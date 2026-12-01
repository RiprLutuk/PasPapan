use super::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Customer {
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    phone: String,
    #[serde(default)]
    address: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    description: String,
    quantity: f64,
    unit_price_cents: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Document {
    kind: String,
    counterparty_id: Option<Uuid>,
    issue_date: String,
    due_date: Option<String>,
    #[serde(default)]
    notes: String,
    lines: Vec<Line>,
    idempotency_key: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Payment {
    amount_cents: i64,
    #[serde(default = "method")]
    method: String,
    #[serde(default)]
    reference: String,
    idempotency_key: Option<Uuid>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    #[serde(default)]
    note: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerMapping {
    cash_account_id: Option<Uuid>,
    receivable_account_id: Option<Uuid>,
    payable_account_id: Option<Uuid>,
    revenue_account_id: Option<Uuid>,
    expense_account_id: Option<Uuid>,
}
fn method() -> String {
    "transfer".into()
}
#[allow(clippy::too_many_arguments)]
async fn post_journal(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    user_id: Uuid,
    entry_date: &str,
    reference: &str,
    description: &str,
    source_type: &str,
    source_id: Uuid,
    debit: Uuid,
    credit: Uuid,
    amount: i64,
) -> Result<Uuid, ApiError> {
    let closed_period = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM accounting_periods WHERE company_id=$1 AND status='closed' AND $2::date BETWEEN starts_on AND ends_on)",
    )
    .bind(company_id)
    .bind(entry_date)
    .fetch_one(&mut **tx)
    .await
    .map_err(database_error)?;
    if closed_period {
        return Err(ApiError::BadRequest("accounting period is closed"));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO accounting_journals(id,company_id,number,entry_date,status,reference,description,source_type,source_id,created_by) VALUES($1,$2,$3,$4::date,'draft',$5,$6,$7,$8,$9)").bind(id).bind(company_id).bind(format!("JRN-{}",id.simple())).bind(entry_date).bind(reference).bind(description).bind(source_type).bind(source_id).bind(user_id).execute(&mut **tx).await.map_err(database_error)?;
    for (account, debit_cents, credit_cents) in [(debit, amount, 0), (credit, 0, amount)] {
        sqlx::query("INSERT INTO accounting_journal_lines(id,journal_id,account_id,debit_cents,credit_cents,memo) VALUES($1,$2,$3,$4,$5,$6)").bind(Uuid::now_v7()).bind(id).bind(account).bind(debit_cents).bind(credit_cents).bind(description).execute(&mut **tx).await.map_err(database_error)?;
    }
    sqlx::query("UPDATE accounting_journals SET status='posted',posted_at=NOW() WHERE id=$1")
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(database_error)?;
    Ok(id)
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
    require_capability(&c, access::COMMERCIAL_MANAGE)?;
    Ok(c)
}
pub async fn list(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, false).await?;
    let customers=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'name',name,'email',email,'phone',phone) FROM commercial_customers WHERE company_id=$1 ORDER BY name").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let documents=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',d.id,'kind',d.kind,'number',d.number,'status',d.status,'issue_date',d.issue_date,'due_date',d.due_date,'total_cents',d.total_cents,'total_cents_exact',d.total_cents::text,'paid_cents_exact',COALESCE((SELECT sum(p.amount_cents) FROM commercial_payments p WHERE p.document_id=d.id AND p.company_id=d.company_id),0)::text,'payments',COALESCE((SELECT jsonb_agg(item ORDER BY paid_at DESC,id DESC) FROM (SELECT p.id,p.paid_at,jsonb_build_object('id',p.id,'paid_at',p.paid_at,'amount_cents_exact',p.amount_cents::text,'method',p.method,'reference',p.reference,'journal_posted',p.journal_id IS NOT NULL) item FROM commercial_payments p WHERE p.document_id=d.id AND p.company_id=d.company_id ORDER BY p.paid_at DESC,p.id DESC LIMIT 50) recent),'[]'::jsonb),'approved_at',d.approved_at,'journal_posted',d.journal_id IS NOT NULL,'counterparty',coalesce(c.name,'')) FROM commercial_documents d LEFT JOIN commercial_customers c ON c.id=d.counterparty_id AND c.company_id=d.company_id WHERE d.company_id=$1 ORDER BY d.created_at DESC,d.id DESC LIMIT 100").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    let mapping=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('cash_account_id',cash_account_id,'receivable_account_id',receivable_account_id,'payable_account_id',payable_account_id,'revenue_account_id',revenue_account_id,'expense_account_id',expense_account_id) FROM commercial_ledger_mappings WHERE company_id=$1").bind(c.company_id).fetch_optional(&s.pool).await.map_err(database_error)?;
    Ok(Json(
        json!({"customers":customers,"documents":documents,"ledger_mapping":mapping}),
    ))
}
pub async fn save_mapping(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<LedgerMapping>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    require_capability(&c, access::ACCOUNTING_MANAGE)?;
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    let mut ids = std::collections::HashSet::new();
    for (account, kind) in [
        (b.cash_account_id, "asset"),
        (b.receivable_account_id, "asset"),
        (b.payable_account_id, "liability"),
        (b.revenue_account_id, "income"),
        (b.expense_account_id, "expense"),
    ] {
        if let Some(id) = account {
            let valid: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM accounting_accounts WHERE company_id=$1 AND id=$2 AND account_type=$3 AND is_active)")
                .bind(c.company_id).bind(id).bind(kind).fetch_one(&mut *tx).await.map_err(database_error)?;
            if !valid || !ids.insert(id) {
                return Err(ApiError::BadRequest(
                    "mapping account missing, duplicated, or incorrect type",
                ));
            }
        }
    }
    sqlx::query("INSERT INTO commercial_ledger_mappings(company_id,cash_account_id,receivable_account_id,payable_account_id,revenue_account_id,expense_account_id,updated_by) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(company_id) DO UPDATE SET cash_account_id=EXCLUDED.cash_account_id,receivable_account_id=EXCLUDED.receivable_account_id,payable_account_id=EXCLUDED.payable_account_id,revenue_account_id=EXCLUDED.revenue_account_id,expense_account_id=EXCLUDED.expense_account_id,updated_by=EXCLUDED.updated_by,updated_at=NOW()").bind(c.company_id).bind(b.cash_account_id).bind(b.receivable_account_id).bind(b.payable_account_id).bind(b.revenue_account_id).bind(b.expense_account_id).bind(c.user_id).execute(&mut *tx).await.map_err(database_error)?;
    people::audit(&mut tx,&c,c.company_id,"commercial.ledger_mapping_changed",json!({"cash":b.cash_account_id,"receivable":b.receivable_account_id,"payable":b.payable_account_id,"revenue":b.revenue_account_id,"expense":b.expense_account_id})).await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"ok":true})))
}
pub async fn customer(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Customer>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.name.trim().is_empty() {
        return Err(ApiError::BadRequest("customer name required"));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO commercial_customers(id,company_id,name,email,phone,address) VALUES($1,$2,$3,$4,$5,$6)").bind(id).bind(c.company_id).bind(b.name.trim()).bind(b.email.trim()).bind(b.phone.trim()).bind(b.address.trim()).execute(&s.pool).await.map_err(database_error)?;
    Ok(Json(json!({"id":id})))
}
pub async fn document(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Document>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if !matches!(b.kind.as_str(), "quote" | "invoice" | "vendor_bill")
        || !is_date(&b.issue_date)
        || b.due_date
            .as_ref()
            .is_some_and(|date| !is_date(date) || date < &b.issue_date)
        || b.notes.len() > 4000
        || !(1..=200).contains(&b.lines.len())
    {
        return Err(ApiError::BadRequest("invalid commercial document"));
    }
    let mut line_totals = Vec::with_capacity(b.lines.len());
    let mut total = 0i64;
    for line in &b.lines {
        if line.description.trim().is_empty()
            || line.description.chars().count() > 500
            || !line.quantity.is_finite()
            || line.quantity <= 0.0
            || line.quantity > 99_999_999_999.999
            || line.unit_price_cents < 0
        {
            return Err(ApiError::BadRequest("invalid commercial line"));
        }
        let milli = (line.quantity * 1000.0).round();
        if milli < 1.0 || milli / 1000.0 != line.quantity {
            return Err(ApiError::BadRequest(
                "quantity supports at most three decimal places",
            ));
        }
        let milli = milli as i64;
        let amount = (i128::from(milli) * i128::from(line.unit_price_cents) + 500) / 1000;
        let line_total = i64::try_from(amount)
            .map_err(|_| ApiError::BadRequest("commercial total exceeds supported range"))?;
        total = total.checked_add(line_total).ok_or(ApiError::BadRequest(
            "commercial total exceeds supported range",
        ))?;
        line_totals.push((milli, line_total));
    }
    if total == 0 && b.kind != "quote" {
        return Err(ApiError::BadRequest(
            "invoice and vendor bill totals must be positive",
        ));
    }
    let snapshot = json!({"kind":b.kind,"counterparty_id":b.counterparty_id,"issue_date":b.issue_date,"due_date":b.due_date,"notes":b.notes.trim(),"lines":b.lines.iter().zip(line_totals.iter()).map(|(line,(quantity,_))|json!({"description":line.description.trim(),"quantity_milli":quantity,"unit_price_cents":line.unit_price_cents})).collect::<Vec<_>>()});
    let id = Uuid::now_v7();
    let number = format!("{}-{}", b.kind.to_uppercase(), id.simple());
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    if let Some(key) = b.idempotency_key {
        let prior=sqlx::query_as::<_,(Uuid,String,i64,Option<Uuid>,Value,Option<Uuid>)>("SELECT id,number,total_cents,journal_id,request_snapshot,created_by FROM commercial_documents WHERE company_id=$1 AND idempotency_key=$2")
            .bind(c.company_id).bind(key).fetch_optional(&mut *tx).await.map_err(database_error)?;
        if let Some((id, number, total, journal, previous, actor)) = prior {
            if previous != snapshot || actor != Some(c.user_id) {
                return Err(ApiError::Conflict(
                    "document key already used for a different request",
                ));
            }
            tx.commit().await.map_err(database_error)?;
            return Ok(Json(
                json!({"id":id,"number":number,"total_cents":total,"journal_posted":journal.is_some(),"duplicate":true}),
            ));
        }
    }
    if let Some(customer) = b.counterparty_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM commercial_customers WHERE id=$1 AND company_id=$2)",
        )
        .bind(customer)
        .bind(c.company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(database_error)?;
        if !exists {
            return Err(ApiError::BadRequest("customer not found"));
        }
    }
    sqlx::query("INSERT INTO commercial_documents(id,company_id,kind,number,counterparty_id,status,issue_date,due_date,total_cents,notes,created_by,idempotency_key,request_snapshot) VALUES($1,$2,$3,$4,$5,'issued',$6::date,$7::date,$8,$9,$10,$11,$12)").bind(id).bind(c.company_id).bind(&b.kind).bind(&number).bind(b.counterparty_id).bind(&b.issue_date).bind(b.due_date).bind(total).bind(b.notes.trim()).bind(c.user_id).bind(b.idempotency_key).bind(b.idempotency_key.map(|_|snapshot)).execute(&mut *tx).await.map_err(database_error)?;
    for (x, (milli, line_total)) in b.lines.into_iter().zip(line_totals) {
        let quantity = format!("{}.{:03}", milli / 1000, milli % 1000);
        sqlx::query("INSERT INTO commercial_document_lines(id,document_id,description,quantity,unit_price_cents,total_cents) VALUES($1,$2,$3,$4::text::numeric,$5,$6)").bind(Uuid::now_v7()).bind(id).bind(x.description.trim()).bind(quantity).bind(x.unit_price_cents).bind(line_total).execute(&mut *tx).await.map_err(database_error)?;
    }
    let mapping=sqlx::query_as::<_,(Option<Uuid>,Option<Uuid>,Option<Uuid>,Option<Uuid>,Option<Uuid>)>("SELECT cash_account_id,receivable_account_id,payable_account_id,revenue_account_id,expense_account_id FROM commercial_ledger_mappings WHERE company_id=$1").bind(c.company_id).fetch_optional(&mut *tx).await.map_err(database_error)?;
    let journal = match (b.kind.as_str(), mapping) {
        ("invoice", Some((_, Some(receivable), _, Some(revenue), _))) => Some(
            post_journal(
                &mut tx,
                c.company_id,
                c.user_id,
                &b.issue_date,
                &number,
                &format!("Invoice {number}"),
                "commercial_invoice",
                id,
                receivable,
                revenue,
                total,
            )
            .await?,
        ),
        ("vendor_bill", Some((_, _, Some(payable), _, Some(expense)))) => Some(
            post_journal(
                &mut tx,
                c.company_id,
                c.user_id,
                &b.issue_date,
                &number,
                &format!("Vendor bill {number}"),
                "commercial_vendor_bill",
                id,
                expense,
                payable,
                total,
            )
            .await?,
        ),
        _ => None,
    };
    if let Some(journal_id) = journal {
        sqlx::query("UPDATE commercial_documents SET journal_id=$1 WHERE id=$2")
            .bind(journal_id)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(database_error)?;
    }
    tx.commit().await.map_err(database_error)?;
    Ok(Json(
        json!({"id":id,"number":number,"total_cents":total,"journal_posted":journal.is_some(),"duplicate":false}),
    ))
}
pub async fn payment(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<Payment>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.amount_cents <= 0
        || b.method.trim().is_empty()
        || b.method.chars().count() > 80
        || b.reference.chars().count() > 120
    {
        return Err(ApiError::BadRequest("invalid payment"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, c.company_id).await?;
    if let Some(key) = b.idempotency_key {
        let prior = sqlx::query_as::<_,(Uuid,Uuid,i64,String,String,Option<Uuid>,Option<Uuid>)>("SELECT id,document_id,amount_cents,method,reference,created_by,journal_id FROM commercial_payments WHERE company_id=$1 AND idempotency_key=$2")
            .bind(c.company_id).bind(key).fetch_optional(&mut *tx).await.map_err(database_error)?;
        if let Some((payment, document, amount, method, reference, actor, journal)) = prior {
            if document != id
                || amount != b.amount_cents
                || method != b.method.trim()
                || reference != b.reference.trim()
                || actor != Some(c.user_id)
            {
                return Err(ApiError::Conflict(
                    "payment key already used for a different request",
                ));
            }
            tx.commit().await.map_err(database_error)?;
            return Ok(Json(
                json!({"ok":true,"id":payment,"journal_posted":journal.is_some(),"duplicate":true}),
            ));
        }
    }
    let document=sqlx::query_as::<_,(String,String,i64,Option<Uuid>)>("SELECT kind,issue_date::text,total_cents,journal_id FROM commercial_documents WHERE id=$1 AND company_id=$2 AND status='issued' FOR UPDATE").bind(id).bind(c.company_id).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::BadRequest("unpaid document not found"))?;
    if !matches!(document.0.as_str(), "invoice" | "vendor_bill") {
        return Err(ApiError::BadRequest(
            "only invoices and vendor bills can be paid",
        ));
    }
    let paid_text=sqlx::query_scalar::<_,String>("SELECT COALESCE(sum(amount_cents),0)::text FROM commercial_payments WHERE company_id=$1 AND document_id=$2")
        .bind(c.company_id).bind(id).fetch_one(&mut *tx).await.map_err(database_error)?;
    let paid: i64 = paid_text
        .parse()
        .map_err(|_| ApiError::Conflict("existing payment total exceeds supported range"))?;
    let outstanding = document
        .2
        .checked_sub(paid)
        .filter(|value| *value > 0)
        .ok_or(ApiError::Conflict("document has no outstanding balance"))?;
    if b.amount_cents > outstanding {
        return Err(ApiError::BadRequest("payment exceeds outstanding balance"));
    }
    let payment_date: String = sqlx::query_scalar(
        "SELECT (now() AT TIME ZONE timezone)::date::text FROM companies WHERE id=$1",
    )
    .bind(c.company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(database_error)?;
    if payment_date < document.1 {
        return Err(ApiError::BadRequest(
            "payment cannot precede the document date",
        ));
    }
    let payment_id = Uuid::now_v7();
    sqlx::query("INSERT INTO commercial_payments(id,company_id,document_id,amount_cents,method,reference,created_by,idempotency_key) VALUES($1,$2,$3,$4,$5,$6,$7,$8)").bind(payment_id).bind(c.company_id).bind(id).bind(b.amount_cents).bind(b.method.trim()).bind(b.reference.trim()).bind(c.user_id).bind(b.idempotency_key).execute(&mut *tx).await.map_err(database_error)?;
    let journal = if let Some(original) = document.3 {
        let source_type = if document.0 == "invoice" {
            "commercial_invoice"
        } else {
            "commercial_vendor_bill"
        };
        let control: Vec<Uuid> = sqlx::query_scalar("SELECT l.account_id FROM accounting_journals j JOIN accounting_journal_lines l ON l.journal_id=j.id JOIN accounting_accounts a ON a.id=l.account_id AND a.company_id=j.company_id WHERE j.id=$1 AND j.company_id=$2 AND j.source_type=$3 AND j.source_id=$4 AND j.status='posted' AND (($3='commercial_invoice' AND l.debit_cents>0 AND a.account_type='asset') OR ($3='commercial_vendor_bill' AND l.credit_cents>0 AND a.account_type='liability'))")
            .bind(original).bind(c.company_id).bind(source_type).bind(id).fetch_all(&mut *tx).await.map_err(database_error)?;
        if control.len() != 1 {
            return Err(ApiError::Conflict(
                "original commercial journal is missing or invalid",
            ));
        }
        let cash=sqlx::query_scalar::<_,Uuid>("SELECT a.id FROM commercial_ledger_mappings m JOIN accounting_accounts a ON a.id=m.cash_account_id AND a.company_id=m.company_id WHERE m.company_id=$1 AND a.is_active AND a.account_type='asset'")
            .bind(c.company_id).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::Conflict("active cash account is required for payment"))?;
        if cash == control[0] {
            return Err(ApiError::Conflict("cash and control accounts must differ"));
        }
        let (debit, credit) = if document.0 == "invoice" {
            (cash, control[0])
        } else {
            (control[0], cash)
        };
        Some(
            post_journal(
                &mut tx,
                c.company_id,
                c.user_id,
                &payment_date,
                b.reference.trim(),
                "Commercial payment",
                "commercial_payment",
                payment_id,
                debit,
                credit,
                b.amount_cents,
            )
            .await?,
        )
    } else {
        None
    };
    if let Some(journal_id) = journal {
        sqlx::query("UPDATE commercial_payments SET journal_id=$1 WHERE id=$2")
            .bind(journal_id)
            .bind(payment_id)
            .execute(&mut *tx)
            .await
            .map_err(database_error)?;
    }
    sqlx::query("UPDATE commercial_documents SET status=CASE WHEN COALESCE((SELECT sum(amount_cents) FROM commercial_payments WHERE document_id=$1),0)>=total_cents THEN 'paid' ELSE status END WHERE id=$1").bind(id).execute(&mut *tx).await.map_err(database_error)?;
    people::audit(
        &mut tx,
        &c,
        payment_id,
        "commercial.payment_recorded",
        json!({"document_id":id,"amount_cents":b.amount_cents,"journal_id":journal}),
    )
    .await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(
        json!({"ok":true,"id":payment_id,"journal_posted":journal.is_some(),"duplicate":false}),
    ))
}
pub async fn approve(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<Approval>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.note.chars().count() > 1000 {
        return Err(ApiError::BadRequest("approval note too long"));
    }
    let updated=sqlx::query("UPDATE commercial_documents SET approved_by=$1,approved_at=NOW(),approval_note=$2 WHERE id=$3 AND company_id=$4 AND approved_at IS NULL AND status='issued'")
        .bind(c.user_id).bind(b.note.trim()).bind(id).bind(c.company_id).execute(&s.pool).await.map_err(database_error)?.rows_affected();
    if updated == 0 {
        return Err(ApiError::BadRequest(
            "document not found or already approved",
        ));
    }
    Ok(Json(json!({"ok":true})))
}

