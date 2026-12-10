use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use rcgen::generate_simple_self_signed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use snapmail_core::{IncomingProvider, MailError};
use snapmail_pop3::protocol::{parse_uidl_response, Pop3Transport};
use snapmail_pop3::{Pop3Client, Pop3Config, Pop3Security, Pop3TlsBackend};

struct ChunkedStream {
    chunks: Vec<Vec<u8>>,
    pos: usize,
    written: Vec<u8>,
}

impl ChunkedStream {
    fn new(chunks: Vec<&[u8]>) -> Self {
        Self {
            chunks: chunks.into_iter().map(|c| c.to_vec()).collect(),
            pos: 0,
            written: Vec::new(),
        }
    }
}

impl AsyncRead for ChunkedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.pos >= self.chunks.len() {
            return Poll::Ready(Ok(()));
        }
        let pos = self.pos;
        let to_copy = self.chunks[pos].len().min(buf.remaining());
        buf.put_slice(&self.chunks[pos][..to_copy]);
        if to_copy == self.chunks[pos].len() {
            self.pos += 1;
        } else {
            self.chunks[pos] = self.chunks[pos][to_copy..].to_vec();
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for ChunkedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.written.extend_from_slice(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn dot_unstuffing_and_chunk_boundaries() {
    let payload = concat!(
        "+OK 42 octets\r\n",
        "..leading dot\r\n",
        "...double dot\r\n",
        "mid.dot\r\n",
        " .\r\n",
        ".\r\n"
    );
    let chunks: Vec<&[u8]> = payload.as_bytes().chunks(3).collect();
    let mut transport = Pop3Transport::new(ChunkedStream::new(chunks));

    let body = transport
        .send_multiline_command("RETR 1")
        .await
        .expect("RETR should succeed");

    let expected = b".leading dot\r\n..double dot\r\nmid.dot\r\n .\r\n";
    assert_eq!(body, expected);
}

#[tokio::test]
async fn empty_multiline_body() {
    let chunks = vec![b"+OK 0 octets\r\n".as_slice(), b".\r".as_slice(), b"\n".as_slice()];
    let mut transport = Pop3Transport::new(ChunkedStream::new(chunks));

    let body = transport
        .send_multiline_command("RETR 2")
        .await
        .expect("empty multiline body should succeed");

    assert!(body.is_empty());
}

#[tokio::test]
async fn err_response_returns_protocol_error() {
    let chunks = vec![b"-ERR no such message\r\n".as_slice()];
    let mut transport = Pop3Transport::new(ChunkedStream::new(chunks));

    let err = transport
        .send_multiline_command("RETR 99")
        .await
        .expect_err("should fail on -ERR");

    match err {
        MailError::Protocol(msg) => assert!(msg.contains("no such message")),
        other => panic!("expected Protocol error, got {other:?}"),
    }
}

#[test]
fn uidl_parsing_handles_entries_and_empty() {
    let raw = b"1 abc-123\r\n2 def-456\r\n\r\n";
    let parsed = parse_uidl_response(raw).expect("UIDL parse");
    assert_eq!(
        parsed,
        vec![(1, "abc-123".to_string()), (2, "def-456".to_string())]
    );
    assert!(parse_uidl_response(b"").expect("empty UIDL").is_empty());
}

#[tokio::test]
async fn loopback_tls_pop3s_session_and_no_dele() {
    let cert = generate_simple_self_signed(vec!["localhost".into()]).expect("generate cert");
    let cert_der = CertificateDer::from(cert.cert.der().to_vec());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));

    let server_config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der.clone()], key_der)
        .expect("server config");

    let mut root_store = RootCertStore::empty();
    root_store.add(cert_der).expect("add root cert");
    let client_config = Arc::new(
        ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth(),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let acceptor = TlsAcceptor::from(Arc::new(server_config));
    let seen_commands: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_commands);

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let tls = acceptor.accept(tcp).await.expect("tls accept");
        let (reader, mut writer) = tokio::io::split(tls);
        let mut lines = BufReader::new(reader);

        writer
            .write_all(b"+OK mock POP3S ready\r\n")
            .await
            .expect("greeting");

        let mut line = String::new();
        loop {
            line.clear();
            let n = lines.read_line(&mut line).await.expect("read cmd");
            if n == 0 {
                break;
            }
            let cmd = line.trim_end_matches(['\r', '\n']).to_string();
            seen_clone.lock().expect("lock").push(cmd.clone());

            if cmd == "USER alice" {
                writer.write_all(b"+OK\r\n").await.unwrap();
            } else if cmd == "PASS secret" {
                writer.write_all(b"+OK logged in\r\n").await.unwrap();
            } else if cmd == "UIDL" {
                writer
                    .write_all(b"+OK\r\n1 uid-alpha\r\n2 uid-beta\r\n.\r\n")
                    .await
                    .unwrap();
            } else if cmd == "RETR 1" {
                writer
                    .write_all(
                        b"+OK 30 octets\r\nSubject: Hi\r\n\r\n..dot line\r\n.\r\n",
                    )
                    .await
                    .unwrap();
            } else if cmd == "QUIT" {
                writer.write_all(b"+OK bye\r\n").await.unwrap();
                break;
            } else {
                writer.write_all(b"-ERR unknown\r\n").await.unwrap();
            }
        }
    });

    let cfg = Pop3Config::new("localhost", "alice", "secret").with_port(port);
    let mut client = Pop3Client::with_tls_config(cfg, client_config);

    let caps = client.capabilities();
    assert!(!caps.supports_remote_folders);
    assert!(!caps.supports_server_flags);
    assert!(!caps.supports_push);

    client.connect().await.expect("connect");
    let uids = client.list_remote_uids().await.expect("UIDL");
    assert_eq!(
        uids,
        vec![(1, "uid-alpha".to_string()), (2, "uid-beta".to_string())]
    );

    let raw = client.fetch_raw_message(1).await.expect("RETR 1");
    assert_eq!(raw, b"Subject: Hi\r\n\r\n.dot line\r\n");

    client.disconnect().await.expect("QUIT");
    server_task.await.expect("server task");

    let cmds = seen_commands.lock().expect("lock");
    assert!(!cmds.iter().any(|c| c.to_ascii_uppercase().starts_with("DELE")));
    assert_eq!(
        *cmds,
        vec!["USER alice", "PASS secret", "UIDL", "RETR 1", "QUIT"]
    );
}

