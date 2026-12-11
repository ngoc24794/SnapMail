use std::sync::Arc;

use rcgen::generate_simple_self_signed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::RootCertStore;
use snapmail_core::{MailError, OutgoingAttachment, OutgoingMessage, OutgoingProvider};
use snapmail_smtp::{
    build_rfc5322_message, dot_stuff_for_smtp, extract_bare_email, SmtpClient, SmtpConfig,
    SmtpSecurity, SmtpTlsBackend, DEFAULT_SMTPS_PORT, DEFAULT_SMTP_PORT,
    DEFAULT_SMTP_SUBMISSION_PORT,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

fn build_test_tls() -> (Arc<rustls::ServerConfig>, Arc<rustls::ClientConfig>) {
    let cert = generate_simple_self_signed(vec!["localhost".to_string()]).expect("generate cert");
    let cert_der = CertificateDer::from(cert.cert.der().to_vec());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        cert.key_pair.serialize_der(),
    ));

    let server_cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der.clone()], key_der)
        .expect("server config");

    let mut roots = RootCertStore::empty();
    roots.add(cert_der).expect("add cert to root store");
    let client_cfg = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();

    (Arc::new(server_cfg), Arc::new(client_cfg))
}

async fn run_mock_smtp_session<S>(
    stream: S,
    send_greeting: bool,
    accept_auth_plain: bool,
) -> (Vec<String>, Vec<u8>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (reader, mut writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(reader);
    let mut commands = Vec::new();
    let mut data_bytes = Vec::new();

    if send_greeting {
        writer
            .write_all(b"220 localhost ESMTP Mock\r\n")
            .await
            .unwrap();
    }

    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.unwrap();
        if n == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
        commands.push(trimmed.clone());

        let upper = trimmed.to_ascii_uppercase();
        if upper.starts_with("EHLO ") || upper.starts_with("HELO ") {
            if accept_auth_plain {
                writer
                    .write_all(b"250-localhost\r\n250 AUTH PLAIN LOGIN\r\n")
                    .await
                    .unwrap();
            } else {
                writer
                    .write_all(b"250-localhost\r\n250 AUTH LOGIN\r\n")
                    .await
                    .unwrap();
            }
        } else if upper.starts_with("AUTH PLAIN ") {
            writer.write_all(b"235 2.7.0 Authentication successful\r\n").await.unwrap();
        } else if upper == "AUTH LOGIN" {
            writer.write_all(b"334 VXNlcm5hbWU6\r\n").await.unwrap();
            let mut u = String::new();
            reader.read_line(&mut u).await.unwrap();
            commands.push(u.trim_end_matches(&['\r', '\n'][..]).to_string());
            writer.write_all(b"334 UGFzc3dvcmQ6\r\n").await.unwrap();
            let mut p = String::new();
            reader.read_line(&mut p).await.unwrap();
            commands.push(p.trim_end_matches(&['\r', '\n'][..]).to_string());
            writer.write_all(b"235 2.7.0 Authentication successful\r\n").await.unwrap();
        } else if upper.starts_with("MAIL FROM:") {
            writer.write_all(b"250 2.1.0 Ok\r\n").await.unwrap();
        } else if upper.starts_with("RCPT TO:") {
            writer.write_all(b"250 2.1.5 Ok\r\n").await.unwrap();
        } else if upper == "DATA" {
            writer
                .write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                .await
                .unwrap();
            loop {
                let mut buf = Vec::new();
                let m = reader.read_until(b'\n', &mut buf).await.unwrap();
                if m == 0 {
                    break;
                }
                if buf == b".\r\n" || buf == b".\n" {
                    break;
                }
                data_bytes.extend_from_slice(&buf);
            }
            writer.write_all(b"250 2.0.0 Ok: queued\r\n").await.unwrap();
        } else if upper == "QUIT" {
            writer.write_all(b"221 2.0.0 Bye\r\n").await.unwrap();
            break;
        } else {
            writer.write_all(b"500 Unknown command\r\n").await.unwrap();
        }
    }

    (commands, data_bytes)
}

