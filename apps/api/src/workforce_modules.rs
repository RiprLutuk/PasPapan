use super::*;
use axum::extract::{Path, Query};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct ModuleQuery {
    pub offset: Option<i64>,
    pub limit: Option<i64>,
    pub search: Option<String>,
    pub module: Option<String>,
    pub month: Option<String>,
    pub mine: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateWorkspaceRecordRequest {
    pub module_key: String,
    pub title: String,
    pub detail: String,
    pub status: Option<String>,
    pub amount: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateWorkspaceRecordStatusRequest {
    pub status: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePayrollRequest {
    pub calculation: Option<payroll_rules::Input>,
    pub period_start: String,
    pub period_end: String,
    pub status: Option<String>,
    pub user_id: Option<String>,
    pub gross_amount: Option<i64>,
    pub deduction_amount: Option<i64>,
    pub version: Option<i64>,
}

fn require_module_access(context: &AuthContext, module_key: &str) -> Result<(), ApiError> {
    if module_key.starts_with("/admin") {
        require_capability(context, access::WORKSPACE_RECORDS_MANAGE)
    } else {
        Ok(())
    }
}

fn can_manage_workspace_records(context: &AuthContext) -> bool {
    context
        .capabilities
        .iter()
        .any(|capability| capability == access::WORKSPACE_RECORDS_MANAGE)
}

fn require_record_mutation_access(
    context: &AuthContext,
    module_key: &str,
    created_by: Uuid,
) -> Result<(), ApiError> {
    if can_manage_workspace_records(context) {
        return Ok(());
    }
    if !module_key.starts_with("/admin") && created_by == context.user_id {
        return Ok(());
    }
    Err(ApiError::Forbidden)
}

pub async fn overview(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    require_capability(&context, access::DASHBOARD_VIEW)?;

    let employee_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_memberships WHERE company_id = $1 AND employment_status = 'active'",
    )
    .bind(context.company_id)
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    let today_present_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT a.user_id) FROM attendances a JOIN companies c ON c.id=a.company_id WHERE a.company_id = $1 AND a.attendance_date = (now() AT TIME ZONE c.timezone)::date AND a.checked_in_at IS NOT NULL",
    )
    .bind(context.company_id)
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    let pending_requests_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workforce_requests WHERE company_id = $1 AND status IN ('pending_manager', 'pending_admin')",
    )
    .bind(context.company_id)
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    let active_locations_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM attendance_locations WHERE company_id = $1 AND active = true",
    )
    .bind(context.company_id)
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    let recent_attendances = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_build_object(
            'id', a.id,
            'full_name', u.full_name,
            'date', a.attendance_date::text,
            'checked_in_at', to_char(a.checked_in_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone), 'HH24:MI'),
            'checked_out_at', to_char(a.checked_out_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone), 'HH24:MI'),
            'location_name', COALESCE(l.name, 'Lokasi kerja')
        )
        FROM attendances a
        JOIN users u ON u.id = a.user_id
        JOIN companies c ON c.id = a.company_id
        LEFT JOIN attendance_locations l ON l.company_id = a.company_id AND l.id = a.check_in_location_id
        WHERE a.company_id = $1
        ORDER BY a.attendance_date DESC, a.checked_in_at DESC NULLS LAST
        LIMIT 8",
    )
    .bind(context.company_id)
    .fetch_all(&state.pool)
    .await
    .map_err(database_error)?;

    let recent_audit_events = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_build_object(
            'id', e.id,
            'event_type', e.event_type,
            'actor_name', COALESCE(u.full_name, 'Sistem'),
            'subject_type', e.subject_type,
            'created_at', to_char(e.occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI')
        )
        FROM audit_events e
        LEFT JOIN users u ON u.id = e.actor_id
        WHERE e.company_id = $1
        ORDER BY e.occurred_at DESC
        LIMIT 8",
    )
    .bind(context.company_id)
    .fetch_all(&state.pool)
    .await
    .map_err(database_error)?;

    let attendance_trend = sqlx::query_scalar::<_,Value>(
        "SELECT jsonb_build_object('date',d.day::date::text,
          'present',(SELECT count(DISTINCT a.user_id) FROM attendances a WHERE a.company_id=c.id AND a.attendance_date=d.day::date AND a.checked_in_at IS NOT NULL),
          'scheduled',(SELECT count(*) FROM shift_assignments s WHERE s.company_id=c.id AND s.work_date=d.day::date))
         FROM companies c CROSS JOIN LATERAL generate_series((now() AT TIME ZONE c.timezone)::date-13,(now() AT TIME ZONE c.timezone)::date,interval '1 day') d(day)
         WHERE c.id=$1 ORDER BY d.day",
    ).bind(context.company_id).fetch_all(&state.pool).await.map_err(database_error)?;
    let request_breakdown=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('kind',kind,'status',status,'count',count(*)) FROM workforce_requests WHERE company_id=$1 AND status IN ('pending_manager','pending_admin') GROUP BY kind,status ORDER BY kind,status")
        .bind(context.company_id).fetch_all(&state.pool).await.map_err(database_error)?;
    let allowed = |permission: &str| context.capabilities.iter().any(|p| p == permission);
    let traffic=allowed(access::SYSTEM_VIEW).then(||json!({"started_at":state.traffic.started_at(),"buckets":state.traffic.snapshot(context.company_id),"failures":state.traffic.failures(context.company_id)}));
    Ok(Json(json!({
        "employee_count": employee_count,
        "today_present_count": today_present_count,
        "pending_requests_count": pending_requests_count,
        "active_locations_count": active_locations_count,
        "recent_attendances": if allowed(access::ATTENDANCES_VIEW) { recent_attendances } else { vec![] },
        "recent_audit_events": if allowed(access::AUDIT_VIEW) { recent_audit_events } else { vec![] },
        "attendance_trend": attendance_trend,
        "request_breakdown": request_breakdown,
        "traffic": traffic
    })))
}

