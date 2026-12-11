use serde::{Deserialize, Serialize};

pub const FOLDER_INBOX: &str = "inbox";
pub const FOLDER_SENT: &str = "sent";
pub const FOLDER_DRAFTS: &str = "drafts";
pub const FOLDER_ARCHIVE: &str = "archive";
pub const FOLDER_TRASH: &str = "trash";
pub const SYSTEM_FOLDERS: [&str; 5] = [
    FOLDER_INBOX,
    FOLDER_SENT,
    FOLDER_DRAFTS,
    FOLDER_ARCHIVE,
    FOLDER_TRASH,
];

fn default_inbox_folder() -> String {
    FOLDER_INBOX.to_string()
}

pub fn new_id() -> String {
    cuid2::create_id()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TlsMode {
    #[default]
    ImplicitTls,
    StartTls,
    LegacyTls,
}

impl TlsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ImplicitTls => "implicit",
            Self::StartTls => "starttls",
            Self::LegacyTls => "legacy",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "starttls" | "stls" => Self::StartTls,
            "legacy" | "native" | "schannel" => Self::LegacyTls,
            _ => Self::ImplicitTls,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountSettings {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub username: String,
    pub pop3_host: String,
    pub pop3_port: u16,
    pub pop3_tls: TlsMode,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: TlsMode,
    pub allow_insecure_tls: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ConnectionTestResult {
    pub pop3_ok: bool,
    pub pop3_message: String,
    pub smtp_ok: bool,
    pub smtp_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub is_system: bool,
    pub unread_count: usize,
    pub total_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub color_hex: String,
    pub message_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RuleMatchMode {
    #[default]
    Any,
    All,
}

impl RuleMatchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::All => "all",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" | "and" => Self::All,
            _ => Self::Any,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleConditions {
    pub sender_list: Vec<String>,
    pub subject_contains: Option<String>,
    pub has_attachments: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleActions {
    pub move_to_folder: Option<String>,
    pub apply_label_ids: Vec<String>,
    pub mark_read: bool,
    pub star: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MailRule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub priority: i32,
    pub match_mode: RuleMatchMode,
    pub conditions: RuleConditions,
    pub actions: RuleActions,
    pub stop_processing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedAttachment {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProtocolCapabilities {
    pub supports_remote_folders: bool,
    pub supports_server_flags: bool,
    pub supports_push: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub display_name: Option<String>,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub protocol: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentMeta {
    pub id: String,
    pub filename: Option<String>,
    pub content_type: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageHeader {
    pub id: String,
    pub account_id: String,
    pub remote_uid: String,
    pub subject: String,
    pub from_addr: String,
    pub to_addr: String,
    #[serde(default)]
    pub cc_addr: Option<String>,
    pub date_ts: i64,
    pub snippet: String,
    pub is_read: bool,
    pub has_attachments: bool,
    #[serde(default)]
    pub attachment_count: u32,
    #[serde(default)]
    pub message_id_header: Option<String>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references_header: Option<String>,
    #[serde(default = "default_inbox_folder")]
    pub folder: String,
    #[serde(default)]
    pub is_starred: bool,
    #[serde(default)]
    pub label_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDetail {
    pub header: MessageHeader,
    pub text_body: String,
    pub html_body: Option<String>,
    pub raw_sha256: String,
    pub attachments: Vec<AttachmentMeta>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageFilter {
    pub account_id: Option<String>,
    pub query: Option<String>,
    pub folder: Option<String>,
    pub label_id: Option<String>,
    pub starred_only: bool,
    pub include_trash: bool,
    pub unread_only: bool,
    pub with_attachments_only: bool,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingAttachment {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingMessage {
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub plain_body: String,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub attachments: Vec<OutgoingAttachment>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    pub account_id: String,
    pub reply_to_message_id: Option<String>,
    pub mode: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub bcc_addrs: String,
    pub subject: String,
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<String>,
    pub updated_ts: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EmailSignature {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub body: String,
    pub is_default: bool,
    pub include_on_new: bool,
    pub include_on_reply: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Contact {
    pub id: String,
    pub name: String,
    pub email: String,
    pub company: String,
    pub notes: String,
    pub is_favorite: bool,
    pub use_count: u32,
    pub last_used_ts: i64,
    pub updated_at: i64,
}
