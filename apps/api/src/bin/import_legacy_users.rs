//! Create reset-required employee accounts, or link explicitly reviewed members.
//! The legacy database is read-only; credentials are never read or copied.
use argon2::{
    Argon2, PasswordHasher,
    password_hash::{SaltString, rand_core::OsRng},
};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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
    #[serde(default)]
    existing_users: HashMap<String, Uuid>,
    #[serde(default)]
    employee_codes: HashMap<String, String>,
    #[serde(default)]
    allow_generated_codes: bool,
}

#[derive(Debug)]
struct LegacyUser {
    id: String,
    email: String,
    name: String,
    code: String,
    phone: String,
    address: String,
    employment_status: String,
    legacy_role: String,
    record: Value,
    generated_code: bool,
}

fn validate_mapping(mapping: &Mapping) -> Result<()> {
    let label = mapping.source_label.as_bytes();
    if label.is_empty()
        || label.len() > 64
        || !label[0].is_ascii_lowercase() && !label[0].is_ascii_digit()
        || !label
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        || mapping.source_company_id <= 0
        || mapping
            .existing_users
            .keys()
            .any(|key| key.trim().is_empty())
        || mapping
            .existing_users
            .values()
            .collect::<HashSet<_>>()
            .len()
            != mapping.existing_users.len()
    {
        return Err("invalid source label, company or existing-user mapping".into());
    }
    Ok(())
}

fn validate_user(user: &LegacyUser) -> Result<()> {
    if user.id.trim().is_empty()
        || user.name.trim().is_empty()
        || user.name.len() > 200
        || user.code.trim().is_empty()
        || user.code.len() > 80
        || user.phone.len() > 64
        || user.address.len() > 500
        || user.email.len() > 254
        || user.email.split_once('@').is_none_or(|(local, domain)| {
            local.is_empty() || domain.is_empty() || domain.contains('@')
        })
        || user.email.chars().any(char::is_whitespace)
        || !matches!(
            user.employment_status.as_str(),
            "active" | "inactive" | "resigned"
        )
        || !matches!(user.legacy_role.as_str(), "user" | "admin" | "superadmin")
    {
        return Err("legacy user has unsupported or incomplete fields; review required".into());
    }
    Ok(())
}

fn random_password_hash() -> Result<String> {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let password = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| "could not generate password hash".into())
}