#[test]
fn mime_builder_encodes_vietnamese_subject_and_omits_bcc() {
    let msg = OutgoingMessage {
        from: "Sender Name <sender@example.com>".to_string(),
        to: vec!["Recipient <to@example.com>".to_string()],
        cc: vec!["cc@example.com".to_string()],
        bcc: vec!["secret-bcc@example.com".to_string()],
        subject: "Thông báo họp tuần mới — Tiếng Việt".to_string(),
        plain_body: "Xin chào,\nĐây là nội dung tiếng Việt.".to_string(),
        in_reply_to: Some("<orig@example.com>".to_string()),
        references: Some("<orig@example.com>".to_string()),
        attachments: vec![],
        ..Default::default()
    };

    let raw = build_rfc5322_message(&msg);
    let text = String::from_utf8(raw).expect("valid utf8");

    assert!(text.contains("Subject: =?UTF-8?B?"));
    assert!(!text.contains("secret-bcc@example.com"));
    assert!(!text.contains("\r\nBcc:"));
    assert!(text.contains("To: Recipient <to@example.com>\r\n"));
    assert!(text.contains("Cc: cc@example.com\r\n"));
    assert!(text.contains("In-Reply-To: <orig@example.com>\r\n"));
    assert!(text.contains("References: <orig@example.com>\r\n"));
    assert!(text.contains("Content-Transfer-Encoding: base64\r\n"));
}

#[test]
fn mime_builder_supports_multipart_attachments() {
    let msg = OutgoingMessage {
        from: "a@example.com".to_string(),
        to: vec!["b@example.com".to_string()],
        cc: vec![],
        bcc: vec![],
        subject: "With Attachment".to_string(),
        plain_body: "See attached.".to_string(),
        in_reply_to: None,
        references: None,
        attachments: vec![OutgoingAttachment {
            filename: "báo-cáo.txt".to_string(),
            content_type: "text/plain".to_string(),
            bytes: b"hello attachment".to_vec(),
        }],
        ..Default::default()
    };

    let raw = build_rfc5322_message(&msg);
    let text = String::from_utf8(raw).expect("valid utf8");
    assert!(text.contains("multipart/mixed; boundary=\""));
    assert!(text.contains("Content-Type: text/plain; name=\"b_o-c_o.txt\""));
    assert!(text.contains("Content-Disposition: attachment; filename=\"b_o-c_o.txt\"; filename*=UTF-8''b%C3%A1o-c%C3%A1o.txt"));
}

#[test]
fn dot_stuffing_escapes_leading_dots() {
    let input = b"First line\r\n.hidden dot\r\n..\r\nNormal\r\n";
    let stuffed = dot_stuff_for_smtp(input);
    assert_eq!(
        stuffed,
        b"First line\r\n..hidden dot\r\n...\r\nNormal\r\n.\r\n"
    );
}

#[test]
fn extract_bare_email_handles_display_names() {
    assert_eq!(
        extract_bare_email("Nguyen Van A <a@example.com>"),
        "a@example.com"
    );
    assert_eq!(extract_bare_email(" <b@example.com> "), "b@example.com");
    assert_eq!(extract_bare_email("c@example.com"), "c@example.com");
}

#[test]
fn smtp_security_infers_from_port_and_override() {
    assert_eq!(
        SmtpSecurity::infer(DEFAULT_SMTPS_PORT, None).unwrap(),
        SmtpSecurity::ImplicitTls
    );
    assert_eq!(
        SmtpSecurity::infer(DEFAULT_SMTP_SUBMISSION_PORT, None).unwrap(),
        SmtpSecurity::StartTls
    );
    assert_eq!(
        SmtpSecurity::infer(DEFAULT_SMTP_PORT, None).unwrap(),
        SmtpSecurity::StartTls
    );
    assert_eq!(
        SmtpSecurity::infer(587, Some("implicit")).unwrap(),
        SmtpSecurity::ImplicitTls
    );
    assert_eq!(
        SmtpSecurity::infer(465, Some("starttls")).unwrap(),
        SmtpSecurity::StartTls
    );
}