pub async fn attendances(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(query): Query<ModuleQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    require_capability(&context, access::ATTENDANCES_VIEW)?;

    let month_prefix = query.month.unwrap_or_default();
    let offset = query.offset.unwrap_or(0);
    let limit = query.limit.unwrap_or(200);
    let search = query.search.unwrap_or_default();
    if offset < 0 || !(1..=200).contains(&limit) || search.len() > 200 {
        return Err(ApiError::BadRequest("invalid attendance pagination"));
    }
    if !month_prefix.is_empty() && !is_month(&month_prefix) {
        return Err(ApiError::BadRequest("invalid attendance month"));
    }
    let rows = sqlx::query_scalar::<_, Value>(
        "WITH entries AS (
          SELECT a.id::text AS id,a.user_id,u.full_name,u.email,ep.employee_code,a.attendance_date::text AS date,
            to_char(a.checked_in_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone),'HH24:MI') AS checked_in_at,
            to_char(a.checked_out_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone),'HH24:MI') AS checked_out_at,
            CASE WHEN a.work_mode='wfh' THEN 'WFH' ELSE COALESCE(loc.name,'Lokasi kerja') END AS location_name,
            CASE WHEN legacy.source_record->>'status'='late' THEN 'Terlambat'
                 WHEN a.checked_in_at IS NOT NULL AND a.checked_out_at IS NOT NULL THEN 'Lengkap'
                 WHEN a.checked_in_at IS NOT NULL THEN 'Sudah masuk' ELSE 'Belum tercatat' END AS status,
            legacy.source_record->>'note' AS legacy_note
          FROM attendances a JOIN users u ON u.id=a.user_id JOIN companies c ON c.id=a.company_id
          LEFT JOIN employee_profiles ep ON ep.company_id=a.company_id AND ep.user_id=a.user_id
          LEFT JOIN attendance_locations loc ON loc.company_id=a.company_id AND loc.id=a.check_in_location_id
          LEFT JOIN legacy_attendance_imports legacy ON legacy.company_id=a.company_id AND legacy.attendance_id=a.id
          WHERE a.company_id=$1
          UNION ALL
          SELECT 'legacy:'||legacy.source_label||':'||legacy.source_company_id::text||':'||legacy.source_attendance_id,
            legacy.user_id,u.full_name,u.email,ep.employee_code,legacy.source_record->>'date',NULL::text,NULL::text,
            'Catatan migrasi',CASE legacy.source_record->>'status' WHEN 'sick' THEN 'Sakit' WHEN 'excused' THEN 'Izin' WHEN 'absent' THEN 'Tidak hadir' ELSE 'Perlu tinjauan' END,legacy.source_record->>'note'
          FROM legacy_attendance_imports legacy JOIN users u ON u.id=legacy.user_id
          LEFT JOIN employee_profiles ep ON ep.company_id=legacy.company_id AND ep.user_id=legacy.user_id
          WHERE legacy.company_id=$1 AND legacy.attendance_id IS NULL
        ) SELECT jsonb_build_object('id',id,'user_id',user_id,'full_name',full_name,'email',email,'employee_code',employee_code,
            'date',date,'checked_in_at',checked_in_at,'checked_out_at',checked_out_at,'location_name',location_name,'status',status,'legacy_note',legacy_note)
        FROM entries WHERE ($2='' OR date LIKE ($2||'%'))
          AND ($5='' OR full_name ILIKE '%'||$5||'%' OR employee_code ILIKE '%'||$5||'%')
        ORDER BY date DESC,full_name ASC,id
        LIMIT $3 OFFSET $4",
    )
    .bind(context.company_id)
    .bind(month_prefix.trim())
    .bind(limit).bind(offset).bind(search.trim())
    .fetch_all(&state.pool)
    .await
    .map_err(database_error)?;

    Ok(Json(rows))
}

pub async fn activity_logs(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<Value>>, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    require_capability(&context, access::AUDIT_VIEW)?;

    let logs = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_build_object(
            'id', e.id,
            'title', e.event_type,
            'detail', COALESCE(u.full_name, 'Sistem') || ' · ' || e.subject_type || ' (' || COALESCE(left(e.subject_id::text, 8), '—') || ')',
            'status', 'Tercatat',
            'updated', to_char(e.occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI')
        )
        FROM audit_events e
        LEFT JOIN users u ON u.id = e.actor_id
        WHERE e.company_id = $1
        ORDER BY e.occurred_at DESC
        LIMIT 100",
    )
    .bind(context.company_id)
    .fetch_all(&state.pool)
    .await
    .map_err(database_error)?;

    Ok(Json(logs))
}

