use super::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    enabled: bool,
    cash_account_id: Option<Uuid>,
    transfer_account_id: Option<Uuid>,
    qris_account_id: Option<Uuid>,
    revenue_account_id: Uuid,
    tax_account_id: Option<Uuid>,
    version: Option<i64>,
}
async fn context(
    s: &AppState,
    h: &axum::http::HeaderMap,
    write: bool,
) -> Result<AuthContext, ApiError> {
    if write {
        require_trusted_origin(h, &s.app_origin)?;
    }
    let c = authenticated_context(&s.pool, h).await?;
    require_capability(&c, access::POS_MANAGE)?;
    require_capability(
        &c,
        if write {
            access::ACCOUNTING_MANAGE
        } else {
            access::ACCOUNTING_VIEW
        },
    )?;
    Ok(c)
}
pub async fn get(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let c = context(&s, &h, false).await?;
    let row=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('enabled',enabled,'cash_account_id',cash_account_id,'transfer_account_id',transfer_account_id,'qris_account_id',qris_account_id,'revenue_account_id',revenue_account_id,'tax_account_id',tax_account_id,'version',version) FROM pos_ledger_settings WHERE company_id=$1").bind(c.company_id).fetch_optional(&s.pool).await.map_err(database_error)?;
    Ok(Json(row.unwrap_or(Value::Null)))
}
pub async fn save(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Settings>,
) -> Result<Json<Value>, ApiError> {
    let c = context(&s, &h, true).await?;
    if b.enabled
        && b.cash_account_id.is_none()
        && b.transfer_account_id.is_none()
        && b.qris_account_id.is_none()
    {
        return Err(ApiError::BadRequest(
            "configure at least one settlement account",
        ));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    for (id, expected) in [
        (b.cash_account_id, "asset"),
        (b.transfer_account_id, "asset"),
        (b.qris_account_id, "asset"),
        (Some(b.revenue_account_id), "income"),
        (b.tax_account_id, "liability"),
    ] {
        if let Some(id) = id {
            let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounting_accounts WHERE company_id=$1 AND id=$2 AND is_active AND account_type=$3)")
            .bind(c.company_id).bind(id).bind(expected).fetch_one(&mut *tx).await.map_err(database_error)?;
            if !valid {
                return Err(ApiError::BadRequest("account not found or incorrect type"));
            }
        }
    }
    let existing = sqlx::query_scalar::<_, i64>(
        "SELECT version FROM pos_ledger_settings WHERE company_id=$1 FOR UPDATE",
    )
    .bind(c.company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(database_error)?;
    if existing != b.version {
        return Err(ApiError::Conflict(
            "POS ledger settings changed; refresh and retry",
        ));
    }
    let version=sqlx::query_scalar::<_,i64>("INSERT INTO pos_ledger_settings(company_id,enabled,cash_account_id,transfer_account_id,qris_account_id,revenue_account_id,tax_account_id,updated_by) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(company_id) DO UPDATE SET enabled=EXCLUDED.enabled,cash_account_id=EXCLUDED.cash_account_id,transfer_account_id=EXCLUDED.transfer_account_id,qris_account_id=EXCLUDED.qris_account_id,revenue_account_id=EXCLUDED.revenue_account_id,tax_account_id=EXCLUDED.tax_account_id,updated_by=EXCLUDED.updated_by,updated_at=now(),version=pos_ledger_settings.version+1 RETURNING version")
        .bind(c.company_id).bind(b.enabled).bind(b.cash_account_id).bind(b.transfer_account_id).bind(b.qris_account_id).bind(b.revenue_account_id).bind(b.tax_account_id).bind(c.user_id).fetch_one(&mut *tx).await.map_err(database_error)?;
    people::audit(
        &mut tx,
        &c,
        c.company_id,
        "pos.ledger_settings_changed",
        json!({"enabled":b.enabled,"version":version}),
    )
    .await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"version":version})))
}

