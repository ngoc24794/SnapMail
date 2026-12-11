use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use snapmail_core::{IncomingProvider, MailError, ProtocolCapabilities};

use crate::config::{default_tls_config, Pop3Config, Pop3Security, Pop3TlsBackend};
use crate::protocol::{parse_uidl_response, Pop3Transport, POP3_CMD_TIMEOUT};

const POP3_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}

enum Pop3Stream {
    Rustls(tokio_rustls::client::TlsStream<TcpStream>),
    #[cfg(feature = "legacy-tls")]
    Native(tokio_native_tls::TlsStream<TcpStream>),
}

impl AsyncRead for Pop3Stream {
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

impl AsyncWrite for Pop3Stream {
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

pub struct Pop3Client {
    config: Pop3Config,
    tls_config: Option<Arc<ClientConfig>>,
    transport: Option<Pop3Transport<Box<dyn AsyncStream>>>,
}

impl Pop3Client {
    pub fn new(config: Pop3Config) -> Self {
        Self {
            config,
            tls_config: None,
            transport: None,
        }
    }

    pub fn with_tls_config(config: Pop3Config, tls_config: Arc<ClientConfig>) -> Self {
        Self {
            config,
            tls_config: Some(tls_config),
            transport: None,
        }
    }

    pub async fn connect_stream<S>(&mut self, stream: S) -> Result<(), MailError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut transport = Pop3Transport::new(Box::new(stream) as Box<dyn AsyncStream>);
        transport.read_greeting().await?;
        self.authenticate_transport(transport).await
    }

    async fn authenticate_transport(
        &mut self,
        mut transport: Pop3Transport<Box<dyn AsyncStream>>,
    ) -> Result<(), MailError> {
        validate_no_crlf("USER", &self.config.username)?;
        validate_no_crlf("PASS", &self.config.password)?;

        transport
            .send_command(&format!("USER {}", self.config.username))
            .await
            .map_err(|e| MailError::Auth(e.to_string()))?;

        transport
            .send_command(&format!("PASS {}", self.config.password))
            .await
            .map_err(|e| MailError::Auth(e.to_string()))?;

        self.transport = Some(transport);
        Ok(())
    }

    pub async fn noop(&mut self) -> Result<(), MailError> {
        self.transport_mut()?.send_command("NOOP").await?;
        Ok(())
    }

    fn transport_mut(&mut self) -> Result<&mut Pop3Transport<Box<dyn AsyncStream>>, MailError> {
        self.transport
            .as_mut()
            .ok_or_else(|| MailError::Connection("not connected".into()))
    }

async fn open_tcp_and_negotiate_stls(
    host: &str,
    port: u16,
    security: Pop3Security,
) -> Result<TcpStream, MailError> {
    let addr = format!("{host}:{port}");
    let mut tcp = tokio::time::timeout(POP3_CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| MailError::Connection(format!("{addr}: connection timed out")))?
        .map_err(|e| MailError::Connection(format!("{addr}: {e}")))?;

    if security == Pop3Security::StartTls {
        tokio::time::timeout(POP3_CMD_TIMEOUT, read_unbuffered_status_line(&mut tcp))
            .await
            .map_err(|_| MailError::Protocol("POP3 greeting timed out".into()))??;
        tokio::time::timeout(POP3_CMD_TIMEOUT, async {
            tcp.write_all(b"STLS\r\n").await?;
            tcp.flush().await?;
            Ok::<(), std::io::Error>(())
        })
        .await
        .map_err(|_| MailError::Protocol("POP3 STLS write timed out".into()))??;
        tokio::time::timeout(POP3_CMD_TIMEOUT, read_unbuffered_status_line(&mut tcp))
            .await
            .map_err(|_| MailError::Protocol("POP3 STLS response timed out".into()))??;
    }

    Ok(tcp)
}

    async fn connect_rustls(&mut self) -> Result<(), MailError> {
        let tls_config = match &self.tls_config {
            Some(cfg) => Arc::clone(cfg),
            None => default_tls_config()?,
        };
        let server_name = ServerName::try_from(self.config.host.clone()).map_err(|e| {
            MailError::Tls(format!("invalid server name '{}': {e}", self.config.host))
        })?;
        let connector = TlsConnector::from(tls_config);

        let tcp = Self::open_tcp_and_negotiate_stls(
            &self.config.host,
            self.config.port,
            self.config.security,
        )
        .await?;
        let tls_stream = tokio::time::timeout(POP3_CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| MailError::Tls("POP3 TLS handshake timed out".into()))?
            .map_err(|e| MailError::Tls(e.to_string()))?;

        let mut transport =
            Pop3Transport::new(Box::new(Pop3Stream::Rustls(tls_stream)) as Box<dyn AsyncStream>);
        if self.config.security == Pop3Security::ImplicitTls {
            transport.read_greeting().await?;
        }
        self.authenticate_transport(transport).await
    }

