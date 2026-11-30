use super::*;
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn prepare(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    context: &AuthContext,
    request: &CreateRequestRequest,
) -> Result<Value, ApiError> {
    let mut details = json!({});
    if request.kind == "attendance_correction" {
        let starts = request
            .corrected_check_in
            .as_deref()
            .ok_or(ApiError::BadRequest("corrected check-in time is required"))?;
        let ends = request
            .corrected_check_out
            .as_deref()
            .ok_or(ApiError::BadRequest("corrected check-out time is required"))?;
        let time_valid = |value: &str| {
            value.len() == 5
                && value.as_bytes()[2] == b':'
                && value[..2].parse::<u8>().is_ok_and(|h| h < 24)
                && value[3..].parse::<u8>().is_ok_and(|m| m < 60)
        };
        if request.starts_on != request.ends_on
            || !starts.is_ascii()
            || !ends.is_ascii()
            || !time_valid(starts)
            || !time_valid(ends)
            || starts == ends
        {
            return Err(ApiError::BadRequest(
                "correction requires a single work date and valid HH:MM times",
            ));
        }
        people::lock_company(tx, context.company_id).await?;
        let historical: bool = sqlx::query_scalar(
            "SELECT $2::date <= (now() AT TIME ZONE timezone)::date FROM companies WHERE id=$1",
        )
        .bind(context.company_id)
        .bind(&request.starts_on)
        .fetch_one(&mut **tx)
        .await
        .map_err(database_error)?;
        if !historical {
            return Err(ApiError::BadRequest("cannot correct future attendance"));
        }
        let locked: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM payroll_periods WHERE company_id=$1 AND status IN ('published','closed') AND $2::date BETWEEN period_start AND period_end)",
        )
        .bind(context.company_id)
        .bind(&request.starts_on)
        .fetch_one(&mut **tx)
        .await
        .map_err(database_error)?;
        if locked {
            return Err(ApiError::Conflict(
                "attendance correction is locked because payroll for this date is published; create a payroll adjustment instead",
            ));
        }
        sqlx::query("SELECT user_id FROM company_memberships WHERE company_id=$1 AND user_id=$2 FOR NO KEY UPDATE")
            .bind(context.company_id).bind(context.user_id).execute(&mut **tx).await.map_err(database_error)?;
        let selected = request
            .attendance_session_id
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| ApiError::BadRequest("invalid attendance session"))?;
        let sessions: Vec<Value> = sqlx::query_scalar("SELECT jsonb_build_object('id',id,'checked_in_at',checked_in_at,'checked_out_at',checked_out_at,'attendance_timezone',attendance_timezone) FROM attendances WHERE company_id=$1 AND user_id=$2 AND attendance_date=$3::date ORDER BY session_index FOR UPDATE")
            .bind(context.company_id).bind(context.user_id).bind(&request.starts_on).fetch_all(&mut **tx).await.map_err(database_error)?;
        let snapshot = match selected {
            Some(id) => sessions
                .iter()
                .find(|s| s["id"].as_str() == Some(id.to_string().as_str()))
                .cloned()
                .ok_or(ApiError::BadRequest("attendance session not found"))?,
            None if sessions.len() > 1 => {
                return Err(ApiError::BadRequest("select an attendance session"));
            }
            None => sessions.first().cloned().unwrap_or(Value::Null),
        };
        let original: Option<Value> = if let Some(id) = snapshot["id"]
            .as_str()
            .and_then(|v| Uuid::parse_str(v).ok())
        {
            sqlx::query_scalar("SELECT jsonb_build_object('session_index',a.session_index,'check_in_local',to_char(a.checked_in_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone),'YYYY-MM-DD HH24:MI:SS'),'check_out_local',to_char(a.checked_out_at AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone),'YYYY-MM-DD HH24:MI:SS'),'timezone',COALESCE(a.attendance_timezone,c.timezone)) FROM attendances a JOIN companies c ON c.id=a.company_id WHERE a.id=$1 AND a.company_id=$2 AND a.user_id=$3")
                .bind(id).bind(context.company_id).bind(context.user_id).fetch_optional(&mut **tx).await.map_err(database_error)?
        } else {
            None
        };
        let correction_timezone: String =
            sqlx::query_scalar("SELECT COALESCE($2,timezone) FROM companies WHERE id=$1")
                .bind(context.company_id)
                .bind(original.as_ref().and_then(|v| v["timezone"].as_str()))
                .fetch_one(&mut **tx)
                .await
                .map_err(database_error)?;
        let valid_range: bool = sqlx::query_scalar("SELECT (($1::date+$2::time) AT TIME ZONE $4) < (($1::date+$3::time+CASE WHEN $5 THEN interval '1 day' ELSE interval '0 day' END) AT TIME ZONE $4) AND (($1::date+$3::time+CASE WHEN $5 THEN interval '1 day' ELSE interval '0 day' END) AT TIME ZONE $4)<=now()")
            .bind(&request.starts_on).bind(starts).bind(ends).bind(&correction_timezone).bind(ends<starts)
            .fetch_one(&mut **tx).await.map_err(database_error)?;
        if !valid_range {
            return Err(ApiError::BadRequest(
                "corrected attendance must end in the past and have a valid duration",
            ));
        }
        details = json!({"corrected_check_in":starts,"corrected_check_out":ends,"crosses_midnight":ends <= starts,"attendance_snapshot":snapshot,"attendance_original":original,"correction_timezone":correction_timezone});
    }
    if request.kind != "attendance_correction" && request.attendance_session_id.is_some() {
        return Err(ApiError::BadRequest(
            "attendance session is only valid for corrections",
        ));
    }
    if request.kind == "shift_swap" {
        if request.starts_on != request.ends_on {
            return Err(ApiError::BadRequest(
                "shift swap requires a single work date",
            ));
        }
        let target = Uuid::parse_str(request.target_user_id.as_deref().unwrap_or(""))
            .map_err(|_| ApiError::BadRequest("invalid swap colleague"))?;
        people::lock_company(tx, context.company_id).await?;
        let shifts=sqlx::query_as::<_,(Uuid,Uuid)>("SELECT user_id,shift_id FROM shift_assignments WHERE company_id=$1 AND work_date=$2::date AND user_id IN ($3,$4) ORDER BY user_id FOR UPDATE")
            .bind(context.company_id).bind(&request.starts_on).bind(context.user_id).bind(target).fetch_all(&mut **tx).await.map_err(database_error)?;
        let source_shift = shifts
            .iter()
            .find(|row| row.0 == context.user_id)
            .map(|row| row.1)
            .ok_or(ApiError::BadRequest(
                "your shift is not assigned on this date",
            ))?;
        let target_shift = shifts
            .iter()
            .find(|row| row.0 == target)
            .map(|row| row.1)
            .ok_or(ApiError::BadRequest(
                "colleague shift is not assigned on this date",
            ))?;
        if source_shift == target_shift {
            return Err(ApiError::BadRequest(
                "both employees already have the same shift",
            ));
        }
        details = json!({"source_shift_id":source_shift,"target_shift_id":target_shift,"colleague_consented":false});
    }
    Ok(details)
}

