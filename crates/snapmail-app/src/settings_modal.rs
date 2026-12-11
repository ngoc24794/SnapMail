use std::sync::OnceLock;

use cpui::{Color, IconName, Key, Scrollbar, Style, Ui};
use snapmail_core::{
    new_id, AccountSettings, AppCommand, ConnectionTestResult, EmailSignature, Folder, Label,
    MailRule, MessageHeader, RuleActions, RuleConditions, RuleMatchMode, SignatureImagePosition,
    SignatureLayout, TlsMode, FOLDER_ARCHIVE, FOLDER_INBOX, FOLDER_TRASH,
};

use crate::i18n::{self, Lang};
use crate::icons::SoftIcons;
use crate::sig_preview::render_rich_signature_preview;
use crate::theme::{
    Theme, BODY_SM, HEADLINE_LG, LABEL_MD, LABEL_PALETTE, LABEL_SM, LG, MD, MONO_SM, RADIUS_DEFAULT,
    RADIUS_FULL, RADIUS_LG, RADIUS_MD, RADIUS_SM, RADIUS_XL, SM, TITLE_MD, TITLE_SM, XL, XS,
};
use crate::worker::WorkerHandle;

static SOFT_ICONS: OnceLock<SoftIcons> = OnceLock::new();

const CONTROL_H: f32 = 34.0;
const ROW_H: f32 = 40.0;

fn soft_icons() -> &'static SoftIcons {
    SOFT_ICONS.get_or_init(SoftIcons::load)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Accounts,
    MailRules,
    FoldersLabels,
    Signatures,
    General,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsModalAction {
    None,
    SaveSignature(EmailSignature),
    DeleteSignature(String),
    PickSignatureImage,
    ReorderRules(Vec<String>),
    PreviewRuleMatches(MailRule),
    SaveRule {
        rule: MailRule,
        apply_to_existing: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StatusBanner {
    Info(String),
    Error(String),
}

pub struct SettingsModalState {
    pub is_open: bool,
    pub active_tab: SettingsTab,

    // Account settings form state
    account_id: String,
    display_name: String,
    email: String,
    username: String,
    password: String,
    show_password: bool,
    pop3_host: String,
    pop3_port_str: String,
    pop3_tls: TlsMode,
    smtp_host: String,
    smtp_port_str: String,
    smtp_tls: TlsMode,
    allow_insecure_tls: bool,
    is_testing_connection: bool,
    connection_result: Option<ConnectionTestResult>,
    account_banner: Option<StatusBanner>,
    account_form_dirty: bool,

    // Mail Rules editor state
    has_initialized_rule_selection: bool,
    editing_rule_id: Option<String>,
    editing_rule_priority: i32,
    rule_name: String,
    rule_enabled: bool,
    rule_match_mode: RuleMatchMode,
    rule_sender_list_text: String,
    rule_to_recipients_text: String,
    rule_subject_contains: String,
    rule_has_words: String,
    rule_doesnt_have: String,
    rule_has_attachments: bool,
    rule_larger_than_kb_str: String,
    rule_smaller_than_kb_str: String,
    rule_skip_inbox: bool,
    rule_move_to_trash: bool,
    rule_move_enabled: bool,
    rule_target_folder: String,
    rule_label_ids: Vec<String>,
    rule_mark_read: bool,
    rule_star: bool,
    rule_stop_processing: bool,
    apply_rule_on_save: bool,
    rule_preview_result: Option<(usize, Vec<MessageHeader>)>,
    rules_banner: Option<StatusBanner>,

    // Folders & Labels manager state
    new_folder_name: String,
    renaming_folder_id: Option<String>,
    renaming_folder_name: String,
    new_label_name: String,
    new_label_color: String,
    editing_label_id: Option<String>,
    editing_label_name: String,
    editing_label_color: String,
    folders_banner: Option<StatusBanner>,

    // Signatures editor state
    has_initialized_sig_selection: bool,
    editing_sig_id: Option<String>,
    sig_name: String,
    sig_body: String,
    sig_layout: SignatureLayout,
    sig_left_column: String,
    sig_right_column: String,
    sig_image_path: Option<String>,
    sig_image_width: u32,
    sig_image_position: SignatureImagePosition,
    sig_show_divider: bool,
    sig_is_default: bool,
    sig_include_on_new: bool,
    sig_include_on_reply: bool,
    sig_banner: Option<StatusBanner>,

    // General tab pending changes (synced to SnapMailApp)
    pub pending_theme_is_dark: Option<bool>,
    pub pending_lang_is_vi: Option<bool>,
}

impl Default for SettingsModalState {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsModalState {
    pub fn new() -> Self {
        Self {
            is_open: false,
            active_tab: SettingsTab::Accounts,

            account_id: String::new(),
            display_name: String::new(),
            email: String::new(),
            username: String::new(),
            password: String::new(),
            show_password: false,
            pop3_host: String::new(),
            pop3_port_str: "995".to_string(),
            pop3_tls: TlsMode::ImplicitTls,
            smtp_host: String::new(),
            smtp_port_str: "587".to_string(),
            smtp_tls: TlsMode::StartTls,
            allow_insecure_tls: false,
            is_testing_connection: false,
            connection_result: None,
            account_banner: None,
            account_form_dirty: false,

            has_initialized_rule_selection: false,
            editing_rule_id: None,
            editing_rule_priority: 10,
            rule_name: "New Rule".to_string(),
            rule_enabled: true,
            rule_match_mode: RuleMatchMode::All,
            rule_sender_list_text: String::new(),
            rule_to_recipients_text: String::new(),
            rule_subject_contains: String::new(),
            rule_has_words: String::new(),
            rule_doesnt_have: String::new(),
            rule_has_attachments: false,
            rule_larger_than_kb_str: String::new(),
            rule_smaller_than_kb_str: String::new(),
            rule_skip_inbox: false,
            rule_move_to_trash: false,
            rule_move_enabled: false,
            rule_target_folder: FOLDER_ARCHIVE.to_string(),
            rule_label_ids: Vec::new(),
            rule_mark_read: false,
            rule_star: false,
            rule_stop_processing: true,
            apply_rule_on_save: false,
            rule_preview_result: None,
            rules_banner: None,

            new_folder_name: String::new(),
            renaming_folder_id: None,
            renaming_folder_name: String::new(),
            new_label_name: String::new(),
            new_label_color: LABEL_PALETTE[0].to_string(),
            editing_label_id: None,
            editing_label_name: String::new(),
            editing_label_color: LABEL_PALETTE[0].to_string(),
            folders_banner: None,

            has_initialized_sig_selection: false,
            editing_sig_id: None,
            sig_name: String::new(),
            sig_body: String::new(),
            sig_layout: SignatureLayout::SingleColumn,
            sig_left_column: String::new(),
            sig_right_column: String::new(),
            sig_image_path: None,
            sig_image_width: 110,
            sig_image_position: SignatureImagePosition::Left,
            sig_show_divider: true,
            sig_is_default: false,
            sig_include_on_new: true,
            sig_include_on_reply: false,
            sig_banner: None,

            pending_theme_is_dark: None,
            pending_lang_is_vi: None,
        }
    }

    pub fn open(&mut self, tab: SettingsTab) {
        self.is_open = true;
        self.active_tab = tab;
        self.account_banner = None;
        self.rules_banner = None;
        self.folders_banner = None;
        self.sig_banner = None;
        self.account_form_dirty = false;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.account_form_dirty = false;
    }

    pub fn open_new_rule_for_sender(&mut self, sender_email: &str) {
        let trimmed = sender_email.trim();
        self.is_open = true;
        self.active_tab = SettingsTab::MailRules;
        self.editing_rule_id = None;
        self.editing_rule_priority = 10;
        self.rule_name = if trimmed.is_empty() {
            "New Rule".to_string()
        } else {
            format!("Rule for {trimmed}")
        };
        self.rule_enabled = true;
        self.rule_match_mode = RuleMatchMode::All;
        self.rule_sender_list_text = trimmed.to_string();
        self.rule_to_recipients_text.clear();
        self.rule_subject_contains.clear();
        self.rule_has_words.clear();
        self.rule_doesnt_have.clear();
        self.rule_has_attachments = false;
        self.rule_larger_than_kb_str.clear();
        self.rule_smaller_than_kb_str.clear();
        self.rule_skip_inbox = false;
        self.rule_move_to_trash = false;
        self.rule_move_enabled = false;
        self.rule_target_folder = FOLDER_ARCHIVE.to_string();
        self.rule_label_ids.clear();
        self.rule_mark_read = false;
        self.rule_star = false;
        self.rule_stop_processing = true;
        self.apply_rule_on_save = false;
        self.rule_preview_result = None;
        self.rules_banner = None;
    }

    pub fn on_account_settings_loaded(&mut self, settings: AccountSettings) {
        if self.account_form_dirty {
            return;
        }
        self.account_id = settings.id;
        self.display_name = settings.display_name;
        self.email = settings.email;
        self.username = settings.username;
        self.password.clear();
        self.pop3_host = settings.pop3_host;
        self.pop3_port_str = if settings.pop3_port == 0 {
            "995".to_string()
        } else {
            settings.pop3_port.to_string()
        };
        self.pop3_tls = settings.pop3_tls;
        self.smtp_host = settings.smtp_host;
        self.smtp_port_str = if settings.smtp_port == 0 {
            "587".to_string()
        } else {
            settings.smtp_port.to_string()
        };
        self.smtp_tls = settings.smtp_tls;
        self.allow_insecure_tls = settings.allow_insecure_tls;
    }

    pub fn on_account_settings_saved(&mut self, settings: AccountSettings) {
        self.account_form_dirty = false;
        self.on_account_settings_loaded(settings);
        self.account_banner = Some(StatusBanner::Info(
            "Account settings saved securely.".to_string(),
        ));
    }

    pub fn on_connection_test_finished(&mut self, result: ConnectionTestResult) {
        self.is_testing_connection = false;
        self.account_banner = None;
        self.connection_result = Some(result);
    }

    pub fn on_rules_loaded(&mut self, rules: &[MailRule]) {
        if let Some(editing_id) = self.editing_rule_id.clone() {
            if let Some(updated) = rules.iter().find(|r| r.id == editing_id) {
                self.load_rule_into_editor(updated);
            } else {
                self.reset_rule_editor(rules);
            }
        } else if !self.has_initialized_rule_selection && !rules.is_empty() {
            self.has_initialized_rule_selection = true;
            let mut sorted: Vec<&MailRule> = rules.iter().collect();
            sorted.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.name.cmp(&b.name)));
            if let Some(first) = sorted.first() {
                self.load_rule_into_editor(first);
            }
        }
    }

    pub fn on_rule_saved(&mut self, rule: &MailRule) {
        self.editing_rule_id = Some(rule.id.clone());
        self.editing_rule_priority = rule.priority;
        self.rules_banner = Some(StatusBanner::Info(format!(
            "Saved rule '{}'",
            rule.name
        )));
    }

    pub fn on_rule_matches_preview(&mut self, total_count: usize, samples: Vec<MessageHeader>) {
        self.rule_preview_result = Some((total_count, samples));
    }

    pub fn has_rule_preview(&self) -> bool {
        self.rule_preview_result.is_some()
    }

    pub fn build_preview_rule(&self) -> Option<MailRule> {
        let sender_list = parse_sender_list(&self.rule_sender_list_text);
        let to_recipients = parse_sender_list(&self.rule_to_recipients_text);
        let subject_contains = opt_trimmed(&self.rule_subject_contains);
        let has_words = parse_sender_list(&self.rule_has_words);
        let doesnt_have = parse_sender_list(&self.rule_doesnt_have);
        let has_attachments = self.rule_has_attachments.then_some(true);
        let larger_than_kb = self.rule_larger_than_kb_str.trim().parse::<u64>().ok().filter(|&v| v > 0);
        let smaller_than_kb = self.rule_smaller_than_kb_str.trim().parse::<u64>().ok().filter(|&v| v > 0);
        if sender_list.is_empty()
            && to_recipients.is_empty()
            && subject_contains.is_none()
            && has_words.is_empty()
            && doesnt_have.is_empty()
            && has_attachments.is_none()
            && larger_than_kb.is_none()
            && smaller_than_kb.is_none()
        {
            return None;
        }
        Some(MailRule {
            id: self.editing_rule_id.clone().unwrap_or_default(),
            name: self.rule_name.trim().to_string(),
            enabled: true,
            priority: self.editing_rule_priority,
            match_mode: self.rule_match_mode,
            conditions: RuleConditions {
                sender_list,
                to_recipients,
                subject_contains,
                has_words,
                doesnt_have,
                has_attachments,
                larger_than_kb,
                smaller_than_kb,
            },
            actions: RuleActions::default(),
            stop_processing: self.rule_stop_processing,
        })
    }

    #[allow(dead_code)]
    pub fn on_signatures_loaded(&mut self, signatures: &[EmailSignature]) {
        if let Some(editing_id) = self.editing_sig_id.clone() {
            if let Some(updated) = signatures.iter().find(|s| s.id == editing_id) {
                self.load_signature_into_editor(updated);
            } else {
                self.reset_signature_editor();
            }
        } else if !self.has_initialized_sig_selection && !signatures.is_empty() {
            self.has_initialized_sig_selection = true;
            if let Some(first) = signatures.first() {
                self.load_signature_into_editor(first);
            }
        }
    }

    #[allow(dead_code)]
    pub fn on_signature_saved(&mut self, sig: &EmailSignature, lang: Lang) {
        self.load_signature_into_editor(sig);
        self.sig_banner = Some(StatusBanner::Info(i18n::signatures_saved_msg(
            lang, &sig.name,
        )));
    }

    pub fn set_signature_image_path(&mut self, path: String) {
        let trimmed = path.trim().to_string();
        self.sig_image_path = (!trimmed.is_empty()).then_some(trimmed);
    }

    fn load_signature_into_editor(&mut self, sig: &EmailSignature) {
        self.editing_sig_id = Some(sig.id.clone());
        self.sig_name = sig.name.clone();
        self.sig_body = sig.body.clone();
        self.sig_layout = sig.layout;
        self.sig_left_column = sig.left_column.clone();
        self.sig_right_column = sig.right_column.clone();
        self.sig_image_path = sig.image_path.clone();
        self.sig_image_width = sig.clamped_image_width();
        self.sig_image_position = sig.image_position;
        self.sig_show_divider = sig.show_divider;
        self.sig_is_default = sig.is_default;
        self.sig_include_on_new = sig.include_on_new;
        self.sig_include_on_reply = sig.include_on_reply;
    }

    fn reset_signature_editor(&mut self) {
        self.has_initialized_sig_selection = true;
        self.editing_sig_id = None;
        self.sig_name.clear();
        self.sig_body.clear();
        self.sig_layout = SignatureLayout::SingleColumn;
        self.sig_left_column.clear();
        self.sig_right_column.clear();
        self.sig_image_path = None;
        self.sig_image_width = 110;
        self.sig_image_position = SignatureImagePosition::Left;
        self.sig_show_divider = true;
        self.sig_is_default = false;
        self.sig_include_on_new = true;
        self.sig_include_on_reply = false;
    }

    pub fn on_rules_run_finished(&mut self, folder: &str, modified_count: usize) {
        self.rules_banner = Some(StatusBanner::Info(format!(
            "Applied rules on '{folder}': {modified_count} messages updated"
        )));
    }

    pub fn on_error(&mut self, msg: &str) {
        self.is_testing_connection = false;
        let banner = StatusBanner::Error(msg.to_string());
        match self.active_tab {
            SettingsTab::Accounts => self.account_banner = Some(banner),
            SettingsTab::MailRules => self.rules_banner = Some(banner),
            SettingsTab::FoldersLabels => self.folders_banner = Some(banner),
            SettingsTab::Signatures => self.sig_banner = Some(banner),
            SettingsTab::General => {}
        }
    }

    fn load_rule_into_editor(&mut self, rule: &MailRule) {
        self.editing_rule_id = Some(rule.id.clone());
        self.editing_rule_priority = rule.priority;
        self.rule_name = rule.name.clone();
        self.rule_enabled = rule.enabled;
        self.rule_match_mode = rule.match_mode;
        self.rule_sender_list_text = rule.conditions.sender_list.join("\n");
        self.rule_to_recipients_text = rule.conditions.to_recipients.join(", ");
        self.rule_subject_contains = rule.conditions.subject_contains.clone().unwrap_or_default();
        self.rule_has_words = rule.conditions.has_words.join(", ");
        self.rule_doesnt_have = rule.conditions.doesnt_have.join(", ");
        self.rule_has_attachments = rule.conditions.has_attachments.unwrap_or(false);
        self.rule_larger_than_kb_str = rule
            .conditions
            .larger_than_kb
            .map(|v| v.to_string())
            .unwrap_or_default();
        self.rule_smaller_than_kb_str = rule
            .conditions
            .smaller_than_kb
            .map(|v| v.to_string())
            .unwrap_or_default();
        self.rule_skip_inbox = rule.actions.skip_inbox;
        self.rule_move_to_trash = rule.actions.move_to_trash;
        self.rule_move_enabled = rule.actions.move_to_folder.is_some();
        self.rule_target_folder = rule
            .actions
            .move_to_folder
            .clone()
            .unwrap_or_else(|| FOLDER_ARCHIVE.to_string());
        self.rule_label_ids = rule.actions.apply_label_ids.clone();
        self.rule_mark_read = rule.actions.mark_read;
        self.rule_star = rule.actions.star;
        self.rule_stop_processing = rule.stop_processing;
        self.rule_preview_result = None;
    }

    fn reset_rule_editor(&mut self, existing_rules: &[MailRule]) {
        self.editing_rule_id = None;
        self.editing_rule_priority = existing_rules
            .iter()
            .map(|r| r.priority)
            .max()
            .unwrap_or(0)
            + 10;
        self.rule_name = "New Rule".to_string();
        self.rule_enabled = true;
        self.rule_match_mode = RuleMatchMode::All;
        self.rule_sender_list_text.clear();
        self.rule_to_recipients_text.clear();
        self.rule_subject_contains.clear();
        self.rule_has_words.clear();
        self.rule_doesnt_have.clear();
        self.rule_has_attachments = false;
        self.rule_larger_than_kb_str.clear();
        self.rule_smaller_than_kb_str.clear();
        self.rule_skip_inbox = false;
        self.rule_move_to_trash = false;
        self.rule_move_enabled = false;
        self.rule_target_folder = FOLDER_ARCHIVE.to_string();
        self.rule_label_ids.clear();
        self.rule_mark_read = false;
        self.rule_star = false;
        self.rule_stop_processing = true;
        self.apply_rule_on_save = false;
        self.rule_preview_result = None;
    }

    fn validate_account_form(&self, is_vi: bool) -> Result<AccountSettings, String> {
        let email = self.email.trim();
        if email.is_empty() || !email.contains('@') {
            return Err(if is_vi {
                "Vui lòng nhập địa chỉ email hợp lệ.".to_string()
            } else {
                "Please enter a valid email address.".to_string()
            });
        }
        let pop3_host = self.pop3_host.trim();
        if pop3_host.is_empty() {
            return Err(if is_vi {
                "Vui lòng nhập máy chủ POP3.".to_string()
            } else {
                "POP3 host is required.".to_string()
            });
        }
        let pop3_port = self
            .pop3_port_str
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| {
                if is_vi {
                    "Cổng POP3 phải từ 1 đến 65535.".to_string()
                } else {
                    "POP3 port must be between 1 and 65535.".to_string()
                }
            })?;

        let smtp_host = self.smtp_host.trim();
        if smtp_host.is_empty() {
            return Err(if is_vi {
                "Vui lòng nhập máy chủ SMTP.".to_string()
            } else {
                "SMTP host is required.".to_string()
            });
        }
        let smtp_port = self
            .smtp_port_str
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| {
                if is_vi {
                    "Cổng SMTP phải từ 1 đến 65535.".to_string()
                } else {
                    "SMTP port must be between 1 and 65535.".to_string()
                }
            })?;

        let username = if self.username.trim().is_empty() {
            email.to_string()
        } else {
            self.username.trim().to_string()
        };

        Ok(AccountSettings {
            id: self.account_id.clone(),
            email: email.to_string(),
            display_name: self.display_name.trim().to_string(),
            username,
            pop3_host: pop3_host.to_string(),
            pop3_port,
            pop3_tls: self.pop3_tls,
            smtp_host: smtp_host.to_string(),
            smtp_port,
            smtp_tls: self.smtp_tls,
            allow_insecure_tls: self.allow_insecure_tls,
        })
    }

    fn build_rule_from_editor(&self, existing_rules: &[MailRule]) -> Result<MailRule, String> {
        let name = self.rule_name.trim();
        if name.is_empty() {
            return Err("Rule name is required.".to_string());
        }
        let sender_list = parse_sender_list(&self.rule_sender_list_text);
        let to_recipients = parse_sender_list(&self.rule_to_recipients_text);
        let subject_contains = opt_trimmed(&self.rule_subject_contains);
        let has_words = parse_sender_list(&self.rule_has_words);
        let doesnt_have = parse_sender_list(&self.rule_doesnt_have);
        let has_attachments = self.rule_has_attachments.then_some(true);
        let larger_than_kb = parse_optional_kb(&self.rule_larger_than_kb_str, "Larger than (KB)")?;
        let smaller_than_kb = parse_optional_kb(&self.rule_smaller_than_kb_str, "Smaller than (KB)")?;

        if sender_list.is_empty()
            && to_recipients.is_empty()
            && subject_contains.is_none()
            && has_words.is_empty()
            && doesnt_have.is_empty()
            && has_attachments.is_none()
            && larger_than_kb.is_none()
            && smaller_than_kb.is_none()
        {
            return Err("Add at least one filter condition.".to_string());
        }

        let id = self.editing_rule_id.clone().unwrap_or_else(new_id);
        let priority = if self.editing_rule_id.is_some() {
            self.editing_rule_priority
        } else {
            existing_rules.iter().map(|r| r.priority).max().unwrap_or(0) + 10
        };

        let move_to_folder = if self.rule_move_enabled && !self.rule_target_folder.trim().is_empty()
        {
            Some(self.rule_target_folder.clone())
        } else {
            None
        };

        Ok(MailRule {
            id,
            name: name.to_string(),
            enabled: self.rule_enabled,
            priority,
            match_mode: self.rule_match_mode,
            conditions: RuleConditions {
                sender_list,
                to_recipients,
                subject_contains,
                has_words,
                doesnt_have,
                has_attachments,
                larger_than_kb,
                smaller_than_kb,
            },
            actions: RuleActions {
                skip_inbox: self.rule_skip_inbox,
                move_to_folder,
                move_to_trash: self.rule_move_to_trash,
                apply_label_ids: self.rule_label_ids.clone(),
                mark_read: self.rule_mark_read,
                star: self.rule_star,
            },
            stop_processing: self.rule_stop_processing,
        })
    }
}

