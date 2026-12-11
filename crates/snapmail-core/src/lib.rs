pub mod error;
pub mod events;
pub mod models;
pub mod provider;

pub use error::MailError;
pub use events::{AppCommand, AppEvent};
pub use models::{
    escape_html_text, new_id, text_to_html_lines, Account, AccountSettings, AttachmentMeta,
    ConnectionTestResult, Contact, Draft, EmailSignature, ExtractedAttachment, Folder, Label,
    MailRule, MessageDetail, MessageFilter, MessageHeader, OutgoingAttachment,
    OutgoingInlineImage, OutgoingMessage, ProtocolCapabilities, RuleActions, RuleConditions,
    RuleMatchMode, SignatureImagePosition, SignatureLayout, TlsMode, FOLDER_ARCHIVE,
    FOLDER_DRAFTS, FOLDER_INBOX, FOLDER_SENT, FOLDER_TRASH, SYSTEM_FOLDERS,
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

    #[test]
    fn signature_rich_rendering_and_escaping() {
        let mut sig = EmailSignature {
            name: "Corp".into(),
            layout: SignatureLayout::TwoColumn,
            left_column: "Alice <Dev>\nSnapMail".into(),
            right_column: "Phone: 0909 & Co\nWeb: https://snapmail.local".into(),
            image_path: Some("logo.png".into()),
            image_width: 999,
            image_position: SignatureImagePosition::Left,
            show_divider: true,
            ..Default::default()
        };
        assert!(sig.is_rich());
        assert_eq!(sig.clamped_image_width(), 320);
        assert_eq!(
            sig.render_plain_text(),
            "Alice <Dev>\nSnapMail\nPhone: 0909 & Co\nWeb: https://snapmail.local"
        );
        let html = sig.render_html(Some("sig-logo@snapmail.local"));
        assert!(html.contains("<table role=\"presentation\""));
        assert!(html.contains("src=\"cid:sig-logo@snapmail.local\""));
        assert!(html.contains("width=\"320\""));
        assert!(html.contains("border-left:2px solid #cbd5e1"));
        assert!(html.contains("Alice &lt;Dev&gt;<br/>SnapMail"));
        assert!(html.contains("0909 &amp; Co"));

        sig.show_divider = false;
        sig.image_position = SignatureImagePosition::Top;
        let html_top = sig.render_html(Some("sig-logo@snapmail.local"));
        assert!(html_top.contains("colspan=\"2\""));
        assert!(!html_top.contains("border-left:2px solid"));
    }
}
