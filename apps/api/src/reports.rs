use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    report_key: String,
    format: String,
    frequency: String,
    recipient_email: String,
}
async fn ctx(s: &AppState, h: &axum::http::HeaderMap) -> Result<AuthContext, ApiError> {
    let c = authenticated_context(&s.pool, h).await?;
    require_capability(&c, access::REPORTS_VIEW)?;
    Ok(c)
}
fn require_report_domain(context: &AuthContext, key: &str) -> Result<(), ApiError> {
    let capability = paspapan_adapters::report_access::required_capability(key)
        .ok_or(ApiError::BadRequest("unknown report"))?;
    require_capability(context, capability)
}
fn csv_cell(value: &str) -> String {
    let dangerous = value.starts_with(['\t', '\r', '\n'])
        || value.trim_start().starts_with(['=', '+', '-', '@']);
    format!(
        "\"{}{}\"",
        if dangerous { "'" } else { "" },
        value.replace('"', "\"\"")
    )
}

fn csv_response(filename: &str, header_line: &str, mut rows: Vec<Vec<String>>) -> Response {
    let partial = rows.len() > 10_000;
    rows.truncate(10_000);
    let filename = if partial {
        filename.replace(".csv", "-partial.csv")
    } else {
        filename.to_owned()
    };
    let mut out = format!("{header_line}\n");
    for row in rows {
        out.push_str(
            &row.into_iter()
                .map(|value| csv_cell(&value))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push('\n');
    }
    (
        ([
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::HeaderName::from_static("x-report-truncated"),
                if partial { "true" } else { "false" },
            ),
            (
                header::CONTENT_DISPOSITION,
                &format!("attachment; filename={filename}"),
            ),
        ]),
        out,
    )
        .into_response()
}
pub(crate) fn pdf_response(filename: &str, title: &str, lines: Vec<String>) -> Response {
    let bytes = paspapan_adapters::pdf::render(title, &lines);
    (
        [
            (header::CONTENT_TYPE, "application/pdf"),
            (
                header::CONTENT_DISPOSITION,
                &format!("attachment; filename={filename}"),
            ),
        ],
        bytes,
    )
        .into_response()
}