fn opt_trimmed(raw: &str) -> Option<String> {
    let s = raw.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn parse_optional_kb(raw: &str, label: &str) -> Result<Option<u64>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let val = s
        .parse::<u64>()
        .map_err(|_| format!("{label} must be a positive whole number."))?;
    if val == 0 {
        Ok(None)
    } else {
        Ok(Some(val))
    }
}

pub struct SettingsRenderCtx<'a> {
    pub theme: &'a Theme,
    pub is_vi: bool,
    pub folders: &'a [Folder],
    pub labels: &'a [Label],
    pub rules: &'a [MailRule],
    pub signatures: &'a [EmailSignature],
    pub worker: &'a WorkerHandle,
    pub data_dir_display: Option<&'a str>,
}

pub fn parse_sender_list(raw: &str) -> Vec<String> {
    raw.split([',', '\n', '\r'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn render_settings_modal(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) -> SettingsModalAction {
    if !state.is_open {
        return SettingsModalAction::None;
    }

    if ui.key_pressed(Key::Escape) {
        state.close();
        return SettingsModalAction::None;
    }

    let mut action = SettingsModalAction::None;
    let t = ctx.theme;
    let (win_w, win_h) = ui.window_size();
    let modal_w = (win_w - 48.0).clamp(680.0, 940.0);
    let modal_h = (win_h - 48.0).clamp(480.0, 740.0);

    ui.container(
        Style::column()
            .absolute()
            .inset(0.0)
            .bg(t.scrim)
            .center()
            .p(XL),
    )
    .children(|ui| {
        ui.container(
            Style::row()
                .w(modal_w)
                .h(modal_h)
                .bg(t.modal_surface)
                .border(1.0, t.modal_border)
                .rounded(RADIUS_XL)
                .p(1.0)
                .overflow_hidden(),
        )
        .children(|ui| {
            render_left_nav(ui, state, ctx);
            ui.container(Style::column().w(1.0).h_fill().bg(t.glass_border_subtle));
            ui.container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .bg(t.modal_surface)
                    .rounded_r(RADIUS_XL - 1.0)
                    .overflow_hidden(),
            )
            .children(|ui| match state.active_tab {
                SettingsTab::Accounts => {
                    ui.key("settings_tab_accounts", |ui| render_accounts_tab(ui, state, ctx));
                }
                SettingsTab::MailRules => {
                    action = ui.key("settings_tab_rules", |ui| render_rules_tab(ui, state, ctx));
                }
                SettingsTab::FoldersLabels => {
                    ui.key("settings_tab_folders_labels", |ui| {
                        render_folders_labels_tab(ui, state, ctx)
                    });
                }
                SettingsTab::Signatures => {
                    action = ui.key("settings_tab_signatures", |ui| {
                        render_signatures_tab(ui, state, ctx)
                    });
                }
                SettingsTab::General => {
                    ui.key("settings_tab_general", |ui| render_general_tab(ui, state, ctx));
                }
            });
        });
    });

    action
}

fn render_left_nav(ui: &mut Ui, state: &mut SettingsModalState, ctx: &SettingsRenderCtx<'_>) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;
    let icons = soft_icons();

    ui.container(
        Style::column()
            .w(220.0)
            .h_fill()
            .bg(t.modal_sidebar)
            .rounded_l(RADIUS_XL - 1.0)
            .p(LG)
            .justify_between(),
    )
    .children(|ui| {
        ui.column().w_fill().gap(LG).children(|ui| {
            ui.row().w_fill().items_center().gap(SM).px(XS).children(|ui| {
                if let Some(bmp) = &icons.settings {
                    ui.image(bmp).size(20.0, 20.0).alt("Settings");
                } else {
                    ui.icon(IconName::Settings)
                        .size(18.0)
                        .text_color(t.primary);
                }
                ui.text(if is_vi { "Cài đặt" } else { "Settings" })
                    .text_size(TITLE_MD)
                    .font_semibold()
                    .text_color(t.on_surface);
            });

            let nav_items = [
                (
                    SettingsTab::Accounts,
                    icons.inbox.as_ref(),
                    IconName::Mail,
                    if is_vi { "Tài khoản" } else { "Accounts" },
                ),
                (
                    SettingsTab::MailRules,
                    icons.starred.as_ref(),
                    IconName::Filter,
                    if is_vi { "Quy tắc thư" } else { "Mail Rules" },
                ),
                (
                    SettingsTab::FoldersLabels,
                    icons.folder_teal.as_ref(),
                    IconName::Folder,
                    if is_vi {
                        "Thư mục & Nhãn"
                    } else {
                        "Folders & Labels"
                    },
                ),
                (
                    SettingsTab::Signatures,
                    None,
                    IconName::Edit,
                    i18n::settings_signatures_tab(if is_vi { Lang::Vi } else { Lang::En }),
                ),
                (
                    SettingsTab::General,
                    icons.settings.as_ref(),
                    IconName::Settings,
                    if is_vi { "Chung" } else { "General" },
                ),
            ];

            ui.column().w_fill().gap(XS).children(|ui| {
                for (tab, soft_bmp, fallback_icon, label) in nav_items {
                    let active = state.active_tab == tab;
                    let fg = if active {
                        t.on_surface
                    } else {
                        t.on_surface_muted
                    };
                    let icon_fg = if active { t.primary } else { t.on_surface_muted };

                    let ((), resp) = ui
                        .container(
                            Style::row()
                                .w_fill()
                                .h(38.0)
                                .when(active, |s| {
                                    s.bg(t.nav_active_bg)
                                        .border(1.0, t.nav_active_border)
                                })
                                .rounded(RADIUS_LG)
                                .px(MD)
                                .gap(SM)
                                .items_center(),
                        )
                        .hover(|s| {
                            if active {
                                s.bg(t.nav_active_bg)
                            } else {
                                s.bg(t.nav_hover_bg)
                            }
                        })
                        .children_with_response(|ui| {
                            if let Some(bmp) = soft_bmp {
                                ui.image(bmp).size(18.0, 18.0).alt(label);
                            } else {
                                ui.icon(fallback_icon).size(16.0).text_color(icon_fg);
                            }
                            ui.text(label)
                                .text_size(LABEL_MD)
                                .text_color(fg)
                                .when(active, |el| el.font_semibold());
                        });

                    if resp.clicked() {
                        state.active_tab = tab;
                    }
                }
            });
        });

        ui.column().w_fill().gap(SM).children(|ui| {
            ui.container(
                Style::column()
                    .w_fill()
                    .h(1.0)
                    .bg(t.glass_border_subtle),
            );
            ui.row()
                .w_fill()
                .items_center()
                .justify_between()
                .px(XS)
                .children(|ui| {
                    ui.text(concat!("SnapMail v", env!("CARGO_PKG_VERSION")))
                        .text_size(MONO_SM)
                        .text_color(t.on_surface_muted);
                    ui.container(
                        Style::default()
                            .w(7.0)
                            .h(7.0)
                            .rounded(RADIUS_FULL)
                            .bg(t.success_dot),
                    );
                });
        });
    });
}

fn render_close_button(ui: &mut Ui, state: &mut SettingsModalState, t: &Theme, is_vi: bool) {
    let tip = if is_vi {
        "Đóng cài đặt"
    } else {
        "Close settings"
    };
    let mut inner_clicked = false;
    let ((), outer_resp) = ui
        .container(
            Style::default()
                .w(28.0)
                .h(28.0)
                .rounded(RADIUS_FULL)
                .bg(t.glass_pill)
                .border(1.0, t.glass_border_subtle)
                .center(),
        )
        .hover(|s| s.bg(t.nav_hover_bg).border(1.0, t.glass_border))
        .children_with_response(|ui| {
            if ui
                .button("")
                .icon(IconName::Close)
                .icon_only()
                .tooltip(tip)
                .ghost()
                .small()
                .clicked()
            {
                inner_clicked = true;
            }
        });
    if inner_clicked || outer_resp.clicked() {
        state.close();
    }
}

fn render_toggle_pill(ui: &mut Ui<'_>, t: &Theme, label: &str, active: bool) -> bool {
    let bg = if active { t.primary_tint } else { t.glass_pill };
    let border = if active {
        t.card_selected_border
    } else {
        t.glass_border_subtle
    };
    let fg = if active {
        t.on_primary_tint
    } else {
        t.on_surface
    };
    let ((), resp) = ui
        .container(
            Style::row()
                .h(26.0)
                .px(10.0)
                .rounded(RADIUS_FULL)
                .bg(bg)
                .border(1.0, border)
                .center(),
        )
        .hover(|s| s.bg(if active { t.primary_tint } else { t.nav_hover_bg }))
        .children_with_response(|ui| {
            let mut txt = ui.text(label).text_size(11.0).text_color(fg);
            if active {
                txt = txt.font_semibold();
            }
            let _ = txt;
        });
    resp.clicked()
}

fn render_glass_pill_button(
    ui: &mut Ui,
    t: &Theme,
    label: &str,
    icon: Option<IconName>,
    disabled: bool,
) -> bool {
    let fg = if disabled {
        t.on_surface_muted
    } else {
        t.on_surface
    };
    let ((), resp) = ui
        .container(
            Style::row()
                .h(34.0)
                .bg(t.glass_pill)
                .border(1.0, t.glass_border)
                .rounded(RADIUS_LG)
                .px(MD)
                .gap(XS)
                .items_center(),
        )
        .hover(|s| {
            if disabled {
                s.bg(t.glass_pill)
            } else {
                s.bg(t.nav_hover_bg).border(1.0, t.nav_active_border)
            }
        })
        .children_with_response(|ui| {
            if let Some(ic) = icon {
                ui.icon(ic).size(14.0).text_color(fg);
            }
            ui.text(label)
                .text_size(LABEL_MD)
                .font_medium()
                .text_color(fg);
        });
    !disabled && resp.clicked()
}

fn render_control_input(
    ui: &mut Ui,
    t: &Theme,
    value: &mut String,
    placeholder: &str,
    mono: bool,
    is_password: bool,
) {
    ui.container(
        Style::row()
            .w_fill()
            .h(CONTROL_H)
            .bg(t.glass_search)
            .border(1.0, t.glass_border_subtle)
            .rounded(RADIUS_MD)
            .px(10.0)
            .items_center(),
    )
    .children(|ui| {
        let mut inp = ui
            .text_input(value)
            .unframed()
            .small()
            .w_fill()
            .placeholder(placeholder);
        if mono {
            inp = inp.mono();
        }
        if is_password {
            let _ = inp.password();
        }
    });
}

fn render_indigo_cta_button(
    ui: &mut Ui,
    t: &Theme,
    label: &str,
    icon: Option<IconName>,
) -> bool {
    render_indigo_cta_button_w(ui, t, label, icon, None)
}

fn render_indigo_cta_button_w(
    ui: &mut Ui,
    t: &Theme,
    label: &str,
    icon: Option<IconName>,
    fixed_w: Option<f32>,
) -> bool {
    let mut style = Style::row()
        .h(CONTROL_H)
        .bg(t.compose_btn_bg)
        .rounded(RADIUS_LG)
        .px(MD)
        .gap(XS)
        .items_center()
        .justify_center();
    if let Some(w) = fixed_w {
        style = style.w(w);
    }
    let ((), resp) = ui
        .container(style)
        .hover(|s| s.bg(t.compose_btn_hover))
        .children_with_response(|ui| {
            if let Some(ic) = icon {
                ui.icon(ic).size(14.0).text_color(t.on_primary);
            }
            ui.text(label)
                .text_size(LABEL_MD)
                .font_semibold()
                .text_color(t.on_primary);
        });
    resp.clicked()
}

fn render_status_banner(ui: &mut Ui, t: &Theme, banner: &StatusBanner) {
    let (bg, border, fg, dot_color, icon) = match banner {
        StatusBanner::Info(_) => {
            let bg = t.modal_card_bg.mix(t.success_dot, if t.is_dark { 0.14 } else { 0.08 });
            let border = t.success_dot.mix(t.glass_border, 0.45);
            let fg = if t.is_dark {
                Color::hex(0xA7F3D0)
            } else {
                Color::hex(0x065F46)
            };
            (bg, border, fg, t.success_dot, IconName::Check)
        }
        StatusBanner::Error(_) => {
            let bg = t.modal_card_bg.mix(t.danger_text, if t.is_dark { 0.16 } else { 0.08 });
            let border = t.danger_text.mix(t.glass_border, 0.45);
            (bg, border, t.danger_text, t.danger_text, IconName::Alert)
        }
    };
    let text = match banner {
        StatusBanner::Info(s) | StatusBanner::Error(s) => s.as_str(),
    };

    ui.container(
        Style::row()
            .w_fill()
            .bg(bg)
            .border(1.0, border)
            .rounded(RADIUS_LG)
            .px(MD)
            .py(SM)
            .gap(SM)
            .items_center(),
    )
    .children(|ui| {
        ui.container(
            Style::default()
                .w(8.0)
                .h(8.0)
                .rounded(RADIUS_FULL)
                .bg(dot_color),
        );
        ui.icon(icon).size(14.0).text_color(fg);
        ui.text(text).text_size(LABEL_SM).text_color(fg);
    });
}

fn render_tls_segmented_pills(
    ui: &mut Ui,
    t: &Theme,
    current: &mut TlsMode,
    options: &[(TlsMode, &str)],
) {
    ui.container(
        Style::row()
            .w_fill()
            .h(CONTROL_H)
            .bg(t.modal_sidebar)
            .border(1.0, t.glass_border_subtle)
            .rounded(RADIUS_MD)
            .p(3.0)
            .gap(2.0)
            .items_center(),
    )
    .children(|ui| {
        for &(mode, label) in options {
            let active = *current == mode;
            let fg = if active {
                t.on_surface
            } else {
                t.on_surface_muted
            };
            let ((), resp) = ui
                .container(
                    Style::row()
                        .w_fill()
                        .h(28.0)
                        .when(active, |s| {
                            s.bg(t.nav_active_bg)
                                .border(1.0, t.nav_active_border)
                        })
                        .rounded(RADIUS_DEFAULT)
                        .px(SM)
                        .center(),
                )
                .hover(|s| {
                    if active {
                        s.bg(t.nav_active_bg)
                    } else {
                        s.bg(t.nav_hover_bg)
                    }
                })
                .children_with_response(|ui| {
                    ui.text(label)
                        .text_size(LABEL_SM)
                        .text_color(fg)
                        .when(active, |el| el.font_semibold());
                });
            if resp.clicked() {
                *current = mode;
            }
        }
    });
}

fn render_accounts_tab(ui: &mut Ui, state: &mut SettingsModalState, ctx: &SettingsRenderCtx<'_>) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;
    let prev_snapshot = (
        state.display_name.clone(),
        state.email.clone(),
        state.username.clone(),
        state.password.clone(),
        state.pop3_host.clone(),
        state.pop3_port_str.clone(),
        state.pop3_tls,
        state.smtp_host.clone(),
        state.smtp_port_str.clone(),
        state.smtp_tls,
        state.allow_insecure_tls,
    );

    // Top Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(MD)
            .items_center()
            .justify_between()
            .gap(MD),
    )
    .children(|ui| {
        ui.column().gap(2.0).children(|ui| {
            ui.text(if is_vi {
                "Tài khoản Email"
            } else {
                "Email Account"
            })
            .text_size(HEADLINE_LG)
            .font_semibold()
            .text_color(t.on_surface);

            ui.text(if is_vi {
                "Cấu hình máy chủ POP3/SMTP và thông tin đăng nhập"
            } else {
                "Configure POP3/SMTP servers and credentials"
            })
            .text_size(BODY_SM)
            .text_color(t.on_surface_muted);
        });

        render_close_button(ui, state, t, is_vi);
    });

    ui.container(
        Style::column()
            .w_fill()
            .h(1.0)
            .bg(t.glass_border_subtle),
    );

    // Scrollable Form Content
    ui.scroll()
        .w_fill()
        .h_fill()
        .scrollbar(Scrollbar::Hover)
        .children(|ui| {
            ui.column().w_fill().p(XL).gap(MD).children(|ui| {
                // Status Banner
                if let Some(banner) = &state.account_banner {
                    render_status_banner(ui, t, banner);
                }

                // Card 1: Identity
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(14.0)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(SM)
                        .children(|ui| {
                            ui.text(if is_vi { "Danh tính" } else { "Identity" })
                                .text_size(TITLE_SM)
                                .font_semibold()
                                .text_color(t.on_surface);

                            ui.container(
                                Style::row()
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border_subtle)
                                    .rounded(RADIUS_FULL)
                                    .px(SM)
                                    .py(2.0)
                                    .gap(XS)
                                    .items_center(),
                            )
                            .children(|ui| {
                                ui.container(
                                    Style::default()
                                        .w(6.0)
                                        .h(6.0)
                                        .rounded(RADIUS_FULL)
                                        .bg(t.success_dot),
                                );
                                ui.text(if is_vi {
                                    "Lưu trong Windows Keyring"
                                } else {
                                    "Stored in Windows Keyring"
                                })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            });
                        });

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi { "Tên hiển thị" } else { "Display Name" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("acc_display_name", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.display_name,
                                    "Ngoc Nguyen",
                                    false,
                                    false,
                                );
                            });
                        });

                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi {
                                "Địa chỉ Email"
                            } else {
                                "Email Address"
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);
                            ui.key("acc_email", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.email,
                                    "name@company.com",
                                    true,
                                    false,
                                );
                            });
                        });
                    });

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi {
                                "Tên đăng nhập"
                            } else {
                                "Username"
                            })
                            .text_size(LABEL_SM)
                            .text_color(t.on_surface_muted);
                            ui.key("acc_username", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.username,
                                    "name@company.com",
                                    true,
                                    false,
                                );
                            });
                        });

                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi { "Mật khẩu" } else { "Password" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);

                            ui.row().w_fill().items_center().gap(XS).children(|ui| {
                                ui.key("acc_password", |ui| {
                                    render_control_input(
                                        ui,
                                        t,
                                        &mut state.password,
                                        if is_vi {
                                            "Để trống để giữ nguyên"
                                        } else {
                                            "Leave blank to keep existing"
                                        },
                                        true,
                                        !state.show_password,
                                    );
                                });

                                let eye_icon = if state.show_password {
                                    IconName::EyeOff
                                } else {
                                    IconName::Eye
                                };
                                let ((), eye_resp) = ui
                                    .container(
                                        Style::default()
                                            .w(CONTROL_H)
                                            .h(CONTROL_H)
                                            .rounded(RADIUS_MD)
                                            .bg(t.glass_pill)
                                            .border(1.0, t.glass_border_subtle)
                                            .center(),
                                    )
                                    .hover(|s| s.bg(t.nav_hover_bg))
                                    .children_with_response(|ui| {
                                        ui.icon(eye_icon)
                                            .size(14.0)
                                            .text_color(t.on_surface_muted);
                                    });
                                if eye_resp.clicked() {
                                    state.show_password = !state.show_password;
                                }
                            });
                        });
                    });
                });

                // Card 2: Incoming Mail (POP3)
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(14.0)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(SM)
                        .children(|ui| {
                            ui.text(if is_vi {
                                "Thư đến (POP3)"
                            } else {
                                "Incoming Mail (POP3)"
                            })
                            .text_size(TITLE_SM)
                            .font_semibold()
                            .text_color(t.on_surface);

                            ui.row().items_center().gap(XS).children(|ui| {
                                ui.container(
                                    Style::default()
                                        .w(6.0)
                                        .h(6.0)
                                        .rounded(RADIUS_FULL)
                                        .bg(t.success_dot),
                                );
                                ui.text(if is_vi {
                                    "Chỉ đọc · Không xóa thư trên máy chủ"
                                } else {
                                    "Read-only · Never deletes server mail"
                                })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            });
                        });

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi { "Máy chủ" } else { "Host" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("pop3_host", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.pop3_host,
                                    "mail.company.com",
                                    true,
                                    false,
                                );
                            });
                        });

                        ui.column().w(84.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Cổng" } else { "Port" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            let prev_pop3_port = state.pop3_port_str.clone();
                            ui.key("pop3_port", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.pop3_port_str,
                                    "995",
                                    true,
                                    false,
                                );
                            });
                            if state.pop3_port_str != prev_pop3_port {
                                match state.pop3_port_str.trim() {
                                    "110" if state.pop3_tls == TlsMode::ImplicitTls => {
                                        state.pop3_tls = TlsMode::StartTls;
                                    }
                                    "995" if state.pop3_tls == TlsMode::StartTls => {
                                        state.pop3_tls = TlsMode::ImplicitTls;
                                    }
                                    _ => {}
                                }
                            }
                        });

                        ui.column().w(260.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Bảo mật TLS" } else { "TLS Mode" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            let pop3_options = [
                                (TlsMode::StartTls, "STLS"),
                                (TlsMode::ImplicitTls, "POP3S"),
                                (TlsMode::LegacyTls, "Legacy TLS"),
                            ];
                            let prev_pop3_tls = state.pop3_tls;
                            render_tls_segmented_pills(ui, t, &mut state.pop3_tls, &pop3_options);
                            if state.pop3_tls != prev_pop3_tls {
                                match state.pop3_tls {
                                    TlsMode::StartTls if state.pop3_port_str.trim() == "995" => {
                                        state.pop3_port_str = "110".to_string();
                                    }
                                    TlsMode::ImplicitTls if state.pop3_port_str.trim() == "110" => {
                                        state.pop3_port_str = "995".to_string();
                                    }
                                    _ => {}
                                }
                            }
                        });
                    });
                });

                // Card 3: Outgoing Mail (SMTP)
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(14.0)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.text(if is_vi {
                        "Thư đi (SMTP)"
                    } else {
                        "Outgoing Mail (SMTP)"
                    })
                    .text_size(TITLE_SM)
                    .font_semibold()
                    .text_color(t.on_surface);

                    ui.row().w_fill().gap(MD).children(|ui| {
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.text(if is_vi { "Máy chủ" } else { "Host" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.key("smtp_host", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.smtp_host,
                                    "mail.company.com",
                                    true,
                                    false,
                                );
                            });
                        });

                        ui.column().w(84.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Cổng" } else { "Port" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            let prev_smtp_port = state.smtp_port_str.clone();
                            ui.key("smtp_port", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.smtp_port_str,
                                    "587",
                                    true,
                                    false,
                                );
                            });
                            if state.smtp_port_str != prev_smtp_port {
                                match state.smtp_port_str.trim() {
                                    "25" | "587" if state.smtp_tls == TlsMode::ImplicitTls => {
                                        state.smtp_tls = TlsMode::StartTls;
                                    }
                                    "465" if state.smtp_tls == TlsMode::StartTls => {
                                        state.smtp_tls = TlsMode::ImplicitTls;
                                    }
                                    _ => {}
                                }
                            }
                        });

                        ui.column().w(260.0).gap(XS).children(|ui| {
                            ui.text(if is_vi { "Bảo mật TLS" } else { "TLS Mode" })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            let smtp_options = [
                                (TlsMode::StartTls, "STARTTLS"),
                                (TlsMode::ImplicitTls, "SMTPS"),
                                (TlsMode::LegacyTls, "Legacy TLS"),
                            ];
                            let prev_smtp_tls = state.smtp_tls;
                            render_tls_segmented_pills(ui, t, &mut state.smtp_tls, &smtp_options);
                            if state.smtp_tls != prev_smtp_tls {
                                match state.smtp_tls {
                                    TlsMode::StartTls if state.smtp_port_str.trim() == "465" => {
                                        state.smtp_port_str = "587".to_string();
                                    }
                                    TlsMode::ImplicitTls
                                        if matches!(
                                            state.smtp_port_str.trim(),
                                            "25" | "587"
                                        ) =>
                                    {
                                        state.smtp_port_str = "465".to_string();
                                    }
                                    _ => {}
                                }
                            }
                        });
                    });
                });

                // Card 4: Security & Diagnostics
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(14.0)
                        .gap(SM),
                )
                .children(|ui| {
                    ui.text(if is_vi {
                        "Bảo mật & Chẩn đoán"
                    } else {
                        "Security & Diagnostics"
                    })
                    .text_size(TITLE_SM)
                    .font_semibold()
                    .text_color(t.on_surface);

                    ui.checkbox(
                        &mut state.allow_insecure_tls,
                        if is_vi {
                            "Cho phép chứng chỉ TLS tự ký / nội bộ (Không an toàn)"
                        } else {
                            "Allow self-signed / corporate TLS certificates (Insecure opt-in)"
                        },
                    );
                    let warn_fg = if t.is_dark {
                        Color::hex(0xFBBF24)
                    } else {
                        Color::hex(0x92400E)
                    };
                    ui.text(if is_vi {
                        "Chỉ bật tùy chọn này cho máy chủ nội bộ sử dụng chứng chỉ riêng."
                    } else {
                        "Only enable this for internal corporate mail relays using private root CAs."
                    })
                    .text_size(LABEL_SM)
                    .text_color(warn_fg);

                    if let Some(res) = &state.connection_result {
                        render_connection_test_banner(ui, t, res);
                    }
                });
            });
        });

    // Footer Actions
    ui.container(Style::column().w_fill().bg(t.modal_sidebar))
        .children(|ui| {
            ui.container(
                Style::column()
                    .w_fill()
                    .h(1.0)
                    .bg(t.glass_border_subtle),
            );
            ui.row()
                .w_fill()
                .h(54.0)
                .px(XL)
                .items_center()
                .justify_end()
                .gap(SM)
                .children(|ui| {
                    let test_label = if state.is_testing_connection {
                        if is_vi {
                            "Đang kiểm tra..."
                        } else {
                            "Testing..."
                        }
                    } else if is_vi {
                        "Kiểm tra kết nối"
                    } else {
                        "Test Connection"
                    };
                    if render_glass_pill_button(
                        ui,
                        t,
                        test_label,
                        Some(IconName::Refresh),
                        state.is_testing_connection,
                    ) {
                        match state.validate_account_form(is_vi) {
                            Ok(settings) => {
                                state.is_testing_connection = true;
                                state.account_banner = None;
                                let pass = if state.password.is_empty() {
                                    None
                                } else {
                                    Some(state.password.clone())
                                };
                                ctx.worker.send(AppCommand::TestAccountConnection {
                                    settings,
                                    pop3_password: pass.clone(),
                                    smtp_password: pass,
                                });
                            }
                            Err(msg) => {
                                state.account_banner = Some(StatusBanner::Error(msg));
                            }
                        }
                    }

                    let save_label = if is_vi {
                        "Lưu cài đặt"
                    } else {
                        "Save Settings"
                    };
                    if render_indigo_cta_button(ui, t, save_label, Some(IconName::Check)) {
                        match state.validate_account_form(is_vi) {
                            Ok(settings) => {
                                state.account_banner = None;
                                let pass = if state.password.is_empty() {
                                    None
                                } else {
                                    Some(state.password.clone())
                                };
                                ctx.worker.send(AppCommand::SaveAccountSettings {
                                    settings,
                                    pop3_password: pass.clone(),
                                    smtp_password: pass,
                                });
                            }
                            Err(msg) => {
                                state.account_banner = Some(StatusBanner::Error(msg));
                            }
                        }
                    }
                });
        });

    let curr_snapshot = (
        state.display_name.clone(),
        state.email.clone(),
        state.username.clone(),
        state.password.clone(),
        state.pop3_host.clone(),
        state.pop3_port_str.clone(),
        state.pop3_tls,
        state.smtp_host.clone(),
        state.smtp_port_str.clone(),
        state.smtp_tls,
        state.allow_insecure_tls,
    );
    if curr_snapshot != prev_snapshot {
        state.account_form_dirty = true;
    }
}