    #[cfg(feature = "legacy-tls")]
    async fn connect_native(&mut self) -> Result<(), MailError> {
        let mut builder = native_tls::TlsConnector::builder();
        if self.config.accept_invalid_certs {
            builder.danger_accept_invalid_certs(true);
            builder.danger_accept_invalid_hostnames(true);
        }
        let native_connector = builder
            .build()
            .map_err(|e| MailError::Tls(e.to_string()))?;
        let connector = tokio_native_tls::TlsConnector::from(native_connector);

        let tcp = Self::open_tcp_and_negotiate_stls(
            &self.config.host,
            self.config.port,
            self.config.security,
        )
        .await?;
        let tls_stream = tokio::time::timeout(POP3_CONNECT_TIMEOUT, connector.connect(&self.config.host, tcp))
            .await
            .map_err(|_| MailError::Tls("POP3 TLS handshake timed out".into()))?
            .map_err(|e| MailError::Tls(e.to_string()))?;

        let mut transport =
            Pop3Transport::new(Box::new(Pop3Stream::Native(tls_stream)) as Box<dyn AsyncStream>);
        if self.config.security == Pop3Security::ImplicitTls {
            transport.read_greeting().await?;
        }
        self.authenticate_transport(transport).await
    }
}

async fn read_unbuffered_status_line(stream: &mut TcpStream) -> Result<String, MailError> {
    let mut buf = Vec::with_capacity(128);
    let mut byte = [0u8; 1];

    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err(MailError::Protocol("unexpected EOF reading status line".into()));
        }
        buf.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
        if buf.len() > 8192 {
            return Err(MailError::Protocol("status line too long".into()));
        }
    }

    let line = String::from_utf8_lossy(&buf)
        .trim_end_matches(['\r', '\n'])
        .to_string();

    if let Some(rest) = line.strip_prefix("+OK") {
        Ok(rest.trim_start().to_string())
    } else if let Some(rest) = line.strip_prefix("-ERR") {
        Err(MailError::Protocol(format!("-ERR {}", rest.trim_start())))
    } else {
        Err(MailError::Protocol(format!("unexpected response: {line}")))
    }
}

#[async_trait]
impl IncomingProvider for Pop3Client {
    fn capabilities(&self) -> ProtocolCapabilities {
        ProtocolCapabilities {
            supports_remote_folders: false,
            supports_server_flags: false,
            supports_push: false,
        }
    }

    async fn connect(&mut self) -> Result<(), MailError> {
        match self.config.tls_backend {
            Pop3TlsBackend::Rustls => {
                if self.config.accept_invalid_certs {
                    return Err(MailError::Tls(
                        "accept_invalid_certs is not supported with rustls backend; use native/auto".into(),
                    ));
                }
                self.connect_rustls().await
            }
            Pop3TlsBackend::NativeTls => {
                #[cfg(feature = "legacy-tls")]
                {
                    self.connect_native().await
                }
                #[cfg(not(feature = "legacy-tls"))]
                {
                    Err(MailError::Tls("legacy-tls feature not enabled".into()))
                }
            }
            Pop3TlsBackend::Auto => {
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

    async fn list_remote_uids(&mut self) -> Result<Vec<(u32, String)>, MailError> {
        let raw = self.transport_mut()?.send_multiline_command("UIDL").await?;
        parse_uidl_response(&raw)
    }

    async fn fetch_raw_message(&mut self, msg_num: u32) -> Result<Vec<u8>, MailError> {
        let cmd = format!("RETR {msg_num}");
        self.transport_mut()?.send_multiline_command(&cmd).await
    }

    async fn disconnect(&mut self) -> Result<(), MailError> {
        if let Some(mut transport) = self.transport.take() {
            transport.send_command("QUIT").await?;
        }
        Ok(())
    }
}

pub async fn test_connection(config: &Pop3Config) -> Result<String, MailError> {
    let mut client = Pop3Client::new(config.clone());
    client.connect().await?;
    client.noop().await?;
    client.disconnect().await?;

    let sec_label = match (config.security, config.tls_backend) {
        (_, Pop3TlsBackend::NativeTls) => "Legacy TLS",
        (Pop3Security::StartTls, _) => "STLS",
        (Pop3Security::ImplicitTls, _) => "POP3S",
    };
    Ok(format!("POP3 Connected ({sec_label} · {})", config.port))
}

fn validate_no_crlf(label: &str, value: &str) -> Result<(), MailError> {
    if value.contains('\r') || value.contains('\n') {
        return Err(MailError::Protocol(format!(
            "{label} contains forbidden CR/LF characters"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn rejects_crlf_in_pop3_user_and_pass() {
        let mut cfg = Pop3Config::new("localhost", "user\r\nDELE 1", "pass");
        let mut client = Pop3Client::new(cfg.clone());
        let (client_stream, mut server_stream) = duplex(1024);
        tokio::spawn(async move {
            let _ = server_stream.write_all(b"+OK ready\r\n").await;
        });
        let err = client.connect_stream(client_stream).await.expect_err("must reject USER CRLF");
        assert!(matches!(err, MailError::Protocol(_)));

        cfg.username = "user".into();
        cfg.password = "pass\nQUIT".into();
        let mut client2 = Pop3Client::new(cfg);
        let (client_stream2, mut server_stream2) = duplex(1024);
        tokio::spawn(async move {
            let _ = server_stream2.write_all(b"+OK ready\r\n").await;
        });
        let err2 = client2.connect_stream(client_stream2).await.expect_err("must reject PASS CRLF");
        assert!(matches!(err2, MailError::Protocol(_)));
    }

    #[tokio::test]
    async fn rustls_rejects_accept_invalid_certs_explicitly() {
        let mut cfg = Pop3Config::new("localhost", "user", "pass");
        cfg.tls_backend = Pop3TlsBackend::Rustls;
        cfg.accept_invalid_certs = true;
        let mut client = Pop3Client::new(cfg);
        let err = client.connect().await.expect_err("must reject insecure rustls");
        assert!(matches!(err, MailError::Tls(msg) if msg.contains("rustls")));
    }
}
