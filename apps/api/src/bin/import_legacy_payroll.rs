//! Import historical payroll as read-only evidence. Dry-run is the default.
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
    users: HashMap<String, Uuid>,
}
async fn identity(pool: &PgPool) -> Result<(String, String, i32)> {
    Ok(sqlx::query_as(
        "SELECT current_database(), pg_postmaster_start_time()::text, current_setting('port')::int",
    )
    .fetch_one(pool)
    .await?)
}
async fn run(m: Mapping, source: &PgPool, target: &PgPool, apply: bool) -> Result<Value> {
    let label = m.source_label.as_bytes();
    if label.is_empty()
        || label.len() > 64
        || !(label[0].is_ascii_lowercase() || label[0].is_ascii_digit())
        || !label
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
        || m.source_company_id <= 0
        || m.users.is_empty()
        || m.users.keys().any(|k| k.trim().is_empty())
        || m.users.values().collect::<HashSet<_>>().len() != m.users.len()
    {
        return Err("invalid mapping".into());
    }
    if identity(source).await? == identity(target).await? {
        return Err("source and target must be different databases".into());
    }
    let mut src = source.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *src)
        .await?;
    sqlx::query("SET LOCAL TIME ZONE 'UTC'")
        .execute(&mut *src)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
        .bind(m.source_company_id)
        .fetch_one(&mut *src)
        .await?;
    if !exists {
        return Err("source company not found".into());
    }
    // PostgreSQL constructs and compares the JSON itself: nested decimal values never pass through a floating-point representation.
    let rows = sqlx::query("SELECT p.id::text AS id,p.user_id::text AS source_user,p.year::int AS year,p.month::int AS month,p.status, (to_jsonb(p) || jsonb_build_object('basic_salary',p.basic_salary::text,'overtime_pay',p.overtime_pay::text,'total_allowance',p.total_allowance::text,'total_deduction',p.total_deduction::text,'net_salary',p.net_salary::text,'taxable_income',p.taxable_income::text,'non_taxable_income',p.non_taxable_income::text,'pph21_tax',p.pph21_tax::text,'bpjs_employee_total',p.bpjs_employee_total::text,'bpjs_employer_total',p.bpjs_employer_total::text,'employer_contribution_total',p.employer_contribution_total::text))::text AS record FROM payrolls p JOIN users u ON u.id=p.user_id WHERE u.company_id=$1 ORDER BY p.id")
        .bind(m.source_company_id).fetch_all(&mut *src).await?;
    if rows.is_empty() {
        return Err("source company has no payroll rows".into());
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
    let mut users: Vec<_> = m.users.values().copied().collect();
    users.sort_unstable();
    for user in users {
        let member: Option<Uuid> = sqlx::query_scalar("SELECT user_id FROM company_memberships WHERE company_id=$1 AND user_id=$2 FOR NO KEY UPDATE").bind(m.target_company_id).bind(user).fetch_optional(&mut *dst).await?;
        if member.is_none() {
            return Err("mapped user is not a target tenant member".into());
        }
    }
    let mut existing = 0usize;
    for row in &rows {
        let id: String = row.try_get("id")?;
        let source_user: String = row.try_get("source_user")?;
        let user = m
            .users
            .get(&source_user)
            .ok_or("source payroll user has no explicit mapping")?;
        let year: i32 = row.try_get("year")?;
        let month: i32 = row.try_get("month")?;
        let status: String = row.try_get("status")?;
        let record: String = row.try_get("record")?;
        if !(1..=9999).contains(&year)
            || !(1..=12).contains(&month)
            || !matches!(status.as_str(), "draft" | "published" | "paid")
        {
            return Err("unsupported source payroll period or status; review required".into());
        }
        let previous: Option<bool> = sqlx::query_scalar("SELECT user_id=$5 AND source_user_id=$6 AND source_year=$7 AND source_month=$8 AND source_status=$9 AND source_record=$10::text::jsonb FROM legacy_payroll_imports WHERE company_id=$1 AND source_label=$2 AND source_company_id=$3 AND source_payroll_id=$4")
          .bind(m.target_company_id).bind(&m.source_label).bind(m.source_company_id).bind(&id).bind(user).bind(&source_user).bind(year).bind(month).bind(&status).bind(&record).fetch_optional(&mut *dst).await?;
        match previous {
            Some(true) => {
                existing += 1;
                continue;
            }
            Some(false) => {
                return Err(
                    "previously imported source data or mapping changed; reconciliation required"
                        .into(),
                );
            }
            None => {}
        }
        sqlx::query("INSERT INTO legacy_payroll_imports(company_id,source_label,source_company_id,source_payroll_id,source_user_id,user_id,source_year,source_month,source_status,source_record) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10::text::jsonb)")
          .bind(m.target_company_id).bind(&m.source_label).bind(m.source_company_id).bind(&id).bind(&source_user).bind(user).bind(year).bind(month).bind(&status).bind(&record).execute(&mut *dst).await?;
    }
    let recorded: i64 = sqlx::query_scalar("SELECT count(*) FROM legacy_payroll_imports WHERE company_id=$1 AND source_label=$2 AND source_company_id=$3").bind(m.target_company_id).bind(&m.source_label).bind(m.source_company_id).fetch_one(&mut *dst).await?;
    if recorded != i64::try_from(rows.len())? {
        return Err("source rows no longer match imported records; reconciliation required".into());
    }
    if rows.len() > existing {
        sqlx::query("INSERT INTO audit_events(id,company_id,actor_id,event_type,subject_type,subject_id,metadata) VALUES($1,$2,NULL,'legacy.payroll_imported','company',$2,$3)")
          .bind(Uuid::now_v7()).bind(m.target_company_id).bind(json!({"source_label":m.source_label,"source_company_id":m.source_company_id,"source_rows":rows.len(),"new_rows":rows.len()-existing})).execute(&mut *dst).await?;
    }
    if apply {
        dst.commit().await?;
    } else {
        dst.rollback().await?;
    }
    src.rollback().await?;
    Ok(
        json!({"mode":if apply {"applied"} else {"dry_run"},"source_label":m.source_label,"source_company_id":m.source_company_id,"target_company_id":m.target_company_id,"source_rows":rows.len(),"already_imported":existing,"read_only_archive":true,"bank_export_eligible":false}),
    )
}
#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !(args.len() == 1 || args.len() == 2 && args[1] == "--apply") {
        return Err("usage: import_legacy_payroll <mapping.json> [--apply]".into());
    }
    let mapping = serde_json::from_slice(&std::fs::read(&args[0])?)?;
    let source = paspapan_adapters::connect(&std::env::var("LEGACY_DATABASE_URL")?).await?;
    let target =
        paspapan_adapters::connect(&std::env::var("MIGRATION_TARGET_DATABASE_URL")?).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(&run(mapping, &source, &target, args.len() == 2).await?)?
    );
    Ok(())
}