fn render_connection_test_banner(ui: &mut Ui, t: &Theme, res: &ConnectionTestResult) {
    let all_ok = res.pop3_ok && res.smtp_ok;
    let accent = if all_ok { t.success_dot } else { t.danger_text };
    let bg = t
        .modal_card_bg
        .mix(accent, if t.is_dark { 0.14 } else { 0.08 });
    let border = accent.mix(t.glass_border, 0.45);

    ui.container(
        Style::column()
            .w_fill()
            .bg(bg)
            .border(1.0, border)
            .rounded(RADIUS_LG)
            .px(MD)
            .py(SM)
            .gap(XS),
    )
    .children(|ui| {
        render_protocol_status_line(ui, t, "POP3", res.pop3_ok, &res.pop3_message);
        render_protocol_status_line(ui, t, "SMTP", res.smtp_ok, &res.smtp_message);
    });
}

fn render_protocol_status_line(ui: &mut Ui, t: &Theme, proto: &str, ok: bool, msg: &str) {
    let dot_color = if ok { t.success_dot } else { t.danger_text };
    let fg = if ok {
        if t.is_dark {
            Color::hex(0xA7F3D0)
        } else {
            Color::hex(0x065F46)
        }
    } else {
        t.danger_text
    };
    let status = if ok { "OK" } else { "Failed" };

    ui.row().w_fill().items_center().gap(SM).children(|ui| {
        ui.container(
            Style::default()
                .w(7.0)
                .h(7.0)
                .rounded(RADIUS_FULL)
                .bg(dot_color),
        );
        ui.text(format!("{proto} {status}: {msg}"))
            .text_size(LABEL_SM)
            .text_color(fg)
            .truncate();
    });
}

