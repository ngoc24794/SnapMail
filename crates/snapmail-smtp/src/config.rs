use std::sync::Arc;

use rustls::{ClientConfig, RootCertStore};
use snapmail_core::MailError;

pub const DEFAULT_SMTPS_PORT: u16 = 465;
pub const DEFAULT_SMTP_SUBMISSION_PORT: u16 = 587;
pub const DEFAULT_SMTP_PORT: u16 = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpSecurity {
    ImplicitTls,
    StartTls,
}

impl SmtpSecurity {
    pub fn infer(port: u16, env_override: Option<&str>) -> Result<Self, MailError> {
        if let Some(raw) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
            return match raw.to_ascii_lowercase().as_str() {
                "stls" | "starttls" => Ok(Self::StartTls),
                "implicit" | "tls" | "smtps" => Ok(Self::ImplicitTls),
                other => Err(MailError::Other(format!(
                    "invalid SMTP security '{other}': expected 'starttls' or 'implicit'"
                ))),
            };
        }
        if port == DEFAULT_SMTPS_PORT {
            Ok(Self::ImplicitTls)
        } else {
            Ok(Self::StartTls)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SmtpTlsBackend {
    #[default]
    Auto,
    Rustls,
    NativeTls,
}

impl SmtpTlsBackend {
    pub fn from_env_str(val: Option<&str>) -> Result<Self, MailError> {
        let Some(raw) = val.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(Self::Auto);
        };
        match raw.to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "rustls" => Ok(Self::Rustls),
            "native" | "schannel" | "legacy" => Ok(Self::NativeTls),
            other => Err(MailError::Other(format!(
                "invalid SMTP TLS backend '{other}': expected 'auto', 'rustls', or 'native'"
            ))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub security: SmtpSecurity,
    pub tls_backend: SmtpTlsBackend,
    pub accept_invalid_certs: bool,
}

impl SmtpConfig {
    pub fn new(
        host: impl Into<String>,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            port: DEFAULT_SMTP_SUBMISSION_PORT,
            username: username.into(),
            password: password.into(),
            security: SmtpSecurity::StartTls,
            tls_backend: SmtpTlsBackend::Auto,
            accept_invalid_certs: false,
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn with_security(mut self, security: SmtpSecurity) -> Self {
        self.security = security;
        self
    }

    pub fn with_tls_backend(mut self, tls_backend: SmtpTlsBackend) -> Self {
        self.tls_backend = tls_backend;
        self
    }

    pub fn with_accept_invalid_certs(mut self, accept_invalid_certs: bool) -> Self {
        self.accept_invalid_certs = accept_invalid_certs;
        self
    }
}

pub fn default_tls_config() -> Result<Arc<ClientConfig>, MailError> {
    let mut root_store = RootCertStore::empty();
    root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    let config = ClientConfig::builder()
        .with_root_certificates(root_store)
        .with_no_client_auth();

    Ok(Arc::new(config))
}
