use std::env;

use snapmail_core::{OutgoingMessage, OutgoingProvider};
use snapmail_smtp::{
    SmtpClient, SmtpConfig, SmtpSecurity, SmtpTlsBackend, DEFAULT_SMTPS_PORT,
    DEFAULT_SMTP_SUBMISSION_PORT,
};

#[tokio::main]
async fn main() {
    let host = match env::var("SNAPMAIL_SMTP_HOST") {
        Ok(h) if !h.trim().is_empty() => h,
        _ => {
            eprintln!("Usage: set SNAPMAIL_SMTP_HOST, SNAPMAIL_SMTP_USER, SNAPMAIL_SMTP_PASS (optional: SNAPMAIL_SMTP_PORT, SNAPMAIL_SMTP_SECURITY, SNAPMAIL_SMTP_TLS_BACKEND, SNAPMAIL_SMTP_TO, SNAPMAIL_SMTP_INSECURE)");
            std::process::exit(2);
        }
    };

    let user = env::var("SNAPMAIL_SMTP_USER").unwrap_or_default();
    let pass = env::var("SNAPMAIL_SMTP_PASS").unwrap_or_default();
    let port: u16 = env::var("SNAPMAIL_SMTP_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_SMTP_SUBMISSION_PORT);

    let security_env = env::var("SNAPMAIL_SMTP_SECURITY").ok();
    let security = SmtpSecurity::infer(port, security_env.as_deref()).unwrap_or_else(|err| {
        eprintln!("Invalid SNAPMAIL_SMTP_SECURITY: {err}");
        std::process::exit(2);
    });

    let tls_backend_env = env::var("SNAPMAIL_SMTP_TLS_BACKEND").ok();
    let tls_backend =
        SmtpTlsBackend::from_env_str(tls_backend_env.as_deref()).unwrap_or_else(|err| {
            eprintln!("Invalid SNAPMAIL_SMTP_TLS_BACKEND: {err}");
            std::process::exit(2);
        });

    let insecure = matches!(
        env::var("SNAPMAIL_SMTP_INSECURE").ok().as_deref(),
        Some("1") | Some("true") | Some("yes")
    );

    let to_addr = env::var("SNAPMAIL_SMTP_TO").unwrap_or_else(|_| user.clone());

    let config = SmtpConfig::new(host.clone(), user.clone(), pass)
        .with_port(port)
        .with_security(security)
        .with_tls_backend(tls_backend)
        .with_accept_invalid_certs(insecure);

    println!(
        "Connecting to SMTP {}:{} (security={:?}, tls_backend={:?}, default_smtps={}, default_sub={})",
        host, port, security, tls_backend, DEFAULT_SMTPS_PORT, DEFAULT_SMTP_SUBMISSION_PORT
    );

    let mut client = SmtpClient::new(config);
    let msg = OutgoingMessage {
        from: user,
        to: vec![to_addr],
        cc: vec![],
        bcc: vec![],
        subject: "SnapMail SMTP Check (Tiếng Việt UTF-8)".to_string(),
        plain_body: "Xin chào từ SnapMail!\nĐây là email kiểm tra SMTP.".to_string(),
        in_reply_to: None,
        references: None,
        attachments: vec![],
        ..Default::default()
    };

    match client.send_message(&msg).await {
        Ok(()) => println!("SMTP send succeeded."),
        Err(err) => {
            eprintln!("SMTP send failed: {err}");
            std::process::exit(1);
        }
    }
}
