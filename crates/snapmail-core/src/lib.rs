pub mod error;
pub mod events;
pub mod models;
pub mod provider;

pub use error::MailError;
pub use events::{AppCommand, AppEvent};
pub use models::{
    new_id, Account, AccountSettings, AttachmentMeta, ConnectionTestResult, Contact, Draft,
    EmailSignature, ExtractedAttachment, Folder, Label, MailRule, MessageDetail, MessageFilter,
    MessageHeader, OutgoingAttachment, OutgoingMessage, ProtocolCapabilities, RuleActions,
    RuleConditions, RuleMatchMode, TlsMode, FOLDER_ARCHIVE, FOLDER_DRAFTS, FOLDER_INBOX,
    FOLDER_SENT, FOLDER_TRASH, SYSTEM_FOLDERS,
};
pub use provider::{IncomingProvider, OutgoingProvider};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_id_generates_unique_cuid2() {
        let a = new_id();
        let b = new_id();
        assert!(!a.is_empty());
        assert!(!b.is_empty());
        assert_ne!(a, b);
    }

    #[test]
    fn error_variants_format_cleanly() {
        let err = MailError::Auth("bad credentials".into());
        assert_eq!(err.to_string(), "authentication failed: bad credentials");
    }
}
