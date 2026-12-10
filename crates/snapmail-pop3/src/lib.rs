pub mod client;
pub mod config;
pub mod protocol;

pub use client::{test_connection, Pop3Client};
pub use config::{
    default_tls_config, Pop3Config, Pop3Security, Pop3TlsBackend, DEFAULT_POP3S_PORT,
    DEFAULT_POP3_STLS_PORT,
};