fn build_ephemeral_tls_configs() -> (Arc<ServerConfig>, Arc<ClientConfig>) {
    let cert = generate_simple_self_signed(vec!["localhost".into()]).expect("generate cert");
    let cert_der = CertificateDer::from(cert.cert.der().to_vec());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()));

    let server_config = Arc::new(
        ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der.clone()], key_der)
            .expect("server config"),
    );

    let mut root_store = RootCertStore::empty();
    root_store.add(cert_der).expect("add root cert");
    let client_config = Arc::new(
        ClientConfig::builder()
            .with_root_certificates(root_store)
            .with_no_client_auth(),
    );

    (server_config, client_config)
}

#[test]
fn security_infer_handles_port_and_overrides() {
    assert_eq!(
        Pop3Security::infer(110, None).unwrap(),
        Pop3Security::StartTls
    );
    assert_eq!(
        Pop3Security::infer(995, None).unwrap(),
        Pop3Security::ImplicitTls
    );
    assert_eq!(
        Pop3Security::infer(995, Some("stls")).unwrap(),
        Pop3Security::StartTls
    );
    assert_eq!(
        Pop3Security::infer(110, Some("implicit")).unwrap(),
        Pop3Security::ImplicitTls
    );
    assert!(Pop3Security::infer(110, Some("bogus")).is_err());
}

