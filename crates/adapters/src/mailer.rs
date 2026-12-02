//! Multi-driver transactional email adapter supporting:
//! - `local` / `log`: writes RFC 5322 `.eml` and `.json` files into a local spool directory
//! - `smtp`: sends multipart/alternative emails via RFC 5321 SMTP over TCP
//! - `resend` / `webhook`: dispatches transactional emails to an HTTP JSON mail gateway

use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};

use crate::env_var;

trait AsyncReadWrite: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T> AsyncReadWrite for T where T: AsyncRead + AsyncWrite + Unpin + Send {}

static TLS_PROVIDER: OnceLock<()> = OnceLock::new();

fn env_bool(key: &str, default: bool) -> bool {
    env_var(key)
        .ok()
        .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
        .unwrap_or(default)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailDriver {
    Local,
    Smtp,
    Webhook,
    Invalid,
}

impl MailDriver {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Smtp => "smtp",
            Self::Webhook => "webhook",
            Self::Invalid => "invalid",
        }
    }
}

fn parse_driver(value: &str) -> MailDriver {
    match value.trim().to_ascii_lowercase().as_str() {
        "local" | "log" => MailDriver::Local,
        "smtp" => MailDriver::Smtp,
        "resend" | "webhook" | "http" => MailDriver::Webhook,
        _ => MailDriver::Invalid,
    }
}

#[derive(Debug, Clone)]
pub struct MailConfig {
    pub driver: MailDriver,
    pub from_name: String,
    pub from_address: String,
    pub local_spool_dir: PathBuf,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_username: String,
    pub smtp_password: String,
    pub smtp_starttls: bool,
    pub webhook_endpoint: String,
    pub webhook_api_key: String,
}

#[derive(Debug, Clone)]
pub struct MailMessage {
    pub to_name: String,
    pub to_address: String,
    pub subject: String,
    pub text_body: String,
    pub html_body: String,
    pub attachments: Vec<MailAttachment>,
}

#[derive(Debug, Clone)]
pub struct MailAttachment {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct MailDeliveryReceipt {
    pub driver: &'static str,
    pub message_id: String,
    pub spool_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Mailer {
    config: MailConfig,
}

impl Mailer {
    pub fn from_env() -> Self {
        let driver = parse_driver(&env_var("MAIL_DRIVER").unwrap_or_else(|_| "local".to_owned()));

        let smtp_port = env_var("MAIL_SMTP_PORT")
            .ok()
            .and_then(|raw| raw.parse::<u16>().ok())
            .unwrap_or(587);

        Self {
            config: MailConfig {
                driver,
                from_name: env_var("MAIL_FROM_NAME").unwrap_or_else(|_| "PasPapan".to_owned()),
                from_address: env_var("MAIL_FROM_ADDRESS")
                    .unwrap_or_else(|_| "no-reply@paspapan.app".to_owned()),
                local_spool_dir: PathBuf::from(
                    env_var("MAIL_LOCAL_SPOOL").unwrap_or_else(|_| "./var/mail".to_owned()),
                ),
                smtp_host: env_var("MAIL_SMTP_HOST").unwrap_or_else(|_| "127.0.0.1".to_owned()),
                smtp_port,
                smtp_username: env_var("MAIL_SMTP_USER").unwrap_or_default(),
                smtp_password: env_var("MAIL_SMTP_PASSWORD").unwrap_or_default(),
                smtp_starttls: env_bool("MAIL_SMTP_STARTTLS", true),
                webhook_endpoint: env_var("MAIL_WEBHOOK_ENDPOINT")
                    .unwrap_or_else(|_| "https://api.resend.com/emails".to_owned()),
                webhook_api_key: env_var("MAIL_API_KEY").unwrap_or_default(),
            },
        }
    }

    pub fn new(config: MailConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &MailConfig {
        &self.config
    }

    pub fn driver_name(&self) -> &'static str {
        self.config.driver.as_str()
    }

    pub async fn send(&self, message: &MailMessage) -> Result<MailDeliveryReceipt, String> {
        self.send_with_key(message, None).await
    }