async fn pdf_lines(s: &AppState, company_id: Uuid, key: &str) -> Result<Vec<String>, ApiError> {
    if key == "attendance" {
        let rows = sqlx::query_as::<_, paspapan_adapters::report_access::AttendanceExportRow>(
            paspapan_adapters::report_access::ATTENDANCE_EXPORT_SQL,
        )
        .bind(company_id)
        .bind(1_001_i64)
        .fetch_all(&s.pool)
        .await
        .map_err(database_error)?;
        return Ok(rows
            .into_iter()
            .map(|r| [r.0, r.1, r.2, r.3, r.4, r.5, r.6].join(" | "))
            .collect());
    }
    if key == "payroll" {
        let rows = sqlx::query_as::<_, paspapan_adapters::report_access::PayrollExportRow>(
            paspapan_adapters::report_access::PAYROLL_EXPORT_SQL,
        )
        .bind(company_id)
        .bind(1_001_i64)
        .fetch_all(&s.pool)
        .await
        .map_err(database_error)?;
        return Ok(rows
            .into_iter()
            .map(|r| [r.0, r.1, r.2, r.3, r.4, r.5].join(" | "))
            .collect());
    }
    if key == "pos" {
        return sqlx::query_scalar::<_,String>("SELECT concat(receipt_number,' | ',created_at::date::text,' | ',status,' | ',total_cents::text,' cents') FROM pos_sales WHERE company_id=$1 ORDER BY created_at DESC,id DESC LIMIT 1001").bind(company_id).fetch_all(&s.pool).await.map_err(database_error);
    }
    let rows=match key {"leave"=>sqlx::query_scalar::<_,String>("SELECT concat(u.full_name,' — ',r.starts_on::text,' s/d ',r.ends_on::text,' — ',r.status) FROM workforce_requests r JOIN users u ON u.id=r.user_id WHERE r.company_id=$1 AND r.kind='leave' ORDER BY r.created_at DESC LIMIT 1001").bind(company_id).fetch_all(&s.pool).await.map_err(database_error)?,_=>sqlx::query_scalar::<_,String>("SELECT concat(j.number,' — ',j.entry_date::text,' — ',a.code,' — D ',l.debit_cents::text,' / K ',l.credit_cents::text) FROM accounting_journals j JOIN accounting_journal_lines l ON l.journal_id=j.id JOIN accounting_accounts a ON a.id=l.account_id WHERE j.company_id=$1 AND j.status='posted' ORDER BY j.entry_date DESC LIMIT 1001").bind(company_id).fetch_all(&s.pool).await.map_err(database_error)?};
    Ok(rows)
}
pub async fn report_pdf(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(key): Path<String>,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h).await?;
    if !matches!(
        key.as_str(),
        "attendance" | "payroll" | "leave" | "accounting" | "pos"
    ) {
        return Err(ApiError::BadRequest("unknown report"));
    }
    require_report_domain(&c, &key)?;
    let mut lines = pdf_lines(&s, c.company_id, &key).await?;
    let partial = lines.len() > 1_000;
    lines.truncate(1_000);
    if partial {
        lines.insert(
            0,
            "PARTIAL REPORT: only the newest 1,000 rows are included.".to_owned(),
        );
    }
    let filename = if partial {
        format!("{key}-report-partial.pdf")
    } else {
        format!("{key}-report.pdf")
    };
    let mut response = pdf_response(&filename, &format!("PasPapan — {} report", key), lines);
    response.headers_mut().insert(
        "x-report-truncated",
        axum::http::HeaderValue::from_static(if partial { "true" } else { "false" }),
    );
    Ok(response)
}
pub async fn attendance_csv(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h).await?;
    require_report_domain(&c, "attendance")?;
    let rows = sqlx::query_as::<_, paspapan_adapters::report_access::AttendanceExportRow>(
        paspapan_adapters::report_access::ATTENDANCE_EXPORT_SQL,
    )
    .bind(c.company_id)
    .bind(10_001_i64)
    .fetch_all(&s.pool)
    .await
    .map_err(database_error)?;
    Ok(csv_response(
        "attendance-report.csv",
        paspapan_adapters::report_access::ATTENDANCE_EXPORT_HEADER,
        rows.into_iter()
            .map(|r| vec![r.0, r.1, r.2, r.3, r.4, r.5, r.6])
            .collect(),
    ))
}
pub async fn payroll_csv(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h).await?;
    require_report_domain(&c, "payroll")?;
    let rows = sqlx::query_as::<_, paspapan_adapters::report_access::PayrollExportRow>(
        paspapan_adapters::report_access::PAYROLL_EXPORT_SQL,
    )
    .bind(c.company_id)
    .bind(10_001_i64)
    .fetch_all(&s.pool)
    .await
    .map_err(database_error)?;
    Ok(csv_response(
        "payroll-report.csv",
        paspapan_adapters::report_access::PAYROLL_EXPORT_HEADER,
        rows.into_iter()
            .map(|row| vec![row.0, row.1, row.2, row.3, row.4, row.5])
            .collect(),
    ))
}
pub async fn leave_csv(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h).await?;
    require_report_domain(&c, "leave")?;
    let rows=sqlx::query_as::<_,(String,String,String,String,String,String)>("SELECT u.full_name,u.email,r.starts_on::text,r.ends_on::text,r.status,r.reason FROM workforce_requests r JOIN users u ON u.id=r.user_id WHERE r.company_id=$1 AND r.kind='leave' ORDER BY r.created_at DESC LIMIT 10001").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(csv_response(
        "leave-report.csv",
        "employee,email,starts_on,ends_on,status,reason",
        rows.into_iter()
            .map(|row| vec![row.0, row.1, row.2, row.3, row.4, row.5])
            .collect(),
    ))
}
pub async fn accounting_csv(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h).await?;
    require_report_domain(&c, "accounting")?;
    let rows=sqlx::query_as::<_,(String,String,String,String,i64,i64,String)>("SELECT j.number,j.entry_date::text,j.reference,a.code,l.debit_cents,l.credit_cents,j.description FROM accounting_journals j JOIN accounting_journal_lines l ON l.journal_id=j.id JOIN accounting_accounts a ON a.id=l.account_id WHERE j.company_id=$1 AND j.status='posted' ORDER BY j.entry_date DESC,j.number LIMIT 10001").bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(csv_response(
        "accounting-ledger.csv",
        "journal,entry_date,reference,account,debit_cents,credit_cents,description",
        rows.into_iter()
            .map(|row| {
                vec![
                    row.0,
                    row.1,
                    row.2,
                    row.3,
                    row.4.to_string(),
                    row.5.to_string(),
                    row.6,
                ]
            })
            .collect(),
    ))
}
/// POS sale amounts are integer cents; refunds are separate statuses, not positive revenue.
pub async fn pos_csv(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let c = ctx(&s, &h).await?;
    require_report_domain(&c, "pos")?;
    let rows=sqlx::query_as::<_,(String,String,String,String,i64,i64,i64,i64,String,String)>("SELECT p.receipt_number,p.created_at::text,p.status,p.payment_method,p.subtotal_cents,p.discount_cents,p.tax_cents,p.total_cents,COALESCE(u.full_name,''),COALESCE(p.refunded_at::text,'') FROM pos_sales p LEFT JOIN users u ON u.id=p.cashier_id WHERE p.company_id=$1 ORDER BY p.created_at DESC,p.id DESC LIMIT 10001")
        .bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(csv_response(
        "pos-sales.csv",
        "receipt,created_at,status,payment_method,subtotal_cents,discount_cents,tax_cents,total_cents,cashier,refunded_at",
        rows.into_iter()
            .map(|r| {
                vec![
                    r.0,
                    r.1,
                    r.2,
                    r.3,
                    r.4.to_string(),
                    r.5.to_string(),
                    r.6.to_string(),
                    r.7.to_string(),
                    r.8,
                    r.9,
                ]
            })
            .collect(),
    ))
}

