//! Import a reviewed mapping of Laravel attendance into an isolated rewrite tenant.
//! Defaults to a rollback-only dry run. Source connections are always read-only.
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use std::{
    collections::{HashMap, HashSet},
    error::Error,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    source_label: String,
    source_company_id: i64,
    target_company_id: Uuid,
    source_timezone: String,
    users: HashMap<String, Uuid>,
}

#[derive(Debug)]
struct LegacyRow {
    id: String,
    user: String,
    record: Value,
    date: Option<String>,
    time_in: Option<String>,
    time_out: Option<String>,
    status: String,
}

fn validate_mapping(m: &Mapping) -> Result<()> {
    let label = m.source_label.as_bytes();
    if label.is_empty()
        || label.len() > 64
        || !label[0].is_ascii_lowercase() && !label[0].is_ascii_digit()
        || !label
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        || m.source_company_id <= 0
        || m.users.is_empty()
        || m.users.keys().any(|k| k.trim().is_empty())
        || m.users.values().collect::<HashSet<_>>().len() != m.users.len()
    {
        return Err("invalid mapping: source label, company or user mapping".into());
    }
    Ok(())
}

fn coordinates(
    record: &Value,
    latitude: &str,
    longitude: &str,
) -> Result<(Option<f64>, Option<f64>)> {
    let read = |key| match record.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_f64().map(Some).ok_or("invalid legacy coordinates"),
    };
    let (lat, lon) = (read(latitude)?, read(longitude)?);
    match (lat, lon) {
        (None, None) => Ok((None, None)),
        (Some(lat), Some(lon))
            if lat.is_finite()
                && lon.is_finite()
                && (-90.0..=90.0).contains(&lat)
                && (-180.0..=180.0).contains(&lon) =>
        {
            Ok((Some(lat), Some(lon)))
        }
        _ => Err("invalid legacy coordinates".into()),
    }
}

async fn identity(pool: &PgPool) -> Result<(String, String, i32)> {
    Ok(sqlx::query_as(
        "SELECT current_database(), pg_postmaster_start_time()::text, current_setting('port')::int",
    )
    .fetch_one(pool)
    .await?)
}

