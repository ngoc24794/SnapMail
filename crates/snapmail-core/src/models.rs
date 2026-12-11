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
    pub to_recipients: Vec<String>,
    pub has_words: Vec<String>,
    pub doesnt_have: Vec<String>,
    pub larger_than_kb: Option<u64>,
    pub smaller_than_kb: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleActions {
    pub move_to_folder: Option<String>,
    pub apply_label_ids: Vec<String>,
    pub mark_read: bool,
    pub star: bool,
    pub skip_inbox: bool,
    pub move_to_trash: bool,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutgoingInlineImage {
    pub cid: String,
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutgoingMessage {
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub plain_body: String,
    pub html_body: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    pub attachments: Vec<OutgoingAttachment>,
    pub inline_images: Vec<OutgoingInlineImage>,
    pub signature_id: Option<String>,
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SignatureLayout {
    #[default]
    SingleColumn,
    TwoColumn,
}

impl SignatureLayout {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SingleColumn => "single",
            Self::TwoColumn => "two_column",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "two_column" | "two-column" | "2col" | "two" => Self::TwoColumn,
            _ => Self::SingleColumn,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SignatureImagePosition {
    #[default]
    Left,
    Top,
    Right,
}

impl SignatureImagePosition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Top => "top",
            Self::Right => "right",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "top" => Self::Top,
            "right" => Self::Right,
            _ => Self::Left,
        }
    }
}

const DEFAULT_SIGNATURE_IMAGE_WIDTH: u32 = 110;

fn default_signature_image_width() -> u32 {
    DEFAULT_SIGNATURE_IMAGE_WIDTH
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EmailSignature {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub body: String,
    pub layout: SignatureLayout,
    pub left_column: String,
    pub right_column: String,
    pub image_path: Option<String>,
    #[serde(default = "default_signature_image_width")]
    pub image_width: u32,
    pub image_position: SignatureImagePosition,
    #[serde(default = "default_true")]
    pub show_divider: bool,
    pub is_default: bool,
    pub include_on_new: bool,
    pub include_on_reply: bool,
    pub updated_at: i64,
}

impl Default for EmailSignature {
    fn default() -> Self {
        Self {
            id: String::new(),
            account_id: String::new(),
            name: String::new(),
            body: String::new(),
            layout: SignatureLayout::SingleColumn,
            left_column: String::new(),
            right_column: String::new(),
            image_path: None,
            image_width: DEFAULT_SIGNATURE_IMAGE_WIDTH,
            image_position: SignatureImagePosition::Left,
            show_divider: true,
            is_default: false,
            include_on_new: false,
            include_on_reply: false,
            updated_at: 0,
        }
    }
}

impl EmailSignature {
    pub fn clamped_image_width(&self) -> u32 {
        let raw = if self.image_width == 0 {
            DEFAULT_SIGNATURE_IMAGE_WIDTH
        } else {
            self.image_width
        };
        raw.clamp(48, 320)
    }

    pub fn is_rich(&self) -> bool {
        self.layout == SignatureLayout::TwoColumn
            || self
                .image_path
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty())
    }

    pub fn render_plain_text(&self) -> String {
        match self.layout {
            SignatureLayout::SingleColumn => self.body.trim().to_string(),
            SignatureLayout::TwoColumn => {
                let left = self.left_column.trim();
                let right = self.right_column.trim();
                match (left.is_empty(), right.is_empty()) {
                    (true, true) => self.body.trim().to_string(),
                    (false, true) => left.to_string(),
                    (true, false) => right.to_string(),
                    (false, false) => format!("{left}\n{right}"),
                }
            }
        }
    }

    pub fn render_html(&self, image_cid: Option<&str>) -> String {
        let w = self.clamped_image_width();
        let img_html = image_cid
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|cid| {
                let escaped_cid = escape_html_text(cid);
                format!(
                    "<img src=\"cid:{escaped_cid}\" alt=\"\" width=\"{w}\" style=\"display:block;max-width:{w}px;height:auto;border-radius:6px;\" />"
                )
            });

        let table_style = "border-collapse:collapse;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;font-size:13px;line-height:1.45;color:#334155;";

        match self.layout {
            SignatureLayout::TwoColumn => {
                let left_text = text_to_html_lines(self.left_column.trim());
                let right_src = if self.right_column.trim().is_empty() {
                    self.body.trim()
                } else {
                    self.right_column.trim()
                };
                let right_text = text_to_html_lines(right_src);
                let right_td_style = if self.show_divider {
                    "vertical-align:top;border-left:2px solid #cbd5e1;padding-left:14px;"
                } else {
                    "vertical-align:top;padding-left:14px;"
                };

                let mut rows = String::new();
                if self.image_position == SignatureImagePosition::Top {
                    if let Some(ref img) = img_html {
                        rows.push_str(&format!(
                            "<tr><td colspan=\"2\" style=\"padding-bottom:8px;\">{img}</td></tr>"
                        ));
                    }
                }

                let mut left_cell = String::new();
                if self.image_position == SignatureImagePosition::Left {
                    if let Some(ref img) = img_html {
                        left_cell.push_str(img);
                        if !left_text.is_empty() {
                            left_cell.push_str("<div style=\"height:6px;\"></div>");
                        }
                    }
                }
                left_cell.push_str(&left_text);

                let right_img_td = if self.image_position == SignatureImagePosition::Right {
                    img_html
                        .as_ref()
                        .map(|img| format!("<td style=\"vertical-align:top;padding-left:14px;\">{img}</td>"))
                        .unwrap_or_default()
                } else {
                    String::new()
                };

                rows.push_str(&format!(
                    "<tr><td style=\"vertical-align:top;padding-right:14px;\">{left_cell}</td><td style=\"{right_td_style}\">{right_text}</td>{right_img_td}</tr>"
                ));

                format!(
                    "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" style=\"{table_style}\">{rows}</table>"
                )
            }
            SignatureLayout::SingleColumn => {
                let body_html = text_to_html_lines(self.body.trim());
                let Some(img) = img_html else {
                    return format!(
                        "<div style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;font-size:13px;line-height:1.45;color:#334155;\">{body_html}</div>"
                    );
                };
                match self.image_position {
                    SignatureImagePosition::Top => format!(
                        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" style=\"{table_style}\"><tr><td style=\"padding-bottom:8px;\">{img}</td></tr><tr><td>{body_html}</td></tr></table>"
                    ),
                    SignatureImagePosition::Left => format!(
                        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" style=\"{table_style}\"><tr><td style=\"vertical-align:top;padding-right:14px;\">{img}</td><td style=\"vertical-align:top;\">{body_html}</td></tr></table>"
                    ),
                    SignatureImagePosition::Right => format!(
                        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" style=\"{table_style}\"><tr><td style=\"vertical-align:top;padding-right:14px;\">{body_html}</td><td style=\"vertical-align:top;\">{img}</td></tr></table>"
                    ),
                }
            }
        }
    }
}

pub fn escape_html_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn text_to_html_lines(raw: &str) -> String {
    escape_html_text(raw).replace("\r\n", "\n").replace('\n', "<br/>")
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