pub async fn schedules(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Vec<Value>>, ApiError> {
    let c = ctx(&s, &h).await?;
    let allowed: Vec<&str> = ["attendance", "payroll", "leave", "accounting", "pos"]
        .into_iter()
        .filter(|key| {
            paspapan_adapters::report_access::required_capability(key)
                .is_some_and(|permission| c.capabilities.iter().any(|p| p == permission))
        })
        .collect();
    let rows=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',id,'report_key',report_key,'format',format,'frequency',frequency,'recipient_email',recipient_email,'is_active',is_active,'next_run_at',next_run_at,'version',version) FROM report_schedules WHERE company_id=$1 AND report_key=ANY($2) ORDER BY created_at DESC")
        .bind(c.company_id).bind(allowed).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(Json(rows))
}
pub async fn create_schedule(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Schedule>,
) -> Result<Json<Value>, ApiError> {
    require_trusted_origin(&h, &s.app_origin)?;
    let c = ctx(&s, &h).await?;
    require_report_domain(&c, &b.report_key)?;
    if !matches!(
        b.report_key.as_str(),
        "attendance" | "payroll" | "leave" | "accounting" | "pos"
    ) || !matches!(b.format.as_str(), "csv" | "pdf")
        || !matches!(b.frequency.as_str(), "daily" | "weekly" | "monthly")
        || !b.recipient_email.contains('@')
        || b.recipient_email.len() > 320
    {
        return Err(ApiError::BadRequest("invalid report schedule"));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO report_schedules(id,company_id,report_key,format,frequency,recipient_email,next_run_at,created_by) VALUES($1,$2,$3,$4,$5,$6,NOW(),$7)").bind(id).bind(c.company_id).bind(b.report_key).bind(b.format).bind(b.frequency).bind(b.recipient_email.trim()).bind(c.user_id).execute(&s.pool).await.map_err(database_error)?;
    Ok(Json(json!({"id":id})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleStatus {
    active: bool,
    version: i64,
}

pub async fn set_schedule_status(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<ScheduleStatus>,
) -> Result<Json<Value>, ApiError> {
    require_trusted_origin(&h, &s.app_origin)?;
    let c = ctx(&s, &h).await?;
    if b.version < 1 {
        return Err(ApiError::BadRequest("invalid schedule version"));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    let existing=sqlx::query_as::<_,(String,bool,i64)>("SELECT report_key,is_active,version FROM report_schedules WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(id).bind(c.company_id).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::BadRequest("report schedule not found"))?;
    require_report_domain(&c, &existing.0)?;
    if existing.2 != b.version {
        return Err(ApiError::Conflict("schedule changed; refresh and retry"));
    }
    if existing.1 == b.active {
        return Err(ApiError::Conflict("schedule already has that status"));
    }
    let version=sqlx::query_scalar::<_,i64>("UPDATE report_schedules SET is_active=$1,version=version+1,next_run_at=CASE WHEN $1 THEN now() ELSE NULL END WHERE id=$2 AND company_id=$3 RETURNING version")
        .bind(b.active).bind(id).bind(c.company_id).fetch_one(&mut *tx).await.map_err(database_error)?;
    people::audit(
        &mut tx,
        &c,
        id,
        "report.schedule_status_changed",
        json!({"active":b.active,"report_key":existing.0,"version":version}),
    )
    .await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(json!({"id":id,"active":b.active,"version":version})))
}

#[cfg(test)]
mod csv_tests {
    use super::csv_cell;
    #[test]
    fn spreadsheet_formulas_are_neutralized_even_after_whitespace() {
        assert_eq!(csv_cell("  =1+1"), "\"'  =1+1\"");
        assert_eq!(csv_cell("\t@cmd"), "\"'\t@cmd\"");
        assert_eq!(csv_cell("Rina, \"A\""), "\"Rina, \"\"A\"\"\"");
    }
}