async fn run(m: Mapping, source: &PgPool, target: &PgPool, apply: bool) -> Result<Value> {
    validate_mapping(&m)?;
    if identity(source).await? == identity(target).await? {
        return Err("source and target must be different databases".into());
    }
    let mut src = source.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *src)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
        .bind(m.source_company_id)
        .fetch_one(&mut *src)
        .await?;
    if !exists {
        return Err("source company not found".into());
    }
    let rows = sqlx::query("SELECT a.id::text AS id, a.user_id::text AS source_user, to_jsonb(a) AS record, a.date::text AS date, a.time_in::text AS time_in, a.time_out::text AS time_out, a.status AS status FROM attendances a JOIN users u ON u.id=a.user_id WHERE u.company_id=$1 ORDER BY a.user_id,a.date,a.time_in NULLS LAST,a.id")
        .bind(m.source_company_id).fetch_all(&mut *src).await?
        .into_iter().map(|r| -> std::result::Result<LegacyRow, sqlx::Error> { Ok(LegacyRow {
            id:r.try_get("id")?, user:r.try_get("source_user")?, record:r.try_get("record")?, date:r.try_get("date")?, time_in:r.try_get("time_in")?, time_out:r.try_get("time_out")?, status:r.try_get("status")?,
        }) }).collect::<std::result::Result<Vec<_>,_>>()?;
    if rows.is_empty() {
        return Err("source company has no attendance rows".into());
    }
    let mut dst = target.begin().await?;
    let company: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM companies WHERE id=$1 FOR UPDATE")
            .bind(m.target_company_id)
            .fetch_optional(&mut *dst)
            .await?;
    if company.is_none() {
        return Err("target company not found".into());
    }
    let valid_zone: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_timezone_names WHERE name=$1)")
            .bind(&m.source_timezone)
            .fetch_one(&mut *dst)
            .await?;
    if !valid_zone {
        return Err("source timezone is not recognized by PostgreSQL".into());
    }
    let mut mapped_users: Vec<Uuid> = m.users.values().copied().collect();
    mapped_users.sort_unstable();
    for user in mapped_users {
        let member: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM company_memberships WHERE company_id=$1 AND user_id=$2 FOR NO KEY UPDATE",
        )
        .bind(m.target_company_id)
        .bind(user)
        .fetch_optional(&mut *dst)
        .await?;
        if member.is_none() {
            return Err("mapped user is not a target tenant member".into());
        }
    }
    let mut native = 0usize;
    let mut review = 0usize;
    let mut existing = 0usize;
    let mut attachments = 0usize;
    for row in &rows {
        let user = m
            .users
            .get(&row.user)
            .ok_or("source attendance user has no explicit mapping")?;
        let date = row.date.as_deref().ok_or("source attendance has no date")?;
        let timed =
            match (
                row.status.as_str(),
                row.time_in.as_deref(),
                row.time_out.as_deref(),
            ) {
                ("present" | "late", Some(_), _) => true,
                ("excused" | "sick" | "absent", None, None) => false,
                _ => return Err(
                    "source attendance has unsupported status/time combination; review required"
                        .into(),
                ),
            };
        let (latitude_in, longitude_in) = coordinates(&row.record, "latitude_in", "longitude_in")?;
        let (latitude_out, longitude_out) =
            coordinates(&row.record, "latitude_out", "longitude_out")?;
        if row
            .record
            .get("photo")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
            || row
                .record
                .get("attachment")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
        {
            attachments += 1;
        }
        if timed {
            native += 1;
        } else {
            review += 1;
        }
        let previous=sqlx::query_as::<_,(Uuid,String,Value,Option<Uuid>)>("SELECT user_id,source_timezone,source_record,attendance_id FROM legacy_attendance_imports WHERE company_id=$1 AND source_label=$2 AND source_company_id=$3 AND source_attendance_id=$4")
            .bind(m.target_company_id).bind(&m.source_label).bind(m.source_company_id).bind(&row.id).fetch_optional(&mut *dst).await?;
        if let Some((old_user, zone, record, attendance)) = previous {
            if old_user != *user
                || zone != m.source_timezone
                || record != row.record
                || attendance.is_some() != timed
            {
                return Err(
                    "previously imported source data or mapping changed; reconciliation required"
                        .into(),
                );
            }
            if let Some(id) = attendance {
                let matches:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attendances WHERE id=$1 AND company_id=$2 AND user_id=$3 AND attendance_date=$4::text::date AND checked_in_at=$5::text::timestamp AT TIME ZONE $7 AND checked_out_at IS NOT DISTINCT FROM ($6::text::timestamp AT TIME ZONE $7) AND check_in_latitude IS NOT DISTINCT FROM $8 AND check_in_longitude IS NOT DISTINCT FROM $9 AND check_out_latitude IS NOT DISTINCT FROM $10 AND check_out_longitude IS NOT DISTINCT FROM $11)")
                    .bind(id).bind(m.target_company_id).bind(user).bind(date).bind(&row.time_in).bind(&row.time_out).bind(&m.source_timezone).bind(latitude_in).bind(longitude_in).bind(latitude_out).bind(longitude_out).fetch_one(&mut *dst).await?;
                if !matches {
                    return Err("imported attendance was changed; reconciliation required".into());
                }
            }
            existing += 1;
            continue;
        }
        let attendance = if timed {
            let conflict:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attendances a WHERE a.company_id=$1 AND a.user_id=$2 AND a.attendance_date=$3::text::date AND NOT EXISTS(SELECT 1 FROM legacy_attendance_imports l WHERE l.company_id=a.company_id AND l.attendance_id=a.id AND l.source_label=$4 AND l.source_company_id=$5))")
                .bind(m.target_company_id).bind(user).bind(date).bind(&m.source_label).bind(m.source_company_id).fetch_one(&mut *dst).await?;
            if conflict {
                return Err(
                    "target attendance already exists for a source date; review required".into(),
                );
            }
            let out_of_order: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attendances WHERE company_id=$1 AND user_id=$2 AND attendance_date=$3::text::date AND checked_in_at>($4::text::timestamp AT TIME ZONE $5))")
                .bind(m.target_company_id).bind(user).bind(date).bind(&row.time_in).bind(&m.source_timezone).fetch_one(&mut *dst).await?;
            if out_of_order {
                return Err(
                    "new source attendance precedes an imported session; review required".into(),
                );
            }
            let id = Uuid::now_v7();
            sqlx::query("INSERT INTO attendances(id,company_id,user_id,attendance_date,session_index,checked_in_at,checked_out_at,attendance_timezone,shift_snapshot,check_in_policy_snapshot,check_in_latitude,check_in_longitude,check_out_latitude,check_out_longitude) SELECT $1,$2,$3,$4::text::date,COALESCE(MAX(session_index),0)+1,$5::text::timestamp AT TIME ZONE $7,$6::text::timestamp AT TIME ZONE $7,$7,jsonb_build_object('source','legacy_import'),jsonb_build_object('source','legacy_import'),$8,$9,$10,$11 FROM attendances WHERE company_id=$2 AND user_id=$3 AND attendance_date=$4::text::date")
                .bind(id).bind(m.target_company_id).bind(user).bind(date).bind(&row.time_in).bind(&row.time_out).bind(&m.source_timezone).bind(latitude_in).bind(longitude_in).bind(latitude_out).bind(longitude_out).execute(&mut *dst).await?;
            Some(id)
        } else {
            None
        };
        sqlx::query("INSERT INTO legacy_attendance_imports(company_id,source_label,source_company_id,source_attendance_id,source_user_id,user_id,source_timezone,source_record,attendance_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(m.target_company_id).bind(&m.source_label).bind(m.source_company_id).bind(&row.id).bind(&row.user).bind(user).bind(&m.source_timezone).bind(&row.record).bind(attendance).execute(&mut *dst).await?;
    }
    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM legacy_attendance_imports WHERE company_id=$1 AND source_label=$2 AND source_company_id=$3")
        .bind(m.target_company_id).bind(&m.source_label).bind(m.source_company_id).fetch_one(&mut *dst).await?;
    if recorded != i64::try_from(rows.len())? {
        return Err("source rows no longer match imported records; reconciliation required".into());
    }
    if rows.len() > existing {
        sqlx::query("INSERT INTO audit_events(id,company_id,actor_id,event_type,subject_type,subject_id,metadata) VALUES($1,$2,NULL,'legacy.attendance_imported','company',$2,$3)")
            .bind(Uuid::now_v7()).bind(m.target_company_id)
            .bind(json!({"source_label":m.source_label,"source_company_id":m.source_company_id,"source_timezone":m.source_timezone,"source_rows":rows.len(),"new_rows":rows.len()-existing,"native_rows":native,"status_only_rows":review,"rows_with_attachment_references":attachments}))
            .execute(&mut *dst).await?;
    }
    if apply {
        dst.commit().await?;
    } else {
        dst.rollback().await?;
    }
    src.rollback().await?;
    Ok(
        json!({"mode":if apply {"applied"}else{"dry_run"},"source_label":m.source_label,"source_company_id":m.source_company_id,"target_company_id":m.target_company_id,"source_timezone":m.source_timezone,"source_rows":rows.len(),"native_attendance":native,"status_only_needs_review":review,"rows_with_attachment_references":attachments,"already_imported":existing,"attachments_copied":false}),
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !(args.len() == 1 || args.len() == 2 && args[1] == "--apply") {
        return Err("usage: import_legacy_attendance <mapping.json> [--apply]".into());
    }
    let mapping: Mapping = serde_json::from_slice(&std::fs::read(&args[0])?)?;
    let source_url = std::env::var("LEGACY_DATABASE_URL")?;
    let target_url = std::env::var("MIGRATION_TARGET_DATABASE_URL")?;
    let source = paspapan_adapters::connect(&source_url).await?;
    let target = paspapan_adapters::connect(&target_url).await?;
    let report = run(mapping, &source, &target, args.len() == 2).await?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_require_a_valid_pair() {
        assert_eq!(coordinates(&json!({}), "lat", "lon").unwrap(), (None, None));
        assert_eq!(
            coordinates(&json!({"lat":-6.2,"lon":106.8}), "lat", "lon").unwrap(),
            (Some(-6.2), Some(106.8))
        );
        assert!(coordinates(&json!({"lat":-6.2}), "lat", "lon").is_err());
        assert!(coordinates(&json!({"lat":91,"lon":106}), "lat", "lon").is_err());
        assert!(coordinates(&json!({"lat":"-6.2","lon":106}), "lat", "lon").is_err());
    }
}
