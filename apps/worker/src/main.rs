use std::time::Duration;

use paspapan_adapters::mailer::{
    MailAttachment, MailMessage, Mailer, build_account_ready_email, build_notification_email,
    build_password_reset_email,
};
use serde_json::Value;
use sqlx::PgPool;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .init();

    let database_url =
        paspapan_adapters::env_var("DATABASE_URL").map_err(|_| "DATABASE_URL must be set")?;
    let pool = paspapan_adapters::connect(&database_url).await?;
    let mailer = Mailer::from_env();

    info!(
        driver = mailer.driver_name(),
        "outbox worker booted; polling outbox_events"
    );

    let mut ticker = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if let Err(err)=sqlx::query("SELECT dispatch_announcements(NULL::uuid)").execute(&pool).await {
                    error!(error=%err,"failed to deliver scheduled announcements");
                }
                if let Err(err)=enqueue_due_reports(&pool).await { error!(error=%err,"failed to enqueue scheduled reports"); }
                if let Err(err)=purge_expired_integrity_events(&pool).await { error!(error=%err,"failed to purge expired integrity events"); }
                if let Err(err)=purge_expired_qr_history(&pool).await { error!(error=%err,"failed to purge expired QR evidence"); }
                if let Err(err)=purge_collaboration_events(&pool).await { error!(error=%err,"failed to purge expired collaboration events"); }
                if let Err(err)=purge_expired_reset_secrets(&pool).await { error!(error=%err,"failed to purge expired password reset secrets"); }
                if let Err(err) = process_pending_outbox(&pool, &mailer).await {
                    error!(error = %err, "failed to process outbox batch");
                }
            }
            _ = tokio::signal::ctrl_c() => {
                info!("shutting down outbox worker");
                break;
            }
        }
    }

    Ok(())
}

