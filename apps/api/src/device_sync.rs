use super::*;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Register {
    device_key: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    platform: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mutation {
    device_key: String,
    idempotency_key: String,
    resource_type: String,
    resource_id: Uuid,
    #[serde(default)]
    payload: Value,
    #[serde(default)]
    credential: String,
    base_cursor: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueMedia {
    device_key: String,
    credential: String,
    idempotency_key: String,
    file_id: Option<Uuid>,
    #[serde(default)]
    metadata: Value,
}
fn digest(v: &str) -> String {
    format!("{:x}", Sha256::digest(v.as_bytes()))
}
fn credential() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
async fn ctx(
    s: &AppState,
    h: &axum::http::HeaderMap,
    write: bool,
) -> Result<AuthContext, ApiError> {
    if write {
        require_trusted_origin(h, &s.app_origin)?;
    }
    authenticated_context(&s.pool, h).await
}
pub async fn register(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Register>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.device_key.len() < 24
        || b.device_key.len() > 512
        || b.label.chars().count() > 160
        || b.platform.chars().count() > 40
    {
        return Err(ApiError::BadRequest("invalid device key"));
    }
    let hash = digest(&b.device_key);
    let id = Uuid::now_v7();
    let issued = credential();
    let (device_id, cursor)=sqlx::query_as::<_,(Uuid,i64)>("INSERT INTO device_sync_devices(id,company_id,user_id,device_key_hash,label,platform,credential_hash,credential_expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,NOW()+INTERVAL '30 days') ON CONFLICT(company_id,device_key_hash) DO UPDATE SET last_seen_at=NOW(),label=EXCLUDED.label,platform=EXCLUDED.platform,credential_hash=EXCLUDED.credential_hash,credential_expires_at=EXCLUDED.credential_expires_at WHERE device_sync_devices.user_id=EXCLUDED.user_id AND device_sync_devices.revoked_at IS NULL RETURNING id,last_cursor").bind(id).bind(c.company_id).bind(c.user_id).bind(hash).bind(b.label.trim()).bind(b.platform.trim()).bind(digest(&issued)).fetch_optional(&s.pool).await.map_err(database_error)?.ok_or(ApiError::Conflict("device key belongs to another user or is revoked"))?;
    Ok(Json(
        json!({"device_id":device_id,"cursor":cursor,"credential":issued,"credential_expires_in_days":30}),
    ))
}
pub async fn mutate(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<Mutation>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.idempotency_key.trim().is_empty()
        || b.idempotency_key.len() > 200
        || b.resource_type.trim().is_empty()
        || b.resource_type.chars().count() > 100
    {
        return Err(ApiError::BadRequest("invalid mutation"));
    }
    // Keep the cursor check, idempotency insert, and cursor advance in one transaction.
    // A `FOR UPDATE` query outside a transaction releases its lock at statement end,
    // which can otherwise admit two stale offline mutations concurrently.
    let mut transaction = s.pool.begin().await.map_err(database_error)?;
    let (device, current) = sqlx::query_as::<_, (Uuid,i64)>(
        "SELECT id,last_cursor FROM device_sync_devices WHERE company_id=$1 AND user_id=$2 AND device_key_hash=$3 AND credential_hash=$4 AND credential_expires_at>NOW() AND revoked_at IS NULL FOR UPDATE",
    )
    .bind(c.company_id).bind(c.user_id).bind(digest(&b.device_key)).bind(digest(&b.credential))
    .fetch_optional(&mut *transaction)
    .await
    .map_err(database_error)?.ok_or(ApiError::Unauthorized)?;
    let existing = sqlx::query_as::<_, (Uuid,String,Uuid,Value)>("SELECT id,resource_type,resource_id,payload FROM device_sync_mutations WHERE device_id=$1 AND idempotency_key=$2")
        .bind(device).bind(b.idempotency_key.trim()).fetch_optional(&mut *transaction).await.map_err(database_error)?;
    if let Some((id, resource_type, resource_id, payload)) = existing {
        if resource_type != b.resource_type.trim()
            || resource_id != b.resource_id
            || payload != b.payload
        {
            return Err(ApiError::Conflict(
                "idempotency key already used for a different mutation",
            ));
        }
        transaction.commit().await.map_err(database_error)?;
        return Ok(Json(
            json!({"mutation_id":id,"cursor":current,"duplicate":true,"conflict":false,"status":"recorded","applied":false}),
        ));
    }
    if let Some(base) = b.base_cursor
        && base != current
    {
        sqlx::query("UPDATE device_sync_devices SET conflict_count=conflict_count+1,last_seen_at=NOW() WHERE id=$1").bind(device).execute(&mut *transaction).await.map_err(database_error)?;
        transaction.commit().await.map_err(database_error)?;
        return Ok(Json(
            json!({"conflict":true,"cursor":current,"resolution":"refresh_then_reapply"}),
        ));
    }
    let row=sqlx::query_scalar::<_,Uuid>("INSERT INTO device_sync_mutations(id,company_id,device_id,idempotency_key,resource_type,resource_id,payload) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(device_id,idempotency_key) DO NOTHING RETURNING id").bind(Uuid::now_v7()).bind(c.company_id).bind(device).bind(b.idempotency_key.trim()).bind(b.resource_type.trim()).bind(b.resource_id).bind(b.payload).fetch_optional(&mut *transaction).await.map_err(database_error)?;
    let (row, cursor, duplicate) = if let Some(row) = row {
        let cursor=sqlx::query_scalar::<_,i64>("UPDATE device_sync_devices SET last_cursor=last_cursor+1,last_seen_at=NOW() WHERE id=$1 RETURNING last_cursor").bind(device).fetch_one(&mut *transaction).await.map_err(database_error)?;
        (row, cursor, false)
    } else {
        let row = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM device_sync_mutations WHERE device_id=$1 AND idempotency_key=$2",
        )
        .bind(device)
        .bind(b.idempotency_key.trim())
        .fetch_one(&mut *transaction)
        .await
        .map_err(database_error)?;
        (row, current, true)
    };
    transaction.commit().await.map_err(database_error)?;
    Ok(Json(
        json!({"mutation_id":row,"cursor":cursor,"duplicate":duplicate,"conflict":false,"status":"recorded","applied":false}),
    ))
}
pub async fn queue_media(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<QueueMedia>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    if b.idempotency_key.trim().is_empty()
        || b.idempotency_key.len() > 200
        || b.credential.len() < 32
    {
        return Err(ApiError::BadRequest("invalid media queue request"));
    }
    let mut transaction = s.pool.begin().await.map_err(database_error)?;
    let device=sqlx::query_scalar::<_,Uuid>("SELECT id FROM device_sync_devices WHERE company_id=$1 AND user_id=$2 AND device_key_hash=$3 AND credential_hash=$4 AND credential_expires_at>NOW() AND revoked_at IS NULL FOR UPDATE").bind(c.company_id).bind(c.user_id).bind(digest(&b.device_key)).bind(digest(&b.credential)).fetch_optional(&mut *transaction).await.map_err(database_error)?.ok_or(ApiError::Unauthorized)?;
    let previous=sqlx::query_as::<_,(Uuid,Option<Uuid>,Value,String)>("SELECT id,file_id,metadata,status FROM device_sync_media_queue WHERE device_id=$1 AND idempotency_key=$2")
        .bind(device).bind(b.idempotency_key.trim()).fetch_optional(&mut *transaction).await.map_err(database_error)?;
    if let Some((id, file_id, metadata, status)) = previous {
        if file_id != b.file_id || metadata != b.metadata {
            return Err(ApiError::Conflict(
                "idempotency key already used for different media",
            ));
        }
        transaction.commit().await.map_err(database_error)?;
        return Ok(Json(json!({"id":id,"status":status,"duplicate":true})));
    }
    if let Some(file) = b.file_id {
        let valid=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM private_files WHERE id=$1 AND company_id=$2 AND uploaded_by=$3)").bind(file).bind(c.company_id).bind(c.user_id).fetch_one(&mut *transaction).await.map_err(database_error)?;
        if !valid {
            return Err(ApiError::BadRequest("media file not found"));
        }
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO device_sync_media_queue(id,company_id,device_id,file_id,idempotency_key,metadata) VALUES($1,$2,$3,$4,$5,$6)")
        .bind(id).bind(c.company_id).bind(device).bind(b.file_id).bind(b.idempotency_key.trim()).bind(b.metadata).execute(&mut *transaction).await.map_err(database_error)?;
    transaction.commit().await.map_err(database_error)?;
    Ok(Json(json!({"id":id,"status":"queued","duplicate":false})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfflineAttendance {
    device_key: String,
    credential: String,
    idempotency_key: Uuid,
    action: String,
    captured_at: String,
    latitude: f64,
    longitude: f64,
    accuracy_meters: Option<f64>,
    qr_token: String,
}

pub async fn offline_attendance(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Json(b): Json<OfflineAttendance>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    validate_coordinates(b.latitude, b.longitude)?;
    if !matches!(b.action.as_str(), "check_in" | "check_out")
        || b.qr_token.len() != 64
        || !b.qr_token.bytes().all(|byte| byte.is_ascii_hexdigit())
        || b.accuracy_meters.is_some_and(|v| !v.is_finite() || v < 0.0)
        || b.captured_at.len() < 20
        || b.captured_at.len() > 40
        || !b.captured_at.contains('T')
        || !(b.captured_at.ends_with('Z')
            || b.captured_at
                .get(19..)
                .is_some_and(|v| v.contains('+') || v.contains('-')))
    {
        return Err(ApiError::BadRequest("invalid offline attendance evidence"));
    }
    let qr_hash = digest(&b.qr_token.to_ascii_lowercase());
    let snapshot = json!({"action":b.action,"captured_at":b.captured_at,"latitude":b.latitude,"longitude":b.longitude,"accuracy_meters":b.accuracy_meters,"qr_hash":qr_hash});
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    let device=sqlx::query_scalar::<_,Uuid>("SELECT id FROM device_sync_devices WHERE company_id=$1 AND user_id=$2 AND device_key_hash=$3 AND credential_hash=$4 AND credential_expires_at>now() AND revoked_at IS NULL FOR UPDATE")
        .bind(c.company_id).bind(c.user_id).bind(digest(&b.device_key)).bind(digest(&b.credential)).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::Unauthorized)?;
    sqlx::query("SELECT user_id FROM company_memberships WHERE company_id=$1 AND user_id=$2 FOR NO KEY UPDATE")
        .bind(c.company_id).bind(c.user_id).execute(&mut *tx).await.map_err(database_error)?;
    let prior=sqlx::query_as::<_,(Uuid,Uuid,Value,String,Option<Uuid>)>("SELECT id,device_id,request_snapshot,status,attendance_id FROM offline_attendance_evidence WHERE company_id=$1 AND user_id=$2 AND idempotency_key=$3")
        .bind(c.company_id).bind(c.user_id).bind(b.idempotency_key).fetch_optional(&mut *tx).await.map_err(database_error)?;
    if let Some((id, old_device, old_snapshot, status, attendance_id)) = prior {
        if old_device != device || old_snapshot != snapshot {
            return Err(ApiError::Conflict(
                "offline attendance key already used for different evidence",
            ));
        }
        tx.commit().await.map_err(database_error)?;
        return Ok(Json(
            json!({"id":id,"applied":status == "accepted","status":status,"attendance_id":attendance_id,"duplicate":true}),
        ));
    }
    let valid_time: bool = sqlx::query_scalar("SELECT CASE WHEN pg_input_is_valid($1,'timestamp with time zone') THEN $1::timestamptz <= now() + interval '2 minutes' AND $1::timestamptz >= now() - interval '48 hours' ELSE false END")
        .bind(&b.captured_at).fetch_one(&mut *tx).await.map_err(database_error)?;
    if !valid_time {
        return Err(ApiError::BadRequest(
            "offline capture timestamp is invalid or outside the allowed window",
        ));
    }
    let evidence = sqlx::query_as::<_,(Uuid,f64,f64,i32)>("SELECT location_id,latitude,longitude,radius_meters FROM attendance_qr_history WHERE company_id=$1 AND token_hash=$2 AND valid_from <= $3::timestamptz AND $3::timestamptz < valid_until FOR SHARE")
        .bind(c.company_id).bind(&qr_hash).bind(&b.captured_at).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::BadRequest("QR was not valid at the claimed capture time"))?;
    if attendance_locations::distance_meters(b.latitude, b.longitude, evidence.1, evidence.2)
        > f64::from(evidence.3)
    {
        return Err(ApiError::BadRequest(
            "offline scan is outside the recorded location radius",
        ));
    }
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO offline_attendance_evidence(id,company_id,user_id,device_id,idempotency_key,action,captured_at,latitude,longitude,accuracy_meters,qr_hash,location_id,location_snapshot,request_snapshot,attendance_timezone) VALUES($1,$2,$3,$4,$5,$6,$7::timestamptz,$8,$9,$10,$11,$12,$13,$14,(SELECT timezone FROM companies WHERE id=$2))")
        .bind(id).bind(c.company_id).bind(c.user_id).bind(device).bind(b.idempotency_key).bind(&b.action).bind(&b.captured_at).bind(b.latitude).bind(b.longitude).bind(b.accuracy_meters).bind(qr_hash).bind(evidence.0).bind(json!({"latitude":evidence.1,"longitude":evidence.2,"radius_meters":evidence.3})).bind(snapshot).execute(&mut *tx).await.map_err(database_error)?;
    people::audit(
        &mut tx,
        &c,
        id,
        "attendance.offline_evidence_submitted",
        json!({"action":b.action,"location_id":evidence.0}),
    )
    .await?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(
        json!({"id":id,"status":"pending_review","duplicate":false,"applied":false}),
    ))
}

pub async fn list_offline_attendance(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Vec<Value>>, ApiError> {
    let c = ctx(&s, &h, false).await?;
    let rows=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',e.id,'action',e.action,'captured_at',e.captured_at,'received_at',e.created_at,'status',e.status,'review_note',e.review_note,'reviewed_at',e.reviewed_at,'attendance_id',e.attendance_id,'location_name',l.name) FROM offline_attendance_evidence e JOIN attendance_locations l ON l.id=e.location_id AND l.company_id=e.company_id WHERE e.company_id=$1 AND e.user_id=$2 ORDER BY e.created_at DESC LIMIT 100")
        .bind(c.company_id).bind(c.user_id).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(Json(rows))
}

pub async fn list_offline_attendance_admin(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
) -> Result<Json<Vec<Value>>, ApiError> {
    let c = ctx(&s, &h, false).await?;
    require_capability(&c, access::ATTENDANCES_VIEW)?;
    let rows=sqlx::query_scalar::<_,Value>("SELECT jsonb_build_object('id',e.id,'user_id',e.user_id,'full_name',u.full_name,'action',e.action,'captured_at',e.captured_at,'received_at',e.created_at,'status',e.status,'latitude',e.latitude,'longitude',e.longitude,'accuracy_meters',e.accuracy_meters,'location_name',l.name,'location_snapshot',e.location_snapshot) FROM offline_attendance_evidence e JOIN attendance_locations l ON l.id=e.location_id AND l.company_id=e.company_id JOIN users u ON u.id=e.user_id WHERE e.company_id=$1 AND e.status='pending_review' ORDER BY e.created_at LIMIT 200")
        .bind(c.company_id).fetch_all(&s.pool).await.map_err(database_error)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewOfflineAttendance {
    decision: String,
    note: String,
}

pub async fn review_offline_attendance(
    State(s): State<AppState>,
    h: axum::http::HeaderMap,
    Path(id): Path<Uuid>,
    Json(b): Json<ReviewOfflineAttendance>,
) -> Result<Json<Value>, ApiError> {
    let c = ctx(&s, &h, true).await?;
    require_capability(&c, access::ATTENDANCES_MANAGE)?;
    if !matches!(b.decision.as_str(), "accept" | "reject")
        || b.note.trim().is_empty()
        || b.note.chars().count() > 1000
    {
        return Err(ApiError::BadRequest(
            "decision and review note are required",
        ));
    }
    let mut tx = s.pool.begin().await.map_err(database_error)?;
    // Payroll publication takes the same company lock, so the date check cannot race it.
    people::lock_company(&mut tx, c.company_id).await?;
    let row = sqlx::query_as::<_,(Uuid,String,String,String,f64,f64,Uuid,Value,String,bool,String)>("SELECT e.user_id,e.action,e.captured_at::text,(e.captured_at AT TIME ZONE e.attendance_timezone)::date::text,e.latitude,e.longitude,e.location_id,e.location_snapshot,e.status,e.captured_at<=now(),e.attendance_timezone FROM offline_attendance_evidence e JOIN companies c ON c.id=e.company_id WHERE e.company_id=$1 AND e.id=$2 FOR UPDATE OF e")
        .bind(c.company_id).bind(id).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::BadRequest("offline evidence not found"))?;
    let (
        user,
        action,
        captured,
        work_date,
        latitude,
        longitude,
        location,
        location_snapshot,
        status,
        not_future,
        capture_timezone,
    ) = row;
    if user == c.user_id {
        return Err(ApiError::Forbidden);
    }
    if status != "pending_review" {
        return Err(ApiError::Conflict("offline evidence already reviewed"));
    }
    let mut attendance = None;
    if b.decision == "accept" {
        if !not_future {
            return Err(ApiError::BadRequest("capture time is in the future"));
        }
        sqlx::query("SELECT user_id FROM company_memberships WHERE company_id=$1 AND user_id=$2 FOR NO KEY UPDATE")
            .bind(c.company_id).bind(user).execute(&mut *tx).await.map_err(database_error)?;
        let locked: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM payroll_periods WHERE company_id=$1 AND status IN ('published','closed') AND $2::text::date BETWEEN period_start AND period_end)")
            .bind(c.company_id).bind(&work_date).fetch_one(&mut *tx).await.map_err(database_error)?;
        if locked {
            return Err(ApiError::Conflict(
                "payroll for this date is already published",
            ));
        }
        if action == "check_in" {
            let conflict: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attendances WHERE company_id=$1 AND user_id=$2 AND checked_in_at IS NOT NULL AND (checked_out_at IS NULL OR checked_out_at >= $3::text::timestamptz))")
                .bind(c.company_id).bind(user).bind(&captured).fetch_one(&mut *tx).await.map_err(database_error)?;
            if conflict {
                return Err(ApiError::Conflict(
                    "attendance overlaps an existing session or another session remains open",
                ));
            }
            let next: i64=sqlx::query_scalar("SELECT COALESCE(max(session_index)::bigint,0)+1 FROM attendances WHERE company_id=$1 AND user_id=$2 AND attendance_date=$3::text::date")
                .bind(c.company_id).bind(user).bind(&work_date).fetch_one(&mut *tx).await.map_err(database_error)?;
            if next > i16::MAX as i64 {
                return Err(ApiError::Conflict("too many attendance sessions"));
            }
            let attendance_id = Uuid::now_v7();
            sqlx::query("INSERT INTO attendances(id,company_id,user_id,attendance_date,session_index,checked_in_at,check_in_latitude,check_in_longitude,check_in_location_id,work_mode,attendance_timezone,shift_snapshot,checkout_grace_minutes,check_in_policy_snapshot) SELECT $1,c.id,$2,$3::text::date,$4::smallint,$5::text::timestamptz,$6,$7,$8,'onsite',$11,jsonb_strip_nulls(jsonb_build_object('source','offline_review','id',s.id,'name',s.name,'starts_at',s.starts_at::text,'ends_at',s.ends_at::text,'crosses_midnight',s.crosses_midnight,'checkout_grace_minutes',COALESCE(s.checkout_grace_minutes,240),'max_work_minutes',COALESCE(s.max_work_minutes,960))),COALESCE(s.checkout_grace_minutes,240),jsonb_build_object('source','offline_review','mode','onsite','location',jsonb_build_object('id',$8,'latitude',$9::jsonb->'latitude','longitude',$9::jsonb->'longitude','radius_meters',$9::jsonb->'radius_meters')) FROM companies c LEFT JOIN shift_assignments sa ON sa.company_id=c.id AND sa.user_id=$2 AND sa.work_date=$3::text::date LEFT JOIN shifts s ON s.id=sa.shift_id WHERE c.id=$10")
                .bind(attendance_id).bind(user).bind(&work_date).bind(next as i16).bind(&captured).bind(latitude).bind(longitude).bind(location).bind(&location_snapshot).bind(c.company_id).bind(&capture_timezone).execute(&mut *tx).await.map_err(database_error)?;
            attendance = Some(attendance_id);
        } else {
            let open=sqlx::query_as::<_,(Uuid,String)>("SELECT a.id,a.attendance_date::text FROM attendances a JOIN companies c ON c.id=a.company_id WHERE a.company_id=$1 AND a.user_id=$2 AND a.checked_in_at IS NOT NULL AND a.checked_out_at IS NULL AND a.work_mode='onsite' AND a.checked_in_at<$3::text::timestamptz AND (a.attendance_date=($3::text::timestamptz AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone))::date OR (a.attendance_date<($3::text::timestamptz AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone))::date AND COALESCE((a.shift_snapshot->>'crosses_midnight')::boolean,false) AND $3::text::timestamptz <= ((a.attendance_date + 1 + (a.shift_snapshot->>'ends_at')::time + make_interval(mins=>a.checkout_grace_minutes)) AT TIME ZONE COALESCE(a.attendance_timezone,c.timezone)))) ORDER BY a.checked_in_at DESC LIMIT 1 FOR UPDATE OF a")
                .bind(c.company_id).bind(user).bind(&captured).fetch_optional(&mut *tx).await.map_err(database_error)?.ok_or(ApiError::Conflict("no eligible open attendance for this checkout"))?;
            let prior_locked:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM payroll_periods WHERE company_id=$1 AND status IN ('published','closed') AND $2::text::date BETWEEN period_start AND period_end)").bind(c.company_id).bind(&open.1).fetch_one(&mut *tx).await.map_err(database_error)?;
            if prior_locked {
                return Err(ApiError::Conflict(
                    "payroll for the attendance date is already published",
                ));
            }
            sqlx::query("UPDATE attendances SET checked_out_at=$1::text::timestamptz,check_out_latitude=$2,check_out_longitude=$3,check_out_location_id=$4,updated_at=now() WHERE id=$5 AND company_id=$6")
                .bind(&captured).bind(latitude).bind(longitude).bind(location).bind(open.0).bind(c.company_id).execute(&mut *tx).await.map_err(database_error)?;
            attendance = Some(open.0);
        }
    }
    let new_status = if b.decision == "accept" {
        "accepted"
    } else {
        "rejected"
    };
    sqlx::query("UPDATE offline_attendance_evidence SET status=$1,reviewed_by=$2,reviewed_at=now(),review_note=$3,attendance_id=$4 WHERE company_id=$5 AND id=$6")
        .bind(new_status).bind(c.user_id).bind(b.note.trim()).bind(attendance).bind(c.company_id).bind(id).execute(&mut *tx).await.map_err(database_error)?;
    people::audit(
        &mut tx,
        &c,
        id,
        "attendance.offline_evidence_reviewed",
        json!({"decision":new_status,"attendance_id":attendance}),
    )
    .await?;
    sqlx::query("INSERT INTO notifications(id,company_id,user_id,title,body) VALUES($1,$2,$3,'Bukti presensi offline ditinjau',$4)")
        .bind(Uuid::now_v7()).bind(c.company_id).bind(user).bind(if b.decision=="accept" {"Bukti presensi offline diterima."} else {"Bukti presensi offline ditolak; lihat catatan peninjau."}).execute(&mut *tx).await.map_err(database_error)?;
    tx.commit().await.map_err(database_error)?;
    Ok(Json(
        json!({"status":new_status,"attendance_id":attendance}),
    ))
}