#[tokio::test]
async fn implicit_tls_loopback_sends_message_and_bcc_envelope() {
    let (server_cfg, client_cfg) = build_test_tls();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let acceptor = TlsAcceptor::from(server_cfg);
        let tls = acceptor.accept(tcp).await.unwrap();
        run_mock_smtp_session(tls, true, true).await
    });

    let cfg = SmtpConfig::new("localhost", "Sender <sender@example.com>", "secret")
        .with_port(port)
        .with_security(SmtpSecurity::ImplicitTls)
        .with_tls_backend(SmtpTlsBackend::Rustls);

    let mut client = SmtpClient::with_tls_config(cfg, client_cfg);
    let msg = OutgoingMessage {
        from: "Sender <sender@example.com>".to_string(),
        to: vec!["To <to@example.com>".to_string()],
        cc: vec!["cc@example.com".to_string()],
        bcc: vec!["bcc@example.com".to_string()],
        subject: "Implicit TLS Test".to_string(),
        plain_body: "Body line".to_string(),
        in_reply_to: None,
        references: None,
        attachments: vec![],
        ..Default::default()
    };

    client.send_message(&msg).await.expect("send implicit tls");
    let (commands, data_bytes) = server_task.await.unwrap();

    assert!(commands.iter().any(|c| c == "MAIL FROM:<sender@example.com>"));
    assert!(commands.iter().any(|c| c == "RCPT TO:<to@example.com>"));
    assert!(commands.iter().any(|c| c == "RCPT TO:<cc@example.com>"));
    assert!(commands.iter().any(|c| c == "RCPT TO:<bcc@example.com>"));
    assert!(commands.iter().any(|c| c.starts_with("AUTH PLAIN ")));

    let data_str = String::from_utf8(data_bytes).unwrap();
    assert!(!data_str.contains("bcc@example.com"));
}

#[tokio::test]
async fn starttls_loopback_upgrades_and_supports_auth_login() {
    let (server_cfg, client_cfg) = build_test_tls();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let server_task = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"220 localhost ESMTP Mock\r\n").await.unwrap();

        let mut buf = [0u8; 512];
        let n = tcp.read(&mut buf).await.unwrap();
        let ehlo = String::from_utf8_lossy(&buf[..n]).to_string();
        assert!(ehlo.starts_with("EHLO "));

        tcp.write_all(b"250-localhost\r\n250 STARTTLS\r\n")
            .await
            .unwrap();

        let n = tcp.read(&mut buf).await.unwrap();
        let stls = String::from_utf8_lossy(&buf[..n]).to_string();
        assert_eq!(stls.trim(), "STARTTLS");

        tcp.write_all(b"220 2.0.0 Ready to start TLS\r\n")
            .await
            .unwrap();

        let acceptor = TlsAcceptor::from(server_cfg);
        let tls = acceptor.accept(tcp).await.unwrap();
        run_mock_smtp_session(tls, false, false).await
    });

    let cfg = SmtpConfig::new("localhost", "user@example.com", "pw")
        .with_port(port)
        .with_security(SmtpSecurity::StartTls)
        .with_tls_backend(SmtpTlsBackend::Rustls);

    let mut client = SmtpClient::with_tls_config(cfg, client_cfg);
    let msg = OutgoingMessage {
        from: "user@example.com".to_string(),
        to: vec!["dest@example.com".to_string()],
        cc: vec![],
        bcc: vec![],
        subject: "STARTTLS Test".to_string(),
        plain_body: "Hello".to_string(),
        in_reply_to: None,
        references: None,
        attachments: vec![],
        ..Default::default()
    };

    client.send_message(&msg).await.expect("send starttls");
    let (commands, _) = server_task.await.unwrap();
    assert!(commands.iter().any(|c| c == "AUTH LOGIN"));
}