    /// A stable outbox ID prevents repeated provider delivery when an acknowledgement is lost.
    pub async fn send_with_key(
        &self,
        message: &MailMessage,
        key: Option<&str>,
    ) -> Result<MailDeliveryReceipt, String> {
        validate_address(&self.config.from_address)?;
        validate_address(&message.to_address)?;

        let message_id = format!("<paspapan-{}@paspapan.app>", uuid::Uuid::now_v7());
        let raw_mime = format_mime_message(&self.config, message, &message_id);

        match self.config.driver {
            MailDriver::Local => self.write_local_spool(&message_id, &raw_mime).await,
            MailDriver::Smtp => match tokio::time::timeout(
                std::time::Duration::from_secs(20),
                self.send_smtp(message, &message_id, &raw_mime),
            )
            .await
            .unwrap_or_else(|_| Err("SMTP delivery timed out".to_owned()))
            {
                Ok(receipt) => Ok(receipt),
                Err(smtp_err) => {
                    // Always spool locally as fallback so no critical reset email is lost
                    let mut fallback = self.write_local_spool(&message_id, &raw_mime).await?;
                    fallback.driver = "smtp-fallback-local";
                    Err(format!(
                        "SMTP delivery failed ({smtp_err}); message spooled to {:?}",
                        fallback.spool_path
                    ))
                }
            },
            MailDriver::Webhook => self.send_webhook(message, key).await,
            MailDriver::Invalid => Err("invalid MAIL_DRIVER configuration".to_owned()),
        }
    }

    async fn send_webhook(
        &self,
        message: &MailMessage,
        key: Option<&str>,
    ) -> Result<MailDeliveryReceipt, String> {
        let endpoint = reqwest::Url::parse(&self.config.webhook_endpoint)
            .map_err(|_| "invalid mail API endpoint".to_owned())?;
        let local_test = cfg!(test)
            && endpoint.scheme() == "http"
            && matches!(
                endpoint.host_str(),
                Some("127.0.0.1") | Some("localhost") | Some("::1")
            );
        if (endpoint.scheme() != "https" && !local_test)
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
        {
            return Err("mail API endpoint must use HTTPS without embedded credentials".to_owned());
        }
        if self.config.webhook_api_key.trim().is_empty() {
            return Err("mail API key is not configured".to_owned());
        }
        let attachments: Vec<_> = message
            .attachments
            .iter()
            .map(|a| serde_json::json!({"filename":a.filename,"content":BASE64.encode(&a.bytes)}))
            .collect();
        let payload = serde_json::json!({"from":self.config.from_address,"to":[message.to_address],"subject":message.subject,"text":message.text_body,"html":message.html_body,"attachments":attachments});
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|_| "failed to initialize mail API client".to_owned())?;
        let mut request = client
            .post(endpoint)
            .bearer_auth(self.config.webhook_api_key.trim())
            .json(&payload);
        if let Some(key) = key {
            request = request.header("Idempotency-Key", key);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| "mail API request failed".to_owned())?;
        if !response.status().is_success() {
            return Err(format!(
                "mail API returned HTTP {}",
                response.status().as_u16()
            ));
        }
        if response.content_length().is_some_and(|len| len > 65_536) {
            return Err("mail API response too large".to_owned());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "failed to read mail API response".to_owned())?
        {
            if body.len().saturating_add(chunk.len()) > 65_536 {
                return Err("mail API response too large".to_owned());
            }
            body.extend_from_slice(&chunk);
        }
        let body: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| "invalid mail API response".to_owned())?;
        let id = body
            .get("id")
            .and_then(|value| value.as_str())
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .ok_or_else(|| "mail API response has no delivery ID".to_owned())?;
        Ok(MailDeliveryReceipt {
            driver: "webhook",
            message_id: id.to_owned(),
            spool_path: None,
        })
    }

    async fn write_local_spool(
        &self,
        message_id: &str,
        raw_mime: &str,
    ) -> Result<MailDeliveryReceipt, String> {
        tokio::fs::create_dir_all(&self.config.local_spool_dir)
            .await
            .map_err(|e| format!("failed to create mail spool directory: {e}"))?;

        let safe_id: String = message_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let file_name = format!("{safe_id}.eml");
        let full_path = self.config.local_spool_dir.join(&file_name);
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options
            .open(&full_path)
            .await
            .map_err(|e| format!("failed to create spooled email: {e}"))?;
        if let Err(error) = file.write_all(raw_mime.as_bytes()).await {
            drop(file);
            let _ = tokio::fs::remove_file(&full_path).await;
            return Err(format!("failed to write spooled email: {error}"));
        }

        Ok(MailDeliveryReceipt {
            driver: "local",
            message_id: message_id.to_owned(),
            spool_path: Some(full_path.to_string_lossy().into_owned()),
        })
    }