pub async fn list_payrolls(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(query): Query<ModuleQuery>,
) -> Result<Json<Value>, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    let is_admin = query.mine != Some(true)
        && context
            .capabilities
            .iter()
            .any(|p| p == access::PAYROLL_VIEW);

    let periods = if is_admin {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_build_object(
                'id', id,
                'period_start', period_start::text,
                'period_end', period_end::text,
                'status', status,
                'version', version
            )
            FROM payroll_periods
            WHERE company_id = $1
            ORDER BY period_start DESC",
        )
        .bind(context.company_id)
        .fetch_all(&state.pool)
        .await
        .map_err(database_error)?
    } else {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_build_object(
                'id', pp.id,
                'period_start', pp.period_start::text,
                'period_end', pp.period_end::text,
                'status', pp.status,
                'version', pp.version
            )
            FROM payroll_periods pp
            WHERE pp.company_id = $1 AND pp.status IN ('published', 'closed')
              AND EXISTS (
                SELECT 1 FROM payroll_records pr
                WHERE pr.period_id = pp.id AND pr.company_id = pp.company_id AND pr.user_id = $2
              )
            ORDER BY pp.period_start DESC",
        )
        .bind(context.company_id)
        .bind(context.user_id)
        .fetch_all(&state.pool)
        .await
        .map_err(database_error)?
    };

    let records = if is_admin {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_build_object(
                'id', pr.id,
                'period_id', pr.period_id,
                'user_id', pr.user_id,
                'full_name', u.full_name,
                'period_start', pp.period_start::text,
                'period_end', pp.period_end::text,
                'period_status', pp.status,
                'gross_amount', pr.gross_amount::bigint,
                'deduction_amount', pr.deduction_amount::bigint,
                'calculation', pr.calculation,
                'net_amount', pr.net_amount::bigint
            )
            FROM payroll_records pr
            JOIN payroll_periods pp ON pp.id = pr.period_id
            JOIN users u ON u.id = pr.user_id
            WHERE pr.company_id = $1
            ORDER BY pp.period_start DESC, u.full_name ASC",
        )
        .bind(context.company_id)
        .fetch_all(&state.pool)
        .await
        .map_err(database_error)?
    } else {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_build_object(
                'id', pr.id,
                'period_id', pr.period_id,
                'user_id', pr.user_id,
                'full_name', u.full_name,
                'period_start', pp.period_start::text,
                'period_end', pp.period_end::text,
                'period_status', pp.status,
                'gross_amount', pr.gross_amount::bigint,
                'deduction_amount', pr.deduction_amount::bigint,
                'calculation', pr.calculation,
                'net_amount', pr.net_amount::bigint
            )
            FROM payroll_records pr
            JOIN payroll_periods pp ON pp.id = pr.period_id
            JOIN users u ON u.id = pr.user_id
            WHERE pr.company_id = $1 AND pr.user_id = $2 AND pp.status IN ('published', 'closed')
            ORDER BY pp.period_start DESC",
        )
        .bind(context.company_id)
        .bind(context.user_id)
        .fetch_all(&state.pool)
        .await
        .map_err(database_error)?
    };

    // Historical payroll remains separate from actionable payroll records and bank exports.
    let historical_records = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_build_object(
            'source_label', l.source_label, 'source_payroll_id', l.source_payroll_id,
            'user_id', l.user_id, 'full_name', u.full_name,
            'year', l.source_year, 'month', l.source_month, 'status', l.source_status,
            'basic_salary', l.source_record->>'basic_salary',
            'total_allowance', l.source_record->>'total_allowance',
            'total_deduction', l.source_record->>'total_deduction',
            'net_salary', l.source_record->>'net_salary'
        ) FROM legacy_payroll_imports l JOIN users u ON u.id=l.user_id
        WHERE l.company_id=$1 AND ($3 OR (l.user_id=$2 AND l.source_status IN ('published','paid')))
        ORDER BY l.source_year DESC, l.source_month DESC, u.full_name, l.source_payroll_id",
    )
    .bind(context.company_id)
    .bind(context.user_id)
    .bind(is_admin)
    .fetch_all(&state.pool)
    .await
    .map_err(database_error)?;

    Ok(Json(json!({
        "periods": periods,
        "records": records,
        "historical_records": historical_records
    })))
}