async fn journal_date(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company: Uuid,
) -> Result<String, ApiError> {
    let date: String = sqlx::query_scalar(
        "SELECT (now() AT TIME ZONE timezone)::date::text FROM companies WHERE id=$1",
    )
    .bind(company)
    .fetch_one(&mut **tx)
    .await
    .map_err(database_error)?;
    let closed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounting_periods WHERE company_id=$1 AND status='closed' AND $2::text::date BETWEEN starts_on AND ends_on)")
        .bind(company).bind(&date).fetch_one(&mut **tx).await.map_err(database_error)?;
    if closed {
        return Err(ApiError::Conflict("accounting period is closed"));
    }
    Ok(date)
}
#[allow(clippy::too_many_arguments)]
pub async fn post_sale(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    c: &AuthContext,
    sale: Uuid,
    receipt: &str,
    method: &str,
    subtotal: i64,
    discount: i64,
    tax: i64,
    total: i64,
) -> Result<Option<Uuid>, ApiError> {
    let settings=sqlx::query_as::<_,(bool,Option<Uuid>,Option<Uuid>,Option<Uuid>,Uuid,Option<Uuid>)>("SELECT enabled,cash_account_id,transfer_account_id,qris_account_id,revenue_account_id,tax_account_id FROM pos_ledger_settings WHERE company_id=$1")
        .bind(c.company_id).fetch_optional(&mut **tx).await.map_err(database_error)?;
    let Some((true, cash, transfer, qris, revenue, tax_account)) = settings else {
        return Ok(None);
    };
    let settlement = match method {
        "cash" => cash,
        "transfer" => transfer,
        "qris" => qris,
        _ => None,
    }
    .ok_or(ApiError::BadRequest(
        "payment method has no settlement account",
    ))?;
    let tax_account = if tax > 0 {
        Some(tax_account.ok_or(ApiError::BadRequest("tax account is not configured"))?)
    } else {
        None
    };
    let mut accounts = vec![(settlement, "asset"), (revenue, "income")];
    if let Some(t) = tax_account {
        accounts.push((t, "liability"));
    }
    for (account, kind) in accounts {
        let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounting_accounts WHERE company_id=$1 AND id=$2 AND is_active AND account_type=$3)")
        .bind(c.company_id).bind(account).bind(kind).fetch_one(&mut **tx).await.map_err(database_error)?;
        if !valid {
            return Err(ApiError::Conflict(
                "configured POS accounting account is inactive or invalid",
            ));
        }
    }
    if total == 0 {
        return Ok(None);
    }
    let date = journal_date(tx, c.company_id).await?;
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO accounting_journals(id,company_id,number,entry_date,status,reference,description,source_type,source_id,created_by) VALUES($1,$2,$3,$4::text::date,'draft',$5,'POS sale','pos_sale',$6,$7)")
        .bind(id).bind(c.company_id).bind(format!("JRN-{}",id.simple())).bind(date).bind(receipt).bind(sale).bind(c.user_id).execute(&mut **tx).await.map_err(database_error)?;
    for (account, debit, credit) in [
        (Some(settlement), total, 0),
        (Some(revenue), 0, subtotal - discount),
        (tax_account, 0, tax),
    ] {
        if let Some(account) = account
            && debit + credit > 0
        {
            sqlx::query("INSERT INTO accounting_journal_lines(id,journal_id,account_id,debit_cents,credit_cents,memo) VALUES($1,$2,$3,$4,$5,'POS sale')")
            .bind(Uuid::now_v7()).bind(id).bind(account).bind(debit).bind(credit).execute(&mut **tx).await.map_err(database_error)?;
        }
    }
    sqlx::query("UPDATE accounting_journals SET status='posted',posted_at=now() WHERE id=$1")
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(database_error)?;
    Ok(Some(id))
}
pub async fn reverse_sale(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    c: &AuthContext,
    sale: Uuid,
    original: Uuid,
) -> Result<Uuid, ApiError> {
    let date = journal_date(tx, c.company_id).await?;
    let id = Uuid::now_v7();
    let reference:Option<String>=sqlx::query_scalar("SELECT reference FROM accounting_journals WHERE id=$1 AND company_id=$2 AND source_type='pos_sale' AND source_id=$3 AND status='posted' FOR SHARE")
        .bind(original).bind(c.company_id).bind(sale).fetch_optional(&mut **tx).await.map_err(database_error)?;
    let reference = reference.ok_or(ApiError::Conflict(
        "original POS journal is missing or invalid",
    ))?;
    sqlx::query("INSERT INTO accounting_journals(id,company_id,number,entry_date,status,reference,description,source_type,source_id,created_by) VALUES($1,$2,$3,$4::text::date,'draft',$5,'POS refund','pos_refund',$6,$7)")
        .bind(id).bind(c.company_id).bind(format!("JRN-{}",id.simple())).bind(date).bind(reference).bind(sale).bind(c.user_id).execute(&mut **tx).await.map_err(database_error)?;
    sqlx::query("INSERT INTO accounting_journal_lines(id,journal_id,account_id,debit_cents,credit_cents,memo) SELECT gen_random_uuid(),$1,account_id,credit_cents,debit_cents,'POS refund reversal' FROM accounting_journal_lines WHERE journal_id=$2")
        .bind(id).bind(original).execute(&mut **tx).await.map_err(database_error)?;
    sqlx::query("UPDATE accounting_journals SET status='posted',posted_at=now() WHERE id=$1")
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(database_error)?;
    Ok(id)
}