    async fn send_smtp(
        &self,
        message: &MailMessage,
        message_id: &str,
        raw_mime: &str,
    ) -> Result<MailDeliveryReceipt, String> {
        let addr = format!("{}:{}", self.config.smtp_host, self.config.smtp_port);
        let stream = TcpStream::connect(&addr)
            .await
            .map_err(|e| format!("cannot connect to SMTP {addr}: {e}"))?;
        let mut reader: BufReader<Box<dyn AsyncReadWrite>> = BufReader::new(Box::new(stream));

        read_smtp_expect(&mut reader, "220").await?;
        write_smtp_cmd(&mut reader, "EHLO paspapan.app").await?;
        read_smtp_expect(&mut reader, "250").await?;

        if self.config.smtp_starttls {
            // SQLx and the SMTP adapter can otherwise pull both Rustls crypto
            // providers into the binary. Select one process-wide before TLS use.
            TLS_PROVIDER.get_or_init(|| {
                let _ = tokio_rustls::rustls::crypto::ring::default_provider().install_default();
            });
            write_smtp_cmd(&mut reader, "STARTTLS").await?;
            read_smtp_expect(&mut reader, "220").await?;

            let server_name = ServerName::try_from(self.config.smtp_host.clone())
                .map_err(|_| "SMTP host is not a valid TLS server name".to_owned())?;
            let root_store =
                RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let tls_config = ClientConfig::builder()
                .with_root_certificates(root_store)
                .with_no_client_auth();
            let tls_stream = TlsConnector::from(Arc::new(tls_config))
                .connect(server_name, reader.into_inner())
                .await
                .map_err(|error| format!("SMTP STARTTLS handshake failed: {error}"))?;
            reader = BufReader::new(Box::new(tls_stream));

            // RFC 3207 requires EHLO again after the transport is upgraded.
            write_smtp_cmd(&mut reader, "EHLO paspapan.app").await?;
            read_smtp_expect(&mut reader, "250").await?;
        }

        if !self.config.smtp_username.is_empty() {
            let auth_plain = format!(
                "\0{}\0{}",
                sanitize_header(&self.config.smtp_username),
                sanitize_header(&self.config.smtp_password)
            );
            let encoded = BASE64.encode(auth_plain.as_bytes());
            write_smtp_cmd(&mut reader, &format!("AUTH PLAIN {encoded}")).await?;
            read_smtp_expect(&mut reader, "235").await?;
        }

        write_smtp_cmd(
            &mut reader,
            &format!("MAIL FROM:<{}>", sanitize_header(&self.config.from_address)),
        )
        .await?;
        read_smtp_expect(&mut reader, "250").await?;

        write_smtp_cmd(
            &mut reader,
            &format!("RCPT TO:<{}>", sanitize_header(&message.to_address)),
        )
        .await?;
        read_smtp_expect(&mut reader, "250").await?;

        write_smtp_cmd(&mut reader, "DATA").await?;
        read_smtp_expect(&mut reader, "354").await?;

        // Dot-stuff lines starting with '.'
        let mut payload = String::with_capacity(raw_mime.len() + 16);
        for line in raw_mime.lines() {
            if line.starts_with('.') {
                payload.push('.');
            }
            payload.push_str(line);
            payload.push_str("\r\n");
        }
        payload.push_str(".\r\n");
        reader
            .get_mut()
            .write_all(payload.as_bytes())
            .await
            .map_err(|e| e.to_string())?;
        read_smtp_expect(&mut reader, "250").await?;

        let _ = write_smtp_cmd(&mut reader, "QUIT").await;

        Ok(MailDeliveryReceipt {
            driver: "smtp",
            message_id: message_id.to_owned(),
            spool_path: None,
        })
    }

    pub fn spooled_messages_count(spool_dir: &Path) -> usize {
        std::fs::read_dir(spool_dir)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "eml"))
                    .count()
            })
            .unwrap_or(0)
    }
}