pub async fn apply(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    context: &AuthContext,
    id: Uuid,
) -> Result<(), ApiError> {
    let (user,kind,date,target,details)=sqlx::query_as::<_,(Uuid,String,String,Option<Uuid>,Value)>("SELECT user_id,kind,starts_on::text,target_user_id,metadata FROM workforce_requests WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(context.company_id).bind(id).fetch_one(&mut **tx).await.map_err(database_error)?;
    if kind == "attendance_correction" {
        let locked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM payroll_periods WHERE company_id=$1 AND status IN ('published','closed') AND $2::date BETWEEN period_start AND period_end)")
            .bind(context.company_id).bind(&date).fetch_one(&mut **tx).await.map_err(database_error)?;
        if locked {
            return Err(ApiError::Conflict(
                "attendance correction is locked because payroll for this date is published",
            ));
        }
        let starts = details["corrected_check_in"]
            .as_str()
            .ok_or(ApiError::BadRequest(
                "correction details are missing; resubmit request",
            ))?;
        let ends = details["corrected_check_out"]
            .as_str()
            .ok_or(ApiError::BadRequest(
                "correction details are missing; resubmit request",
            ))?;
        sqlx::query("SELECT user_id FROM company_memberships WHERE company_id=$1 AND user_id=$2 FOR NO KEY UPDATE")
            .bind(context.company_id).bind(user).execute(&mut **tx).await.map_err(database_error)?;
        let sessions: Vec<(Uuid,Option<String>,Value)> = sqlx::query_as("SELECT id,attendance_timezone,jsonb_build_object('id',id,'checked_in_at',checked_in_at,'checked_out_at',checked_out_at,'attendance_timezone',attendance_timezone) FROM attendances WHERE company_id=$1 AND user_id=$2 AND attendance_date=$3::date FOR UPDATE")
            .bind(context.company_id).bind(user).bind(&date).fetch_all(&mut **tx).await.map_err(database_error)?;
        let selected =
            if let Some(snapshot) = details.get("attendance_snapshot") {
                if snapshot.is_null() {
                    if !sessions.is_empty() {
                        return Err(ApiError::Conflict(
                            "attendance changed; submit a new correction",
                        ));
                    }
                    None
                } else {
                    Some(sessions.iter().find(|row| &row.2 == snapshot).ok_or(
                        ApiError::Conflict("attendance changed; submit a new correction"),
                    )?)
                }
            } else {
                if sessions.len() > 1 {
                    return Err(ApiError::Conflict(
                        "select an attendance session in a new correction",
                    ));
                }
                sessions.first()
            };
        let timezone: String =
            sqlx::query_scalar("SELECT COALESCE($2,timezone) FROM companies WHERE id=$1")
                .bind(context.company_id)
                .bind(
                    details["correction_timezone"]
                        .as_str()
                        .or_else(|| selected.and_then(|row| row.1.as_deref())),
                )
                .fetch_one(&mut **tx)
                .await
                .map_err(database_error)?;
        let conflict: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attendances a WHERE a.company_id=$1 AND a.user_id=$2 AND a.checked_in_at IS NOT NULL AND ($8::uuid IS NULL OR a.id<>$8) AND tstzrange(a.checked_in_at,a.checked_out_at,'[)') && tstzrange(($3::date+$4::time) AT TIME ZONE $7,($3::date+$5::time+CASE WHEN $6::boolean THEN interval '1 day' ELSE interval '0 day' END) AT TIME ZONE $7,'[)'))")
            .bind(context.company_id).bind(user).bind(&date).bind(starts).bind(ends).bind(details["crosses_midnight"].as_bool().unwrap_or(false)).bind(&timezone).bind(selected.map(|row|row.0)).fetch_one(&mut **tx).await.map_err(database_error)?;
        if conflict {
            return Err(ApiError::Conflict(
                "corrected attendance overlaps another session",
            ));
        }
        if let Some((session, _, _)) = selected {
            sqlx::query("UPDATE attendances SET checked_in_at=($2::date+$3::time) AT TIME ZONE $6,checked_out_at=($2::date+$4::time+CASE WHEN $5::boolean THEN interval '1 day' ELSE interval '0 day' END) AT TIME ZONE $6,attendance_timezone=COALESCE(attendance_timezone,$6),updated_at=now() WHERE id=$1")
                .bind(session).bind(&date).bind(starts).bind(ends).bind(details["crosses_midnight"].as_bool().unwrap_or(false)).bind(&timezone).execute(&mut **tx).await.map_err(database_error)?;
        } else {
            sqlx::query("INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at,checked_out_at,attendance_timezone) VALUES($1,$2,$3,$4::date,($4::date+$5::time) AT TIME ZONE $8,($4::date+$6::time+CASE WHEN $7::boolean THEN interval '1 day' ELSE interval '0 day' END) AT TIME ZONE $8,$8)")
                .bind(Uuid::now_v7()).bind(context.company_id).bind(user).bind(&date).bind(starts).bind(ends).bind(details["crosses_midnight"].as_bool().unwrap_or(false)).bind(&timezone).execute(&mut **tx).await.map_err(database_error)?;
        }
    }
    if kind == "shift_swap" {
        if details["colleague_consented"] != true {
            return Err(ApiError::Conflict(
                "colleague must consent before approving the swap",
            ));
        }
        let target = target.ok_or(ApiError::BadRequest("swap colleague is missing"))?;
        let source_shift = Uuid::parse_str(details["source_shift_id"].as_str().unwrap_or(""))
            .map_err(|_| ApiError::BadRequest("shift snapshot is missing"))?;
        let target_shift = Uuid::parse_str(details["target_shift_id"].as_str().unwrap_or(""))
            .map_err(|_| ApiError::BadRequest("shift snapshot is missing"))?;
        let rows=sqlx::query_as::<_,(Uuid,Uuid)>("SELECT user_id,shift_id FROM shift_assignments WHERE company_id=$1 AND work_date=$2::date AND user_id IN($3,$4) ORDER BY user_id FOR UPDATE")
            .bind(context.company_id).bind(&date).bind(user).bind(target).fetch_all(&mut **tx).await.map_err(database_error)?;
        if rows.len() != 2
            || !rows.contains(&(user, source_shift))
            || !rows.contains(&(target, target_shift))
        {
            return Err(ApiError::Conflict(
                "schedule changed since the swap request; submit a new request",
            ));
        }
        sqlx::query("UPDATE shift_assignments SET shift_id=CASE WHEN user_id=$3 THEN $5 ELSE $6 END WHERE company_id=$1 AND work_date=$2::date AND user_id IN($3,$4)")
            .bind(context.company_id).bind(&date).bind(user).bind(target).bind(target_shift).bind(source_shift).execute(&mut **tx).await.map_err(database_error)?;
    }
    Ok(())
}

