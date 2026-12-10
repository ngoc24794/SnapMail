use std::env;
use std::process;

use snapmail_core::IncomingProvider;
use snapmail_pop3::{Pop3Client, Pop3Config, Pop3Security, Pop3TlsBackend, DEFAULT_POP3S_PORT};

fn require_env(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn parse_bool_env(name: &str) -> bool {
    env::var(name)
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

#[tokio::main]
async fn main() {
    let host = require_env("SNAPMAIL_HOST");
    let user = require_env("SNAPMAIL_USER");
    let pass = require_env("SNAPMAIL_PASS");

    let (Some(host), Some(user), Some(pass)) = (host, user, pass) else {
        eprintln!(
            "Usage: set SNAPMAIL_HOST, SNAPMAIL_USER, SNAPMAIL_PASS (optional SNAPMAIL_PORT, default {DEFAULT_POP3S_PORT}; SNAPMAIL_SECURITY=stls|implicit; SNAPMAIL_TLS_BACKEND=auto|rustls|native; SNAPMAIL_TLS_INSECURE=1|true) before running pop3_check."
        );
        process::exit(1);
    };

    let port = match env::var("SNAPMAIL_PORT") {
        Ok(val) if !val.trim().is_empty() => match val.trim().parse::<u16>() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Invalid SNAPMAIL_PORT '{val}': {e}");
                process::exit(1);
            }
        },
        _ => DEFAULT_POP3S_PORT,
    };

    let sec_override = env::var("SNAPMAIL_SECURITY").ok();
    let security = match Pop3Security::infer(port, sec_override.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Invalid SNAPMAIL_SECURITY: {e}");
            process::exit(1);
        }
    };

    let backend_override = env::var("SNAPMAIL_TLS_BACKEND").ok();
    let tls_backend = match Pop3TlsBackend::from_env_str(backend_override.as_deref()) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Invalid SNAPMAIL_TLS_BACKEND: {e}");
            process::exit(1);
        }
    };
    let accept_invalid_certs = parse_bool_env("SNAPMAIL_TLS_INSECURE");

    let mode_label = match security {
        Pop3Security::ImplicitTls => "Implicit TLS (POP3S)",
        Pop3Security::StartTls => "STARTTLS (STLS)",
    };
    println!(
        "Connecting to {host}:{port} as {user} using {mode_label} (tls_backend={tls_backend:?}, insecure={accept_invalid_certs})..."
    );

    let config = Pop3Config::new(host, user, pass)
        .with_port(port)
        .with_security(security)
        .with_tls_backend(tls_backend)
        .with_accept_invalid_certs(accept_invalid_certs);
    let mut client = Pop3Client::new(config);

    if let Err(e) = client.connect().await {
        eprintln!("Connect failed: {e}");
        process::exit(1);
    }

    let mut uids = match client.list_remote_uids().await {
        Ok(list) => list,
        Err(e) => {
            eprintln!("UIDL failed: {e}");
            let _ = client.disconnect().await;
            process::exit(1);
        }
    };

    uids.sort_by(|a, b| b.0.cmp(&a.0));
    let latest = uids.into_iter().take(5).collect::<Vec<_>>();

    for (msg_num, uid) in latest {
        match client.fetch_raw_message(msg_num).await {
            Ok(raw) => println!("({msg_num}, {uid}, {})", raw.len()),
            Err(e) => eprintln!("Failed to fetch message {msg_num} ({uid}): {e}"),
        }
    }

    if let Err(e) = client.disconnect().await {
        eprintln!("Disconnect failed: {e}");
        process::exit(1);
    }
}