/// Generates the immutable view of one payroll record. Employees can download
/// only their published slips; payroll administrators can download every slip.
pub async fn payslip_pdf(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    let can_view_all = context
        .capabilities
        .iter()
        .any(|capability| capability == access::PAYROLL_VIEW);
    let record = sqlx::query_as::<_, (String, String, String, String, i64, i64, i64, Option<Value>)>(
        "SELECT u.full_name, pp.period_start::text, pp.period_end::text, pp.status,
                pr.gross_amount::bigint, pr.deduction_amount::bigint, pr.net_amount::bigint, pr.calculation
         FROM payroll_records pr
         JOIN payroll_periods pp ON pp.id=pr.period_id AND pp.company_id=pr.company_id
         JOIN users u ON u.id=pr.user_id
         WHERE pr.id=$1 AND pr.company_id=$2
           AND ($3 OR (pr.user_id=$4 AND pp.status IN ('published','closed')))"
    )
    .bind(id)
    .bind(context.company_id)
    .bind(can_view_all)
    .bind(context.user_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(database_error)?
    .ok_or(ApiError::BadRequest("payslip not found"))?;

    let mut lines = vec![
        format!("Employee: {}", record.0),
        format!("Period: {} — {}", record.1, record.2),
        format!("Status: {}", record.3),
        String::new(),
        format!("Gross pay: IDR {}", record.4),
        format!("Deductions: IDR {}", record.5),
        format!("NET PAY: IDR {}", record.6),
    ];
    if let Some(calculation) = record.7.and_then(|value| value.get("components").cloned()) {
        lines.push(String::new());
        lines.push("Calculation details:".to_owned());
        if let Some(components) = calculation.as_array() {
            lines.extend(components.iter().filter_map(|component| {
                let label = component.get("label")?.as_str()?;
                let amount = component.get("amount")?.as_i64()?;
                (amount != 0).then(|| format!("{label}: IDR {amount}"))
            }));
        }
    }
    Ok(crate::reports::pdf_response(
        &format!("payslip-{}-{}.pdf", record.1, id),
        "PasPapan payslip",
        lines,
    ))
}

pub async fn save_payroll(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(request): Json<SavePayrollRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_trusted_origin(&headers, &state.app_origin)?;
    let context = authenticated_context(&state.pool, &headers).await?;
    require_capability(&context, access::PAYROLL_MANAGE)?;

    let period_start = request.period_start.trim();
    let period_end = request.period_end.trim();
    if !is_date(period_start) || !is_date(period_end) || period_end < period_start {
        return Err(ApiError::BadRequest("invalid payroll period dates"));
    }
    let status = request.status.as_deref().unwrap_or("draft").trim();
    if !matches!(status, "draft" | "published" | "closed") {
        return Err(ApiError::BadRequest("invalid payroll status"));
    }
    let mut gross = request.gross_amount.unwrap_or(0);
    let mut deduction = request.deduction_amount.unwrap_or(0);
    if gross < 0
        || deduction < 0
        || deduction > gross
        || gross > 999_999_999_999
        || deduction > 999_999_999_999
    {
        return Err(ApiError::BadRequest("invalid payroll amounts"));
    }
    let target = request
        .user_id
        .as_deref()
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| ApiError::BadRequest("invalid user"))?;
    let mut tx = state.pool.begin().await.map_err(database_error)?;
    sqlx::query("SELECT id FROM companies WHERE id=$1 FOR UPDATE")
        .bind(context.company_id)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
    let previous = sqlx::query_as::<_, (Uuid, String, i64)>("SELECT id,status,version FROM payroll_periods WHERE company_id=$1 AND period_start=$2::date AND period_end=$3::date FOR UPDATE")
        .bind(context.company_id).bind(period_start).bind(period_end).fetch_optional(&mut *tx).await.map_err(database_error)?;
    if let Some((_, old_status, version)) = previous.as_ref() {
        if request.version != Some(*version) {
            return Err(ApiError::Conflict("payroll was changed; reload and retry"));
        }
        if old_status == "closed"
            || old_status == "published" && (target.is_some() || status != "closed")
        {
            return Err(ApiError::Conflict(
                "published payroll is locked; only closing is allowed",
            ));
        }
    } else if status != "draft" {
        return Err(ApiError::BadRequest("create a draft payroll period first"));
    }
    let period_id = previous
        .as_ref()
        .map(|row| row.0)
        .unwrap_or_else(Uuid::now_v7);
    if previous.is_none() {
        let overlaps: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM payroll_periods WHERE company_id=$1 AND period_start<=$3::date AND period_end>=$2::date)")
            .bind(context.company_id).bind(period_start).bind(period_end).fetch_one(&mut *tx).await.map_err(database_error)?;
        if overlaps {
            return Err(ApiError::Conflict("payroll periods must not overlap"));
        }
        sqlx::query("INSERT INTO payroll_periods(id,company_id,period_start,period_end,status) VALUES($1,$2,$3::date,$4::date,'draft')")
            .bind(period_id).bind(context.company_id).bind(period_start).bind(period_end).execute(&mut *tx).await.map_err(database_error)?;
    }
    if let Some(target_user_id) = target {
        let calculation = if let Some(input) = &request.calculation {
            let (calculated_gross, calculated_deduction, snapshot) =
                payroll_rules::snapshot(&mut tx, context.company_id, input).await?;
            gross = calculated_gross;
            deduction = calculated_deduction;
            Some(snapshot)
        } else {
            None
        };
        let member: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_memberships WHERE company_id=$1 AND user_id=$2 AND employment_status='active')")
            .bind(context.company_id).bind(target_user_id).fetch_one(&mut *tx).await.map_err(database_error)?;
        if !member {
            return Err(ApiError::BadRequest("active employee not found"));
        }
        sqlx::query(
            "INSERT INTO payroll_records (id, period_id, company_id, user_id, gross_amount, deduction_amount)
             VALUES ($1, $2, $3, $4, $5, $6)
             ON CONFLICT (period_id, user_id)
             DO UPDATE SET gross_amount = EXCLUDED.gross_amount, deduction_amount = EXCLUDED.deduction_amount, updated_at = now()",
        )
        .bind(Uuid::now_v7())
        .bind(period_id)
        .bind(context.company_id)
        .bind(target_user_id)
        .bind(gross)
        .bind(deduction)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
        sqlx::query("UPDATE payroll_records SET calculation=$4 WHERE company_id=$1 AND period_id=$2 AND user_id=$3").bind(context.company_id).bind(period_id).bind(target_user_id).bind(calculation).execute(&mut *tx).await.map_err(database_error)?;
    }
    if status == "published" {
        let open_sessions: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attendances WHERE company_id=$1 AND attendance_date BETWEEN $2::date AND $3::date AND checked_in_at IS NOT NULL AND checked_out_at IS NULL)")
            .bind(context.company_id).bind(period_start).bind(period_end).fetch_one(&mut *tx).await.map_err(database_error)?;
        if open_sessions {
            return Err(ApiError::Conflict(
                "cannot publish payroll while attendance sessions are open",
            ));
        }
        sqlx::query("UPDATE payroll_records r SET bank_account_snapshot=jsonb_build_object('bank_code',a.bank_code,'account_number',a.account_number,'account_name',a.account_name) FROM employee_payroll_accounts a WHERE r.company_id=$1 AND r.period_id=$2 AND a.company_id=r.company_id AND a.user_id=r.user_id").bind(context.company_id).bind(period_id).execute(&mut *tx).await.map_err(database_error)?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM payroll_records WHERE company_id=$1 AND period_id=$2",
        )
        .bind(context.company_id)
        .bind(period_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(database_error)?;
        if count == 0 {
            return Err(ApiError::BadRequest(
                "cannot publish an empty payroll period",
            ));
        }
        sqlx::query("INSERT INTO notifications(id,company_id,user_id,title,body) SELECT gen_random_uuid(),company_id,user_id,'Slip gaji tersedia','Slip gaji baru tersedia di halaman slip gaji.' FROM payroll_records WHERE company_id=$1 AND period_id=$2")
            .bind(context.company_id).bind(period_id).execute(&mut *tx).await.map_err(database_error)?;
    }
    if previous.is_some() {
        sqlx::query(
            "UPDATE payroll_periods SET status=$3,version=version+1 WHERE company_id=$1 AND id=$2",
        )
        .bind(context.company_id)
        .bind(period_id)
        .bind(status)
        .execute(&mut *tx)
        .await
        .map_err(database_error)?;
    }
    sqlx::query("INSERT INTO audit_events(id,company_id,actor_id,event_type,subject_type,subject_id,metadata) VALUES($1,$2,$3,'payroll.saved','payroll_period',$4,$5)")
        .bind(Uuid::now_v7()).bind(context.company_id).bind(context.user_id).bind(period_id).bind(json!({"status": status, "user_id": target}))
        .execute(&mut *tx).await.map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "period_id": period_id, "status": status })),
    ))
}

