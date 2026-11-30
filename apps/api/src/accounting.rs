use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    code: String,
    name: String,
    account_type: String,
    normal_balance: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalLine {
    account_id: Uuid,
    debit_cents: i64,
    credit_cents: i64,
    #[serde(default)]
    memo: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    entry_date: String,
    reference: String,
    description: String,
    lines: Vec<JournalLine>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Period {
    starts_on: String,
    ends_on: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reconciliation {
    account_id: Uuid,
    statement_date: String,
    statement_balance_cents: i64,
    #[serde(default)]
    note: String,
}
async fn ctx(
    s: &AppState,
    h: &axum::http::HeaderMap,
    write: bool,
) -> Result<AuthContext, ApiError> {
    if write {
        require_trusted_origin(h, &s.app_origin)?;
    }
    let c = authenticated_context(&s.pool, h).await?;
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
pub async fn list(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, false).await?;
    let accounts=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'code',code,'name',name,'type',account_type,'normal_balance',normal_balance) FROM accounting_accounts WHERE company_id=$1 AND is_active ORDER BY code").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let journals=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'number',number,'entry_date',entry_date,'status',status,'reference',reference,'description',description,'period_id',period_id) FROM accounting_journals WHERE company_id=$1 ORDER BY entry_date DESC LIMIT 100").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let periods=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'starts_on',starts_on,'ends_on',ends_on,'status',status) FROM accounting_periods WHERE company_id=$1 ORDER BY starts_on DESC").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let reconciliations=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',r.id,'account_id',r.account_id,'account_code',a.code,'statement_date',r.statement_date,'statement_balance_cents',r.statement_balance_cents,'ledger_balance_cents',r.ledger_balance_cents,'difference_cents',r.statement_balance_cents::numeric-r.ledger_balance_cents::numeric,'statement_balance_cents_exact',r.statement_balance_cents::text,'ledger_balance_cents_exact',r.ledger_balance_cents::text,'difference_cents_exact',(r.statement_balance_cents::numeric-r.ledger_balance_cents::numeric)::text,'note',r.note) FROM accounting_reconciliations r JOIN accounting_accounts a ON a.id=r.account_id WHERE r.company_id=$1 ORDER BY r.statement_date DESC LIMIT 100").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(Json(
        json!({"accounts":accounts,"journals":journals,"periods":periods,"reconciliations":reconciliations}),
    ))
}
pub async fn financial_report(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, false).await?;
    let balances = sqlx::query_scalar::<_, Value>("SELECT jsonb_build_object('code',a.code,'name',a.name,'type',a.account_type,'normal_balance',a.normal_balance,'balance_cents',COALESCE(sum(CASE WHEN j.id IS NULL THEN 0 WHEN a.normal_balance='debit' THEN l.debit_cents::numeric-l.credit_cents::numeric ELSE l.credit_cents::numeric-l.debit_cents::numeric END),0),'balance_cents_exact',COALESCE(sum(CASE WHEN j.id IS NULL THEN 0 WHEN a.normal_balance='debit' THEN l.debit_cents::numeric-l.credit_cents::numeric ELSE l.credit_cents::numeric-l.debit_cents::numeric END),0)::text) FROM accounting_accounts a LEFT JOIN accounting_journal_lines l ON l.account_id=a.id LEFT JOIN accounting_journals j ON j.id=l.journal_id AND j.status='posted' AND j.company_id=a.company_id WHERE a.company_id=$1 GROUP BY a.id ORDER BY a.code")
        .bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let totals = sqlx::query_scalar::<_, Value>("SELECT COALESCE(jsonb_object_agg(account_type,total),'{}'::jsonb) FROM (SELECT a.account_type,COALESCE(sum(CASE WHEN j.id IS NULL THEN 0 WHEN a.normal_balance='debit' THEN l.debit_cents::numeric-l.credit_cents::numeric ELSE l.credit_cents::numeric-l.debit_cents::numeric END),0) total FROM accounting_accounts a LEFT JOIN accounting_journal_lines l ON l.account_id=a.id LEFT JOIN accounting_journals j ON j.id=l.journal_id AND j.status='posted' AND j.company_id=a.company_id WHERE a.company_id=$1 GROUP BY a.account_type) x")
        .bind(c.company_id).fetch_one(&s.pool).await.map_err(database_error)?;
    let totals_exact = sqlx::query_scalar::<_, Value>("SELECT COALESCE(jsonb_object_agg(account_type,total::text),'{}'::jsonb) FROM (SELECT a.account_type,COALESCE(sum(CASE WHEN j.id IS NULL THEN 0 WHEN a.normal_balance='debit' THEN l.debit_cents::numeric-l.credit_cents::numeric ELSE l.credit_cents::numeric-l.debit_cents::numeric END),0) total FROM accounting_accounts a LEFT JOIN accounting_journal_lines l ON l.account_id=a.id LEFT JOIN accounting_journals j ON j.id=l.journal_id AND j.status='posted' AND j.company_id=a.company_id WHERE a.company_id=$1 GROUP BY a.account_type) x")
        .bind(c.company_id).fetch_one(&s.pool).await.map_err(database_error)?;
    Ok(Json(
        json!({"balances":balances,"totals":totals,"totals_exact":totals_exact}),
    ))
}
pub async fn period(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Period>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if !is_date(&b.starts_on) || !is_date(&b.ends_on) || b.ends_on < b.starts_on {
        return Err(ApiError::BadRequest("invalid accounting period"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    let overlaps:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounting_periods WHERE company_id=$1 AND starts_on<=$3::text::date AND ends_on>=$2::text::date)")
        .bind(c.company_id).bind(&b.starts_on).bind(&b.ends_on).fetch_one(&mut *tx).await.map_err(database_error)?;
    if overlaps {
        return Err(ApiError::Conflict("accounting periods must not overlap"));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO accounting_periods(id,company_id,starts_on,ends_on) VALUES($1,$2,$3::text::date,$4::text::date)")
        .bind(id).bind(c.company_id).bind(b.starts_on).bind(b.ends_on).execute(&mut *tx).await.map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"id":id})))
}
pub async fn close_period(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    let changed=sqlx::query("UPDATE accounting_periods SET status='closed',closed_by=$1,closed_at=NOW() WHERE id=$2 AND company_id=$3 AND status='open'").bind(c.user_id).bind(id).bind(c.company_id).execute(&mut *tx).await.map_err(database_error)?.rows_affected();
    if changed == 0 {
        return Err(ApiError::BadRequest("period not found or already closed"));
    }
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"ok":true})))
}
pub async fn reconcile(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Reconciliation>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if !is_date(&b.statement_date) || b.note.len() > 1000 {
        return Err(ApiError::BadRequest("invalid reconciliation"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM accounting_accounts WHERE company_id=$1 AND id=$2)",
    )
    .bind(c.company_id)
    .bind(b.account_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(database_error)?;
    if !exists {
        return Err(ApiError::BadRequest("account not found"));
    }
    let ledger_text=sqlx::query_scalar::<_,String>("SELECT COALESCE(sum(l.debit_cents::numeric-l.credit_cents::numeric),0)::text FROM accounting_journal_lines l JOIN accounting_journals j ON j.id=l.journal_id WHERE j.company_id=$1 AND l.account_id=$2 AND j.status='posted' AND j.entry_date <= $3::text::date")
        .bind(c.company_id).bind(b.account_id).bind(&b.statement_date).fetch_one(&mut *tx).await.map_err(database_error)?;
    let ledger: i64 = ledger_text
        .parse()
        .map_err(|_| ApiError::BadRequest("ledger balance exceeds supported range"))?;
    let difference = b
        .statement_balance_cents
        .checked_sub(ledger)
        .ok_or(ApiError::BadRequest(
            "reconciliation difference exceeds supported range",
        ))?;
    let id = Uuid::now_v7();
    let saved_id=sqlx::query_scalar::<_,Uuid>("INSERT INTO accounting_reconciliations(id,company_id,account_id,statement_date,statement_balance_cents,ledger_balance_cents,note,reconciled_by) VALUES($1,$2,$3,$4::text::date,$5,$6,$7,$8) ON CONFLICT(company_id,account_id,statement_date) DO UPDATE SET statement_balance_cents=EXCLUDED.statement_balance_cents,ledger_balance_cents=EXCLUDED.ledger_balance_cents,note=EXCLUDED.note,reconciled_by=EXCLUDED.reconciled_by RETURNING id")
        .bind(id).bind(c.company_id).bind(b.account_id).bind(&b.statement_date).bind(b.statement_balance_cents).bind(ledger).bind(b.note.trim()).bind(c.user_id).fetch_one(&mut *tx).await.map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(
        json!({"id":saved_id,"ledger_balance_cents":ledger,"difference_cents":difference}),
    ))
}
pub async fn account(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Account>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.code.trim().is_empty()
        || b.name.trim().is_empty()
        || !matches!(
            b.account_type.as_str(),
            "asset" | "liability" | "equity" | "income" | "expense"
        )
        || !matches!(b.normal_balance.as_str(), "debit" | "credit")
    {
        return Err(ApiError::BadRequest("invalid account"));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO accounting_accounts(id,company_id,code,name,account_type,normal_balance) VALUES($1,$2,$3,$4,$5,$6)").bind(id).bind(c.company_id).bind(b.code.trim()).bind(b.name.trim()).bind(b.account_type).bind(b.normal_balance).execute(&s.pool).await.map_err(database_error)?;
    Ok(Json(json!({"id":id})))
}
pub async fn journal(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Journal>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if !(2..=200).contains(&b.lines.len())
        || !is_date(&b.entry_date)
        || b.reference.len() > 120
        || b.description.len() > 1000
        || b.lines.iter().any(|x| {
            x.debit_cents < 0
                || x.credit_cents < 0
                || (x.debit_cents == 0) == (x.credit_cents == 0)
                || x.memo.len() > 500
        })
    {
        return Err(ApiError::BadRequest("invalid journal"));
    }
    let debit = b
        .lines
        .iter()
        .try_fold(0i64, |sum, line| sum.checked_add(line.debit_cents))
        .ok_or(ApiError::BadRequest(
            "journal total exceeds supported range",
        ))?;
    let credit = b
        .lines
        .iter()
        .try_fold(0i64, |sum, line| sum.checked_add(line.credit_cents))
        .ok_or(ApiError::BadRequest(
            "journal total exceeds supported range",
        ))?;
    if debit <= 0 || debit != credit {
        return Err(ApiError::BadRequest("invalid journal"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    let closed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounting_periods WHERE company_id=$1 AND status='closed' AND $2::text::date BETWEEN starts_on AND ends_on)")
        .bind(c.company_id).bind(&b.entry_date).fetch_one(&mut *tx).await.map_err(database_error)?;
    if closed {
        return Err(ApiError::BadRequest("accounting period is closed"));
    }
    let period_id=sqlx::query_scalar::<_,Uuid>("SELECT id FROM accounting_periods WHERE company_id=$1 AND $2::date BETWEEN starts_on AND ends_on ORDER BY starts_on DESC LIMIT 1").bind(c.company_id).bind(&b.entry_date).fetch_optional(&mut *tx).await.map_err(database_error)?;
    if let Some(period) = period_id {
        let open = sqlx::query_scalar::<_, bool>(
            "SELECT status='open' FROM accounting_periods WHERE id=$1",
        )
        .bind(period)
        .fetch_one(&mut *tx)
        .await
        .map_err(database_error)?;
        if !open {
            return Err(ApiError::BadRequest("accounting period is closed"));
        }
    }
    let id = Uuid::now_v7();
    let number = format!("JRN-{}", id.simple());
    sqlx::query("INSERT INTO accounting_journals(id,company_id,period_id,number,entry_date,status,reference,description,created_by) VALUES($1,$2,$3,$4,$5::date,'draft',$6,$7,$8)").bind(id).bind(c.company_id).bind(period_id).bind(number).bind(b.entry_date).bind(b.reference).bind(b.description).bind(c.user_id).execute(&mut *tx).await.map_err(database_error)?;
    for line in b.lines {
        let valid=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM accounting_accounts WHERE id=$1 AND company_id=$2 AND is_active)").bind(line.account_id).bind(c.company_id).fetch_one(&mut *tx).await.map_err(database_error)?;
        if !valid {
            return Err(ApiError::BadRequest("account not found"));
        }
        sqlx::query("INSERT INTO accounting_journal_lines(id,journal_id,account_id,debit_cents,credit_cents,memo) VALUES($1,$2,$3,$4,$5,$6)").bind(Uuid::now_v7()).bind(id).bind(line.account_id).bind(line.debit_cents).bind(line.credit_cents).bind(line.memo).execute(&mut *tx).await.map_err(database_error)?;
    }
    sqlx::query("UPDATE accounting_journals SET status='posted',posted_at=NOW() WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"id":id})))
}