pub fn build_password_reset_email(
    recipient_name: &str,
    recipient_email: &str,
    reset_url: &str,
    expires_minutes: u32,
) -> MailMessage {
    let safe_name = sanitize_header(recipient_name);
    let text_body = format!(
        "Halo {safe_name},\n\n\
Kami menerima permintaan untuk mengatur ulang kata sandi akun PasPapan Anda.\n\
Buka tautan berikut untuk membuat kata sandi baru (berlaku {expires_minutes} menit):\n\n\
{reset_url}\n\n\
Jika Anda tidak meminta pemulihan akses ini, abaikan email ini.\n\n\
Salam,\nTim PasPapan"
    );

    let html_body = format!(
        "<!doctype html><html lang=\"id\"><body style=\"font-family:'Plus Jakarta Sans',sans-serif;background:#f5f8f5;padding:24px;color:#18221d;\">\
<div style=\"max-width:480px;margin:0 auto;background:#ffffff;border:1px solid #d9e3db;border-radius:12px;padding:28px;\">\
<h2 style=\"margin:0 0 12px;font-size:20px;color:#1e331a;\">Atur ulang kata sandi PasPapan</h2>\
<p style=\"margin:0 0 16px;font-size:14px;line-height:1.55;color:#56655b;\">Halo <strong>{safe_name}</strong>, gunakan tombol di bawah ini untuk mengatur ulang kata sandi akun kerja Anda. Tautan ini berlaku selama {expires_minutes} menit.</p>\
<p style=\"margin:0 0 20px;\"><a href=\"{reset_url}\" style=\"display:inline-block;background:#3b6e31;color:#ffffff;text-decoration:none;font-weight:700;font-size:14px;padding:11px 18px;border-radius:8px;\">Atur Ulang Kata Sandi</a></p>\
<p style=\"margin:0;font-size:12px;color:#56655b;word-break:break-all;\">Atau salin tautan ini: {reset_url}</p>\
</div></body></html>"
    );

    MailMessage {
        to_name: safe_name,
        to_address: sanitize_header(recipient_email),
        subject: "Instruksi Pemulihan Kata Sandi · PasPapan".to_owned(),
        text_body,
        html_body,
        attachments: Vec::new(),
    }
}

pub fn build_account_ready_email(
    recipient_name: &str,
    recipient_email: &str,
    login_url: &str,
) -> MailMessage {
    let safe_name = sanitize_header(recipient_name);
    let text_body = format!(
        "Halo {safe_name},\n\nAkun kerja PasPapan Anda sudah dibuat. Gunakan email ini untuk masuk:\n{recipient_email}\n\nBuka aplikasi:\n{login_url}\n\nDemi keamanan, password tidak pernah dikirim melalui email. Hubungi administrator Anda bila memerlukan bantuan.\n\nSalam,\nTim PasPapan"
    );
    let html_body = format!(
        "<!doctype html><html lang=\"id\"><body style=\"font-family:Arial,sans-serif;background:#f5f8f5;padding:24px;color:#18221d;\"><div style=\"max-width:480px;margin:0 auto;background:#fff;border:1px solid #d9e3db;border-radius:12px;padding:28px;\"><h2 style=\"margin:0 0 12px;color:#1e331a;\">Akun PasPapan Anda siap</h2><p style=\"font-size:14px;line-height:1.55;color:#56655b;\">Halo <strong>{safe_name}</strong>, administrator telah membuat akun kerja Anda.</p><p style=\"font-size:14px;line-height:1.55;color:#56655b;\"><strong>Email login:</strong><br>{recipient_email}</p><p><a href=\"{login_url}\" style=\"display:inline-block;background:#3b6e31;color:#fff;text-decoration:none;font-weight:700;font-size:14px;padding:11px 18px;border-radius:8px;\">Buka PasPapan</a></p><p style=\"font-size:12px;line-height:1.55;color:#56655b;\">Untuk keamanan, password tidak dikirim melalui email. Hubungi administrator bila memerlukan bantuan.</p></div></body></html>"
    );

    MailMessage {
        to_name: safe_name,
        to_address: sanitize_header(recipient_email),
        subject: "Akun PasPapan Anda siap".to_owned(),
        text_body,
        html_body,
        attachments: Vec::new(),
    }
}