pub async fn list_records(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Query(query): Query<ModuleQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    let module_key = query
        .module
        .as_deref()
        .unwrap_or("/workspace")
        .trim()
        .to_owned();
    if module_key.is_empty() || module_key.len() > 120 {
        return Err(ApiError::BadRequest("invalid module key"));
    }
    require_module_access(&context, &module_key)?;

    // Employee-facing generic records are private by default. Only explicitly
    // privileged administrators may query company-wide records.
    let only_mine = !can_manage_workspace_records(&context)
        || query.mine.unwrap_or(false)
        || module_key == "/face-enrollment";
    let rows = if only_mine {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_build_object(
                'id', r.id,
                'module_key', r.module_key,
                'title', r.title,
                'detail', r.detail,
                'status', r.status,
                'amount', r.amount,
                'created_by_name', u.full_name,
                'updated', to_char(r.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI')
            )
            FROM workspace_records r
            JOIN users u ON u.id = r.created_by
            WHERE r.company_id = $1 AND r.module_key = $2 AND r.created_by = $3
            ORDER BY r.created_at DESC
            LIMIT 200",
        )
        .bind(context.company_id)
        .bind(&module_key)
        .bind(context.user_id)
        .fetch_all(&state.pool)
        .await
        .map_err(database_error)?
    } else {
        sqlx::query_scalar::<_, Value>(
            "SELECT jsonb_build_object(
                'id', r.id,
                'module_key', r.module_key,
                'title', r.title,
                'detail', r.detail,
                'status', r.status,
                'amount', r.amount,
                'created_by_name', u.full_name,
                'updated', to_char(r.updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI')
            )
            FROM workspace_records r
            JOIN users u ON u.id = r.created_by
            WHERE r.company_id = $1 AND r.module_key = $2
            ORDER BY r.created_at DESC
            LIMIT 200",
        )
        .bind(context.company_id)
        .bind(&module_key)
        .fetch_all(&state.pool)
        .await
        .map_err(database_error)?
    };

    Ok(Json(rows))
}