fn generated_employee_code(label: &str, company: i64, id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(label.as_bytes());
    hash.update([0]);
    hash.update(company.to_be_bytes());
    hash.update([0]);
    hash.update(id.as_bytes());
    let digest = hash.finalize();
    format!(
        "LEGACY-{}",
        digest[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

async fn identity(pool: &PgPool) -> Result<(String, String, i32)> {
    Ok(sqlx::query_as(
        "SELECT current_database(),pg_postmaster_start_time()::text,current_setting('port')::int",
    )
    .fetch_one(pool)
    .await?)
}

async fn target_snapshot(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company: Uuid,
    user: Uuid,
) -> Result<Option<Value>> {
    Ok(sqlx::query_scalar("SELECT jsonb_build_object('email',u.email,'full_name',u.full_name,'user_status',u.status,'role',m.role,'employment_status',m.employment_status,'employee_code',p.employee_code,'phone',p.phone,'address',p.address) FROM company_memberships m JOIN users u ON u.id=m.user_id JOIN employee_profiles p ON p.company_id=m.company_id AND p.user_id=m.user_id WHERE m.company_id=$1 AND m.user_id=$2")
        .bind(company).bind(user).fetch_optional(&mut **tx).await?)
}

async fn run(mapping: Mapping, source: &PgPool, target: &PgPool, apply: bool) -> Result<Value> {
    validate_mapping(&mapping)?;
    if identity(source).await? == identity(target).await? {
        return Err("source and target must be different databases".into());
    }
    let mut src = source.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *src)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
        .bind(mapping.source_company_id)
        .fetch_one(&mut *src)
        .await?;
    if !exists {
        return Err("source company not found".into());
    }
    // Explicit allowlist: never select password, reset tokens, 2FA secrets or recovery codes.
    let rows=sqlx::query("SELECT u.id::text AS id, u.email, u.name, u.nip, u.phone, u.address, u.employment_status, u.\"group\" AS legacy_role, jsonb_build_object('id',u.id::text,'nip',u.nip,'name',u.name,'email',u.email,'phone',u.phone,'gender',u.gender,'birth_date',u.birth_date,'birth_place',u.birth_place,'address',u.address,'education_id',u.education_id,'division_id',u.division_id,'job_title_id',u.job_title_id,'group',u.\"group\",'email_verified_at',u.email_verified_at,'profile_photo_path',u.profile_photo_path,'created_at',u.created_at,'updated_at',u.updated_at,'language',u.language,'employment_status',u.employment_status,'account_deletion_requested_at',u.account_deletion_requested_at,'account_deletion_reason',u.account_deletion_reason,'account_deletion_reviewed_at',u.account_deletion_reviewed_at,'account_deletion_reviewed_by',u.account_deletion_reviewed_by,'account_deletion_review_notes',u.account_deletion_review_notes,'manager_id',u.manager_id,'ptkp_status',u.ptkp_status,'bank_name',u.bank_name,'bank_account_name',u.bank_account_name,'bank_account_number',u.bank_account_number,'probation_ends_at',u.probation_ends_at,'contract_ends_at',u.contract_ends_at,'resignation_submitted_at',u.resignation_submitted_at,'resigned_at',u.resigned_at,'resignation_reason',u.resignation_reason,'exit_interview_completed_at',u.exit_interview_completed_at,'account_auto_disable_at',u.account_auto_disable_at,'basic_salary',u.basic_salary::text,'hourly_rate',u.hourly_rate::text) AS record FROM users u WHERE u.company_id=$1 ORDER BY u.id")
        .bind(mapping.source_company_id).fetch_all(&mut *src).await?;
    let mut users = Vec::with_capacity(rows.len());
    let mut ids = HashSet::new();
    let mut emails = HashSet::new();
    let mut code_counts = HashMap::<String, usize>::new();
    for row in rows {
        let email: Option<String> = row.try_get("email")?;
        let mut user = LegacyUser {
            id: row.try_get("id")?,
            email: email.unwrap_or_default().trim().to_ascii_lowercase(),
            name: row
                .try_get::<Option<String>, _>("name")?
                .unwrap_or_default(),
            code: row.try_get::<Option<String>, _>("nip")?.unwrap_or_default(),
            phone: row
                .try_get::<Option<String>, _>("phone")?
                .unwrap_or_default(),
            address: row
                .try_get::<Option<String>, _>("address")?
                .unwrap_or_default(),
            employment_status: row
                .try_get::<Option<String>, _>("employment_status")?
                .unwrap_or_default(),
            legacy_role: row
                .try_get::<Option<String>, _>("legacy_role")?
                .unwrap_or_default(),
            record: row.try_get("record")?,
            generated_code: false,
        };
        user.name = user.name.trim().to_owned();
        user.code = user.code.trim().to_owned();
        if !ids.insert(user.id.clone()) || !emails.insert(user.email.clone()) {
            return Err("duplicate source identity or normalized email".into());
        }
        if !user.code.is_empty() {
            *code_counts.entry(user.code.clone()).or_default() += 1;
        }
        users.push(user);
    }
    if users.is_empty() {
        return Err("source company has no users".into());
    }
    if mapping
        .existing_users
        .keys()
        .chain(mapping.employee_codes.keys())
        .any(|id| !ids.contains(id))
    {
        return Err("mapping contains an unknown source user".into());
    }
    let manager_links = users
        .iter()
        .filter(|user| {
            user.record
                .get("manager_id")
                .is_some_and(|value| !value.is_null())
        })
        .count();
    let managers_outside_source = users
        .iter()
        .filter_map(|user| user.record.get("manager_id").and_then(Value::as_str))
        .filter(|manager| !ids.contains(*manager))
        .count();
    let division_links = users
        .iter()
        .filter(|user| {
            user.record
                .get("division_id")
                .is_some_and(|value| !value.is_null())
        })
        .count();
    let job_title_links = users
        .iter()
        .filter(|user| {
            user.record
                .get("job_title_id")
                .is_some_and(|value| !value.is_null())
        })
        .count();
    let mut codes = HashSet::new();
    for user in &mut users {
        if let Some(code) = mapping.employee_codes.get(&user.id) {
            user.code = code.trim().to_owned();
        } else if user.code.is_empty()
            || user.code.len() > 80
            || code_counts.get(&user.code).copied().unwrap_or(0) > 1
        {
            user.code =
                generated_employee_code(&mapping.source_label, mapping.source_company_id, &user.id);
            user.generated_code = true;
        }
        validate_user(user)?;
        if !codes.insert(user.code.clone()) {
            return Err("employee codes conflict after mapping; review required".into());
        }
    }
    let mut dst = target.begin().await?;
    let company: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM companies WHERE id=$1 FOR UPDATE")
            .bind(mapping.target_company_id)
            .fetch_optional(&mut *dst)
            .await?;
    if company.is_none() {
        return Err("target company not found".into());
    }
    let mut resolved = HashMap::<String, Uuid>::new();
    let mut generated_codes = Vec::<Value>::new();
    let (mut created, mut linked, mut existing, mut privileged) = (0usize, 0usize, 0usize, 0usize);
    for user in &users {
        if user.legacy_role != "user" {
            privileged += 1;
        }
        let previous=sqlx::query_as::<_,(Uuid,Value,Value,bool)>("SELECT user_id,source_record,target_snapshot,created_by_import FROM legacy_user_imports WHERE company_id=$1 AND source_label=$2 AND source_company_id=$3 AND source_user_id=$4")
            .bind(mapping.target_company_id).bind(&mapping.source_label).bind(mapping.source_company_id).bind(&user.id).fetch_optional(&mut *dst).await?;
        if let Some((id, record, snapshot, was_created)) = previous {
            if record != user.record
                || mapping
                    .existing_users
                    .get(&user.id)
                    .is_some_and(|mapped| *mapped != id)
                || target_snapshot(&mut dst, mapping.target_company_id, id)
                    .await?
                    .as_ref()
                    != Some(&snapshot)
                || (was_created || mapping.employee_codes.contains_key(&user.id))
                    && snapshot["employee_code"].as_str() != Some(user.code.as_str())
            {
                return Err(
                    "previously imported source or target user changed; reconciliation required"
                        .into(),
                );
            }
            if was_created {
                created += 1
            } else {
                linked += 1
            };
            existing += 1;
            resolved.insert(user.id.clone(), id);
            continue;
        }
        let (id, was_created) = if let Some(id) = mapping.existing_users.get(&user.id) {
            let snapshot = target_snapshot(&mut dst, mapping.target_company_id, *id)
                .await?
                .ok_or("mapped existing user is not a target tenant member with a profile")?;
            if snapshot["email"]
                .as_str()
                .map(|s| s.trim().to_ascii_lowercase())
                .as_deref()
                != Some(user.email.as_str())
            {
                return Err("mapped existing user's email differs; review required".into());
            }
            linked += 1;
            if mapping.employee_codes.contains_key(&user.id)
                && snapshot["employee_code"].as_str() != Some(user.code.as_str())
            {
                return Err("mapped existing user's employee code differs; review required".into());
            }
            (*id, false)
        } else {
            let email_exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM users WHERE lower(email)=lower($1))",
            )
            .bind(&user.email)
            .fetch_one(&mut *dst)
            .await?;
            let code_exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM employee_profiles WHERE company_id=$1 AND employee_code=$2)").bind(mapping.target_company_id).bind(&user.code).fetch_one(&mut *dst).await?;
            if email_exists || code_exists {
                return Err(
                    "target email or employee code already exists; explicit review required".into(),
                );
            }
            let id = Uuid::now_v7();
            sqlx::query("INSERT INTO users(id,email,password_hash,full_name) VALUES($1,$2,$3,$4)")
                .bind(id)
                .bind(&user.email)
                .bind(random_password_hash()?)
                .bind(&user.name)
                .execute(&mut *dst)
                .await?;
            sqlx::query("INSERT INTO company_memberships(company_id,user_id,role,employment_status) VALUES($1,$2,'employee',$3)").bind(mapping.target_company_id).bind(id).bind(&user.employment_status).execute(&mut *dst).await?;
            sqlx::query("INSERT INTO employee_profiles(company_id,user_id,employee_code,phone,address) VALUES($1,$2,$3,$4,$5)").bind(mapping.target_company_id).bind(id).bind(&user.code).bind(&user.phone).bind(&user.address).execute(&mut *dst).await?;
            created += 1;
            if user.generated_code {
                generated_codes.push(json!({"source_id":user.id,"employee_code":user.code}));
            }
            (id, true)
        };
        let snapshot = target_snapshot(&mut dst, mapping.target_company_id, id)
            .await?
            .ok_or("target user profile unavailable")?;
        sqlx::query("INSERT INTO legacy_user_imports(company_id,source_label,source_company_id,source_user_id,user_id,source_record,target_snapshot,created_by_import) VALUES($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(mapping.target_company_id).bind(&mapping.source_label).bind(mapping.source_company_id).bind(&user.id).bind(id).bind(&user.record).bind(snapshot).bind(was_created).execute(&mut *dst).await?;
        resolved.insert(user.id.clone(), id);
    }
    let recorded:i64=sqlx::query_scalar("SELECT count(*) FROM legacy_user_imports WHERE company_id=$1 AND source_label=$2 AND source_company_id=$3").bind(mapping.target_company_id).bind(&mapping.source_label).bind(mapping.source_company_id).fetch_one(&mut *dst).await?;
    if recorded != i64::try_from(users.len())? {
        return Err(
            "source users no longer match imported records; reconciliation required".into(),
        );
    }
    if apply && !mapping.allow_generated_codes && !generated_codes.is_empty() {
        return Err(
            "generated employee codes require explicit allow_generated_codes in mapping".into(),
        );
    }
    if users.len() > existing {
        sqlx::query("INSERT INTO audit_events(id,company_id,actor_id,event_type,subject_type,subject_id,metadata) VALUES($1,$2,NULL,'legacy.users_imported','company',$2,$3)")
            .bind(Uuid::now_v7()).bind(mapping.target_company_id).bind(json!({"source_label":mapping.source_label,"source_company_id":mapping.source_company_id,"source_users":users.len(),"new_rows":users.len()-existing,"created":created,"linked":linked,"privileged_roles_not_promoted":privileged})).execute(&mut *dst).await?;
    }
    if apply {
        dst.commit().await?
    } else {
        dst.rollback().await?
    };
    src.rollback().await?;
    let mut report = json!({"mode":if apply {"applied"}else{"dry_run"},"source_label":mapping.source_label,"source_company_id":mapping.source_company_id,"target_company_id":mapping.target_company_id,"source_users":users.len(),"created":created,"linked":linked,"already_imported":existing,"privileged_roles_not_promoted":privileged,"proposed_generated_codes":generated_codes,"password_reset_required_for_created":true,"source_manager_links":manager_links,"managers_outside_source_company":managers_outside_source,"source_division_links":division_links,"source_job_title_links":job_title_links,"manager_and_organization_mapping_complete":false,"profile_photos_copied":false});
    if apply {
        report["mappings"] = serde_json::to_value(resolved)?;
    }
    Ok(report)
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !(args.len() == 1 || args.len() == 2 && args[1] == "--apply") {
        return Err("usage: import_legacy_users <mapping.json> [--apply]".into());
    }
    let mapping: Mapping = serde_json::from_slice(&std::fs::read(&args[0])?)?;
    let source = paspapan_adapters::connect(&std::env::var("LEGACY_DATABASE_URL")?).await?;
    let target =
        paspapan_adapters::connect(&std::env::var("MIGRATION_TARGET_DATABASE_URL")?).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&run(mapping, &source, &target, args.len() == 2).await?)?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use argon2::{PasswordHash, PasswordVerifier};

    #[test]
    fn generated_codes_are_stable_and_source_scoped() {
        let first = generated_employee_code("legacy", 1, "user-a");
        assert_eq!(first, generated_employee_code("legacy", 1, "user-a"));
        assert_ne!(first, generated_employee_code("legacy", 1, "user-b"));
        assert_ne!(first, generated_employee_code("legacy", 2, "user-a"));
        assert_ne!(first, generated_employee_code("other", 1, "user-a"));
    }

    #[test]
    fn imported_accounts_do_not_accept_the_legacy_password() {
        let hash = random_password_hash().unwrap();
        let parsed = PasswordHash::new(&hash).unwrap();
        assert!(
            Argon2::default()
                .verify_password(b"old-password", &parsed)
                .is_err()
        );
    }
}