pub async fn invitations(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<Value>>, ApiError> {
    let context = authenticated_context(&state.pool, &headers).await?;
    let rows=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',r.id,'full_name',u.full_name,'date',r.starts_on::text,'reason',r.reason) FROM workforce_requests r JOIN users u ON u.id=r.user_id WHERE r.company_id=$1 AND r.target_user_id=$2 AND r.kind='shift_swap' AND r.status='pending_manager' AND COALESCE((r.metadata->>'colleague_consented')::bool,false)=false ORDER BY r.created_at")
        .bind(context.company_id).bind(context.user_id).fetch_all(&state.pool).await.map_err(database_error)?;
    Ok(Json(rows))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    accepted: bool,
}
pub async fn consent(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(body): Json<Consent>,
) -> Result<StatusCode, ApiError> {
    require_trusted_origin(&headers, &state.app_origin)?;
    let context = authenticated_context(&state.pool, &headers).await?;
    let mut tx = state.pool.begin().await.map_err(database_error)?;
    people::lock_company(&mut tx, context.company_id).await?;
    let changed=sqlx::query("UPDATE workforce_requests SET metadata=jsonb_set(metadata,'{colleague_consented}',$4::jsonb),status=CASE WHEN $5 THEN status ELSE 'cancelled' END,updated_at=now() WHERE company_id=$1 AND id=$2 AND target_user_id=$3 AND kind='shift_swap' AND status='pending_manager' AND COALESCE((metadata->>'colleague_consented')::bool,false)=false")
        .bind(context.company_id).bind(id).bind(context.user_id).bind(json!(body.accepted)).bind(body.accepted).execute(&mut *tx).await.map_err(database_error)?.rows_affected();
    if changed != 1 {
        return Err(ApiError::Conflict("swap invitation is no longer available"));
    }
    record_request_audit(&mut tx, &context, id, "request.swap_consent").await?;
    tx.commit().await.map_err(database_error)?;
    Ok(StatusCode::NO_CONTENT)
}