pub async fn create_record(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(request): Json<CreateWorkspaceRecordRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_trusted_origin(&headers, &state.app_origin)?;
    let context = authenticated_context(&state.pool, &headers).await?;

    let module_key = request.module_key.trim();
    let title = request.title.trim();
    let detail = request.detail.trim();
    let status = request.status.as_deref().unwrap_or("Aktif").trim();
    let amount = request
        .amount
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if module_key.is_empty() || module_key.len() > 120 {
        return Err(ApiError::BadRequest("invalid module key"));
    }
    if title.is_empty() || title.len() > 200 {
        return Err(ApiError::BadRequest("title must be 1 to 200 characters"));
    }
    if detail.len() > 65536 {
        return Err(ApiError::BadRequest("detail is too long"));
    }
    if status.is_empty() || status.len() > 80 {
        return Err(ApiError::BadRequest("invalid status"));
    }
    require_module_access(&context, module_key)?;

    if module_key == "/face-enrollment" {
        sqlx::query(
            "DELETE FROM workspace_records
             WHERE company_id = $1 AND created_by = $2 AND module_key = $3",
        )
        .bind(context.company_id)
        .bind(context.user_id)
        .bind(module_key)
        .execute(&state.pool)
        .await
        .map_err(database_error)?;
    }

    let id = Uuid::now_v7();
    let record = sqlx::query_scalar::<_, Value>(
        "INSERT INTO workspace_records (id, company_id, created_by, module_key, title, detail, status, amount)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING jsonb_build_object(
            'id', id,
            'module_key', module_key,
            'title', title,
            'detail', detail,
            'status', status,
            'amount', amount,
            'updated', to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI')
         )",
    )
    .bind(id)
    .bind(context.company_id)
    .bind(context.user_id)
    .bind(module_key)
    .bind(title)
    .bind(detail)
    .bind(status)
    .bind(amount)
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    Ok((StatusCode::CREATED, Json(record)))
}