#[tokio::test]
async fn loopback_stls_pop3_session_and_no_dele() {
    use tokio::io::AsyncReadExt;

    let (server_config, client_config) = build_ephemeral_tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let acceptor = TlsAcceptor::from(server_config);
    let seen_commands: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_commands);

    let server_task = tokio::spawn(async move {
        let (mut tcp, _) = listener.accept().await.expect("accept");
        tcp.write_all(b"+OK mock STLS server ready\r\n")
            .await
            .expect("greeting");

        let mut stls_line = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            let n = tcp.read(&mut byte).await.expect("read STLS");
            if n == 0 {
                panic!("unexpected EOF waiting for STLS");
            }
            stls_line.push(byte[0]);
            if byte[0] == b'\n' {
                break;
            }
        }
        let stls_cmd = String::from_utf8_lossy(&stls_line)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        assert_eq!(stls_cmd, "STLS");
        seen_clone.lock().expect("lock").push(stls_cmd);

        tcp.write_all(b"+OK Begin TLS\r\n")
            .await
            .expect("STLS ok");
        tcp.flush().await.expect("flush");

        let tls = acceptor.accept(tcp).await.expect("tls accept after STLS");
        let (reader, mut writer) = tokio::io::split(tls);
        let mut lines = BufReader::new(reader);

        let mut line = String::new();
        loop {
            line.clear();
            let n = lines.read_line(&mut line).await.expect("read encrypted cmd");
            if n == 0 {
                break;
            }
            let cmd = line.trim_end_matches(['\r', '\n']).to_string();
            seen_clone.lock().expect("lock").push(cmd.clone());

            if cmd == "USER bob" {
                writer.write_all(b"+OK\r\n").await.unwrap();
            } else if cmd == "PASS hunter2" {
                writer.write_all(b"+OK logged in\r\n").await.unwrap();
            } else if cmd == "UIDL" {
                writer
                    .write_all(b"+OK\r\n1 stls-uid-1\r\n.\r\n")
                    .await
                    .unwrap();
            } else if cmd == "RETR 1" {
                writer
                    .write_all(b"+OK\r\nSubject: STLS\r\n\r\n..escaped\r\n.\r\n")
                    .await
                    .unwrap();
            } else if cmd == "QUIT" {
                writer.write_all(b"+OK bye\r\n").await.unwrap();
                break;
            } else {
                writer.write_all(b"-ERR unknown\r\n").await.unwrap();
            }
        }
    });

    let cfg = Pop3Config::new("localhost", "bob", "hunter2")
        .with_port(port)
        .with_security(Pop3Security::StartTls);
    let mut client = Pop3Client::with_tls_config(cfg, client_config);

    client.connect().await.expect("STLS connect");
    let uids = client.list_remote_uids().await.expect("UIDL");
    assert_eq!(uids, vec![(1, "stls-uid-1".to_string())]);

    let raw = client.fetch_raw_message(1).await.expect("RETR 1");
    assert_eq!(raw, b"Subject: STLS\r\n\r\n.escaped\r\n");

    client.disconnect().await.expect("QUIT");
    server_task.await.expect("server task");

    let cmds = seen_commands.lock().expect("lock");
    assert!(!cmds.iter().any(|c| c.to_ascii_uppercase().starts_with("DELE")));
    assert_eq!(
        *cmds,
        vec!["STLS", "USER bob", "PASS hunter2", "UIDL", "RETR 1", "QUIT"]
    );
}

#[tokio::test]
async fn stls_rejected_never_sends_credentials_in_plaintext() {
    let (_server_config, client_config) = build_ephemeral_tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let seen_commands: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_commands);

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let (reader, mut writer) = tokio::io::split(tcp);
        let mut lines = BufReader::new(reader);
        writer
            .write_all(b"+OK mock plaintext POP3\r\n")
            .await
            .unwrap();

        let mut line = String::new();
        while lines.read_line(&mut line).await.unwrap() > 0 {
            let cmd = line.trim_end_matches(['\r', '\n']).to_string();
            seen_clone.lock().unwrap().push(cmd.clone());
            if cmd == "STLS" {
                writer
                    .write_all(b"-ERR STLS not supported\r\n")
                    .await
                    .unwrap();
                break;
            }
            line.clear();
        }
    });

    let cfg = Pop3Config::new("localhost", "bob", "secret")
        .with_port(port)
        .with_security(Pop3Security::StartTls);
    let mut client = Pop3Client::with_tls_config(cfg, client_config);

    let err = client.connect().await.expect_err("STLS rejection should fail");
    match err {
        MailError::Protocol(msg) => assert!(msg.contains("STLS not supported")),
        other => panic!("expected MailError::Protocol, got {other:?}"),
    }

    server_task.await.expect("server task");
    let cmds = seen_commands.lock().unwrap();
    assert_eq!(*cmds, vec!["STLS"]);
    assert!(!cmds.iter().any(|c| c.starts_with("USER") || c.starts_with("PASS")));
}