pub fn build_notification_email(
    name: &str,
    email: &str,
    title: &str,
    body: &str,
    app_url: &str,
) -> MailMessage {
    let name = sanitize_header(name);
    let title = sanitize_header(title);
    let body = sanitize_header(body);
    let safe_name = escape_html(&name);
    let safe_title = escape_html(&title);
    let safe_body = escape_html(&body).replace('\n', "<br>");
    let safe_app_url = escape_html(app_url);

    MailMessage {
        to_name: name.clone(),
        to_address: sanitize_header(email),
        subject: format!("{title} · PasPapan"),
        text_body: format!(
            "Halo {name},\n\n{title}\n\n{body}\n\nBuka PasPapan: {app_url}\n\nSalam,\nTim PasPapan"
        ),
        html_body: format!(
            "<!doctype html><html lang=\"id\"><body style=\"font-family:Arial,sans-serif;background:#f5f8f5;padding:24px;color:#18221d;\"><div style=\"max-width:480px;margin:0 auto;background:#fff;border:1px solid #d9e3db;border-radius:12px;padding:28px;\"><p style=\"margin:0 0 8px;color:#3b6e31;font-size:12px;font-weight:700;letter-spacing:.08em;\">NOTIFIKASI PASPAPAN</p><h2 style=\"margin:0 0 16px;color:#1e331a;\">{safe_title}</h2><p style=\"font-size:14px;line-height:1.55;color:#56655b;\">Halo <strong>{safe_name}</strong>,</p><p style=\"font-size:14px;line-height:1.55;color:#56655b;\">{safe_body}</p><p style=\"margin:20px 0 0;\"><a href=\"{safe_app_url}\" style=\"display:inline-block;background:#3b6e31;color:#fff;text-decoration:none;font-weight:700;font-size:14px;padding:11px 18px;border-radius:8px;\">Buka PasPapan</a></p></div></body></html>"
        ),
        attachments: Vec::new(),
    }
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn sanitize_header(input: &str) -> String {
    input
        .chars()
        .filter(|c| *c != '\r' && *c != '\n' && *c != '\0')
        .collect::<String>()
        .trim()
        .to_owned()
}

fn validate_address(address: &str) -> Result<(), String> {
    let trimmed = address.trim();
    if trimmed.is_empty()
        || trimmed.len() > 254
        || !trimmed.contains('@')
        || trimmed.contains(['\r', '\n', '\0', ' '])
    {
        return Err("invalid email address".to_owned());
    }
    Ok(())
}

/// MIME base64 lines must be at most 76 characters (RFC 2045 section 6.8).
fn mime_base64(data: &[u8]) -> String {
    let encoded = BASE64.encode(data);
    let mut wrapped = String::with_capacity(encoded.len() + encoded.len() / 76 * 2);
    for (index, chunk) in encoded.as_bytes().chunks(76).enumerate() {
        if index > 0 {
            wrapped.push_str("\r\n");
        }
        // Base64 is always ASCII.
        wrapped.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
    }
    wrapped
}

pub fn format_mime_message(config: &MailConfig, message: &MailMessage, message_id: &str) -> String {
    // Per-message boundaries prevent user-supplied text from terminating a MIME part.
    let boundary = format!("paspapan_alt_{}", uuid::Uuid::now_v7().simple());
    let mixed_boundary = format!("paspapan_mixed_{}", uuid::Uuid::now_v7().simple());
    let from_name = sanitize_header(&config.from_name);
    let from_addr = sanitize_header(&config.from_address);
    let to_name = sanitize_header(&message.to_name);
    let to_addr = sanitize_header(&message.to_address);
    let subject = sanitize_header(&message.subject);

    let alternative = format!(
        "--{boundary}\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
{}\r\n\
--{boundary}\r\n\
Content-Type: text/html; charset=utf-8\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
{}\r\n\
--{boundary}--\r\n",
        mime_base64(message.text_body.as_bytes()),
        mime_base64(message.html_body.as_bytes())
    );
    if message.attachments.is_empty() {
        return format!(
            "From: \"{from_name}\" <{from_addr}>\r\n\
To: \"{to_name}\" <{to_addr}>\r\n\
Subject: {subject}\r\n\
Message-ID: {message_id}\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\
\r\n\
{alternative}"
        );
    }
    let attachments = message.attachments.iter().map(|attachment| {
        let filename = sanitize_header(&attachment.filename).replace('"', "_");
        format!("--{mixed_boundary}\r\nContent-Type: {}; name=\"{}\"\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"{}\"\r\n\r\n{}\r\n", sanitize_header(&attachment.content_type), filename, filename, mime_base64(&attachment.bytes))
    }).collect::<String>();
    format!(
        "From: \"{from_name}\" <{from_addr}>\r\nTo: \"{to_name}\" <{to_addr}>\r\nSubject: {subject}\r\nMessage-ID: {message_id}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"{mixed_boundary}\"\r\n\r\n--{mixed_boundary}\r\nContent-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n{alternative}{attachments}--{mixed_boundary}--\r\n"
    )
}

async fn write_smtp_cmd<S>(reader: &mut BufReader<S>, command: &str) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let line = format!("{command}\r\n");
    reader
        .get_mut()
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("SMTP write error: {e}"))
}