fn render_rules_tab(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) -> SettingsModalAction {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    // Top Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(MD)
            .items_center()
            .justify_between()
            .gap(MD),
    )
    .children(|ui| {
        ui.column().gap(2.0).children(|ui| {
            ui.text(if is_vi {
                "Quy tắc thư đến"
            } else {
                "Incoming Mail Rules"
            })
            .text_size(HEADLINE_LG)
            .font_semibold()
            .text_color(t.on_surface);

            ui.text(if is_vi {
                "Tự động phân loại thư đến vào thư mục và nhãn."
            } else {
                "Automatically organize incoming emails into folders and labels."
            })
            .text_size(BODY_SM)
            .text_color(t.on_surface_muted);
        });

        ui.row().items_center().gap(SM).children(|ui| {
            let run_label = if is_vi {
                "Chạy trên Inbox"
            } else {
                "Run on Inbox"
            };
            if render_glass_pill_button(ui, t, run_label, Some(IconName::Play), false) {
                ctx.worker
                    .send(AppCommand::RunRulesOnFolder(FOLDER_INBOX.to_string()));
            }

            let new_label = if is_vi {
                "Quy tắc mới"
            } else {
                "New Rule"
            };
            if render_indigo_cta_button(ui, t, new_label, Some(IconName::Plus)) {
                state.reset_rule_editor(ctx.rules);
                state.rules_banner = None;
            }

            render_close_button(ui, state, t, is_vi);
        });
    });

    ui.container(
        Style::column()
            .w_fill()
            .h(1.0)
            .bg(t.glass_border_subtle),
    );

    if let Some(banner) = &state.rules_banner {
        ui.container(Style::column().w_fill().px(LG).pt(SM))
            .children(|ui| {
                render_status_banner(ui, t, banner);
            });
    }

    // 2-Column Split: Left Rules List (264px) + Right Rule Editor
    let mut action = SettingsModalAction::None;
    ui.row().w_fill().h_fill().children(|ui| {
        action = render_rules_list_column(ui, state, ctx);
        ui.container(
            Style::column()
                .w(1.0)
                .h_fill()
                .bg(t.glass_border_subtle),
        );
        let editor_action = render_rule_editor_column(ui, state, ctx);
        if editor_action != SettingsModalAction::None {
            action = editor_action;
        }
    });
    action
}

fn render_rules_list_column(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) -> SettingsModalAction {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;
    let mut action = SettingsModalAction::None;

    let mut sorted_rules: Vec<MailRule> = ctx.rules.to_vec();
    sorted_rules.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.name.cmp(&b.name)));

    ui.container(Style::column().w(240.0).h_fill().bg(t.modal_sidebar))
        .children(|ui| {
            ui.container(
                Style::row()
                    .w_fill()
                    .px(MD)
                    .py(SM)
                    .items_center()
                    .justify_between(),
            )
            .children(|ui| {
                ui.text(if is_vi {
                    "THỨ TỰ ƯU TIÊN"
                } else {
                    "PRIORITY ORDER"
                })
                .text_size(LABEL_SM)
                .font_semibold()
                .text_color(t.on_surface_muted);

                ui.container(
                    Style::row()
                        .bg(t.glass_pill)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_FULL)
                        .px(SM)
                        .py(2.0),
                )
                .children(|ui| {
                    ui.text(format!("{}", sorted_rules.len()))
                        .text_size(MONO_SM)
                        .text_color(t.on_surface_muted);
                });
            });

            ui.container(
                Style::column()
                    .w_fill()
                    .h(1.0)
                    .bg(t.glass_border_subtle),
            );

            ui.scroll()
                .w_fill()
                .h_fill()
                .scrollbar(Scrollbar::Hover)
                .children(|ui| {
                    if sorted_rules.is_empty() {
                        ui.column().w_fill().p(LG).gap(XS).children(|ui| {
                            ui.text(if is_vi {
                                "Chưa có quy tắc nào."
                            } else {
                                "No mail rules yet."
                            })
                            .text_size(BODY_SM)
                            .text_color(t.on_surface_muted);
                        });
                        return;
                    }

                    ui.column().w_fill().p(SM).pr(12.0).gap(SM).children(|ui| {
                        for idx in 0..sorted_rules.len() {
                            let rule = &sorted_rules[idx];
                            let selected =
                                state.editing_rule_id.as_deref() == Some(rule.id.as_str());
                            let card_bg = if selected {
                                t.card_selected_bg
                            } else {
                                t.card_idle_bg
                            };
                            let card_border = if selected {
                                t.card_selected_border
                            } else {
                                t.card_idle_border
                            };
                            let title_fg = if !rule.enabled {
                                t.on_surface_muted
                            } else {
                                t.on_surface
                            };
                            let dot_color = if rule.enabled {
                                t.success_dot
                            } else {
                                t.outline_strong
                            };

                            let mut move_up = false;
                            let mut move_down = false;
                            let mut toggle_enabled = false;

                            let ((), row_resp) = ui
                                .container(
                                    Style::column()
                                        .w_fill()
                                        .bg(card_bg)
                                        .border(1.0, card_border)
                                        .rounded(RADIUS_LG)
                                        .p(MD)
                                        .gap(XS),
                                )
                                .hover(|s| {
                                    if selected {
                                        s.bg(t.card_selected_bg)
                                    } else {
                                        s.bg(t.card_hover_bg)
                                    }
                                })
                                .children_with_response(|ui| {
                                    ui.row()
                                        .w_fill()
                                        .items_center()
                                        .justify_between()
                                        .gap(XS)
                                        .children(|ui| {
                                            ui.row()
                                                .items_center()
                                                .gap(XS)
                                                .children(|ui| {
                                                    ui.container(
                                                        Style::default()
                                                            .w(7.0)
                                                            .h(7.0)
                                                            .rounded(RADIUS_FULL)
                                                            .bg(dot_color),
                                                    );
                                                    ui.container(
                                                        Style::row()
                                                            .bg(t.glass_pill)
                                                            .border(1.0, t.glass_border_subtle)
                                                            .rounded(RADIUS_SM)
                                                            .px(XS)
                                                            .py(1.0),
                                                    )
                                                    .children(|ui| {
                                                        ui.text(format!("#{}", idx + 1))
                                                            .text_size(MONO_SM)
                                                            .text_color(t.on_surface_muted);
                                                    });
                                                    ui.text(&rule.name)
                                                        .text_size(TITLE_SM)
                                                        .font_semibold()
                                                        .text_color(title_fg)
                                                        .truncate();
                                                });

                                            ui.row().items_center().gap(2.0).children(|ui| {
                                                ui.key(("rule_up", &rule.id), |ui| {
                                                    if ui
                                                        .button("")
                                                        .icon(IconName::ChevronUp)
                                                        .icon_only()
                                                        .tooltip(if is_vi {
                                                            "Đưa lên"
                                                        } else {
                                                            "Move rule up"
                                                        })
                                                        .ghost()
                                                        .small()
                                                        .disabled(idx == 0)
                                                        .clicked()
                                                    {
                                                        move_up = true;
                                                    }
                                                });
                                                ui.key(("rule_down", &rule.id), |ui| {
                                                    if ui
                                                        .button("")
                                                        .icon(IconName::ChevronDown)
                                                        .icon_only()
                                                        .tooltip(if is_vi {
                                                            "Đưa xuống"
                                                        } else {
                                                            "Move rule down"
                                                        })
                                                        .ghost()
                                                        .small()
                                                        .disabled(idx + 1 >= sorted_rules.len())
                                                        .clicked()
                                                    {
                                                        move_down = true;
                                                    }
                                                });
                                                ui.key(("rule_toggle", &rule.id), |ui| {
                                                    let mut enabled_val = rule.enabled;
                                                    if ui.switch(&mut enabled_val, "").changed() {
                                                        toggle_enabled = true;
                                                    }
                                                });
                                            });
                                        });

                                    let summary =
                                        format_rule_summary(rule, ctx.folders, ctx.labels, is_vi);
                                    ui.text(summary)
                                        .text_size(BODY_SM)
                                        .text_color(t.on_surface_muted)
                                        .truncate();
                                });

                            if toggle_enabled {
                                let mut updated = rule.clone();
                                updated.enabled = !updated.enabled;
                                ctx.worker.send(AppCommand::SaveRule(updated));
                            } else if move_up && idx > 0 {
                                action = SettingsModalAction::ReorderRules(reordered_rule_ids(
                                    &sorted_rules,
                                    idx,
                                    idx - 1,
                                ));
                            } else if move_down && idx + 1 < sorted_rules.len() {
                                action = SettingsModalAction::ReorderRules(reordered_rule_ids(
                                    &sorted_rules,
                                    idx,
                                    idx + 1,
                                ));
                            } else if row_resp.clicked() {
                                state.load_rule_into_editor(rule);
                                state.rules_banner = None;
                            }
                        }
                    });
                });
        });

    action
}

fn reordered_rule_ids(sorted_rules: &[MailRule], idx_a: usize, idx_b: usize) -> Vec<String> {
    let mut ids: Vec<String> = sorted_rules.iter().map(|r| r.id.clone()).collect();
    ids.swap(idx_a, idx_b);
    ids
}

fn format_rule_summary(rule: &MailRule, folders: &[Folder], labels: &[Label], is_vi: bool) -> String {
    let mut cond_parts = Vec::new();
    if !rule.conditions.sender_list.is_empty() {
        cond_parts.push(format!("From: {}", rule.conditions.sender_list[0]));
    }
    if !rule.conditions.to_recipients.is_empty() {
        cond_parts.push(format!("To: {}", rule.conditions.to_recipients[0]));
    }
    if let Some(subj) = &rule.conditions.subject_contains {
        if !subj.trim().is_empty() {
            cond_parts.push(format!("Subject: {}", subj.trim()));
        }
    }
    if !rule.conditions.has_words.is_empty() {
        cond_parts.push(format!("Words: {}", rule.conditions.has_words.join(", ")));
    }
    if !rule.conditions.doesnt_have.is_empty() {
        cond_parts.push(format!("-{}", rule.conditions.doesnt_have.join(", ")));
    }
    if rule.conditions.has_attachments == Some(true) {
        cond_parts.push(if is_vi {
            "Đính kèm".to_string()
        } else {
            "Attach".to_string()
        });
    }
    if let Some(kb) = rule.conditions.larger_than_kb {
        cond_parts.push(format!(">{kb}KB"));
    }
    if let Some(kb) = rule.conditions.smaller_than_kb {
        cond_parts.push(format!("<{kb}KB"));
    }
    let cond_str = if cond_parts.is_empty() {
        "Any mail".to_string()
    } else {
        cond_parts.join(" · ")
    };

    let mut act_parts = Vec::new();
    if rule.actions.move_to_trash {
        act_parts.push("Trash".to_string());
    } else if let Some(folder_slug) = &rule.actions.move_to_folder {
        let folder_name = folders
            .iter()
            .find(|f| f.slug == *folder_slug || f.id == *folder_slug)
            .map(|f| f.name.as_str())
            .unwrap_or(folder_slug.as_str());
        act_parts.push(format!("Move '{folder_name}'"));
    } else if rule.actions.skip_inbox {
        act_parts.push("Archive".to_string());
    }
    if !rule.actions.apply_label_ids.is_empty() {
        let count = rule.actions.apply_label_ids.len();
        if count == 1 {
            let lbl = labels
                .iter()
                .find(|l| l.id == rule.actions.apply_label_ids[0])
                .map(|l| l.name.as_str())
                .unwrap_or("1 label");
            act_parts.push(format!("Label '{lbl}'"));
        } else {
            act_parts.push(format!("+{count} labels"));
        }
    }
    if rule.actions.mark_read {
        act_parts.push("Read".to_string());
    }
    if rule.actions.star {
        act_parts.push("Star".to_string());
    }

    if act_parts.is_empty() {
        cond_str
    } else {
        format!("{cond_str} → {}", act_parts.join(" + "))
    }
}

