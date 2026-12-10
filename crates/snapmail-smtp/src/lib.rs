pub mod client;
pub mod config;
pub mod mime_builder;

pub use client::{test_connection, SmtpClient};
pub use config::{
    default_tls_config, SmtpConfig, SmtpSecurity, SmtpTlsBackend, DEFAULT_SMTPS_PORT,
    DEFAULT_SMTP_PORT, DEFAULT_SMTP_SUBMISSION_PORT,
};
pub use mime_builder::{
    build_rfc5322_message, build_rfc5322_message_with_id, dot_stuff_for_smtp, extract_bare_email,
};