#[tokio::test]
async fn starttls_refuses_when_server_rejects_and_never_sends_auth_in_plaintext() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let server_task = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.unwrap();
        tcp.write_all(b"220 localhost ESMTP Mock\r\n").await.unwrap();

        let mut received = Vec::new();
        let mut buf = [0u8; 512];

        let n = tcp.read(&mut buf).await.unwrap();
        received.push(String::from_utf8_lossy(&buf[..n]).to_string());
        tcp.write_all(b"250-localhost\r\n250 AUTH PLAIN\r\n")
            .await
            .unwrap();

        let n = tcp.read(&mut buf).await.unwrap();
        received.push(String::from_utf8_lossy(&buf[..n]).to_string());
        tcp.write_all(b"502 Command not implemented\r\n")
            .await
            .unwrap();

        // Drain any remaining bytes to confirm no AUTH was sent
        while let Ok(m) = tcp.read(&mut buf).await {
            if m == 0 {
                break;
            }
            received.push(String::from_utf8_lossy(&buf[..m]).to_string());
        }
        received
    });

    let cfg = SmtpConfig::new("localhost", "user@example.com", "secret")
        .with_port(port)
        .with_security(SmtpSecurity::StartTls);
    let mut client = SmtpClient::new(cfg);

    let msg = OutgoingMessage {
        from: "user@example.com".to_string(),
        to: vec!["dest@example.com".to_string()],
        cc: vec![],
        bcc: vec![],
        subject: "Should fail".to_string(),
        plain_body: "Body".to_string(),
        in_reply_to: None,
        references: None,
        attachments: vec![],
        ..Default::default()
    };

    let err = client.send_message(&msg).await.expect_err("must reject");
    assert!(matches!(err, MailError::Tls(_) | MailError::Protocol(_)));

    let received = server_task.await.unwrap();
    let joined = received.join("\n");
    assert!(!joined.contains("AUTH"));
    assert!(!joined.contains("secret"));
}

#[tokio::test]
async fn smtp_send_message_returning_raw_returns_msg_id_and_eml() {
    let (server_cfg, client_cfg) = build_test_tls();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let acceptor = TlsAcceptor::from(server_cfg);

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let tls = acceptor.accept(tcp).await.unwrap();
        run_mock_smtp_session(tls, true, true).await
    });

    let cfg = SmtpConfig::new("localhost", "sender@example.com", "secret")
        .with_port(port)
        .with_security(SmtpSecurity::ImplicitTls);
    let mut client = SmtpClient::with_tls_config(cfg, client_cfg);

    let msg = OutgoingMessage {
        from: "sender@example.com".to_string(),
        to: vec!["dest@example.com".to_string()],
        cc: vec![],
        bcc: vec![],
        subject: "Sent persistence test".to_string(),
        plain_body: "Hello sent folder".to_string(),
        in_reply_to: Some("<parent@example.com>".to_string()),
        references: Some("<root@example.com> <parent@example.com>".to_string()),
        attachments: vec![],
        ..Default::default()
    };

    let (msg_id, raw_eml) = client
        .send_message_returning_raw(&msg)
        .await
        .expect("send_message_returning_raw");
    let (cmds, _) = server_task.await.unwrap();

    assert!(!msg_id.is_empty());
    let raw_str = String::from_utf8_lossy(&raw_eml);
    assert!(raw_str.contains(&format!("Message-ID: <{msg_id}>")));
    assert!(raw_str.contains("In-Reply-To: <parent@example.com>"));
    assert!(cmds.iter().any(|c| c == "QUIT"));
}

#[cfg(feature = "legacy-tls")]
#[tokio::test]
async fn smtp_test_connection_accepts_invalid_certs() {
    let (server_cfg, _) = build_test_tls();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let acceptor = TlsAcceptor::from(server_cfg);

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let tls = acceptor.accept(tcp).await.unwrap();
        run_mock_smtp_session(tls, true, true).await
    });

    let cfg = SmtpConfig::new("localhost", "sender@example.com", "secret")
        .with_port(port)
        .with_security(SmtpSecurity::ImplicitTls)
        .with_accept_invalid_certs(true);
    let status = snapmail_smtp::test_connection(&cfg)
        .await
        .expect("smtp test_connection");
    let (cmds, _) = server_task.await.unwrap();

    assert!(status.contains("SMTP Connected"));
    assert!(cmds.iter().any(|c| c.starts_with("EHLO ")));
    assert!(cmds.iter().any(|c| c == "QUIT"));
}