pub async fn update_record_status(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<UpdateWorkspaceRecordStatusRequest>,
) -> Result<Json<Value>, ApiError> {
    require_trusted_origin(&headers, &state.app_origin)?;
    let context = authenticated_context(&state.pool, &headers).await?;
    let record_id = Uuid::parse_str(&id).map_err(|_| ApiError::BadRequest("invalid record id"))?;
    let status = request.status.trim();
    if status.is_empty() || status.len() > 80 {
        return Err(ApiError::BadRequest("invalid status"));
    }

    let record = sqlx::query_as::<_, (String, Uuid)>(
        "SELECT module_key, created_by FROM workspace_records WHERE company_id = $1 AND id = $2",
    )
    .bind(context.company_id)
    .bind(record_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(database_error)?
    .ok_or(ApiError::BadRequest("record not found"))?;
    require_record_mutation_access(&context, &record.0, record.1)?;

    let updated = sqlx::query_scalar::<_, Value>(
        "UPDATE workspace_records
         SET status = $1, updated_at = now()
         WHERE company_id = $2 AND id = $3
         RETURNING jsonb_build_object(
            'id', id,
            'module_key', module_key,
            'title', title,
            'detail', detail,
            'status', status,
            'amount', amount,
            'updated', to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI')
         )",
    )
    .bind(status)
    .bind(context.company_id)
    .bind(record_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(database_error)?
    .ok_or(ApiError::BadRequest("record not found"))?;

    Ok(Json(updated))
}

pub async fn delete_record(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    require_trusted_origin(&headers, &state.app_origin)?;
    let context = authenticated_context(&state.pool, &headers).await?;
    let record_id = Uuid::parse_str(&id).map_err(|_| ApiError::BadRequest("invalid record id"))?;

    let record = sqlx::query_as::<_, (String, Uuid)>(
        "SELECT module_key, created_by FROM workspace_records WHERE company_id = $1 AND id = $2",
    )
    .bind(context.company_id)
    .bind(record_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(database_error)?
    .ok_or(ApiError::BadRequest("record not found"))?;
    require_record_mutation_access(&context, &record.0, record.1)?;

    let affected = sqlx::query("DELETE FROM workspace_records WHERE company_id = $1 AND id = $2")
        .bind(context.company_id)
        .bind(record_id)
        .execute(&state.pool)
        .await
        .map_err(database_error)?
        .rows_affected();

    if affected == 0 {
        return Err(ApiError::BadRequest("record not found"));
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn system_health(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    require_capability(&context, access::SYSTEM_VIEW)?;

    let pg_telemetry = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_build_object(
            'server_version', current_setting('server_version'),
            'max_connections', current_setting('max_connections')::int,
            'database_size_bytes', pg_database_size(current_database())::bigint,
            'database_size_pretty', pg_size_pretty(pg_database_size(current_database())),
            'activity', (
                SELECT jsonb_build_object(
                    'total_connections', count(*)::int,
                    'active_queries', count(*) FILTER (WHERE state = 'active')::int,
                    'idle_connections', count(*) FILTER (WHERE state = 'idle')::int,
                    'idle_in_transaction', count(*) FILTER (WHERE state LIKE 'idle in transaction%')::int,
                    'waiting_locks', count(*) FILTER (WHERE wait_event_type = 'Lock')::int,
                    'longest_query_ms', COALESCE(MAX(EXTRACT(EPOCH FROM (clock_timestamp() - query_start)) * 1000) FILTER (WHERE state = 'active'), 0)::bigint
                )
                FROM pg_stat_activity
                WHERE datname = current_database()
            ),
            'sessions', COALESCE((
                SELECT jsonb_agg(row_to_json(s))
                FROM (
                    SELECT
                        pid,
                        COALESCE(usename, 'background') AS usename,
                        COALESCE(NULLIF(application_name, ''), 'sqlx-pool') AS application_name,
                        COALESCE(state, 'background') AS state,
                        COALESCE(wait_event_type, '-') AS wait_event_type,
                        GREATEST(0, COALESCE(EXTRACT(EPOCH FROM (clock_timestamp() - state_change)) * 1000, 0))::bigint AS state_duration_ms,
                        '[redacted]'::text AS query_preview
                    FROM pg_stat_activity
                    WHERE datname = current_database()
                    ORDER BY CASE WHEN state = 'active' THEN 0 ELSE 1 END, query_start DESC NULLS LAST
                    LIMIT 15
                ) s
            ), '[]'::jsonb),
            'database_stats', (
                SELECT jsonb_build_object(
                    'xact_commit', xact_commit::bigint,
                    'xact_rollback', xact_rollback::bigint,
                    'blks_read', blks_read::bigint,
                    'blks_hit', blks_hit::bigint,
                    'cache_hit_ratio_pct', CASE
                        WHEN (blks_hit + blks_read) > 0
                        THEN round((blks_hit::numeric / (blks_hit + blks_read)::numeric) * 100, 2)
                        ELSE 100.0
                    END,
                    'deadlocks', deadlocks::bigint,
                    'temp_bytes', temp_bytes::bigint,
                    'tup_returned', tup_returned::bigint,
                    'tup_inserted', tup_inserted::bigint,
                    'tup_updated', tup_updated::bigint,
                    'tup_deleted', tup_deleted::bigint
                )
                FROM pg_stat_database
                WHERE datname = current_database()
            ),
            'extensions', COALESCE((
                SELECT jsonb_agg(jsonb_build_object('name', extname, 'version', extversion) ORDER BY extname)
                FROM pg_extension
            ), '[]'::jsonb)
        )",
    )
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    let tenant_metrics = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_build_object(
            'company_id', $1,
            'stored_files_count', (SELECT count(*)::bigint FROM private_files WHERE company_id = $1),
            'stored_files_bytes', COALESCE((SELECT sum(byte_size)::bigint FROM private_files WHERE company_id = $1), 0),
            'audit_events_count', (SELECT count(*)::bigint FROM audit_events WHERE company_id = $1),
            'active_sessions_count', (
                SELECT count(*)::bigint
                FROM sessions s
                JOIN company_memberships m ON m.user_id = s.user_id
                WHERE m.company_id = $1 AND s.revoked_at IS NULL AND s.expires_at > now() AND s.idle_expires_at > now()
            )
        )",
    )
    .bind(context.company_id)
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    let cfg = state.storage.config();
    let storage_cfg = json!({
        "driver": state.storage.driver_name(),
        "bucket": cfg.bucket,
        "region": cfg.region,
        "endpoint": cfg.endpoint,
        "force_path_style": cfg.force_path_style
    });

    let mail_cfg = state.mailer.config();
    let mailer_info = json!({
        "driver": state.mailer.driver_name(),
        "from_name": mail_cfg.from_name,
        "from_address": mail_cfg.from_address,
        "spooled_messages": paspapan_adapters::mailer::Mailer::spooled_messages_count(&mail_cfg.local_spool_dir)
    });

    Ok(Json(json!({
        "postgres": pg_telemetry,
        "sqlx_pool": {
            "size": state.pool.size(),
            "idle": state.pool.num_idle(),
            "active": state.pool.size().saturating_sub(state.pool.num_idle() as u32)
        },
        "storage": storage_cfg,
        "mailer": mailer_info,
        "tenant": tenant_metrics
    })))
}

pub async fn events_stream(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Response, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    let requested_cursor = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value >= 0);
    let current_cursor:i64=sqlx::query_scalar("SELECT COALESCE((SELECT last_sequence FROM collaboration_event_cursors WHERE company_id=$1),0)")
        .bind(context.company_id).fetch_one(&state.pool).await.map_err(database_error)?;
    let mut cursor = requested_cursor
        .filter(|value| *value <= current_cursor)
        .unwrap_or(current_cursor);
    let mut collaboration_events = state.collaboration_events.subscribe();
    let stream = async_stream::stream! {
        let mut pulse_interval = tokio::time::interval(Duration::from_secs(5));
        loop {
            let should_pulse = tokio::select! {
                _ = pulse_interval.tick() => true,
                event = collaboration_events.recv() => {
                    match event {
                        Ok((company, _)) if company == context.company_id => false,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => false,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => continue,
                    }
                }
            };
            let current = match authenticated_context(&state.pool, &headers).await {
                Ok(current) if current.user_id == context.user_id && current.company_id == context.company_id => current,
                _ => break,
            };
            // Notifications are only wakeups; the ordered database log is authoritative.
            // Re-check current room access, including on replay after a reconnect.
            if let Ok(events)=sqlx::query_as::<_,(i64,bool)>("SELECT e.sequence,EXISTS(SELECT 1 FROM collaboration_thread_members m JOIN collaboration_threads t ON t.id=m.thread_id AND t.company_id=m.company_id WHERE m.company_id=e.company_id AND m.thread_id=e.thread_id AND m.user_id=$3 AND t.archived_at IS NULL) FROM collaboration_events e WHERE e.company_id=$1 AND e.sequence>$2 ORDER BY e.sequence LIMIT 256")
                .bind(current.company_id).bind(cursor).bind(current.user_id).fetch_all(&state.pool).await {
                for (sequence,allowed) in events {
                    cursor=sequence;
                    if allowed {
                        yield Ok::<_,std::convert::Infallible>(axum::body::Bytes::from(format!("id: {sequence}\nevent: collaboration_changed\ndata: {{}}\n\n")));
                    }
                }
            }
            if should_pulse {
                let data = match event_pulse(&state, &current).await {
                    Ok(pulse) => format!("event: pulse\ndata: {pulse}\n\n"),
                    Err(_) => "event: pulse\ndata: {\"status\":\"temporary_unavailable\"}\n\n".to_owned(),
                };
                yield Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(data));
            }
        }
    };
    let mut response = axum::body::Body::from_stream(stream).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    response.headers_mut().insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    Ok(response)
}

async fn event_pulse(state: &AppState, context: &AuthContext) -> Result<Value, ApiError> {
    let mut pulse = sqlx::query_scalar::<_, Value>(
        "SELECT jsonb_build_object(
            'timestamp', to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'),
            'unread_notifications', (
                SELECT count(*)::bigint
                FROM notifications
                WHERE company_id = $1 AND user_id = $2 AND read_at IS NULL
            ),
            'latest_notification', (
                SELECT jsonb_build_object(
                    'id', id,
                    'title', title,
                    'body', body,
                    'created_at', to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')
                )
                FROM notifications
                WHERE company_id = $1 AND user_id = $2 AND read_at IS NULL
                ORDER BY created_at DESC
                LIMIT 1
            ),
            'pending_approvals', (
                SELECT count(*)::bigint
                FROM workforce_requests
                WHERE company_id = $1 AND status IN ('pending_manager', 'pending_admin')
            ),
            'checked_in_today', (
                SELECT count(*)::bigint
                FROM attendances a
                JOIN companies c ON c.id = a.company_id
                WHERE a.company_id = $1
                  AND a.attendance_date = (now() AT TIME ZONE c.timezone)::date
                  AND a.checked_in_at IS NOT NULL
            ),
            'pg_active_connections', (
                SELECT count(*)::int
                FROM pg_stat_activity
                WHERE datname = current_database() AND state = 'active'
            ),
            'latest_audit_at', (
                SELECT to_char(max(occurred_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS')
                FROM audit_events
                WHERE company_id = $1
            )
        )",
    )
    .bind(context.company_id)
    .bind(context.user_id)
    .fetch_one(&state.pool)
    .await
    .map_err(database_error)?;

    let allowed = |permission: &str| context.capabilities.iter().any(|p| p == permission);
    if !allowed(access::DASHBOARD_VIEW) {
        pulse.as_object_mut().unwrap().remove("checked_in_today");
        pulse.as_object_mut().unwrap().remove("pending_approvals");
        if allowed(access::APPROVALS_VIEW) {
            let pending: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM workforce_requests r WHERE r.company_id=$1
                 AND r.status IN ('pending_manager','pending_admin') AND r.user_id<>$2
                 AND ($3 OR EXISTS(SELECT 1 FROM employee_profiles p WHERE p.company_id=r.company_id AND p.user_id=r.user_id AND p.manager_user_id=$2))",
            ).bind(context.company_id).bind(context.user_id).bind(allowed(access::APPROVALS_COMPANY)).fetch_one(&state.pool).await.map_err(database_error)?;
            pulse["pending_approvals"] = json!(pending);
        }
    }
    if !allowed(access::SYSTEM_VIEW) {
        pulse
            .as_object_mut()
            .unwrap()
            .remove("pg_active_connections");
    }
    if !allowed(access::AUDIT_VIEW) {
        pulse.as_object_mut().unwrap().remove("latest_audit_at");
    }
    Ok(pulse)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(user_id: Uuid, capabilities: &[&str]) -> AuthContext {
        AuthContext {
            capabilities: capabilities
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            user_id,
            full_name: "Test User".to_owned(),
            email: "test@example.test".to_owned(),
            company_id: Uuid::nil(),
            company_name: "Test Company".to_owned(),
            role: "employee".to_owned(),
        }
    }

    #[test]
    fn generic_admin_modules_require_their_own_capability() {
        let user_id = Uuid::now_v7();
        let dashboard_only = context(user_id, &[access::DASHBOARD_VIEW]);
        let workspace_admin = context(user_id, &[access::WORKSPACE_RECORDS_MANAGE]);

        assert!(require_module_access(&dashboard_only, "/admin/assets").is_err());
        assert!(require_module_access(&workspace_admin, "/admin/assets").is_ok());
        assert!(require_module_access(&dashboard_only, "/assets").is_ok());
    }

    #[test]
    fn record_mutations_require_owner_or_explicit_admin_capability() {
        let owner_id = Uuid::now_v7();
        let other_id = Uuid::now_v7();
        let employee = context(owner_id, &[]);
        let admin = context(other_id, &[access::WORKSPACE_RECORDS_MANAGE]);

        assert!(require_record_mutation_access(&employee, "/assets", owner_id).is_ok());
        assert!(require_record_mutation_access(&employee, "/assets", other_id).is_err());
        assert!(require_record_mutation_access(&employee, "/admin/assets", owner_id).is_err());
        assert!(require_record_mutation_access(&admin, "/admin/assets", owner_id).is_ok());
    }
}