#[test]
fn tls_backend_from_env_str_and_config_builders() {
    assert_eq!(Pop3TlsBackend::from_env_str(None).unwrap(), Pop3TlsBackend::Auto);
    assert_eq!(
        Pop3TlsBackend::from_env_str(Some("")).unwrap(),
        Pop3TlsBackend::Auto
    );
    assert_eq!(
        Pop3TlsBackend::from_env_str(Some("auto")).unwrap(),
        Pop3TlsBackend::Auto
    );
    assert_eq!(
        Pop3TlsBackend::from_env_str(Some("rustls")).unwrap(),
        Pop3TlsBackend::Rustls
    );
    assert_eq!(
        Pop3TlsBackend::from_env_str(Some("native")).unwrap(),
        Pop3TlsBackend::NativeTls
    );
    assert_eq!(
        Pop3TlsBackend::from_env_str(Some("schannel")).unwrap(),
        Pop3TlsBackend::NativeTls
    );
    assert_eq!(
        Pop3TlsBackend::from_env_str(Some("legacy")).unwrap(),
        Pop3TlsBackend::NativeTls
    );
    assert!(Pop3TlsBackend::from_env_str(Some("invalid-backend")).is_err());

    let default_cfg = Pop3Config::new("mail.example.com", "user", "pass");
    assert_eq!(default_cfg.tls_backend, Pop3TlsBackend::Auto);
    assert!(!default_cfg.accept_invalid_certs);

    let custom_cfg = default_cfg
        .with_tls_backend(Pop3TlsBackend::NativeTls)
        .with_accept_invalid_certs(true);
    assert_eq!(custom_cfg.tls_backend, Pop3TlsBackend::NativeTls);
    assert!(custom_cfg.accept_invalid_certs);
}

#[tokio::test]
async fn pop3_noop_and_quit_never_sends_dele() {
    let (server_config, client_config) = build_ephemeral_tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let acceptor = TlsAcceptor::from(server_config);
    let seen_commands: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_commands);

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let tls = acceptor.accept(tcp).await.expect("tls accept");
        let (reader, mut writer) = tokio::io::split(tls);
        let mut lines = BufReader::new(reader);

        writer.write_all(b"+OK mock POP3S\r\n").await.unwrap();
        let mut line = String::new();
        loop {
            line.clear();
            let n = lines.read_line(&mut line).await.unwrap();
            if n == 0 {
                break;
            }
            let cmd = line.trim_end_matches(['\r', '\n']).to_string();
            seen_clone.lock().unwrap().push(cmd.clone());
            if cmd == "USER alice" || cmd == "PASS secret" || cmd == "NOOP" {
                writer.write_all(b"+OK\r\n").await.unwrap();
            } else if cmd == "QUIT" {
                writer.write_all(b"+OK bye\r\n").await.unwrap();
                break;
            } else {
                writer.write_all(b"-ERR unknown\r\n").await.unwrap();
            }
        }
    });

    let cfg = Pop3Config::new("localhost", "alice", "secret").with_port(port);
    let mut client = Pop3Client::with_tls_config(cfg, client_config);
    client.connect().await.expect("connect");
    client.noop().await.expect("noop");
    client.disconnect().await.expect("quit");
    server_task.await.expect("server task");

    let cmds = seen_commands.lock().unwrap();
    assert!(!cmds.iter().any(|c| c.to_ascii_uppercase().starts_with("DELE")));
    assert_eq!(*cmds, vec!["USER alice", "PASS secret", "NOOP", "QUIT"]);
}

#[cfg(feature = "legacy-tls")]
#[tokio::test]
async fn pop3_test_connection_runs_noop_and_quit() {
    let (server_config, _) = build_ephemeral_tls_configs();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("local addr").port();
    let acceptor = TlsAcceptor::from(server_config);
    let seen_commands: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen_commands);

    let server_task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let tls = acceptor.accept(tcp).await.expect("tls accept");
        let (reader, mut writer) = tokio::io::split(tls);
        let mut lines = BufReader::new(reader);

        writer.write_all(b"+OK mock POP3S\r\n").await.unwrap();
        let mut line = String::new();
        loop {
            line.clear();
            let n = lines.read_line(&mut line).await.unwrap();
            if n == 0 {
                break;
            }
            let cmd = line.trim_end_matches(['\r', '\n']).to_string();
            seen_clone.lock().unwrap().push(cmd.clone());
            if cmd == "USER alice" || cmd == "PASS secret" || cmd == "NOOP" {
                writer.write_all(b"+OK\r\n").await.unwrap();
            } else if cmd == "QUIT" {
                writer.write_all(b"+OK bye\r\n").await.unwrap();
                break;
            } else {
                writer.write_all(b"-ERR unknown\r\n").await.unwrap();
            }
        }
    });

    let cfg = Pop3Config::new("localhost", "alice", "secret")
        .with_port(port)
        .with_accept_invalid_certs(true);
    let status = snapmail_pop3::test_connection(&cfg)
        .await
        .expect("test_connection");
    server_task.await.expect("server task");

    assert!(status.contains("POP3 Connected"));
    let cmds = seen_commands.lock().unwrap();
    assert!(!cmds.iter().any(|c| c.to_ascii_uppercase().starts_with("DELE")));
    assert_eq!(*cmds, vec!["USER alice", "PASS secret", "NOOP", "QUIT"]);
}
