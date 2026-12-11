pub mod blob;
pub mod rules;
pub mod store;
pub mod sync;

pub use blob::{compute_sha256_hex, BlobStore};
pub use rules::evaluate_rule;
pub use store::{
    load_keyring_password, load_keyring_password_for_account, load_pop3_password,
    load_smtp_password, parse_email_addresses, sanitize_fts5_query, store_account_passwords,
    store_keyring_password, store_keyring_password_for_account, MailStore, StartupSnapshot,
};
pub use sync::sync_account;