pub async fn document_pdf(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h, false).await?;
    let document = sqlx::query_as::<_, (String, String, String, String, Option<String>, i64, String, Option<String>, Option<String>)>(
        "SELECT d.kind,d.number,d.status,d.issue_date::text,d.due_date::text,d.total_cents,d.notes,c.name,d.approved_at::text FROM commercial_documents d LEFT JOIN commercial_customers c ON c.id=d.counterparty_id AND c.company_id=d.company_id WHERE d.id=$1 AND d.company_id=$2",
    )
    .bind(id)
    .bind(c.company_id)
    .fetch_optional(&s.pool)
    .await
    .map_err(database_error)?
    .ok_or(ApiError::BadRequest("document not found"))?;
    let lines = sqlx::query_as::<_, (String, String, i64, i64)>(
        "SELECT description,quantity::text,unit_price_cents,total_cents FROM commercial_document_lines WHERE document_id=$1 ORDER BY id",
    )
    .bind(id)
    .fetch_all(&s.pool)
    .await
    .map_err(database_error)?;
    let mut content = vec![
        format!("{} — {}", document.0.to_uppercase(), document.1),
        format!("Status: {}", document.2),
        format!("Issue date: {}", document.3),
        format!(
            "Counterparty: {}",
            document.7.unwrap_or_else(|| "—".to_owned())
        ),
    ];
    if let Some(due_date) = document.4 {
        content.push(format!("Due date: {due_date}"));
    }
    content.push(String::new());
    content.extend(
        lines
            .into_iter()
            .map(|(description, quantity, price, total)| {
                format!(
                    "{description} — {quantity} x Rp {} = Rp {}",
                    format_rupiah_cents(price),
                    format_rupiah_cents(total)
                )
            }),
    );
    content.push(String::new());
    content.push(format!("TOTAL: Rp {}", format_rupiah_cents(document.5)));
    if !document.6.is_empty() {
        content.push(format!("Notes: {}", document.6));
    }
    if let Some(approved_at) = document.8 {
        content.push(format!("Approved at: {approved_at}"));
    }
    Ok(crate::reports::pdf_response(
        &format!("{}.pdf", document.1),
        "PasPapan commercial document",
        content,
    ))
}

fn format_rupiah_cents(cents: i64) -> String {
    let value = i128::from(cents);
    let sign = if value < 0 { "-" } else { "" };
    let amount = value.abs();
    format!("{sign}{}.{:02}", amount / 100, amount % 100)
}

#[cfg(test)]
mod commercial_pdf_tests {
    use super::format_rupiah_cents;

    #[test]
    fn cents_are_rendered_as_rupiah_without_float_rounding() {
        assert_eq!(format_rupiah_cents(100_000), "1000.00");
        assert_eq!(format_rupiah_cents(101), "1.01");
        assert_eq!(format_rupiah_cents(-1), "-0.01");
        assert_eq!(format_rupiah_cents(i64::MIN), "-92233720368547758.08");
    }
}