async fn read_smtp_expect<S>(reader: &mut BufReader<S>, expected_prefix: &str) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("SMTP read error: {e}"))?;
        if bytes == 0 {
            return Err("SMTP connection closed unexpectedly".to_owned());
        }
        if !line.starts_with(expected_prefix) {
            return Err(format!("unexpected SMTP response: {}", line.trim()));
        }
        // Multi-line SMTP responses have '-' at index 3 (e.g. "250-PIPELINING"), final line has ' '
        if line.as_bytes().get(3).copied() != Some(b'-') {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_mailer_spools_multipart_eml_and_strips_crlf_injection() {
        let temp_dir = std::env::temp_dir().join(format!(
            "paspapan-mail-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mailer = Mailer::new(MailConfig {
            driver: MailDriver::Local,
            from_name: "PasPapan".to_owned(),
            from_address: "no-reply@paspapan.app".to_owned(),
            local_spool_dir: temp_dir.clone(),
            smtp_host: "127.0.0.1".to_owned(),
            smtp_port: 1025,
            smtp_username: String::new(),
            smtp_password: String::new(),
            smtp_starttls: true,
            webhook_endpoint: String::new(),
            webhook_api_key: String::new(),
        });

        let msg = build_password_reset_email(
            "Budi\r\nBcc: attacker@evil.test",
            "budi@perusahaan.com",
            "https://paspapan.app/reset-password?token=abcd",
            30,
        );
        let receipt = mailer.send(&msg).await.expect("mail spooled");
        assert_eq!(receipt.driver, "local");
        let spool_path = receipt.spool_path.expect("spool path");
        let saved = tokio::fs::read_to_string(&spool_path)
            .await
            .expect("read eml");
        assert!(saved.contains("Subject: Instruksi Pemulihan Kata Sandi"));
        let text = saved.split_once("Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n").unwrap().1.split_once("\r\n--paspapan_alt_").unwrap().0;
        let decoded = String::from_utf8(BASE64.decode(text.replace("\r\n", "")).unwrap()).unwrap();
        assert!(decoded.contains("https://paspapan.app/reset-password?token=abcd"));
        assert!(!saved.contains("\r\nBcc:"));
        assert_eq!(Mailer::spooled_messages_count(&temp_dir), 1);
        let _ = tokio::fs::remove_dir_all(&temp_dir).await;
    }

    #[tokio::test]
    async fn concurrent_local_delivery_preserves_every_message_and_restricts_permissions() {
        let spool = std::env::temp_dir().join(format!(
            "paspapan-mail-concurrency-{}",
            uuid::Uuid::now_v7()
        ));
        let mut config = webhook_test_config(String::new());
        config.driver = MailDriver::Local;
        config.local_spool_dir = spool.clone();
        let mailer = Mailer::new(config);
        let mut jobs = Vec::new();
        for index in 0..100 {
            let mailer = mailer.clone();
            jobs.push(tokio::spawn(async move {
                let message = build_password_reset_email(
                    &format!("User {index}"),
                    "recipient@example.test",
                    "https://example.test/reset",
                    30,
                );
                mailer.send(&message).await.unwrap()
            }));
        }
        let mut paths = std::collections::HashSet::new();
        for job in jobs {
            let path = job.await.unwrap().spool_path.unwrap();
            assert!(
                paths.insert(path.clone()),
                "each delivery must have its own file"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o077,
                    0
                );
            }
        }
        assert_eq!(Mailer::spooled_messages_count(&spool), 100);
        tokio::fs::remove_dir_all(spool).await.unwrap();
    }

    #[tokio::test]
    async fn unknown_mail_driver_fails_instead_of_silently_spooling() {
        assert_eq!(parse_driver("smpt"), MailDriver::Invalid);
        let mut config = webhook_test_config("https://example.test".to_owned());
        config.driver = parse_driver("smpt");
        let message = build_password_reset_email(
            "User",
            "recipient@example.test",
            "https://example.test/reset",
            30,
        );
        assert!(
            Mailer::new(config)
                .send(&message)
                .await
                .unwrap_err()
                .contains("MAIL_DRIVER")
        );
    }

    #[tokio::test]
    async fn smtp_transmits_large_attachment_with_valid_line_lengths() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let (read, mut write) = socket.into_split();
            let mut reader = BufReader::new(read);
            write.write_all(b"220 local test\r\n").await.unwrap();
            let mut data = String::new();
            let mut in_data = false;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap() == 0 {
                    break;
                }
                if in_data {
                    if line == ".\r\n" {
                        write.write_all(b"250 accepted\r\n").await.unwrap();
                        in_data = false;
                    } else {
                        assert!(line.len() <= 998, "SMTP line too long: {}", line.len());
                        data.push_str(&line);
                    }
                } else if line.starts_with("EHLO ")
                    || line.starts_with("MAIL FROM:")
                    || line.starts_with("RCPT TO:")
                {
                    write.write_all(b"250 ok\r\n").await.unwrap();
                } else if line == "DATA\r\n" {
                    write.write_all(b"354 continue\r\n").await.unwrap();
                    in_data = true;
                } else if line == "QUIT\r\n" {
                    break;
                } else {
                    panic!("unexpected SMTP command");
                }
            }
            data
        });
        let mut config = webhook_test_config(String::new());
        config.driver = MailDriver::Smtp;
        config.smtp_host = "127.0.0.1".into();
        config.smtp_port = port;
        config.smtp_starttls = false;
        let bytes: Vec<u8> = (0..150_000).map(|i| (i % 251) as u8).collect();
        let mut message = build_password_reset_email(
            "User",
            "recipient@example.test",
            "https://example.test/reset",
            30,
        );
        message.text_body = "x".repeat(5_000);
        message.attachments.push(MailAttachment {
            filename: "report.pdf".into(),
            content_type: "application/pdf".into(),
            bytes: bytes.clone(),
        });
        assert_eq!(
            Mailer::new(config).send(&message).await.unwrap().driver,
            "smtp"
        );
        let data = server.await.unwrap();
        let attachment = data
            .split_once("Content-Disposition: attachment; filename=\"report.pdf\"\r\n\r\n")
            .unwrap()
            .1
            .split_once("\r\n--paspapan_mixed_")
            .unwrap()
            .0;
        assert_eq!(
            BASE64.decode(attachment.replace("\r\n", "")).unwrap(),
            bytes
        );
    }

    #[tokio::test]
    async fn stalled_smtp_times_out_and_returns_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(25)).await;
        });
        let temp_dir = std::env::temp_dir().join(format!("paspapan-smtp-timeout-{}", port));
        let mut config = webhook_test_config(String::new());
        config.driver = MailDriver::Smtp;
        config.smtp_host = "127.0.0.1".into();
        config.smtp_port = port;
        config.local_spool_dir = temp_dir.clone();
        let message = build_password_reset_email(
            "User",
            "recipient@example.test",
            "https://example.test/reset",
            30,
        );
        let error = Mailer::new(config).send(&message).await.unwrap_err();
        assert!(error.contains("SMTP delivery timed out"));
        assert_eq!(Mailer::spooled_messages_count(&temp_dir), 1);
        server.abort();
        tokio::fs::remove_dir_all(temp_dir).await.unwrap();
    }

    fn webhook_test_config(endpoint: String) -> MailConfig {
        MailConfig {
            driver: MailDriver::Webhook,
            from_name: "Test".into(),
            from_address: "sender@example.test".into(),
            local_spool_dir: PathBuf::new(),
            smtp_host: String::new(),
            smtp_port: 0,
            smtp_username: String::new(),
            smtp_password: String::new(),
            smtp_starttls: false,
            webhook_endpoint: endpoint,
            webhook_api_key: "test-key".into(),
        }
    }

    async fn mock_mail_api(
        status: &str,
        response: &str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/emails", listener.local_addr().unwrap());
        let status = status.to_owned();
        let response = response.to_owned();
        let task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                let n = socket.read(&mut buffer).await.unwrap();
                assert!(n > 0);
                data.extend_from_slice(&buffer[..n]);
                if let Some(pos) = data.windows(4).position(|x| x == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&data[..pos]);
                    let length: usize = header
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|n| n.parse().ok())
                        })
                        .unwrap();
                    if data.len() >= pos + 4 + length {
                        break;
                    }
                }
            }
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8(data).unwrap()
        });
        (endpoint, task)
    }

    #[tokio::test]
    async fn webhook_really_posts_attachment_and_requires_provider_acceptance() {
        let (endpoint, captured) = mock_mail_api("200 OK", r#"{"id":"provider-123"}"#).await;
        let mailer = Mailer::new(webhook_test_config(endpoint));
        let mut message = build_password_reset_email(
            "User",
            "recipient@example.test",
            "https://example.test/reset",
            30,
        );
        message.attachments.push(MailAttachment {
            filename: "report.csv".into(),
            content_type: "text/csv".into(),
            bytes: b"name,value".to_vec(),
        });
        let receipt = mailer
            .send_with_key(&message, Some("outbox-123"))
            .await
            .unwrap();
        assert_eq!(receipt.message_id, "provider-123");
        assert_eq!(receipt.driver, "webhook");
        assert!(receipt.spool_path.is_none());
        let request = captured.await.unwrap();
        let lower = request.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer test-key"));
        assert!(lower.contains("idempotency-key: outbox-123"));
        let body: serde_json::Value =
            serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["to"][0], "recipient@example.test");
        assert_eq!(body["attachments"][0]["content"], "bmFtZSx2YWx1ZQ==");
        let (endpoint, captured) =
            mock_mail_api("503 Service Unavailable", r#"{"message":"failed"}"#).await;
        let error = Mailer::new(webhook_test_config(endpoint))
            .send(&message)
            .await
            .unwrap_err();
        assert!(error.contains("503"));
        captured.await.unwrap();
        let (endpoint, captured) = mock_mail_api("200 OK", r#"{}"#).await;
        assert!(
            Mailer::new(webhook_test_config(endpoint))
                .send(&message)
                .await
                .unwrap_err()
                .contains("no delivery ID")
        );
        captured.await.unwrap();
        let config = webhook_test_config("http://example.test/emails".into());
        assert!(
            Mailer::new(config)
                .send(&message)
                .await
                .unwrap_err()
                .contains("HTTPS")
        );
        let mut config = webhook_test_config("https://example.test/emails".into());
        config.webhook_api_key.clear();
        assert!(
            Mailer::new(config)
                .send(&message)
                .await
                .unwrap_err()
                .contains("not configured")
        );
    }

    #[test]
    fn mime_boundaries_cannot_be_predicted_from_user_content() {
        let config = webhook_test_config(String::new());
        let message = MailMessage {
            to_name: "Fixture".into(),
            to_address: "recipient@example.test".into(),
            subject: "Message".into(),
            text_body: "hello\r\n--paspapan_mime_boundary_v1\r\nspoof".into(),
            html_body: "<p>hello</p>".into(),
            attachments: vec![],
        };
        let first = format_mime_message(&config, &message, "<fixture@example.test>");
        let second = format_mime_message(&config, &message, "<fixture@example.test>");
        let get_boundary = |mime: &str| {
            mime.split("boundary=\"")
                .nth(1)
                .unwrap()
                .split('\"')
                .next()
                .unwrap()
                .to_owned()
        };
        let boundary = get_boundary(&first);
        assert_ne!(boundary, get_boundary(&second));
        assert!(!message.text_body.contains(&boundary));
        let encoded = first.split_once("Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n").unwrap().1.split_once("\r\n--paspapan_alt_").unwrap().0;
        assert_eq!(
            BASE64.decode(encoded.replace("\r\n", "")).unwrap(),
            message.text_body.as_bytes()
        );
    }

    #[test]
    fn attachment_base64_is_wrapped_and_lossless_for_large_files() {
        let bytes: Vec<u8> = (0..150_000).map(|i| (i % 251) as u8).collect();
        let wrapped = mime_base64(&bytes);
        assert!(
            wrapped
                .split("\r\n")
                .all(|line| !line.is_empty() && line.len() <= 76)
        );
        let compact = wrapped.replace("\r\n", "");
        assert_eq!(BASE64.decode(compact).unwrap(), bytes);
        let config = webhook_test_config(String::new());
        let message = MailMessage {
            to_name: "Fixture".into(),
            to_address: "recipient@example.test".into(),
            subject: "Report".into(),
            text_body: "See attachment".into(),
            html_body: "<p>See attachment</p>".into(),
            attachments: vec![MailAttachment {
                filename: "report.pdf".into(),
                content_type: "application/pdf".into(),
                bytes: bytes.clone(),
            }],
        };
        let mime = format_mime_message(&config, &message, "<fixture@example.test>");
        let attachment = mime
            .split_once("Content-Disposition: attachment; filename=\"report.pdf\"\r\n\r\n")
            .unwrap()
            .1
            .split_once("\r\n--paspapan_mixed_")
            .unwrap()
            .0;
        assert!(attachment.split("\r\n").all(|line| line.len() <= 76));
        assert_eq!(
            BASE64.decode(attachment.replace("\r\n", "")).unwrap(),
            bytes
        );
        assert_eq!(mime_base64(b""), "");
    }

    #[test]
    fn mime_attachments_are_base64_encoded_in_a_mixed_message() {
        let config = MailConfig {
            driver: MailDriver::Local,
            from_name: "PasPapan".to_owned(),
            from_address: "no-reply@paspapan.app".to_owned(),
            local_spool_dir: PathBuf::new(),
            smtp_host: String::new(),
            smtp_port: 0,
            smtp_username: String::new(),
            smtp_password: String::new(),
            smtp_starttls: false,
            webhook_endpoint: String::new(),
            webhook_api_key: String::new(),
        };
        let message = MailMessage {
            to_name: "Budi".to_owned(),
            to_address: "budi@example.test".to_owned(),
            subject: "Report".to_owned(),
            text_body: "Attached".to_owned(),
            html_body: "<p>Attached</p>".to_owned(),
            attachments: vec![MailAttachment {
                filename: "report.csv".to_owned(),
                content_type: "text/csv".to_owned(),
                bytes: b"name,value".to_vec(),
            }],
        };
        let mime = format_mime_message(&config, &message, "<test@paspapan.test>");
        assert!(mime.contains("multipart/mixed"));
        assert!(mime.contains("filename=\"report.csv\""));
        assert!(mime.contains("bmFtZSx2YWx1ZQ=="));
    }
}