fn render_rule_editor_column(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) -> SettingsModalAction {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;
    let lang = if is_vi { Lang::Vi } else { Lang::En };
    let icons = soft_icons();
    let mut action = SettingsModalAction::None;
    let editor_key = state
        .editing_rule_id
        .clone()
        .unwrap_or_else(|| "__new_rule__".to_string());

    ui.container(
        Style::column()
            .w_fill()
            .min_w(0.0)
            .h_fill()
            .bg(t.modal_surface)
            .justify_between(),
    )
    .children(|ui| {
        ui.scroll()
            .w_fill()
            .h_fill()
            .scrollbar(Scrollbar::Hover)
            .children(|ui| {
                ui.key(("rule_editor_body", &editor_key), |ui| {
                    ui.column().w_fill().p(MD).pr(16.0).gap(SM).children(|ui| {
                        // Rule Name + Enable Toggle + Delete Card
                        ui.container(
                            Style::row()
                                .w_fill()
                                .bg(t.modal_card_bg)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_LG)
                                .p(12.0)
                                .items_center()
                                .justify_between()
                                .gap(MD),
                        )
                        .children(|ui| {
                            ui.key("rule_name_input", |ui| {
                                render_control_input(
                                    ui,
                                    t,
                                    &mut state.rule_name,
                                    if is_vi {
                                        "Tên quy tắc..."
                                    } else {
                                        "Rule name..."
                                    },
                                    false,
                                    false,
                                );
                            });

                            ui.row().items_center().gap(SM).children(|ui| {
                                ui.switch(
                                    &mut state.rule_enabled,
                                    if is_vi { "Bật" } else { "Enabled" },
                                );

                                let del_disabled = state.editing_rule_id.is_none();
                                let ((), del_resp) = ui
                                    .container(
                                        Style::default()
                                            .w(CONTROL_H)
                                            .h(CONTROL_H)
                                            .rounded(RADIUS_MD)
                                            .bg(t.glass_pill)
                                            .border(1.0, t.glass_border_subtle)
                                            .center(),
                                    )
                                    .hover(|s| {
                                        if del_disabled {
                                            s.bg(t.glass_pill)
                                        } else {
                                            s.bg(t.danger_hover_bg)
                                        }
                                    })
                                    .children_with_response(|ui| {
                                        ui.icon(IconName::Trash)
                                            .size(14.0)
                                            .text_color(if del_disabled {
                                                t.on_surface_muted
                                            } else {
                                                t.danger_text
                                            });
                                    });
                                if del_resp.clicked() && !del_disabled {
                                    if let Some(id) = state.editing_rule_id.take() {
                                        ctx.worker.send(AppCommand::DeleteRule(id));
                                        state.reset_rule_editor(ctx.rules);
                                    }
                                }
                            });
                        });

                        // Gmail-Style Filter Criteria Glass Card
                        ui.container(
                            Style::column()
                                .w_fill()
                                .bg(t.modal_card_bg)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_LG)
                                .p(12.0)
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(SM)
                                .children(|ui| {
                                    ui.text(i18n::rules_criteria_heading(lang))
                                        .text_size(LABEL_SM)
                                        .font_semibold()
                                        .text_color(t.on_surface_muted);

                                    ui.row().items_center().gap(XS).children(|ui| {
                                        if render_toggle_pill(
                                            ui,
                                            t,
                                            i18n::rules_match_all_label(lang),
                                            state.rule_match_mode == RuleMatchMode::All,
                                        ) {
                                            state.rule_match_mode = RuleMatchMode::All;
                                        }
                                        if render_toggle_pill(
                                            ui,
                                            t,
                                            i18n::rules_match_any_label(lang),
                                            state.rule_match_mode == RuleMatchMode::Any,
                                        ) {
                                            state.rule_match_mode = RuleMatchMode::Any;
                                        }
                                    });
                                });

                            // From + To/Cc side-by-side
                            ui.row().w_fill().gap(SM).items_start().children(|ui| {
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::rules_from_label(lang))
                                        .text_size(11.0)
                                        .font_semibold()
                                        .text_color(t.on_surface_muted);
                                    ui.key("rule_sender_input", |ui| {
                                        render_control_input(
                                            ui,
                                            t,
                                            &mut state.rule_sender_list_text,
                                            i18n::rules_from_placeholder(lang),
                                            false,
                                            false,
                                        );
                                    });
                                });
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::rules_to_label(lang))
                                        .text_size(11.0)
                                        .font_semibold()
                                        .text_color(t.on_surface_muted);
                                    ui.key("rule_to_input", |ui| {
                                        render_control_input(
                                            ui,
                                            t,
                                            &mut state.rule_to_recipients_text,
                                            i18n::rules_to_placeholder(lang),
                                            false,
                                            false,
                                        );
                                    });
                                });
                            });

                            // Subject
                            ui.column().w_fill().gap(XS).children(|ui| {
                                ui.text(i18n::rules_subject_label(lang))
                                    .text_size(11.0)
                                    .font_semibold()
                                    .text_color(t.on_surface_muted);
                                ui.key("rule_subject_input", |ui| {
                                    render_control_input(
                                        ui,
                                        t,
                                        &mut state.rule_subject_contains,
                                        i18n::rules_subject_placeholder(lang),
                                        false,
                                        false,
                                    );
                                });
                            });

                            // Has the words + Doesn't have side-by-side
                            ui.row().w_fill().gap(SM).items_start().children(|ui| {
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::rules_has_words_label(lang))
                                        .text_size(11.0)
                                        .font_semibold()
                                        .text_color(t.on_surface_muted);
                                    ui.key("rule_has_words_input", |ui| {
                                        render_control_input(
                                            ui,
                                            t,
                                            &mut state.rule_has_words,
                                            i18n::rules_has_words_placeholder(lang),
                                            false,
                                            false,
                                        );
                                    });
                                });
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::rules_doesnt_have_label(lang))
                                        .text_size(11.0)
                                        .font_semibold()
                                        .text_color(t.on_surface_muted);
                                    ui.key("rule_doesnt_have_input", |ui| {
                                        render_control_input(
                                            ui,
                                            t,
                                            &mut state.rule_doesnt_have,
                                            i18n::rules_doesnt_have_placeholder(lang),
                                            false,
                                            false,
                                        );
                                    });
                                });
                            });

                            // Row 4: Larger than (KB) + Smaller than (KB) (2-column grid)
                            ui.row().w_fill().gap(SM).items_start().children(|ui| {
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::rules_larger_than_kb(lang))
                                        .text_size(11.0)
                                        .font_semibold()
                                        .text_color(t.on_surface_muted);
                                    ui.key("rule_larger_kb", |ui| {
                                        render_control_input(
                                            ui,
                                            t,
                                            &mut state.rule_larger_than_kb_str,
                                            "KB",
                                            false,
                                            false,
                                        );
                                    });
                                });
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::rules_smaller_than_kb(lang))
                                        .text_size(11.0)
                                        .font_semibold()
                                        .text_color(t.on_surface_muted);
                                    ui.key("rule_smaller_kb", |ui| {
                                        render_control_input(
                                            ui,
                                            t,
                                            &mut state.rule_smaller_than_kb_str,
                                            "KB",
                                            false,
                                            false,
                                        );
                                    });
                                });
                            });

                            ui.row().w_fill().items_center().children(|ui| {
                                ui.checkbox(
                                    &mut state.rule_has_attachments,
                                    i18n::rules_has_attachment_label(lang),
                                );
                            });
                        });

                        // Gmail-Style Actions Card
                        ui.container(
                            Style::column()
                                .w_fill()
                                .bg(t.modal_card_bg)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_LG)
                                .p(12.0)
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.text(i18n::rules_actions_heading(lang))
                                .text_size(LABEL_SM)
                                .font_semibold()
                                .text_color(t.on_surface_muted);

                            ui.row().w_fill().gap(LG).flex_wrap().children(|ui| {
                                ui.checkbox(
                                    &mut state.rule_skip_inbox,
                                    i18n::rules_skip_inbox_label(lang),
                                );
                                ui.checkbox(
                                    &mut state.rule_mark_read,
                                    i18n::rules_mark_read_label(lang),
                                );
                                ui.checkbox(
                                    &mut state.rule_star,
                                    i18n::rules_star_label(lang),
                                );
                            });

                            // Move to folder
                            ui.row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(MD)
                                .children(|ui| {
                                    ui.checkbox(
                                        &mut state.rule_move_enabled,
                                        if is_vi {
                                            "Chuyển vào thư mục:"
                                        } else {
                                            "Move to folder:"
                                        },
                                    );

                                    let mut folder_options: Vec<(String, String)> = vec![
                                        (FOLDER_INBOX.to_string(), "Inbox".to_string()),
                                        (FOLDER_ARCHIVE.to_string(), "Archive".to_string()),
                                        (FOLDER_TRASH.to_string(), "Trash".to_string()),
                                    ];
                                    for f in ctx.folders {
                                        if !folder_options.iter().any(|(s, _)| s == &f.slug) {
                                            folder_options.push((f.slug.clone(), f.name.clone()));
                                        }
                                    }
                                    if !folder_options
                                        .iter()
                                        .any(|(s, _)| s == &state.rule_target_folder)
                                    {
                                        state.rule_target_folder = FOLDER_ARCHIVE.to_string();
                                    }

                                    ui.key("rule_folder_select", |ui| {
                                        ui.select(&mut state.rule_target_folder, &folder_options)
                                            .small()
                                            .w(180.0);
                                    });
                                });

                            // Apply labels (jewel-toned chips)
                            ui.row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(MD)
                                .children(|ui| {
                                    ui.text(if is_vi {
                                        "Gắn nhãn:"
                                    } else {
                                        "Apply labels:"
                                    })
                                    .text_size(LABEL_SM)
                                    .text_color(t.on_surface);

                                    ui.row().items_center().gap(XS).flex_wrap().children(|ui| {
                                        if ctx.labels.is_empty() {
                                            ui.text(if is_vi {
                                                "Chưa có nhãn"
                                            } else {
                                                "No labels"
                                            })
                                            .text_size(LABEL_SM)
                                            .text_color(t.on_surface_muted);
                                        } else {
                                            for label in ctx.labels {
                                                let selected =
                                                    state.rule_label_ids.contains(&label.id);
                                                let base_color = parse_hex_color(&label.color_hex)
                                                    .unwrap_or(t.primary);
                                                let (jewel_bg, jewel_fg, jewel_border) =
                                                    t.label_pill_colors(base_color);
                                                let pill_bg = if selected {
                                                    jewel_bg
                                                } else {
                                                    t.glass_pill
                                                };
                                                let pill_border = if selected {
                                                    jewel_border
                                                } else {
                                                    t.glass_border_subtle
                                                };
                                                let pill_fg = if selected {
                                                    jewel_fg
                                                } else {
                                                    t.on_surface_muted
                                                };

                                                let ((), pill_resp) = ui
                                                    .container(
                                                        Style::row()
                                                            .bg(pill_bg)
                                                            .border(1.0, pill_border)
                                                            .rounded(RADIUS_FULL)
                                                            .px(SM)
                                                            .py(XS)
                                                            .gap(XS)
                                                            .items_center(),
                                                    )
                                                    .hover(|s| {
                                                        if selected {
                                                            s.bg(jewel_bg)
                                                        } else {
                                                            s.bg(t.nav_hover_bg)
                                                        }
                                                    })
                                                    .children_with_response(|ui| {
                                                        if let Some(gem) =
                                                            icons.label_gem(&label.color_hex)
                                                        {
                                                            ui.image(gem)
                                                                .size(14.0, 14.0)
                                                                .alt(&label.name);
                                                        } else {
                                                            ui.container(
                                                                Style::default()
                                                                    .w(8.0)
                                                                    .h(8.0)
                                                                    .rounded(RADIUS_FULL)
                                                                    .bg(base_color),
                                                            );
                                                        }
                                                        ui.text(&label.name)
                                                            .text_size(LABEL_SM)
                                                            .when(selected, |el| el.font_semibold())
                                                            .text_color(pill_fg);
                                                    });

                                                if pill_resp.clicked() {
                                                    if selected {
                                                        state
                                                            .rule_label_ids
                                                            .retain(|id| id != &label.id);
                                                    } else {
                                                        state
                                                            .rule_label_ids
                                                            .push(label.id.clone());
                                                    }
                                                }
                                            }
                                        }
                                    });
                                });

                            ui.checkbox(
                                &mut state.rule_move_to_trash,
                                i18n::rules_move_to_trash_label(lang),
                            );

                            ui.container(
                                Style::column()
                                    .w_fill()
                                    .h(1.0)
                                    .bg(t.glass_border_subtle),
                            );

                            ui.checkbox(
                                &mut state.rule_stop_processing,
                                i18n::rules_stop_processing_label(lang),
                            );
                        });

                        // Live Match Preview Card
                        ui.container(
                            Style::column()
                                .w_fill()
                                .bg(t.modal_card_bg)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_LG)
                                .p(12.0)
                                .gap(XS),
                        )
                        .children(|ui| {
                            ui.row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(SM)
                                .children(|ui| {
                                    let count_label = match &state.rule_preview_result {
                                        Some((n, _)) => i18n::rules_preview_count(lang, *n),
                                        None => i18n::rules_preview_btn(lang).to_string(),
                                    };
                                    ui.text(count_label)
                                        .text_size(LABEL_SM)
                                        .font_semibold()
                                        .text_color(t.on_surface);

                                    if render_glass_pill_button(
                                        ui,
                                        t,
                                        i18n::rules_preview_btn(lang),
                                        Some(IconName::Search),
                                        false,
                                    ) {
                                        if let Some(preview_rule) = state.build_preview_rule() {
                                            action = SettingsModalAction::PreviewRuleMatches(
                                                preview_rule,
                                            );
                                        } else {
                                            state.rule_preview_result = Some((0, Vec::new()));
                                        }
                                    }
                                });

                            if let Some((_, ref samples)) = state.rule_preview_result {
                                for sample in samples.iter().take(5) {
                                    ui.row().w_fill().items_center().gap(SM).children(|ui| {
                                        ui.text(&sample.from_addr)
                                            .text_size(11.0)
                                            .font_medium()
                                            .text_color(t.on_surface)
                                            .truncate();
                                        ui.text("·")
                                            .text_size(11.0)
                                            .text_color(t.on_surface_muted);
                                        ui.text(&sample.subject)
                                            .text_size(11.0)
                                            .text_color(t.on_surface_muted)
                                            .truncate();
                                    });
                                }
                            }
                        });
                    });
                });
            });

        // Sticky Editor Footer (always visible)
        ui.container(Style::column().w_fill().bg(t.modal_sidebar))
            .children(|ui| {
                ui.container(
                    Style::column()
                        .w_fill()
                        .h(1.0)
                        .bg(t.glass_border_subtle),
                );
                ui.row()
                    .w_fill()
                    .h(52.0)
                    .px(LG)
                    .items_center()
                    .justify_between()
                    .gap(SM)
                    .children(|ui| {
                        let preview_count = state.rule_preview_result.as_ref().map(|(n, _)| *n);
                        let apply_label = i18n::rules_apply_on_save_label(lang, preview_count);
                        ui.row().w_fill().min_w(0.0).items_center().children(|ui| {
                            ui.checkbox(&mut state.apply_rule_on_save, &apply_label);
                        });

                        ui.row().items_center().gap(SM).children(|ui| {
                            let cancel_label = if is_vi { "Hủy" } else { "Cancel" };
                            if render_glass_pill_button(ui, t, cancel_label, None, false) {
                                if let Some(id) = state.editing_rule_id.clone() {
                                    if let Some(existing) = ctx.rules.iter().find(|r| r.id == id) {
                                        state.load_rule_into_editor(existing);
                                    }
                                } else {
                                    state.reset_rule_editor(ctx.rules);
                                }
                                state.rules_banner = None;
                            }

                            let save_label = if is_vi {
                                "Lưu quy tắc"
                            } else {
                                "Save Rule"
                            };
                            if render_indigo_cta_button_w(
                                ui,
                                t,
                                save_label,
                                Some(IconName::Check),
                                Some(116.0),
                            ) {
                                match state.build_rule_from_editor(ctx.rules) {
                                    Ok(rule) => {
                                        state.editing_rule_id = Some(rule.id.clone());
                                        state.rules_banner = None;
                                        action = SettingsModalAction::SaveRule {
                                            rule,
                                            apply_to_existing: state.apply_rule_on_save,
                                        };
                                    }
                                    Err(msg) => {
                                        state.rules_banner = Some(StatusBanner::Error(msg));
                                    }
                                }
                            }
                        });
                    });
            });
    });
    action
}