/// Retention is a privacy control, not just a policy value in the admin UI.
/// Only reviewed signals are purged; unresolved risk stays available to reviewers.
async fn purge_expired_integrity_events(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "DELETE FROM attendance_integrity_events event
         USING attendance_integrity_policies policy
         WHERE event.company_id = policy.company_id
           AND event.reviewed_at IS NOT NULL
           AND event.reviewed_at < NOW() - (policy.retention_days * INTERVAL '1 day')",
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

async fn purge_expired_qr_history(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let result = sqlx::query(
        "DELETE FROM attendance_qr_history WHERE valid_until < NOW() - INTERVAL '72 hours'",
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

async fn purge_collaboration_events(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let result =
        sqlx::query("DELETE FROM collaboration_events WHERE created_at < now()-interval '7 days'")
            .execute(pool)
            .await?;
    Ok(result.rows_affected())
}

/// Reset links expire after 30 minutes. Remove them from the durable outbox after delivery
/// or expiry, including old events that predate token IDs. Expired messages cannot be useful.
async fn purge_expired_reset_secrets(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let result = sqlx::query("UPDATE outbox_events SET payload=payload-'reset_url', processed_at=COALESCE(processed_at,now()) WHERE event_type='auth.password_reset_requested' AND payload ? 'reset_url' AND (processed_at IS NOT NULL OR created_at <= now()-interval '30 minutes')")
        .execute(pool).await?;
    Ok(result.rows_affected())
}

async fn password_reset_is_current(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    payload: &Value,
) -> Result<bool, sqlx::Error> {
    // Events produced by older releases lack token_id and retain their original behavior.
    let Some(token_id) = payload.get("token_id") else {
        return Ok(true);
    };
    let Some(token_id) = token_id
        .as_str()
        .and_then(|value| Uuid::parse_str(value).ok())
    else {
        return Ok(false);
    };
    let Some(user_id) = payload
        .get("user_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
    else {
        return Ok(false);
    };
    let Some(email) = payload.get("email").and_then(Value::as_str) else {
        return Ok(false);
    };
    sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM password_reset_tokens t JOIN users u ON u.id=t.user_id JOIN company_memberships m ON m.company_id=t.company_id AND m.user_id=t.user_id WHERE t.id=$1 AND t.company_id=$2 AND t.user_id=$3 AND t.used_at IS NULL AND t.expires_at>now() AND u.status='active' AND u.email=$4 AND m.employment_status='active')")
        .bind(token_id).bind(company_id).bind(user_id).bind(email).fetch_one(&mut **tx).await
}

async fn enqueue_due_reports(pool: &PgPool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    let rows=sqlx::query_as::<_,(Uuid,Uuid,String,String,String,String)>("SELECT id,company_id,report_key,format,frequency,recipient_email FROM report_schedules WHERE is_active AND next_run_at<=NOW() FOR UPDATE SKIP LOCKED").fetch_all(&mut *tx).await?;
    for (id, company_id, key, format, frequency, email) in rows {
        let event = Uuid::now_v7();
        sqlx::query("INSERT INTO outbox_events(id,company_id,event_type,payload) VALUES($1,$2,'report.scheduled',$3)").bind(event).bind(company_id).bind(serde_json::json!({"schedule_id":id,"report_key":key,"format":format,"recipient_email":email})).execute(&mut *tx).await?;
        let interval = match frequency.as_str() {
            "daily" => "1 day",
            "weekly" => "7 days",
            _ => "1 month",
        };
        sqlx::query("UPDATE report_schedules SET last_run_at=NOW(),next_run_at=NOW()+$1::interval WHERE id=$2").bind(interval).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await
}

fn spreadsheet_csv_cell(value: &str) -> String {
    let dangerous = value.starts_with(['\t', '\r', '\n'])
        || value.trim_start().starts_with(['=', '+', '-', '@']);
    format!(
        "\"{}{}\"",
        if dangerous { "'" } else { "" },
        value.replace('"', "\"\"")
    )
}

async fn scheduled_report_attachment(
    pool: &PgPool,
    company_id: Uuid,
    key: &str,
    format: &str,
) -> Result<MailAttachment, sqlx::Error> {
    let (header, values) = match key {
        "pos" => ("receipt,created_at,status,payment_method,subtotal_cents,discount_cents,tax_cents,total_cents,cashier,refunded_at", sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_build_array(p.receipt_number,p.created_at::text,p.status,p.payment_method,p.subtotal_cents::text,p.discount_cents::text,p.tax_cents::text,p.total_cents::text,COALESCE(u.full_name,''),COALESCE(p.refunded_at::text,'')) FROM pos_sales p LEFT JOIN users u ON u.id=p.cashier_id WHERE p.company_id=$1 ORDER BY p.created_at DESC,p.id DESC LIMIT 1001").bind(company_id).fetch_all(pool).await?),
        "attendance" => {
            let rows = sqlx::query_as::<_, paspapan_adapters::report_access::AttendanceExportRow>(paspapan_adapters::report_access::ATTENDANCE_EXPORT_SQL)
                .bind(company_id).bind(1_001_i64).fetch_all(pool).await?;
            (paspapan_adapters::report_access::ATTENDANCE_EXPORT_HEADER, rows.into_iter().map(|r| serde_json::json!([r.0,r.1,r.2,r.3,r.4,r.5,r.6])).collect())
        },
        "payroll" => {
            let rows = sqlx::query_as::<_, paspapan_adapters::report_access::PayrollExportRow>(paspapan_adapters::report_access::PAYROLL_EXPORT_SQL)
                .bind(company_id).bind(1_001_i64).fetch_all(pool).await?;
            (paspapan_adapters::report_access::PAYROLL_EXPORT_HEADER, rows.into_iter().map(|r| serde_json::json!([r.0,r.1,r.2,r.3,r.4,r.5])).collect())
        },
        "leave" => {
            let rows = sqlx::query_as::<_, paspapan_adapters::report_access::LeaveExportRow>(paspapan_adapters::report_access::LEAVE_EXPORT_SQL)
                .bind(company_id).bind(1_001_i64).fetch_all(pool).await?;
            (paspapan_adapters::report_access::LEAVE_EXPORT_HEADER, rows.into_iter().map(|r| serde_json::json!([r.0,r.1,r.2,r.3,r.4,r.5])).collect())
        },
        _ => {
            let rows = sqlx::query_as::<_, paspapan_adapters::report_access::AccountingExportRow>(paspapan_adapters::report_access::ACCOUNTING_EXPORT_SQL)
                .bind(company_id).bind(1_001_i64).fetch_all(pool).await?;
            (paspapan_adapters::report_access::ACCOUNTING_EXPORT_HEADER, rows.into_iter().map(|r| serde_json::json!([r.0,r.1,r.2,r.3,r.4.to_string(),r.5.to_string(),r.6])).collect())
        },
    };
    let mut rows: Vec<Vec<String>> = values
        .into_iter()
        .map(|value| {
            value
                .as_array()
                .map(|row| {
                    row.iter()
                        .map(|cell| cell.as_str().unwrap_or("").to_owned())
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    let partial = rows.len() > 1_000;
    rows.truncate(1_000);
    let mut lines: Vec<String> = rows.iter().map(|row| row.join(" | ")).collect();
    if partial {
        lines.insert(
            0,
            "PARTIAL REPORT: only the newest 1,000 rows are included.".to_owned(),
        );
    }
    let suffix = if partial { "-partial" } else { "" };

    if format == "pdf" {
        Ok(MailAttachment {
            filename: format!("{key}-report{suffix}.pdf"),
            content_type: "application/pdf".to_owned(),
            bytes: paspapan_adapters::pdf::render(&format!("PasPapan {key} report"), &lines),
        })
    } else {
        let mut content = String::from(header);
        content.push('\n');
        content.push_str(
            &rows
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|value| spreadsheet_csv_cell(value))
                        .collect::<Vec<_>>()
                        .join(",")
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        content.push('\n');
        Ok(MailAttachment {
            filename: format!("{key}-report{suffix}.csv"),
            content_type: "text/csv; charset=utf-8".to_owned(),
            bytes: content.into_bytes(),
        })
    }
}

async fn report_schedule_authorized(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    schedule_id: Uuid,
    company_id: Uuid,
    key: &str,
    format: &str,
    email: &str,
) -> Result<bool, sqlx::Error> {
    // Keep the schedule locked through delivery: a successful pause cannot race a later send.
    let exists=sqlx::query_scalar::<_,Uuid>("SELECT id FROM report_schedules WHERE id=$1 AND company_id=$2 AND is_active AND report_key=$3 AND format=$4 AND recipient_email=$5 FOR SHARE")
        .bind(schedule_id).bind(company_id).bind(key).bind(format).bind(email).fetch_optional(&mut **tx).await?;
    let Some(domain_permission) = paspapan_adapters::report_access::required_capability(key) else {
        return Ok(false);
    };
    if exists.is_none() {
        return Ok(false);
    }
    sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM report_schedules r JOIN company_memberships m ON m.company_id=r.company_id AND m.user_id=r.created_by JOIN users u ON u.id=m.user_id LEFT JOIN member_access a ON a.company_id=m.company_id AND a.user_id=m.user_id LEFT JOIN access_roles ar ON ar.company_id=a.company_id AND ar.id=a.role_id WHERE r.id=$1 AND r.company_id=$2 AND m.employment_status='active' AND u.status='active' AND (m.role='owner' OR (NOT ('admin.reports.view'=ANY(COALESCE(a.denies,'{}'::text[]))) AND ('admin.reports.view'=ANY(COALESCE(ar.permissions,'{}'::text[])) OR 'admin.reports.view'=ANY(COALESCE(a.grants,'{}'::text[])) OR (ar.id IS NULL AND m.role='admin')) AND NOT ($3=ANY(COALESCE(a.denies,'{}'::text[]))) AND ($3=ANY(COALESCE(ar.permissions,'{}'::text[])) OR $3=ANY(COALESCE(a.grants,'{}'::text[])) OR (ar.id IS NULL AND m.role='admin')))))")
        .bind(schedule_id).bind(company_id).bind(domain_permission).fetch_one(&mut **tx).await
}

async fn process_pending_outbox(pool: &PgPool, mailer: &Mailer) -> Result<usize, sqlx::Error> {
    let mut delivered = 0;
    for _ in 0..25 {
        match process_one_outbox(pool, mailer).await? {
            Some(true) => delivered += 1,
            Some(false) => {}
            None => break,
        }
    }
    Ok(delivered)
}

/// Commit each delivery separately so an error on a later event cannot roll back
/// the recorded outcome of earlier messages in the same polling cycle.
async fn process_one_outbox(pool: &PgPool, mailer: &Mailer) -> Result<Option<bool>, sqlx::Error> {
    let app_url = paspapan_adapters::env_var("APP_ORIGIN")
        .ok()
        .and_then(|origins| {
            origins
                .split(',')
                .map(str::trim)
                .find(|origin| !origin.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "https://paspapan.app".to_owned());
    let mut tx = pool.begin().await?;
    let rows = sqlx::query_as::<_, (Uuid, Uuid, String, Value)>(
        "SELECT id, company_id, event_type, payload
         FROM outbox_events
         WHERE processed_at IS NULL AND available_at <= NOW() AND attempts < 5
         ORDER BY available_at ASC, created_at ASC
         LIMIT 1
         FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;

    if rows.is_empty() {
        tx.commit().await?;
        return Ok(None);
    }
    let mut processed = false;
    for (id, company_id, event_type, payload) in rows {
        let result = match event_type.as_str() {
            "auth.password_reset_requested" => {
                let email = payload
                    .get("email")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let full_name = payload
                    .get("full_name")
                    .and_then(Value::as_str)
                    .unwrap_or("Rekan Kerja");
                let reset_url = payload
                    .get("reset_url")
                    .and_then(Value::as_str)
                    .unwrap_or("https://paspapan.app/forgot-password");
                if password_reset_is_current(&mut tx, company_id, &payload).await? {
                    let message = build_password_reset_email(full_name, email, reset_url, 30);
                    mailer.send_with_key(&message, Some(&id.to_string())).await
                } else {
                    Ok(paspapan_adapters::mailer::MailDeliveryReceipt {
                        driver: mailer.driver_name(),
                        message_id: format!("reset-expired-or-used-{id}"),
                        spool_path: None,
                    })
                }
            }
            "people.employee_created" => {
                let email = payload
                    .get("email")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let full_name = payload
                    .get("full_name")
                    .and_then(Value::as_str)
                    .unwrap_or("Rekan Kerja");
                let login_url = payload
                    .get("login_url")
                    .and_then(Value::as_str)
                    .unwrap_or("https://paspapan.app/login");
                mailer
                    .send_with_key(
                        &build_account_ready_email(full_name, email, login_url),
                        Some(&id.to_string()),
                    )
                    .await
            }
            "notification.email" => {
                let notification_id = payload
                    .get("notification_id")
                    .and_then(Value::as_str)
                    .and_then(|value| Uuid::parse_str(value).ok());

                match notification_id {
                    Some(notification_id) => {
                        let row = sqlx::query_as::<_, (String, String, String, String)>(
                            "SELECT u.full_name, u.email, n.title, n.body
                             FROM notifications n
                             JOIN users u ON u.id = n.user_id
                             WHERE n.id = $1 AND n.company_id = $2",
                        )
                        .bind(notification_id)
                        .bind(company_id)
                        .fetch_optional(&mut *tx)
                        .await?;

                        match row {
                            Some((name, email, title, body)) => {
                                mailer
                                    .send_with_key(
                                        &build_notification_email(
                                            &name, &email, &title, &body, &app_url,
                                        ),
                                        Some(&id.to_string()),
                                    )
                                    .await
                            }
                            None => Ok(paspapan_adapters::mailer::MailDeliveryReceipt {
                                driver: mailer.driver_name(),
                                message_id: format!("notification-missing-{id}"),
                                spool_path: None,
                            }),
                        }
                    }
                    None => Ok(paspapan_adapters::mailer::MailDeliveryReceipt {
                        driver: mailer.driver_name(),
                        message_id: format!("notification-invalid-{id}"),
                        spool_path: None,
                    }),
                }
            }
            "report.scheduled" => {
                let email = payload
                    .get("recipient_email")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let key = payload
                    .get("report_key")
                    .and_then(Value::as_str)
                    .unwrap_or("report");
                let format = payload
                    .get("format")
                    .and_then(Value::as_str)
                    .unwrap_or("csv");
                let url = format!("{app_url}/admin/reports");
                // Recheck the current schedule and creator permissions immediately before delivery.
                let schedule_id = payload
                    .get("schedule_id")
                    .and_then(Value::as_str)
                    .and_then(|v| Uuid::parse_str(v).ok());
                let authorized = if let Some(schedule_id) = schedule_id {
                    report_schedule_authorized(&mut tx, schedule_id, company_id, key, format, email)
                        .await?
                } else {
                    false
                };
                if !authorized {
                    warn!(event_id=%id, "scheduled report skipped because access was revoked or schedule changed");
                    Ok(paspapan_adapters::mailer::MailDeliveryReceipt {
                        driver: mailer.driver_name(),
                        message_id: format!("report-access-revoked-{id}"),
                        spool_path: None,
                    })
                } else {
                    let attachment =
                        scheduled_report_attachment(pool, company_id, key, format).await?;
                    let notice = if attachment.filename.contains("-partial.") {
                        " PERHATIAN: laporan terpotong, hanya 1.000 baris terbaru yang disertakan."
                    } else {
                        ""
                    };
                    mailer.send_with_key(&MailMessage{to_name:"Report recipient".to_owned(),to_address:email.to_owned(),subject:format!("PasPapan {key} report"),text_body:format!("Laporan {key} format {format} terlampir.{notice} Arsip dan jadwal dapat dikelola di: {url}"),html_body:format!("<p>Laporan <strong>{key}</strong> format <strong>{format}</strong> terlampir.{notice}</p><p><a href=\"{url}\">Buka Reports</a></p>"),attachments:vec![attachment]}, Some(&id.to_string())).await
                }
            }
            _ => Ok(paspapan_adapters::mailer::MailDeliveryReceipt {
                driver: mailer.driver_name(),
                message_id: format!("noop-{id}"),
                spool_path: None,
            }),
        };

        match result {
            Ok(_) => {
                sqlx::query(
                    "UPDATE outbox_events
                     SET processed_at = NOW(), attempts = attempts + 1,
                         payload = CASE WHEN event_type = 'auth.password_reset_requested' THEN payload - 'reset_url' ELSE payload END
                     WHERE id = $1",
                )
                .bind(id)
                .execute(&mut *tx)
                .await?;
                processed = true;
            }
            Err(err) => {
                warn!(event_id = %id, error = %err, "outbox delivery attempt failed");
                sqlx::query(
                    "UPDATE outbox_events
                     SET attempts = attempts + 1,
                         available_at = NOW() + INTERVAL '60 seconds'
                     WHERE id = $1",
                )
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
        }
    }

    tx.commit().await?;
    Ok(Some(processed))
}

#[cfg(test)]
mod report_csv_tests {
    use super::spreadsheet_csv_cell;
    #[tokio::test]
    #[ignore = "requires isolated local TEST_REPORT_DATABASE_URL"]
    async fn scheduled_attendance_csv_preserves_cells_and_tenant_scope() {
        let url = std::env::var("TEST_REPORT_DATABASE_URL").expect("test database URL");
        assert!(
            url.starts_with("postgresql://")
                && url.contains("@127.0.0.1:")
                && url.ends_with("/paspapan_rewrite")
        );
        let pool = paspapan_adapters::connect(&url).await.unwrap();
        let company = uuid::Uuid::now_v7();
        let user = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO companies(id,name,slug) VALUES($1,'CSV fixture',$2)")
            .bind(company)
            .bind(format!("csv-fixture-{company}"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO users(id,email,password_hash,full_name) VALUES($1,$2,'fixture','  =SUM(1,2)')").bind(user).bind(format!("{user}@example.test")).execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO company_memberships(company_id,user_id,role) VALUES($1,$2,'employee')",
        )
        .bind(company)
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
        let fresh_event = uuid::Uuid::now_v7();
        let expired_event = uuid::Uuid::now_v7();
        let delivered_event = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO outbox_events(id,company_id,event_type,payload,created_at,processed_at) VALUES ($1,$4,'auth.password_reset_requested',jsonb_build_object('reset_url','fresh'),now(),NULL),($2,$4,'auth.password_reset_requested',jsonb_build_object('reset_url','expired'),now()-interval '31 minutes',NULL),($3,$4,'auth.password_reset_requested',jsonb_build_object('reset_url','delivered'),now(),now())")
            .bind(fresh_event).bind(expired_event).bind(delivered_event).bind(company).execute(&pool).await.unwrap();
        super::purge_expired_reset_secrets(&pool).await.unwrap();
        let events = sqlx::query_as::<_, (uuid::Uuid, bool, bool)>("SELECT id,payload ? 'reset_url',processed_at IS NOT NULL FROM outbox_events WHERE id=ANY($1)")
            .bind(vec![fresh_event,expired_event,delivered_event]).fetch_all(&pool).await.unwrap();
        assert!(events.contains(&(fresh_event, true, false)));
        assert!(events.contains(&(expired_event, false, true)));
        assert!(events.contains(&(delivered_event, false, true)));
        let reset_id = uuid::Uuid::now_v7();
        let reset_payload = serde_json::json!({"token_id":reset_id,"user_id":user,"email":format!("{user}@example.test")});
        let mut reset_tx = pool.begin().await.unwrap();
        sqlx::query("INSERT INTO password_reset_tokens(id,company_id,user_id,token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '30 minutes')")
            .bind(reset_id).bind(company).bind(user).bind(format!("fixture-{reset_id}")).execute(&mut *reset_tx).await.unwrap();
        assert!(
            super::password_reset_is_current(&mut reset_tx, company, &reset_payload)
                .await
                .unwrap()
        );
        assert!(
            !super::password_reset_is_current(&mut reset_tx, uuid::Uuid::now_v7(), &reset_payload)
                .await
                .unwrap()
        );
        let wrong_email =
            serde_json::json!({"token_id":reset_id,"user_id":user,"email":"old@example.test"});
        assert!(
            !super::password_reset_is_current(&mut reset_tx, company, &wrong_email)
                .await
                .unwrap()
        );
        sqlx::query("UPDATE password_reset_tokens SET used_at=now() WHERE id=$1")
            .bind(reset_id)
            .execute(&mut *reset_tx)
            .await
            .unwrap();
        assert!(
            !super::password_reset_is_current(&mut reset_tx, company, &reset_payload)
                .await
                .unwrap()
        );
        reset_tx.rollback().await.unwrap();
        sqlx::query("DELETE FROM outbox_events WHERE id=ANY($1)")
            .bind(vec![fresh_event, expired_event, delivered_event])
            .execute(&pool)
            .await
            .unwrap();
        let unrelated_pending: i64 =
            sqlx::query_scalar("SELECT count(*) FROM outbox_events WHERE processed_at IS NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            unrelated_pending, 0,
            "outbox delivery test requires an empty isolated database"
        );
        let active_id = uuid::Uuid::now_v7();
        let active_event = uuid::Uuid::now_v7();
        let reset_url = "https://example.test/reset?token=fixture";
        sqlx::query("INSERT INTO password_reset_tokens(id,company_id,user_id,token_hash,expires_at) VALUES($1,$2,$3,$4,now()+interval '30 minutes')")
            .bind(active_id).bind(company).bind(user).bind(format!("fixture-{active_id}")).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO outbox_events(id,company_id,event_type,payload) VALUES($1,$2,'auth.password_reset_requested',$3)")
            .bind(active_event).bind(company).bind(serde_json::json!({"token_id":active_id,"user_id":user,"email":format!("{user}@example.test"),"full_name":"Fixture","reset_url":reset_url})).execute(&pool).await.unwrap();
        let spool = std::env::temp_dir().join(format!("paspapan-worker-reset-{active_event}"));
        let mailer =
            paspapan_adapters::mailer::Mailer::new(paspapan_adapters::mailer::MailConfig {
                driver: paspapan_adapters::mailer::MailDriver::Local,
                from_name: "Fixture".into(),
                from_address: "sender@example.test".into(),
                local_spool_dir: spool.clone(),
                smtp_host: String::new(),
                smtp_port: 0,
                smtp_username: String::new(),
                smtp_password: String::new(),
                smtp_starttls: false,
                webhook_endpoint: String::new(),
                webhook_api_key: String::new(),
            });
        super::process_pending_outbox(&pool, &mailer).await.unwrap();
        let state = sqlx::query_as::<_, (bool, bool)>(
            "SELECT processed_at IS NOT NULL,payload ? 'reset_url' FROM outbox_events WHERE id=$1",
        )
        .bind(active_event)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, (true, false));
        assert_eq!(
            paspapan_adapters::mailer::Mailer::spooled_messages_count(&spool),
            1
        );
        let first_event = uuid::Uuid::now_v7();
        let second_event = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO outbox_events(id,company_id,event_type,payload) VALUES ($1,$3,'notification.email','{}'),($2,$3,'notification.email','{}')")
            .bind(first_event).bind(second_event).bind(company).execute(&pool).await.unwrap();
        assert_eq!(
            super::process_one_outbox(&pool, &mailer).await.unwrap(),
            Some(true)
        );
        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox_events WHERE id=ANY($1) AND processed_at IS NULL",
        )
        .bind(vec![first_event, second_event])
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining, 1);
        assert_eq!(
            super::process_pending_outbox(&pool, &mailer).await.unwrap(),
            1
        );
        tokio::fs::remove_dir_all(&spool).await.unwrap();
        sqlx::query("INSERT INTO attendances(id,company_id,user_id,attendance_date,checked_in_at) VALUES($1,$2,$3,current_date,now())").bind(uuid::Uuid::now_v7()).bind(company).bind(user).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO legacy_attendance_imports(company_id,source_label,source_company_id,source_attendance_id,source_user_id,user_id,source_timezone,source_record) VALUES($1,'fixture',1,'sick-1','legacy-user',$2,'Asia/Jakarta',jsonb_build_object('date','2025-01-02','status','sick','note','=unsafe note'))").bind(company).bind(user).execute(&pool).await.unwrap();
        let attachment = super::scheduled_report_attachment(&pool, company, "attendance", "csv")
            .await
            .unwrap();
        sqlx::query("INSERT INTO workforce_requests(id,company_id,user_id,kind,starts_on,ends_on,reason) VALUES(gen_random_uuid(),$1,$2,'leave','2025-03-01','2025-03-02','reason fixture')").bind(company).bind(user).execute(&pool).await.unwrap();
        let account = uuid::Uuid::now_v7();
        let journal = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO accounting_accounts(id,company_id,code,name,account_type,normal_balance) VALUES($1,$2,'T-100','Test','asset','debit')").bind(account).bind(company).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO accounting_journals(id,company_id,number,entry_date,reference,description,created_by) VALUES($1,$2,'TEST-001','2025-03-01','REF-123','journal fixture',$3)").bind(journal).bind(company).bind(user).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO accounting_journal_lines(id,journal_id,account_id,debit_cents,credit_cents) VALUES(gen_random_uuid(),$1,$2,100,0),(gen_random_uuid(),$1,$2,0,100)").bind(journal).bind(account).execute(&pool).await.unwrap();
        sqlx::query("UPDATE accounting_journals SET status='posted' WHERE id=$1")
            .bind(journal)
            .execute(&pool)
            .await
            .unwrap();
        let leave_csv = super::scheduled_report_attachment(&pool, company, "leave", "csv")
            .await
            .unwrap();
        let leave_text = String::from_utf8(leave_csv.bytes).unwrap();
        assert!(
            leave_text.contains(&format!("{user}@example.test"))
                && leave_text.contains("reason fixture")
        );
        let accounting_csv =
            super::scheduled_report_attachment(&pool, company, "accounting", "csv")
                .await
                .unwrap();
        let accounting_text = String::from_utf8(accounting_csv.bytes).unwrap();
        assert!(
            accounting_text.contains("REF-123")
                && accounting_text.contains("journal fixture")
                && accounting_text.contains("T-100")
        );
        for (key, expected_header) in [
            (
                "leave",
                paspapan_adapters::report_access::LEAVE_EXPORT_HEADER,
            ),
            (
                "accounting",
                paspapan_adapters::report_access::ACCOUNTING_EXPORT_HEADER,
            ),
        ] {
            let report = super::scheduled_report_attachment(&pool, company, key, "csv")
                .await
                .unwrap();
            assert_eq!(
                String::from_utf8(report.bytes).unwrap().lines().next(),
                Some(expected_header)
            );
        }
        let payroll = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO payroll_periods(id,company_id,period_start,period_end,status) VALUES($1,$2,'2025-01-01','2025-01-31','draft')").bind(payroll).bind(company).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO payroll_records(id,period_id,company_id,user_id,gross_amount,deduction_amount) VALUES($1,$2,$3,$4,1000,100)").bind(uuid::Uuid::now_v7()).bind(payroll).bind(company).bind(user).execute(&pool).await.unwrap();
        let payroll_attachment =
            super::scheduled_report_attachment(&pool, company, "payroll", "csv")
                .await
                .unwrap();
        let payroll_text = String::from_utf8(payroll_attachment.bytes).unwrap();
        assert!(payroll_text.starts_with(paspapan_adapters::report_access::PAYROLL_EXPORT_HEADER));
        assert!(payroll_text.contains("\"2025-01-01\",\"2025-01-31\",\"draft\",\"900.00\""));
        let foreign_payroll =
            super::scheduled_report_attachment(&pool, uuid::Uuid::now_v7(), "payroll", "csv")
                .await
                .unwrap();
        assert!(
            !String::from_utf8(foreign_payroll.bytes)
                .unwrap()
                .contains("900.00")
        );
        let foreign =
            super::scheduled_report_attachment(&pool, uuid::Uuid::now_v7(), "attendance", "csv")
                .await
                .unwrap();
        let sale = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO pos_sales(id,company_id,receipt_number,status,subtotal_cents,discount_cents,tax_cents,total_cents,payment_method,cashier_id) VALUES($1,$2,'POS-FIXTURE','refunded',500,0,0,500,'cash',$3)").bind(sale).bind(company).bind(user).execute(&pool).await.unwrap();
        let pos_csv = super::scheduled_report_attachment(&pool, company, "pos", "csv")
            .await
            .unwrap();
        let pos_pdf = super::scheduled_report_attachment(&pool, company, "pos", "pdf")
            .await
            .unwrap();
        let pos_text = String::from_utf8(pos_csv.bytes).unwrap();
        assert!(
            pos_text.contains("POS-FIXTURE")
                && pos_text.contains("\"refunded\"")
                && pos_text.contains("\"'  =SUM(1,2)\"")
        );
        assert!(pos_pdf.bytes.starts_with(b"%PDF-1.4"));
        sqlx::query("INSERT INTO pos_sales(id,company_id,receipt_number,total_cents,payment_method) SELECT gen_random_uuid(),$1,'LIMIT-'||n,0,'cash' FROM generate_series(1,1001) n").bind(company).execute(&pool).await.unwrap();
        let partial_csv = super::scheduled_report_attachment(&pool, company, "pos", "csv")
            .await
            .unwrap();
        assert_eq!(partial_csv.filename, "pos-report-partial.csv");
        assert_eq!(
            String::from_utf8(partial_csv.bytes)
                .unwrap()
                .lines()
                .count(),
            1001
        );
        let partial_pdf = super::scheduled_report_attachment(&pool, company, "pos", "pdf")
            .await
            .unwrap();
        assert_eq!(partial_pdf.filename, "pos-report-partial.pdf");
        sqlx::query("DELETE FROM pos_sales WHERE company_id=$1 AND receipt_number LIKE 'LIMIT-%'")
            .bind(company)
            .execute(&pool)
            .await
            .unwrap();
        let schedule = uuid::Uuid::now_v7();
        sqlx::query("INSERT INTO report_schedules(id,company_id,report_key,format,frequency,recipient_email,created_by) VALUES($1,$2,'pos','csv','daily','test@example.test',$3)").bind(schedule).bind(company).bind(user).execute(&pool).await.unwrap();
        let mut tx = pool.begin().await.unwrap();
        assert!(
            !super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "pos",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        sqlx::query("INSERT INTO member_access(company_id,user_id,grants) VALUES($1,$2,ARRAY['admin.pos.manage','admin.reports.view'])").bind(company).bind(user).execute(&mut *tx).await.unwrap();
        assert!(
            super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "pos",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        assert!(
            !super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "pos",
                "csv",
                "other@example.test"
            )
            .await
            .unwrap()
        );
        sqlx::query("UPDATE member_access SET denies=ARRAY['admin.pos.manage'] WHERE company_id=$1 AND user_id=$2").bind(company).bind(user).execute(&mut *tx).await.unwrap();
        assert!(
            !super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "pos",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        sqlx::query("UPDATE report_schedules SET report_key='payroll' WHERE id=$1")
            .bind(schedule)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert!(
            !super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "payroll",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        sqlx::query("UPDATE member_access SET grants=array_append(grants,'admin.payroll.view') WHERE company_id=$1 AND user_id=$2").bind(company).bind(user).execute(&mut *tx).await.unwrap();
        assert!(
            super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "payroll",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        sqlx::query("UPDATE member_access SET denies=ARRAY['admin.payroll.view'] WHERE company_id=$1 AND user_id=$2").bind(company).bind(user).execute(&mut *tx).await.unwrap();
        assert!(
            !super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "payroll",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        sqlx::query("UPDATE member_access SET denies=ARRAY['admin.reports.view'] WHERE company_id=$1 AND user_id=$2").bind(company).bind(user).execute(&mut *tx).await.unwrap();
        assert!(
            !super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "payroll",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        sqlx::query("UPDATE member_access SET denies='{}' WHERE company_id=$1 AND user_id=$2")
            .bind(company)
            .bind(user)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE report_schedules SET is_active=false WHERE id=$1")
            .bind(schedule)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert!(
            !super::report_schedule_authorized(
                &mut tx,
                schedule,
                company,
                "payroll",
                "csv",
                "test@example.test"
            )
            .await
            .unwrap()
        );
        tx.rollback().await.unwrap();
        sqlx::query("DELETE FROM report_schedules WHERE id=$1")
            .bind(schedule)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM legacy_attendance_imports WHERE company_id=$1")
            .bind(company)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM payroll_records WHERE company_id=$1")
            .bind(company)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM payroll_periods WHERE company_id=$1")
            .bind(company)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM accounting_journal_lines WHERE journal_id=$1")
            .bind(journal)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM accounting_journals WHERE id=$1")
            .bind(journal)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM accounting_accounts WHERE id=$1")
            .bind(account)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM companies WHERE id=$1")
            .bind(company)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM users WHERE id=$1")
            .bind(user)
            .execute(&pool)
            .await
            .unwrap();
        let contents = String::from_utf8(attachment.bytes).unwrap();
        assert!(contents.starts_with(paspapan_adapters::report_access::ATTENDANCE_EXPORT_HEADER));
        assert!(contents.contains("\"'  =SUM(1,2)\""));
        assert!(contents.contains("\"2025-01-02\",\"\",\"\",\"sick\",\"'=unsafe note\""));
        assert!(!String::from_utf8(foreign.bytes).unwrap().contains("SUM"));
    }

    #[test]
    fn scheduled_exports_escape_formulas_and_quotes() {
        assert_eq!(spreadsheet_csv_cell("  =SUM(1,2)"), "\"'  =SUM(1,2)\"");
        assert_eq!(spreadsheet_csv_cell("Alice, \"A\""), "\"Alice, \"\"A\"\"\"");
    }
}
