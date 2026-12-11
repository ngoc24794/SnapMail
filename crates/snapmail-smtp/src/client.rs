use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

const SMTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const SMTP_CMD_TIMEOUT: Duration = Duration::from_secs(30);
const SMTP_DATA_TIMEOUT: Duration = Duration::from_secs(60);
const SMTP_MAX_LINE_BYTES: usize = 64 * 1024;

use snapmail_core::{MailError, OutgoingMessage, OutgoingProvider};

use crate::config::{default_tls_config, SmtpConfig, SmtpSecurity, SmtpTlsBackend};
use crate::mime_builder::{
    build_rfc5322_message_with_id, dot_stuff_for_smtp, encode_base64, extract_bare_email,
};

enum SmtpStream {
    Rustls(tokio_rustls::client::TlsStream<TcpStream>),
    #[cfg(feature = "legacy-tls")]
    Native(tokio_native_tls::TlsStream<TcpStream>),
}

impl AsyncRead for SmtpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Rustls(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(feature = "legacy-tls")]
            Self::Native(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for SmtpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match &mut *self {
            Self::Rustls(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(feature = "legacy-tls")]
            Self::Native(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Rustls(s) => Pin::new(s).poll_flush(cx),
            #[cfg(feature = "legacy-tls")]
            Self::Native(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut *self {
            Self::Rustls(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(feature = "legacy-tls")]
            Self::Native(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

pub struct SmtpClient {
    config: SmtpConfig,
    tls_config: Option<Arc<ClientConfig>>,
}

impl SmtpClient {
    pub fn new(config: SmtpConfig) -> Self {
        Self {
            config,
            tls_config: None,
        }
    }

    pub fn with_tls_config(config: SmtpConfig, tls_config: Arc<ClientConfig>) -> Self {
        Self {
            config,
            tls_config: Some(tls_config),
        }
    }

    async fn open_tcp_and_negotiate_starttls(
        host: &str,
        port: u16,
        security: SmtpSecurity,
    ) -> Result<TcpStream, MailError> {
        let addr = format!("{host}:{port}");
        let mut tcp = tokio::time::timeout(SMTP_CONNECT_TIMEOUT, TcpStream::connect(&addr))
            .await
            .map_err(|_| MailError::Connection(format!("{addr}: connection timed out")))?
            .map_err(|e| MailError::Connection(format!("{addr}: {e}")))?;

        if security == SmtpSecurity::StartTls {
            let (code, lines) =
                tokio::time::timeout(SMTP_CMD_TIMEOUT, read_unbuffered_smtp_response(&mut tcp))
                    .await
                    .map_err(|_| MailError::Protocol("SMTP greeting timed out".into()))??;
            if code != 220 {
                return Err(MailError::Protocol(format!(
                    "expected 220 greeting, got {code} {}",
                    lines.join(" ")
                )));
            }

            tokio::time::timeout(SMTP_CMD_TIMEOUT, async {
                tcp.write_all(b"EHLO snapmail.local\r\n").await?;
                tcp.flush().await?;
                Ok::<(), std::io::Error>(())
            })
            .await
            .map_err(|_| MailError::Protocol("SMTP EHLO write timed out".into()))??;

            let (ehlo_code, ehlo_lines) =
                tokio::time::timeout(SMTP_CMD_TIMEOUT, read_unbuffered_smtp_response(&mut tcp))
                    .await
                    .map_err(|_| MailError::Protocol("SMTP EHLO response timed out".into()))??;
            if ehlo_code != 250 {
                return Err(MailError::Protocol(format!(
                    "EHLO failed: {ehlo_code} {}",
                    ehlo_lines.join(" ")
                )));
            }

            tokio::time::timeout(SMTP_CMD_TIMEOUT, async {
                tcp.write_all(b"STARTTLS\r\n").await?;
                tcp.flush().await?;
                Ok::<(), std::io::Error>(())
            })
            .await
            .map_err(|_| MailError::Protocol("SMTP STARTTLS write timed out".into()))??;

            let (stls_code, stls_lines) =
                tokio::time::timeout(SMTP_CMD_TIMEOUT, read_unbuffered_smtp_response(&mut tcp))
                    .await
                    .map_err(|_| MailError::Protocol("SMTP STARTTLS response timed out".into()))??;
            if stls_code != 220 {
                return Err(MailError::Protocol(format!(
                    "STARTTLS rejected: {stls_code} {}",
                    stls_lines.join(" ")
                )));
            }
        }

        Ok(tcp)
    }

    async fn connect_rustls(&self) -> Result<SmtpStream, MailError> {
        let tls_config = match &self.tls_config {
            Some(cfg) => Arc::clone(cfg),
            None => default_tls_config()?,
        };
        let server_name = ServerName::try_from(self.config.host.clone()).map_err(|e| {
            MailError::Tls(format!("invalid server name '{}': {e}", self.config.host))
        })?;
        let connector = TlsConnector::from(tls_config);

        let tcp = Self::open_tcp_and_negotiate_starttls(
            &self.config.host,
            self.config.port,
            self.config.security,
        )
        .await?;

        let tls_stream = tokio::time::timeout(SMTP_CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| MailError::Tls("SMTP TLS handshake timed out".into()))?
            .map_err(|e| MailError::Tls(e.to_string()))?;

        Ok(SmtpStream::Rustls(tls_stream))
    }

    #[cfg(feature = "legacy-tls")]
    async fn connect_native(&self) -> Result<SmtpStream, MailError> {
        let mut builder = native_tls::TlsConnector::builder();
        if self.config.accept_invalid_certs {
            builder.danger_accept_invalid_certs(true);
            builder.danger_accept_invalid_hostnames(true);
        }
        let native_connector = builder
            .build()
            .map_err(|e| MailError::Tls(e.to_string()))?;
        let connector = tokio_native_tls::TlsConnector::from(native_connector);

        let tcp = Self::open_tcp_and_negotiate_starttls(
            &self.config.host,
            self.config.port,
            self.config.security,
        )
        .await?;

        let tls_stream = tokio::time::timeout(SMTP_CONNECT_TIMEOUT, connector.connect(&self.config.host, tcp))
            .await
            .map_err(|_| MailError::Tls("SMTP TLS handshake timed out".into()))?
            .map_err(|e| MailError::Tls(e.to_string()))?;

        Ok(SmtpStream::Native(tls_stream))
    }

    async fn connect_tls(&self) -> Result<SmtpStream, MailError> {
        match self.config.tls_backend {
            SmtpTlsBackend::Rustls => {
                if self.config.accept_invalid_certs {
                    return Err(MailError::Tls(
                        "accept_invalid_certs is not supported with rustls backend; use native/auto".into(),
                    ));
                }
                self.connect_rustls().await
            }
            SmtpTlsBackend::NativeTls => {
                #[cfg(feature = "legacy-tls")]
                {
                    self.connect_native().await
                }
                #[cfg(not(feature = "legacy-tls"))]
                {
                    Err(MailError::Tls("legacy-tls feature not enabled".into()))
                }
            }
            SmtpTlsBackend::Auto => {
                if self.config.accept_invalid_certs {
                    #[cfg(feature = "legacy-tls")]
                    {
                        return self.connect_native().await;
                    }
                    #[cfg(not(feature = "legacy-tls"))]
                    {
                        return Err(MailError::Tls(
                            "accept_invalid_certs requires the legacy-tls feature".into(),
                        ));
                    }
                }

                match self.connect_rustls().await {
                    Err(MailError::Tls(_)) if cfg!(feature = "legacy-tls") => {
                        #[cfg(feature = "legacy-tls")]
                        {
                            self.connect_native().await
                        }
                        #[cfg(not(feature = "legacy-tls"))]
                        {
                            unreachable!()
                        }
                    }
                    other => other,
                }
            }
        }
    }

    async fn connect_and_auth(&self) -> Result<BufReader<SmtpStream>, MailError> {
        let stream = self.connect_tls().await?;
        let mut reader = BufReader::new(stream);

        if self.config.security == SmtpSecurity::ImplicitTls {
            let (code, lines) = read_smtp_response(&mut reader).await?;
            if code != 220 {
                return Err(MailError::Protocol(format!(
                    "expected 220 greeting, got {code} {}",
                    lines.join(" ")
                )));
            }
        }

        let (ehlo_code, ehlo_lines) = send_smtp_cmd(&mut reader, "EHLO snapmail.local").await?;
        if ehlo_code != 250 {
            return Err(MailError::Protocol(format!(
                "EHLO failed: {ehlo_code} {}",
                ehlo_lines.join(" ")
            )));
        }

        authenticate(&mut reader, &self.config, &ehlo_lines).await?;
        Ok(reader)
    }

    pub async fn send_message_returning_raw(
        &mut self,
        msg: &OutgoingMessage,
    ) -> Result<(String, Vec<u8>), MailError> {
        let recipients: Vec<String> = msg
            .to
            .iter()
            .chain(msg.cc.iter())
            .chain(msg.bcc.iter())
            .map(|r| extract_bare_email(r))
            .filter(|r| !r.is_empty())
            .collect();

        if recipients.is_empty() {
            return Err(MailError::Protocol(
                "cannot send message with no recipients".into(),
            ));
        }

        let from_bare = extract_bare_email(&msg.from);
        validate_no_crlf("MAIL FROM", &from_bare)?;
        for rcpt in &recipients {
            validate_no_crlf("RCPT TO", rcpt)?;
        }

        let mut reader = self.connect_and_auth().await?;

        let (mail_code, mail_lines) =
            send_smtp_cmd(&mut reader, &format!("MAIL FROM:<{from_bare}>")).await?;
        if mail_code != 250 {
            return Err(MailError::Protocol(format!(
                "MAIL FROM rejected: {mail_code} {}",
                mail_lines.join(" ")
            )));
        }

        for rcpt in recipients {
            let (rcpt_code, rcpt_lines) =
                send_smtp_cmd(&mut reader, &format!("RCPT TO:<{rcpt}>")).await?;
            if rcpt_code != 250 && rcpt_code != 251 {
                return Err(MailError::Protocol(format!(
                    "RCPT TO <{rcpt}> rejected: {rcpt_code} {}",
                    rcpt_lines.join(" ")
                )));
            }
        }

        let (data_code, data_lines) = send_smtp_cmd(&mut reader, "DATA").await?;
        if data_code != 354 {
            return Err(MailError::Protocol(format!(
                "DATA rejected: {data_code} {}",
                data_lines.join(" ")
            )));
        }

        let (message_id_header, raw_mime) = build_rfc5322_message_with_id(msg);
        let stuffed = dot_stuff_for_smtp(&raw_mime);
        tokio::time::timeout(SMTP_DATA_TIMEOUT, async {
            let inner = reader.get_mut();
            inner.write_all(&stuffed).await?;
            inner.flush().await?;
            Ok::<(), std::io::Error>(())
        })
        .await
        .map_err(|_| MailError::Protocol("SMTP DATA write timed out".into()))??;

        let (done_code, done_lines) =
            tokio::time::timeout(SMTP_DATA_TIMEOUT, read_smtp_response(&mut reader))
                .await
                .map_err(|_| MailError::Protocol("SMTP DATA response timed out".into()))??;
        if done_code != 250 {
            return Err(MailError::Protocol(format!(
                "message rejected after DATA: {done_code} {}",
                done_lines.join(" ")
            )));
        }

        let _ = send_smtp_cmd(&mut reader, "QUIT").await;
        Ok((message_id_header, raw_mime))
    }
}

#[async_trait]
impl OutgoingProvider for SmtpClient {
    async fn send_message(&mut self, msg: &OutgoingMessage) -> Result<(), MailError> {
        self.send_message_returning_raw(msg).await.map(|_| ())
    }
}

pub async fn test_connection(config: &SmtpConfig) -> Result<String, MailError> {
    let client = SmtpClient::new(config.clone());
    let mut reader = client.connect_and_auth().await?;
    let _ = send_smtp_cmd(&mut reader, "QUIT").await;

    let sec_label = match (config.security, config.tls_backend) {
        (_, SmtpTlsBackend::NativeTls) => "Legacy TLS",
        (SmtpSecurity::StartTls, _) => "STARTTLS",
        (SmtpSecurity::ImplicitTls, _) => "SMTPS",
    };
    Ok(format!("SMTP Connected ({sec_label} · {})", config.port))
}

async fn authenticate(
    reader: &mut BufReader<SmtpStream>,
    config: &SmtpConfig,
    ehlo_lines: &[String],
) -> Result<(), MailError> {
    let auth_line = ehlo_lines
        .iter()
        .find(|l| l.to_ascii_uppercase().starts_with("AUTH"))
        .map(|l| l.to_ascii_uppercase())
        .unwrap_or_default();

    let supports_plain = auth_line.contains("PLAIN") || auth_line.is_empty();
    let supports_login = auth_line.contains("LOGIN");

    if supports_plain {
        let mut raw_plain = Vec::with_capacity(config.username.len() + config.password.len() + 2);
        raw_plain.push(0);
        raw_plain.extend_from_slice(config.username.as_bytes());
        raw_plain.push(0);
        raw_plain.extend_from_slice(config.password.as_bytes());
        let b64 = encode_base64(&raw_plain);

        let (code, lines) = send_smtp_cmd(reader, &format!("AUTH PLAIN {b64}")).await?;
        if code == 235 {
            return Ok(());
        }
        if !matches!(code, 500 | 504 | 535) && !supports_login {
            return Err(MailError::Auth(format!(
                "AUTH PLAIN failed: {code} {}",
                lines.join(" ")
            )));
        }
        if !supports_login && code == 535 {
            return Err(MailError::Auth(format!(
                "AUTH PLAIN failed: {code} {}",
                lines.join(" ")
            )));
        }
    }

    let (code, lines) = send_smtp_cmd(reader, "AUTH LOGIN").await?;
    if code != 334 {
        return Err(MailError::Auth(format!(
            "AUTH LOGIN failed: {code} {}",
            lines.join(" ")
        )));
    }

    let user_b64 = encode_base64(config.username.as_bytes());
    let (u_code, u_lines) = send_smtp_cmd(reader, &user_b64).await?;
    if u_code != 334 {
        return Err(MailError::Auth(format!(
            "AUTH LOGIN username failed: {u_code} {}",
            u_lines.join(" ")
        )));
    }

    let pass_b64 = encode_base64(config.password.as_bytes());
    let (p_code, p_lines) = send_smtp_cmd(reader, &pass_b64).await?;
    if p_code != 235 {
        return Err(MailError::Auth(format!(
            "AUTH LOGIN password failed: {p_code} {}",
            p_lines.join(" ")
        )));
    }

    Ok(())
}

fn validate_no_crlf(label: &str, value: &str) -> Result<(), MailError> {
    if value.contains('\r') || value.contains('\n') {
        return Err(MailError::Protocol(format!(
            "{label} contains forbidden CR/LF characters"
        )));
    }
    Ok(())
}

async fn send_smtp_cmd(
    reader: &mut BufReader<SmtpStream>,
    cmd: &str,
) -> Result<(u16, Vec<String>), MailError> {
    let wire = format!("{cmd}\r\n");
    tokio::time::timeout(SMTP_CMD_TIMEOUT, async {
        let inner = reader.get_mut();
        inner.write_all(wire.as_bytes()).await?;
        inner.flush().await?;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| MailError::Protocol("SMTP command write timed out".into()))??;
    tokio::time::timeout(SMTP_CMD_TIMEOUT, read_smtp_response(reader))
        .await
        .map_err(|_| MailError::Protocol("SMTP response timed out".into()))?
}

fn parse_smtp_line(raw: &[u8]) -> Result<(u16, bool, String), MailError> {
    let line = String::from_utf8_lossy(raw)
        .trim_end_matches(['\r', '\n'])
        .to_string();
    let bytes = line.as_bytes();
    if bytes.len() < 3 {
        return Err(MailError::Protocol(format!("malformed SMTP line: {line}")));
    }
    let code_str = std::str::from_utf8(&bytes[..3])
        .map_err(|_| MailError::Protocol(format!("non-UTF8 SMTP code: {line}")))?;
    let code = code_str
        .parse::<u16>()
        .map_err(|_| MailError::Protocol(format!("invalid SMTP code in line: {line}")))?;
    let sep = bytes.get(3).copied();
    if let Some(s) = sep {
        if !matches!(s, b' ' | b'-') {
            return Err(MailError::Protocol(format!(
                "invalid SMTP separator in line: {line}"
            )));
        }
    }
    let has_more = sep == Some(b'-');
    let text = if bytes.len() > 4 && line.is_char_boundary(4) {
        line[4..].to_string()
    } else {
        String::new()
    };
    Ok((code, has_more, text))
}

async fn read_smtp_response(
    reader: &mut BufReader<SmtpStream>,
) -> Result<(u16, Vec<String>), MailError> {
    let mut lines = Vec::new();
    let mut buf = Vec::with_capacity(128);

    loop {
        buf.clear();
        let n = read_line_bounded(reader, &mut buf, SMTP_MAX_LINE_BYTES).await?;
        if n == 0 {
            return Err(MailError::Protocol("unexpected EOF reading SMTP response".into()));
        }
        if buf.len() > SMTP_MAX_LINE_BYTES && !buf.ends_with(b"\n") {
            return Err(MailError::Protocol("SMTP response line too long".into()));
        }
        let (code, has_more, text) = parse_smtp_line(&buf)?;
        lines.push(text);
        if !has_more {
            return Ok((code, lines));
        }
    }
}

async fn read_line_bounded<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = (pos + 1).min(max_bytes.saturating_add(1).saturating_sub(total));
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            total += take;
            return Ok(total);
        }
        let remaining = max_bytes.saturating_add(1).saturating_sub(total);
        if remaining == 0 {
            return Ok(total);
        }
        let take = available.len().min(remaining);
        buf.extend_from_slice(&available[..take]);
        reader.consume(take);
        total += take;
        if total > max_bytes {
            return Ok(total);
        }
    }
}

async fn read_unbuffered_smtp_response(
    stream: &mut TcpStream,
) -> Result<(u16, Vec<String>), MailError> {
    let mut lines = Vec::new();
    let mut buf = Vec::with_capacity(128);
    let mut byte = [0u8; 1];

    loop {
        buf.clear();
        loop {
            let n = stream.read(&mut byte).await?;
            if n == 0 {
                return Err(MailError::Protocol(
                    "unexpected EOF reading plaintext SMTP response".into(),
                ));
            }
            buf.push(byte[0]);
            if byte[0] == b'\n' {
                break;
            }
            if buf.len() > 8192 {
                return Err(MailError::Protocol("SMTP response line too long".into()));
            }
        }
        let (code, has_more, text) = parse_smtp_line(&buf)?;
        lines.push(text);
        if !has_more {
            return Ok((code, lines));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_smtp_line_does_not_panic_on_multibyte_utf8_at_byte_3() {
        let res = parse_smtp_line(b"250\xc3\xa9\r\n");
        assert!(res.is_err());
        let ok = parse_smtp_line(b"250-\xc3\xa9\r\n").expect("valid continuation");
        assert_eq!(ok.0, 250);
        assert!(ok.1);
        assert_eq!(ok.2, "é");
    }

    #[test]
    fn validate_no_crlf_rejects_command_injection() {
        assert!(validate_no_crlf("MAIL FROM", "a@b.com\r\nRCPT TO:<evil@b.com>").is_err());
        assert!(validate_no_crlf("RCPT TO", "a@b.com\nDATA").is_err());
        assert!(validate_no_crlf("MAIL FROM", "a@b.com").is_ok());
    }

    #[tokio::test]
    async fn rustls_rejects_accept_invalid_certs_explicitly() {
        let mut cfg = SmtpConfig::new("localhost", "user", "pass");
        cfg.tls_backend = SmtpTlsBackend::Rustls;
        cfg.accept_invalid_certs = true;
        let client = SmtpClient::new(cfg);
        let err = client.connect_tls().await.err().expect("must reject insecure rustls");
        assert!(matches!(err, MailError::Tls(msg) if msg.contains("rustls")));
    }
}