fn render_folders_labels_tab(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;
    let icons = soft_icons();

    // Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(MD)
            .items_center()
            .justify_between(),
    )
    .children(|ui| {
        ui.column().gap(2.0).children(|ui| {
            ui.text(if is_vi {
                "Thư mục & Nhãn"
            } else {
                "Folders & Labels"
            })
            .text_size(HEADLINE_LG)
            .font_semibold()
            .text_color(t.on_surface);

            ui.text(if is_vi {
                "Quản lý thư mục tùy chỉnh và nhãn phân loại thư"
            } else {
                "Organize custom folders and jewel-toned message labels"
            })
            .text_size(BODY_SM)
            .text_color(t.on_surface_muted);
        });

        render_close_button(ui, state, t, is_vi);
    });

    ui.container(
        Style::column()
            .w_fill()
            .h(1.0)
            .bg(t.glass_border_subtle),
    );

    ui.scroll()
        .w_fill()
        .h_fill()
        .scrollbar(Scrollbar::Hover)
        .children(|ui| {
            ui.column().w_fill().p(XL).gap(LG).children(|ui| {
                if let Some(banner) = &state.folders_banner {
                    render_status_banner(ui, t, banner);
                }

                // Custom Folders Card
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(16.0)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .children(|ui| {
                            ui.row().items_center().gap(SM).children(|ui| {
                                if let Some(bmp) = &icons.folder_teal {
                                    ui.image(bmp).size(18.0, 18.0).alt("Folders");
                                }
                                ui.text(if is_vi {
                                    "Thư mục"
                                } else {
                                    "Folders"
                                })
                                .text_size(TITLE_SM)
                                .font_semibold()
                                .text_color(t.on_surface);
                            });

                            ui.container(
                                Style::row()
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border_subtle)
                                    .rounded(RADIUS_FULL)
                                    .px(SM)
                                    .py(2.0),
                            )
                            .children(|ui| {
                                ui.text(format!("{}", ctx.folders.len()))
                                    .text_size(MONO_SM)
                                    .text_color(t.on_surface_muted);
                            });
                        });

                    ui.row().w_fill().items_center().gap(SM).children(|ui| {
                        ui.key("new_folder_input", |ui| {
                            render_control_input(
                                ui,
                                t,
                                &mut state.new_folder_name,
                                if is_vi {
                                    "Tên thư mục mới..."
                                } else {
                                    "New folder name..."
                                },
                                false,
                                false,
                            );
                        });

                        let add_folder_label = if is_vi {
                            "Tạo thư mục"
                        } else {
                            "Add Folder"
                        };
                        if render_indigo_cta_button_w(
                            ui,
                            t,
                            add_folder_label,
                            Some(IconName::Plus),
                            Some(120.0),
                        ) {
                            let name = state.new_folder_name.trim().to_string();
                            if name.is_empty() {
                                state.folders_banner = Some(StatusBanner::Error(
                                    "Folder name cannot be empty.".to_string(),
                                ));
                            } else {
                                ctx.worker.send(AppCommand::CreateFolder(name));
                                state.new_folder_name.clear();
                                state.folders_banner = None;
                            }
                        }
                    });

                    ui.column().w_fill().gap(XS).children(|ui| {
                        let mut custom_idx = 0usize;
                        for folder in ctx.folders {
                            let is_renaming =
                                state.renaming_folder_id.as_deref() == Some(folder.id.as_str());
                            let folder_bmp = if folder.is_system {
                                icons.system_folder(&folder.slug)
                            } else {
                                let bmp = icons.custom_folder(custom_idx);
                                custom_idx += 1;
                                bmp
                            };

                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .h(ROW_H)
                                    .bg(t.card_idle_bg)
                                    .border(1.0, t.glass_border_subtle)
                                    .rounded(RADIUS_MD)
                                    .px(MD)
                                    .items_center()
                                    .justify_between()
                                    .gap(SM),
                            )
                            .children(|ui| {
                                if is_renaming {
                                    ui.row().w_fill().items_center().gap(SM).children(|ui| {
                                        ui.key(("rename_folder_input", &folder.id), |ui| {
                                            render_control_input(
                                                ui,
                                                t,
                                                &mut state.renaming_folder_name,
                                                "",
                                                false,
                                                false,
                                            );
                                        });
                                        if render_indigo_cta_button(
                                            ui,
                                            t,
                                            if is_vi { "Lưu" } else { "Save" },
                                            None,
                                        ) {
                                            let trimmed =
                                                state.renaming_folder_name.trim().to_string();
                                            if !trimmed.is_empty() {
                                                ctx.worker.send(AppCommand::RenameFolder {
                                                    id: folder.id.clone(),
                                                    name: trimmed,
                                                });
                                            }
                                            state.renaming_folder_id = None;
                                        }
                                        if render_glass_pill_button(
                                            ui,
                                            t,
                                            if is_vi { "Hủy" } else { "Cancel" },
                                            None,
                                            false,
                                        ) {
                                            state.renaming_folder_id = None;
                                        }
                                    });
                                } else {
                                    ui.row().items_center().gap(SM).children(|ui| {
                                        if let Some(bmp) = folder_bmp {
                                            ui.image(bmp).size(18.0, 18.0).alt(&folder.name);
                                        } else {
                                            ui.icon(IconName::Folder)
                                                .size(16.0)
                                                .text_color(t.on_surface_muted);
                                        }
                                        ui.text(&folder.name)
                                            .text_size(LABEL_MD)
                                            .font_medium()
                                            .text_color(t.on_surface);
                                        if folder.is_system {
                                            ui.container(
                                                Style::row()
                                                    .bg(t.glass_pill)
                                                    .border(1.0, t.glass_border_subtle)
                                                    .rounded(RADIUS_FULL)
                                                    .px(SM)
                                                    .py(1.0),
                                            )
                                            .children(|ui| {
                                                ui.text(if is_vi {
                                                    "Hệ thống"
                                                } else {
                                                    "System"
                                                })
                                                .text_size(LABEL_SM)
                                                .text_color(t.on_surface_muted);
                                            });
                                        }
                                    });

                                    ui.row().items_center().gap(SM).children(|ui| {
                                        ui.text(format!("{} msgs", folder.total_count))
                                            .text_size(MONO_SM)
                                            .text_color(t.on_surface_muted)
                                            .tabular_nums(true);

                                        ui.container(Style::row().w(60.0).items_center().justify_end().gap(XS))
                                            .children(|ui| {
                                                if !folder.is_system {
                                                    ui.key(("rename_folder_btn", &folder.id), |ui| {
                                                        let ((), edit_resp) = ui
                                                            .container(
                                                                Style::default()
                                                                    .w(26.0)
                                                                    .h(26.0)
                                                                    .rounded(RADIUS_DEFAULT)
                                                                    .bg(t.glass_pill)
                                                                    .border(1.0, t.glass_border_subtle)
                                                                    .center(),
                                                            )
                                                            .hover(|s| s.bg(t.nav_hover_bg))
                                                            .children_with_response(|ui| {
                                                                ui.icon(IconName::Edit)
                                                                    .size(13.0)
                                                                    .text_color(t.on_surface_muted);
                                                            });
                                                        if edit_resp.clicked() {
                                                            state.renaming_folder_id =
                                                                Some(folder.id.clone());
                                                            state.renaming_folder_name =
                                                                folder.name.clone();
                                                        }
                                                    });
                                                    ui.key(("delete_folder_btn", &folder.id), |ui| {
                                                        let ((), del_resp) = ui
                                                            .container(
                                                                Style::default()
                                                                    .w(26.0)
                                                                    .h(26.0)
                                                                    .rounded(RADIUS_DEFAULT)
                                                                    .bg(t.glass_pill)
                                                                    .border(1.0, t.glass_border_subtle)
                                                                    .center(),
                                                            )
                                                            .hover(|s| s.bg(t.danger_hover_bg))
                                                            .children_with_response(|ui| {
                                                                ui.icon(IconName::Trash)
                                                                    .size(13.0)
                                                                    .text_color(t.danger_text);
                                                            });
                                                        if del_resp.clicked() {
                                                            ctx.worker.send(AppCommand::DeleteFolder(
                                                                folder.id.clone(),
                                                            ));
                                                        }
                                                    });
                                                }
                                            });
                                    });
                                }
                            });
                        }
                    });
                });

                // Labels Card
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(16.0)
                        .gap(MD),
                )
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .children(|ui| {
                            ui.row().items_center().gap(SM).children(|ui| {
                                if let Some(bmp) = &icons.gem_purple {
                                    ui.image(bmp).size(18.0, 18.0).alt("Labels");
                                }
                                ui.text(if is_vi { "Nhãn" } else { "Labels" })
                                    .text_size(TITLE_SM)
                                    .font_semibold()
                                    .text_color(t.on_surface);
                            });

                            ui.container(
                                Style::row()
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border_subtle)
                                    .rounded(RADIUS_FULL)
                                    .px(SM)
                                    .py(2.0),
                            )
                            .children(|ui| {
                                ui.text(format!("{}", ctx.labels.len()))
                                    .text_size(MONO_SM)
                                    .text_color(t.on_surface_muted);
                            });
                        });

                    ui.row().w_fill().items_center().gap(SM).children(|ui| {
                        ui.key("new_label_input", |ui| {
                            render_control_input(
                                ui,
                                t,
                                &mut state.new_label_name,
                                if is_vi {
                                    "Tên nhãn mới..."
                                } else {
                                    "New label name..."
                                },
                                false,
                                false,
                            );
                        });

                        ui.container(
                            Style::row()
                                .h(CONTROL_H)
                                .bg(t.modal_sidebar)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_FULL)
                                .px(SM)
                                .gap(XS)
                                .items_center(),
                        )
                        .children(|ui| {
                            for hex in LABEL_PALETTE {
                                let color = parse_hex_color(hex).unwrap_or(t.primary);
                                let selected = state.new_label_color.eq_ignore_ascii_case(hex);
                                let ((), swatch_resp) = ui
                                    .container(
                                        Style::default()
                                            .w(20.0)
                                            .h(20.0)
                                            .rounded(RADIUS_FULL)
                                            .when(selected, |s| {
                                                s.border(2.0, t.on_surface).p(2.0)
                                            })
                                            .center(),
                                    )
                                    .children_with_response(|ui| {
                                        ui.container(
                                            Style::default()
                                                .w(if selected { 12.0 } else { 16.0 })
                                                .h(if selected { 12.0 } else { 16.0 })
                                                .rounded(RADIUS_FULL)
                                                .bg(color),
                                        );
                                    });
                                if swatch_resp.clicked() {
                                    state.new_label_color = hex.to_string();
                                }
                            }
                        });

                        let add_lbl = if is_vi { "Tạo nhãn" } else { "Add Label" };
                        if render_indigo_cta_button_w(
                            ui,
                            t,
                            add_lbl,
                            Some(IconName::Plus),
                            Some(120.0),
                        ) {
                            let name = state.new_label_name.trim().to_string();
                            if name.is_empty() {
                                state.folders_banner = Some(StatusBanner::Error(
                                    "Label name cannot be empty.".to_string(),
                                ));
                            } else {
                                ctx.worker.send(AppCommand::CreateLabel {
                                    name,
                                    color_hex: state.new_label_color.clone(),
                                });
                                state.new_label_name.clear();
                                state.folders_banner = None;
                            }
                        }
                    });

                    ui.column().w_fill().gap(XS).children(|ui| {
                        if ctx.labels.is_empty() {
                            ui.text(if is_vi {
                                "Chưa có nhãn nào."
                            } else {
                                "No labels created yet."
                            })
                            .text_size(BODY_SM)
                            .text_color(t.on_surface_muted);
                        } else {
                            for label in ctx.labels {
                                let is_editing =
                                    state.editing_label_id.as_deref() == Some(label.id.as_str());
                                let base_color =
                                    parse_hex_color(&label.color_hex).unwrap_or(t.primary);
                                let (pill_bg, pill_fg, pill_border) =
                                    t.label_pill_colors(base_color);

                                ui.container(
                                    Style::row()
                                        .w_fill()
                                        .h(ROW_H)
                                        .bg(t.card_idle_bg)
                                        .border(1.0, t.glass_border_subtle)
                                        .rounded(RADIUS_MD)
                                        .px(MD)
                                        .items_center()
                                        .justify_between()
                                        .gap(SM),
                                )
                                .children(|ui| {
                                    if is_editing {
                                        ui.row().w_fill().items_center().gap(SM).children(|ui| {
                                            ui.key(("edit_label_input", &label.id), |ui| {
                                                render_control_input(
                                                    ui,
                                                    t,
                                                    &mut state.editing_label_name,
                                                    "",
                                                    false,
                                                    false,
                                                );
                                            });
                                            ui.row().items_center().gap(4.0).children(|ui| {
                                                for hex in LABEL_PALETTE {
                                                    let swatch_col =
                                                        parse_hex_color(hex).unwrap_or(t.primary);
                                                    let selected = state
                                                        .editing_label_color
                                                        .eq_ignore_ascii_case(hex);
                                                    let ((), sw_resp) = ui
                                                        .container(
                                                            Style::default()
                                                                .w(16.0)
                                                                .h(16.0)
                                                                .rounded(RADIUS_FULL)
                                                                .bg(swatch_col)
                                                                .border(
                                                                    if selected { 2.0 } else { 1.0 },
                                                                    if selected {
                                                                        t.on_surface
                                                                    } else {
                                                                        t.glass_border_subtle
                                                                    },
                                                                ),
                                                        )
                                                        .children_with_response(|_| {});
                                                    if sw_resp.clicked() {
                                                        state.editing_label_color =
                                                            (*hex).to_string();
                                                    }
                                                }
                                            });
                                            if render_indigo_cta_button(
                                                ui,
                                                t,
                                                if is_vi { "Lưu" } else { "Save" },
                                                None,
                                            ) {
                                                let trimmed =
                                                    state.editing_label_name.trim().to_string();
                                                if !trimmed.is_empty() {
                                                    ctx.worker.send(AppCommand::UpdateLabel {
                                                        id: label.id.clone(),
                                                        name: trimmed,
                                                        color_hex: state
                                                            .editing_label_color
                                                            .clone(),
                                                    });
                                                }
                                                state.editing_label_id = None;
                                            }
                                            if render_glass_pill_button(
                                                ui,
                                                t,
                                                if is_vi { "Hủy" } else { "Cancel" },
                                                None,
                                                false,
                                            ) {
                                                state.editing_label_id = None;
                                            }
                                        });
                                    } else {
                                        ui.row().items_center().gap(SM).children(|ui| {
                                            if let Some(gem) = icons.label_gem(&label.color_hex) {
                                                ui.image(gem).size(18.0, 18.0).alt(&label.name);
                                            } else {
                                                ui.container(
                                                    Style::default()
                                                        .w(10.0)
                                                        .h(10.0)
                                                        .rounded(RADIUS_FULL)
                                                        .bg(base_color),
                                                );
                                            }

                                            ui.container(
                                                Style::row()
                                                    .bg(pill_bg)
                                                    .border(1.0, pill_border)
                                                    .rounded(RADIUS_FULL)
                                                    .px(SM)
                                                    .py(2.0),
                                            )
                                            .children(|ui| {
                                                ui.text(&label.name)
                                                    .text_size(LABEL_SM)
                                                    .font_semibold()
                                                    .text_color(pill_fg);
                                            });
                                        });

                                        ui.row().items_center().gap(SM).children(|ui| {
                                            ui.text(format!("{} msgs", label.message_count))
                                                .text_size(MONO_SM)
                                                .text_color(t.on_surface_muted)
                                                .tabular_nums(true);

                                            ui.container(
                                                Style::row()
                                                    .w(60.0)
                                                    .items_center()
                                                    .justify_end()
                                                    .gap(XS),
                                            )
                                            .children(|ui| {
                                                ui.key(("edit_label_btn", &label.id), |ui| {
                                                    let ((), edit_resp) = ui
                                                        .container(
                                                            Style::default()
                                                                .w(26.0)
                                                                .h(26.0)
                                                                .rounded(RADIUS_DEFAULT)
                                                                .bg(t.glass_pill)
                                                                .border(1.0, t.glass_border_subtle)
                                                                .center(),
                                                        )
                                                        .hover(|s| s.bg(t.nav_hover_bg))
                                                        .children_with_response(|ui| {
                                                            ui.icon(IconName::Edit)
                                                                .size(13.0)
                                                                .text_color(t.on_surface_muted);
                                                        });
                                                    if edit_resp.clicked() {
                                                        state.editing_label_id =
                                                            Some(label.id.clone());
                                                        state.editing_label_name =
                                                            label.name.clone();
                                                        state.editing_label_color =
                                                            label.color_hex.clone();
                                                    }
                                                });
                                                ui.key(("delete_label_btn", &label.id), |ui| {
                                                    let ((), del_resp) = ui
                                                        .container(
                                                            Style::default()
                                                                .w(26.0)
                                                                .h(26.0)
                                                                .rounded(RADIUS_DEFAULT)
                                                                .bg(t.glass_pill)
                                                                .border(1.0, t.glass_border_subtle)
                                                                .center(),
                                                        )
                                                        .hover(|s| s.bg(t.danger_hover_bg))
                                                        .children_with_response(|ui| {
                                                            ui.icon(IconName::Trash)
                                                                .size(13.0)
                                                                .text_color(t.danger_text);
                                                        });
                                                    if del_resp.clicked() {
                                                        ctx.worker.send(AppCommand::DeleteLabel(
                                                            label.id.clone(),
                                                        ));
                                                    }
                                                });
                                            });
                                        });
                                    }
                                });
                            }
                        }
                    });
                });
            });
        });
}

fn render_signatures_tab(
    ui: &mut Ui,
    state: &mut SettingsModalState,
    ctx: &SettingsRenderCtx<'_>,
) -> SettingsModalAction {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;
    let lang = if is_vi { Lang::Vi } else { Lang::En };
    let mut action = SettingsModalAction::None;

    // Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(MD)
            .items_center()
            .justify_between()
            .gap(MD),
    )
    .children(|ui| {
        ui.column().gap(2.0).children(|ui| {
            ui.text(i18n::settings_signatures_tab(lang))
                .text_size(HEADLINE_LG)
                .font_semibold()
                .text_color(t.on_surface);

            ui.text(i18n::signatures_header_subtitle(lang))
                .text_size(BODY_SM)
                .text_color(t.on_surface_muted);
        });

        ui.row().items_center().gap(SM).children(|ui| {
            if render_indigo_cta_button(
                ui,
                t,
                i18n::signatures_new_btn(lang),
                Some(IconName::Plus),
            ) {
                state.reset_signature_editor();
                state.sig_banner = None;
            }

            render_close_button(ui, state, t, is_vi);
        });
    });

    ui.container(
        Style::column()
            .w_fill()
            .h(1.0)
            .bg(t.glass_border_subtle),
    );

    if let Some(banner) = &state.sig_banner {
        ui.container(Style::column().w_fill().px(LG).pt(SM))
            .children(|ui| {
                render_status_banner(ui, t, banner);
            });
    }

    // 2-Column Split: Left Signatures List (264px) + Right Signature Editor
    ui.row().w_fill().h_fill().children(|ui| {
        // Left list
        ui.container(Style::column().w(240.0).h_fill().bg(t.modal_sidebar))
            .children(|ui| {
                ui.scroll()
                    .w_fill()
                    .h_fill()
                    .scrollbar(Scrollbar::Hover)
                    .children(|ui| {
                        if ctx.signatures.is_empty() {
                            ui.column().w_fill().p(LG).gap(XS).children(|ui| {
                                ui.text(i18n::signatures_empty_list(lang))
                                    .text_size(BODY_SM)
                                    .text_color(t.on_surface_muted);
                            });
                        } else {
                            ui.column().w_fill().p(SM).pr(12.0).gap(XS).children(|ui| {
                                for sig in ctx.signatures {
                                    let selected = state.editing_sig_id.as_deref()
                                        == Some(sig.id.as_str());
                                    let ((), row_resp) = ui
                                        .container(
                                            Style::column()
                                                .w_fill()
                                                .when(selected, |s| {
                                                    s.bg(t.card_selected_bg).border(
                                                        1.0,
                                                        t.card_selected_border,
                                                    )
                                                })
                                                .rounded(RADIUS_LG)
                                                .p(SM)
                                                .gap(XS),
                                        )
                                        .hover(|s| {
                                            if selected {
                                                s.bg(t.card_selected_bg)
                                            } else {
                                                s.bg(t.nav_hover_bg)
                                            }
                                        })
                                        .children_with_response(|ui| {
                                            ui.row()
                                                .w_fill()
                                                .items_center()
                                                .justify_between()
                                                .gap(XS)
                                                .children(|ui| {
                                                    ui.text(&sig.name)
                                                        .text_size(LABEL_MD)
                                                        .font_semibold()
                                                        .text_color(t.on_surface)
                                                        .truncate();
                                                    if sig.is_default {
                                                        ui.container(
                                                            Style::row()
                                                                .bg(t.primary_tint)
                                                                .rounded(RADIUS_FULL)
                                                                .px(6.0)
                                                                .py(1.0),
                                                        )
                                                        .children(|ui| {
                                                            ui.text(i18n::signatures_default_badge(
                                                                lang,
                                                            ))
                                                            .text_size(10.0)
                                                            .font_semibold()
                                                            .text_color(t.on_primary_tint);
                                                        });
                                                    }
                                                });

                                            ui.row().items_center().gap(XS).children(|ui| {
                                                if sig.include_on_new {
                                                    ui.container(
                                                        Style::row()
                                                            .bg(t.glass_pill)
                                                            .border(1.0, t.glass_border_subtle)
                                                            .rounded(RADIUS_SM)
                                                            .px(5.0)
                                                            .py(1.0),
                                                    )
                                                    .children(|ui| {
                                                        ui.text(i18n::signatures_new_badge(lang))
                                                            .text_size(10.0)
                                                            .text_color(t.on_surface_muted);
                                                    });
                                                }
                                                if sig.include_on_reply {
                                                    ui.container(
                                                        Style::row()
                                                            .bg(t.glass_pill)
                                                            .border(1.0, t.glass_border_subtle)
                                                            .rounded(RADIUS_SM)
                                                            .px(5.0)
                                                            .py(1.0),
                                                    )
                                                    .children(|ui| {
                                                        ui.text(i18n::signatures_reply_badge(
                                                            lang,
                                                        ))
                                                        .text_size(10.0)
                                                        .text_color(t.on_surface_muted);
                                                    });
                                                }
                                            });
                                        });
                                    if row_resp.clicked() {
                                        state.load_signature_into_editor(sig);
                                        state.sig_banner = None;
                                    }
                                }
                            });
                        }
                    });
            });

        ui.container(
            Style::column()
                .w(1.0)
                .h_fill()
                .bg(t.glass_border_subtle),
        );

        // Right editor with sticky footer
        ui.container(
            Style::column()
                .w_fill()
                .h_fill()
                .bg(t.modal_surface)
                .justify_between(),
        )
        .children(|ui| {
            ui.scroll()
                .w_fill()
                .h_fill()
                .scrollbar(Scrollbar::Hover)
                .children(|ui| {
                    ui.column().w_fill().p(MD).pr(16.0).gap(SM).children(|ui| {
                    ui.container(
                        Style::column()
                            .w_fill()
                            .bg(t.modal_card_bg)
                            .border(1.0, t.glass_border_subtle)
                            .rounded(RADIUS_LG)
                            .p(12.0)
                            .gap(SM),
                    )
                    .children(|ui| {
                        ui.row().w_fill().items_center().gap(MD).children(|ui| {
                            ui.text(i18n::signatures_name_label(lang))
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.container(Style::row().w_fill()).children(|ui| {
                                ui.key("sig_name", |ui| {
                                    render_control_input(
                                        ui,
                                        t,
                                        &mut state.sig_name,
                                        i18n::signatures_name_placeholder(lang),
                                        false,
                                        false,
                                    );
                                });
                            });
                        });

                        ui.row().w_fill().gap(MD).flex_wrap().children(|ui| {
                            ui.checkbox(
                                &mut state.sig_is_default,
                                i18n::signatures_set_default(lang),
                            );
                            ui.checkbox(
                                &mut state.sig_include_on_new,
                                i18n::signatures_include_new(lang),
                            );
                            ui.checkbox(
                                &mut state.sig_include_on_reply,
                                i18n::signatures_include_reply(lang),
                            );
                        });

                        // Layout toggle pills
                        ui.row().w_fill().items_center().justify_between().gap(SM).children(|ui| {
                            ui.text(i18n::signatures_layout_label(lang))
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                            ui.row().items_center().gap(XS).children(|ui| {
                                for (layout, label) in [
                                    (SignatureLayout::SingleColumn, i18n::signatures_layout_single(lang)),
                                    (SignatureLayout::TwoColumn, i18n::signatures_layout_two(lang)),
                                ] {
                                    if render_toggle_pill(ui, t, label, state.sig_layout == layout) {
                                        state.sig_layout = layout;
                                    }
                                }
                            });
                        });

                        // Image controls
                        ui.column().w_fill().gap(XS).children(|ui| {
                            ui.row().w_fill().items_center().justify_between().gap(SM).children(|ui| {
                                ui.text(i18n::signatures_image_label(lang))
                                    .text_size(LABEL_SM)
                                    .text_color(t.on_surface_muted);
                                ui.row().items_center().gap(XS).children(|ui| {
                                    if render_glass_pill_button(
                                        ui,
                                        t,
                                        i18n::signatures_choose_image(lang),
                                        Some(IconName::Image),
                                        false,
                                    ) {
                                        action = SettingsModalAction::PickSignatureImage;
                                    }
                                    if state.sig_image_path.is_some()
                                        && render_glass_pill_button(
                                            ui,
                                            t,
                                            i18n::signatures_remove_image(lang),
                                            Some(IconName::Close),
                                            false,
                                        )
                                    {
                                        state.sig_image_path = None;
                                    }
                                });
                            });

                            if let Some(ref img_path) = state.sig_image_path {
                                let file_name = std::path::Path::new(img_path)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or(img_path.as_str());
                                ui.text(file_name)
                                    .text_size(11.0)
                                    .mono()
                                    .text_color(t.on_surface_muted)
                                    .truncate();
                                ui.row().w_fill().items_center().justify_between().gap(SM).flex_wrap().children(|ui| {
                                    ui.row().items_center().gap(XS).children(|ui| {
                                        ui.text(i18n::signatures_image_pos_label(lang))
                                            .text_size(11.0)
                                            .text_color(t.on_surface_muted);
                                        for (pos, label) in [
                                            (SignatureImagePosition::Left, i18n::signatures_pos_left(lang)),
                                            (SignatureImagePosition::Top, i18n::signatures_pos_top(lang)),
                                            (SignatureImagePosition::Right, i18n::signatures_pos_right(lang)),
                                        ] {
                                            if render_toggle_pill(
                                                ui,
                                                t,
                                                label,
                                                state.sig_image_position == pos,
                                            ) {
                                                state.sig_image_position = pos;
                                            }
                                        }
                                    });

                                    ui.row().items_center().gap(XS).children(|ui| {
                                        ui.text(i18n::signatures_image_width_label(lang))
                                            .text_size(11.0)
                                            .text_color(t.on_surface_muted);
                                        for w in [80u32, 110, 140, 180] {
                                            let w_label = format!("{w}px");
                                            if render_toggle_pill(
                                                ui,
                                                t,
                                                &w_label,
                                                state.sig_image_width == w,
                                            ) {
                                                state.sig_image_width = w;
                                            }
                                        }
                                    });
                                });
                            }
                        });

                        if state.sig_layout == SignatureLayout::SingleColumn {
                            ui.column().w_fill().gap(XS).children(|ui| {
                                ui.text(i18n::signatures_body_label(lang))
                                    .text_size(LABEL_SM)
                                    .text_color(t.on_surface_muted);
                                ui.container(
                                    Style::column()
                                        .w_fill()
                                        .bg(t.glass_pill)
                                        .border(1.0, t.glass_border_subtle)
                                        .rounded(RADIUS_MD)
                                        .p(SM),
                                )
                                .children(|ui| {
                                    ui.key("sig_body", |ui| {
                                        ui.textarea(&mut state.sig_body)
                                            .unframed()
                                            .multiline(3)
                                            .max_rows(6)
                                            .w_fill()
                                            .placeholder(i18n::signatures_body_placeholder(lang));
                                    });
                                });
                            });
                        } else {
                            ui.checkbox(
                                &mut state.sig_show_divider,
                                i18n::signatures_show_divider(lang),
                            );
                            ui.row().w_fill().gap(MD).items_start().children(|ui| {
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::signatures_left_col_label(lang))
                                        .text_size(LABEL_SM)
                                        .text_color(t.on_surface_muted);
                                    ui.container(
                                        Style::column()
                                            .w_fill()
                                            .bg(t.glass_pill)
                                            .border(1.0, t.glass_border_subtle)
                                            .rounded(RADIUS_MD)
                                            .p(SM),
                                    )
                                    .children(|ui| {
                                        ui.key("sig_left_col", |ui| {
                                            ui.textarea(&mut state.sig_left_column)
                                                .unframed()
                                                .multiline(3)
                                                .max_rows(6)
                                                .w_fill()
                                                .placeholder(i18n::signatures_left_col_placeholder(lang));
                                        });
                                    });
                                });

                                ui.column().w_fill().gap(XS).children(|ui| {
                                    ui.text(i18n::signatures_right_col_label(lang))
                                        .text_size(LABEL_SM)
                                        .text_color(t.on_surface_muted);
                                    ui.container(
                                        Style::column()
                                            .w_fill()
                                            .bg(t.glass_pill)
                                            .border(1.0, t.glass_border_subtle)
                                            .rounded(RADIUS_MD)
                                            .p(SM),
                                    )
                                    .children(|ui| {
                                        ui.key("sig_right_col", |ui| {
                                            ui.textarea(&mut state.sig_right_column)
                                                .unframed()
                                                .multiline(3)
                                                .max_rows(6)
                                                .w_fill()
                                                .placeholder(i18n::signatures_right_col_placeholder(lang));
                                        });
                                    });
                                });
                            });
                        }
                    });

                    // Real Native Live Preview card
                    let draft_sig = EmailSignature {
                        id: state.editing_sig_id.clone().unwrap_or_default(),
                        account_id: state.account_id.clone(),
                        name: state.sig_name.clone(),
                        body: state.sig_body.clone(),
                        layout: state.sig_layout,
                        left_column: state.sig_left_column.clone(),
                        right_column: state.sig_right_column.clone(),
                        image_path: state.sig_image_path.clone(),
                        image_width: state.sig_image_width,
                        image_position: state.sig_image_position,
                        show_divider: state.sig_show_divider,
                        is_default: state.sig_is_default,
                        include_on_new: state.sig_include_on_new,
                        include_on_reply: state.sig_include_on_reply,
                        updated_at: 0,
                    };
                    ui.container(
                        Style::column()
                            .w_fill()
                            .bg(t.modal_card_bg)
                            .border(1.0, t.glass_border_subtle)
                            .rounded(RADIUS_LG)
                            .p(14.0)
                            .gap(SM),
                    )
                    .children(|ui| {
                        ui.text(i18n::signatures_preview_label(lang))
                            .text_size(LABEL_SM)
                            .font_semibold()
                            .text_color(t.on_surface_muted);
                        render_rich_signature_preview(ui, *t, &draft_sig);
                    });
                });
            });

            // Sticky Signatures Footer (always visible)
            ui.container(Style::column().w_fill().bg(t.modal_sidebar))
                .children(|ui| {
                    ui.container(
                        Style::column()
                            .w_fill()
                            .h(1.0)
                            .bg(t.glass_border_subtle),
                    );
                    ui.row()
                        .w_fill()
                        .h(52.0)
                        .px(LG)
                        .items_center()
                        .justify_between()
                        .gap(SM)
                        .children(|ui| {
                            if let Some(ref id) = state.editing_sig_id {
                                let del_id = id.clone();
                                if render_glass_pill_button(
                                    ui,
                                    t,
                                    i18n::signatures_delete_btn(lang),
                                    Some(IconName::Trash),
                                    false,
                                ) {
                                    action = SettingsModalAction::DeleteSignature(del_id);
                                    state.reset_signature_editor();
                                }
                            } else {
                                ui.container(Style::row().w(1.0));
                            }

                            if render_indigo_cta_button(
                                ui,
                                t,
                                i18n::signatures_save_btn(lang),
                                Some(IconName::Check),
                            ) {
                                let name = state.sig_name.trim().to_string();
                                if name.is_empty() {
                                    state.sig_banner = Some(StatusBanner::Error(
                                        i18n::signatures_name_required_err(lang).to_string(),
                                    ));
                                } else {
                                    let sig = EmailSignature {
                                        id: state
                                            .editing_sig_id
                                            .clone()
                                            .unwrap_or_else(new_id),
                                        account_id: state.account_id.clone(),
                                        name,
                                        body: state.sig_body.clone(),
                                        layout: state.sig_layout,
                                        left_column: state.sig_left_column.clone(),
                                        right_column: state.sig_right_column.clone(),
                                        image_path: state.sig_image_path.clone(),
                                        image_width: state.sig_image_width,
                                        image_position: state.sig_image_position,
                                        show_divider: state.sig_show_divider,
                                        is_default: state.sig_is_default,
                                        include_on_new: state.sig_include_on_new,
                                        include_on_reply: state.sig_include_on_reply,
                                        updated_at: 0,
                                    };
                                    state.editing_sig_id = Some(sig.id.clone());
                                    state.sig_banner = None;
                                    action = SettingsModalAction::SaveSignature(sig);
                                }
                            }
                        });
                });
        });
    });

    action
}

fn render_general_tab(ui: &mut Ui, state: &mut SettingsModalState, ctx: &SettingsRenderCtx<'_>) {
    let t = ctx.theme;
    let is_vi = ctx.is_vi;

    // Header
    ui.container(
        Style::row()
            .w_fill()
            .px(XL)
            .py(MD)
            .items_center()
            .justify_between(),
    )
    .children(|ui| {
        ui.column().gap(2.0).children(|ui| {
            ui.text(if is_vi { "Chung" } else { "General" })
                .text_size(HEADLINE_LG)
                .font_semibold()
                .text_color(t.on_surface);

            ui.text(if is_vi {
                "Tổng quan giao diện, phím tắt và lưu trữ cục bộ"
            } else {
                "Appearance, keyboard shortcuts, and local-first storage"
            })
            .text_size(BODY_SM)
            .text_color(t.on_surface_muted);
        });

        render_close_button(ui, state, t, is_vi);
    });

    ui.container(
        Style::column()
            .w_fill()
            .h(1.0)
            .bg(t.glass_border_subtle),
    );

    ui.scroll()
        .w_fill()
        .h_fill()
        .scrollbar(Scrollbar::Hover)
        .children(|ui| {
            ui.column().w_fill().p(XL).gap(MD).children(|ui| {
                // Card 1: Appearance & Language (Interactive Controls)
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(14.0)
                        .gap(SM),
                )
                .children(|ui| {
                    ui.text(if is_vi {
                        "Giao diện & Ngôn ngữ"
                    } else {
                        "Appearance & Language"
                    })
                    .text_size(TITLE_SM)
                    .font_semibold()
                    .text_color(t.on_surface);

                    // Theme row
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(MD)
                        .children(|ui| {
                            ui.text(if is_vi { "Chủ đề" } else { "Theme" })
                                .text_size(BODY_SM)
                                .text_color(t.on_surface_muted);

                            ui.row().items_center().gap(XS).children(|ui| {
                                let light_active = !t.is_dark;
                                let dark_active = t.is_dark;

                                let ((), light_resp) = ui
                                    .container(
                                        Style::row()
                                            .h(30.0)
                                            .rounded(RADIUS_FULL)
                                            .bg(if light_active {
                                                t.nav_active_bg
                                            } else {
                                                t.glass_pill
                                            })
                                            .border(
                                                1.0,
                                                if light_active {
                                                    t.nav_active_border
                                                } else {
                                                    t.glass_border_subtle
                                                },
                                            )
                                            .px(MD)
                                            .gap(6.0)
                                            .items_center(),
                                    )
                                    .hover(|s| s.bg(t.nav_hover_bg))
                                    .children_with_response(|ui| {
                                        ui.icon(IconName::Sun).size(13).text_color(
                                            if light_active {
                                                t.on_primary_tint
                                            } else {
                                                t.on_surface_muted
                                            },
                                        );
                                        ui.text(if is_vi { "Sáng" } else { "Light" })
                                            .text_size(LABEL_SM)
                                            .font_medium()
                                            .text_color(if light_active {
                                                t.on_primary_tint
                                            } else {
                                                t.on_surface
                                            });
                                    });
                                if light_resp.clicked() && t.is_dark {
                                    state.pending_theme_is_dark = Some(false);
                                    ctx.worker.send(AppCommand::SaveAppSetting {
                                        key: "theme".to_string(),
                                        value: "light".to_string(),
                                    });
                                }

                                let ((), dark_resp) = ui
                                    .container(
                                        Style::row()
                                            .h(30.0)
                                            .rounded(RADIUS_FULL)
                                            .bg(if dark_active {
                                                t.nav_active_bg
                                            } else {
                                                t.glass_pill
                                            })
                                            .border(
                                                1.0,
                                                if dark_active {
                                                    t.nav_active_border
                                                } else {
                                                    t.glass_border_subtle
                                                },
                                            )
                                            .px(MD)
                                            .gap(6.0)
                                            .items_center(),
                                    )
                                    .hover(|s| s.bg(t.nav_hover_bg))
                                    .children_with_response(|ui| {
                                        ui.icon(IconName::Moon).size(13).text_color(
                                            if dark_active {
                                                t.on_primary_tint
                                            } else {
                                                t.on_surface_muted
                                            },
                                        );
                                        ui.text(if is_vi { "Tối" } else { "Dark" })
                                            .text_size(LABEL_SM)
                                            .font_medium()
                                            .text_color(if dark_active {
                                                t.on_primary_tint
                                            } else {
                                                t.on_surface
                                            });
                                    });
                                if dark_resp.clicked() && !t.is_dark {
                                    state.pending_theme_is_dark = Some(true);
                                    ctx.worker.send(AppCommand::SaveAppSetting {
                                        key: "theme".to_string(),
                                        value: "dark".to_string(),
                                    });
                                }
                            });
                        });

                    // Language row
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(MD)
                        .children(|ui| {
                            ui.text(if is_vi { "Ngôn ngữ" } else { "Language" })
                                .text_size(BODY_SM)
                                .text_color(t.on_surface_muted);

                            ui.row().items_center().gap(XS).children(|ui| {
                                let en_active = !is_vi;
                                let vi_active = is_vi;

                                let ((), en_resp) = ui
                                    .container(
                                        Style::row()
                                            .h(30.0)
                                            .rounded(RADIUS_FULL)
                                            .bg(if en_active {
                                                t.nav_active_bg
                                            } else {
                                                t.glass_pill
                                            })
                                            .border(
                                                1.0,
                                                if en_active {
                                                    t.nav_active_border
                                                } else {
                                                    t.glass_border_subtle
                                                },
                                            )
                                            .px(MD)
                                            .items_center(),
                                    )
                                    .hover(|s| s.bg(t.nav_hover_bg))
                                    .children_with_response(|ui| {
                                        ui.text("English")
                                            .text_size(LABEL_SM)
                                            .font_medium()
                                            .text_color(if en_active {
                                                t.on_primary_tint
                                            } else {
                                                t.on_surface
                                            });
                                    });
                                if en_resp.clicked() && is_vi {
                                    state.pending_lang_is_vi = Some(false);
                                    ctx.worker.send(AppCommand::SaveAppSetting {
                                        key: "lang".to_string(),
                                        value: "en".to_string(),
                                    });
                                }

                                let ((), vi_resp) = ui
                                    .container(
                                        Style::row()
                                            .h(30.0)
                                            .rounded(RADIUS_FULL)
                                            .bg(if vi_active {
                                                t.nav_active_bg
                                            } else {
                                                t.glass_pill
                                            })
                                            .border(
                                                1.0,
                                                if vi_active {
                                                    t.nav_active_border
                                                } else {
                                                    t.glass_border_subtle
                                                },
                                            )
                                            .px(MD)
                                            .items_center(),
                                    )
                                    .hover(|s| s.bg(t.nav_hover_bg))
                                    .children_with_response(|ui| {
                                        ui.text("Tiếng Việt")
                                            .text_size(LABEL_SM)
                                            .font_medium()
                                            .text_color(if vi_active {
                                                t.on_primary_tint
                                            } else {
                                                t.on_surface
                                            });
                                    });
                                if vi_resp.clicked() && !is_vi {
                                    state.pending_lang_is_vi = Some(true);
                                    ctx.worker.send(AppCommand::SaveAppSetting {
                                        key: "lang".to_string(),
                                        value: "vi".to_string(),
                                    });
                                }
                            });
                        });
                });

                // Card 2: Local-First POP3 Safety with Read-Only badge
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(14.0)
                        .gap(XS),
                )
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(SM)
                        .children(|ui| {
                            ui.text(if is_vi {
                                "An toàn POP3 cục bộ"
                            } else {
                                "Local-First POP3 Safety"
                            })
                            .text_size(TITLE_SM)
                            .font_semibold()
                            .text_color(t.on_surface);

                            ui.container(
                                Style::row()
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border_subtle)
                                    .rounded(RADIUS_FULL)
                                    .px(SM)
                                    .py(2.0)
                                    .gap(XS)
                                    .items_center(),
                            )
                            .children(|ui| {
                                ui.container(
                                    Style::default()
                                        .w(6.0)
                                        .h(6.0)
                                        .rounded(RADIUS_FULL)
                                        .bg(t.success_dot),
                                );
                                ui.text(if is_vi {
                                    "Chỉ đọc · Tắt DELE"
                                } else {
                                    "Read-Only · DELE Disabled"
                                })
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface);
                            });
                        });

                    ui.text(if is_vi {
                        "Lệnh DELE bị vô hiệu hóa hoàn toàn — SnapMail chỉ đọc thư mới và không bao giờ xóa thư trên máy chủ POP3."
                    } else {
                        "DELE command is strictly disabled — SnapMail fetches messages read-only and never deletes mail from your POP3 server."
                    })
                    .text_size(BODY_SM)
                    .text_color(t.on_surface_muted);
                });

                // Card 3: Keyboard Shortcuts
                ui.container(
                    Style::column()
                        .w_fill()
                        .bg(t.modal_card_bg)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_LG)
                        .p(14.0)
                        .gap(SM),
                )
                .children(|ui| {
                    ui.text(if is_vi {
                        "Phím tắt"
                    } else {
                        "Keyboard Shortcuts"
                    })
                    .text_size(TITLE_SM)
                    .font_semibold()
                    .text_color(t.on_surface);

                    render_shortcut_row(
                        ui,
                        t,
                        "Ctrl+N",
                        if is_vi {
                            "Soạn thư mới"
                        } else {
                            "Compose new message"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "/",
                        if is_vi {
                            "Tìm kiếm thư (FTS5)"
                        } else {
                            "Focus search bar (FTS5)"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "Ctrl+Enter",
                        if is_vi {
                            "Gửi thư đang soạn"
                        } else {
                            "Send message in composer"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "Ctrl+S",
                        if is_vi {
                            "Lưu nháp ngay khi đang soạn"
                        } else {
                            "Save draft in composer"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "Ctrl+Shift+K",
                        if is_vi {
                            "Mở / đóng sổ Danh bạ khi soạn thư"
                        } else {
                            "Toggle Contacts picker in composer"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "Ctrl+Shift+C / B",
                        if is_vi {
                            "Mở & trỏ nhanh vào trường Cc / Bcc"
                        } else {
                            "Show & focus Cc / Bcc field"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "Ctrl+Shift+A / G",
                        if is_vi {
                            "Đính kèm tệp / Đổi nhanh chữ ký"
                        } else {
                            "Attach files / Cycle signature"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "F1 / Ctrl+/",
                        if is_vi {
                            "Mở bảng phím tắt trong cửa sổ soạn thư"
                        } else {
                            "Toggle compose shortcuts cheat-sheet"
                        },
                    );
                    render_shortcut_row(
                        ui,
                        t,
                        "Esc",
                        if is_vi {
                            "Đóng cửa sổ nổi / hủy"
                        } else {
                            "Close modal or dismiss"
                        },
                    );
                });

                // Card 4: Local Data Store
                let data_dir = ctx
                    .data_dir_display
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .or_else(|| {
                        std::env::var("SNAPMAIL_DATA_DIR")
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or_else(|| "./data".to_string());
                render_general_info_card(
                    ui,
                    t,
                    if is_vi {
                        "Lưu trữ dữ liệu"
                    } else {
                        "Local Data Store"
                    },
                    &format!("SQLite WAL + FTS5 + SHA-256 .eml blobs ({data_dir})"),
                );
            });
        });
}

fn render_shortcut_row(ui: &mut Ui, t: &Theme, keys: &str, desc: &str) {
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(MD)
        .children(|ui| {
            ui.text(desc)
                .text_size(BODY_SM)
                .text_color(t.on_surface_muted);

            ui.container(
                Style::row()
                    .bg(t.glass_pill)
                    .border(1.0, t.glass_border_subtle)
                    .rounded(RADIUS_SM)
                    .px(SM)
                    .py(2.0),
            )
            .children(|ui| {
                ui.text(keys)
                    .text_size(MONO_SM)
                    .font_semibold()
                    .text_color(t.on_surface);
            });
        });
}

fn render_general_info_card(ui: &mut Ui, t: &Theme, title: &str, body: &str) {
    ui.container(
        Style::column()
            .w_fill()
            .bg(t.modal_card_bg)
            .border(1.0, t.glass_border_subtle)
            .rounded(RADIUS_LG)
            .p(14.0)
            .gap(XS),
    )
    .children(|ui| {
        ui.text(title)
            .text_size(TITLE_SM)
            .font_semibold()
            .text_color(t.on_surface);
        ui.text(body)
            .text_size(BODY_SM)
            .text_color(t.on_surface_muted);
    });
}

fn parse_hex_color(raw: &str) -> Option<Color> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(Color::hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sender_list_handles_multiline_commas_and_blanks() {
        let raw = "  ketoan@huongvietgroup.com, \n\n @partner-client.vn \r\n billing@vendor.com , ";
        let parsed = parse_sender_list(raw);
        assert_eq!(
            parsed,
            vec![
                "ketoan@huongvietgroup.com",
                "@partner-client.vn",
                "billing@vendor.com",
            ]
        );
    }

    #[test]
    fn open_new_rule_for_sender_prefills_name_and_sender_list() {
        let mut state = SettingsModalState::new();
        state.open_new_rule_for_sender("  vip@client.vn  ");
        assert!(state.is_open);
        assert_eq!(state.active_tab, SettingsTab::MailRules);
        assert_eq!(state.rule_name, "Rule for vip@client.vn");
        assert_eq!(state.rule_sender_list_text, "vip@client.vn");
        assert!(state.editing_rule_id.is_none());
    }

    #[test]
    fn account_settings_form_validation_catches_invalid_inputs() {
        let mut state = SettingsModalState::new();
        state.email = "invalid-email".to_string();
        state.pop3_host = "mail.example.com".to_string();
        state.pop3_port_str = "995".to_string();
        state.smtp_host = "smtp.example.com".to_string();
        state.smtp_port_str = "465".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.email = "user@example.com".to_string();
        state.pop3_host = "   ".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.pop3_host = "mail.example.com".to_string();
        state.pop3_port_str = "99999".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.pop3_port_str = "0".to_string();
        assert!(state.validate_account_form(false).is_err());

        state.pop3_port_str = "995".to_string();
        let valid = state
            .validate_account_form(false)
            .expect("valid form should pass");
        assert_eq!(valid.email, "user@example.com");
        assert_eq!(valid.pop3_port, 995);
        assert_eq!(valid.smtp_port, 465);
    }

    #[test]
    fn default_smtp_port_is_587_starttls_and_dirty_flag_protects_account_edits() {
        let mut state = SettingsModalState::new();
        assert_eq!(state.smtp_port_str, "587");
        assert_eq!(state.smtp_tls, TlsMode::StartTls);

        state.account_form_dirty = true;
        state.email = "edited@company.com".to_string();
        state.on_account_settings_loaded(AccountSettings {
            email: "old@company.com".to_string(),
            ..Default::default()
        });
        assert_eq!(state.email, "edited@company.com");
    }

    #[test]
    fn on_rules_loaded_does_not_clobber_unsaved_new_rule_after_init() {
        let rule = MailRule {
            id: "r1".to_string(),
            name: "Existing".to_string(),
            priority: 10,
            ..Default::default()
        };
        let mut state = SettingsModalState::new();
        state.on_rules_loaded(std::slice::from_ref(&rule));
        assert_eq!(state.editing_rule_id.as_deref(), Some("r1"));

        state.reset_rule_editor(std::slice::from_ref(&rule));
        state.rule_name = "Subject Only".to_string();
        state.rule_subject_contains = "Invoice".to_string();
        state.on_rules_loaded(std::slice::from_ref(&rule));
        assert!(state.editing_rule_id.is_none());
        assert_eq!(state.rule_name, "Subject Only");
    }
}
