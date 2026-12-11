use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::OnceLock;

use cpui::{Color, IconName, Key, Scrollbar, Shortcut, Style, Ui, Waker};
use snapmail_core::{Contact, EmailSignature, OutgoingAttachment};

use crate::i18n::{self, Lang};
use crate::icons::SoftIcons;
use crate::sig_preview::render_rich_signature_preview;
use crate::theme::{
    Theme, LABEL_SM, LG, MD, RADIUS_FULL, RADIUS_LG, RADIUS_MD, RADIUS_SM, RADIUS_XL, SM,
    TITLE_MD, XS,
};

static SOFT_ICONS: OnceLock<SoftIcons> = OnceLock::new();

fn soft_icons() -> &'static SoftIcons {
    SOFT_ICONS.get_or_init(SoftIcons::load)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecipientField {
    #[default]
    To,
    Cc,
    Bcc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeFocusTarget {
    To,
    Cc,
    Bcc,
    Subject,
    Body,
    ContactPicker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComposeVimMode {
    #[default]
    Insert,
    Normal,
}

#[derive(Debug, Clone)]
pub struct ComposeModalState {
    pub draft_id: Option<String>,
    pub account_id: String,
    pub reply_to_message_id: Option<String>,
    pub mode: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub bcc_addrs: String,
    pub to_chips: Vec<String>,
    pub cc_chips: Vec<String>,
    pub bcc_chips: Vec<String>,
    pub show_cc: bool,
    pub show_bcc: bool,
    pub active_recipient_field: RecipientField,
    pub show_contact_picker: bool,
    pub contact_picker_query: String,
    pub picker_selected_idx: usize,
    pub picker_last_query: String,
    pub autocomplete_selected_idx: usize,
    pub autocomplete_last_token: String,
    pub autocomplete_dismissed_token: Option<String>,
    pub selected_signature_id: Option<String>,
    pub applied_signature_text: Option<String>,
    pub show_signature_menu: bool,
    pub draft_saved_indicator: bool,
    pub subject: String,
    pub body: String,
    pub attachments: Vec<OutgoingAttachment>,
    pub attachment_paths: Vec<String>,
    pub status: Option<(bool, String)>,
    pub pending_focus: Option<ComposeFocusTarget>,
    pub focused_field: Option<ComposeFocusTarget>,
    pub show_shortcuts_help: bool,
    pub vim_mode: ComposeVimMode,
    pub normal_selected_field: ComposeFocusTarget,
    pub pending_discard_at: Option<std::time::Instant>,
    pub pending_blur: bool,
    pub pending_caret_end: Option<ComposeFocusTarget>,
}

impl ComposeModalState {
    pub fn new(account_id: String) -> Self {
        Self {
            draft_id: None,
            account_id,
            reply_to_message_id: None,
            mode: "compose".to_string(),
            to_addrs: String::new(),
            cc_addrs: String::new(),
            bcc_addrs: String::new(),
            to_chips: Vec::new(),
            cc_chips: Vec::new(),
            bcc_chips: Vec::new(),
            show_cc: false,
            show_bcc: false,
            active_recipient_field: RecipientField::To,
            show_contact_picker: false,
            contact_picker_query: String::new(),
            picker_selected_idx: 0,
            picker_last_query: String::new(),
            autocomplete_selected_idx: 0,
            autocomplete_last_token: String::new(),
            autocomplete_dismissed_token: None,
            selected_signature_id: None,
            applied_signature_text: None,
            show_signature_menu: false,
            draft_saved_indicator: false,
            subject: String::new(),
            body: String::new(),
            attachments: Vec::new(),
            attachment_paths: Vec::new(),
            status: None,
            pending_focus: Some(ComposeFocusTarget::To),
            focused_field: None,
            show_shortcuts_help: false,
            vim_mode: ComposeVimMode::Insert,
            normal_selected_field: ComposeFocusTarget::To,
            pending_discard_at: None,
            pending_blur: false,
            pending_caret_end: None,
        }
    }

    pub fn hydrate_recipients_from_strings(&mut self) {
        let mut seen = self.existing_chips_email_set();
        let mut take_into = |raw: &mut String, chips: &mut Vec<String>| {
            for part in raw.split([',', ';']) {
                let trimmed = part.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let email = extract_bare_email_lower(trimmed);
                if !email.is_empty() && seen.insert(email) {
                    chips.push(trimmed.to_string());
                }
            }
            raw.clear();
        };
        take_into(&mut self.to_addrs, &mut self.to_chips);
        take_into(&mut self.cc_addrs, &mut self.cc_chips);
        take_into(&mut self.bcc_addrs, &mut self.bcc_chips);
        if !self.cc_chips.is_empty() {
            self.show_cc = true;
        }
        if !self.bcc_chips.is_empty() {
            self.show_bcc = true;
        }
    }

    pub fn combined_to(&self) -> String {
        combine_chips_and_live(&self.to_chips, &self.to_addrs)
    }

    pub fn combined_cc(&self) -> String {
        combine_chips_and_live(&self.cc_chips, &self.cc_addrs)
    }

    pub fn combined_bcc(&self) -> String {
        combine_chips_and_live(&self.bcc_chips, &self.bcc_addrs)
    }

    pub fn has_any_recipient(&self) -> bool {
        !self.to_chips.is_empty()
            || !self.to_addrs.trim().is_empty()
            || !self.cc_chips.is_empty()
            || !self.cc_addrs.trim().is_empty()
            || !self.bcc_chips.is_empty()
            || !self.bcc_addrs.trim().is_empty()
    }

    fn existing_chips_email_set(&self) -> HashSet<String> {
        let mut set = HashSet::new();
        for chip in self
            .to_chips
            .iter()
            .chain(self.cc_chips.iter())
            .chain(self.bcc_chips.iter())
        {
            let email = extract_bare_email_lower(chip);
            if !email.is_empty() {
                set.insert(email);
            }
        }
        set
    }

    pub fn existing_recipient_emails(&self) -> HashSet<String> {
        let mut set = self.existing_chips_email_set();
        for raw in [&self.to_addrs, &self.cc_addrs, &self.bcc_addrs] {
            for part in raw.split([',', ';']) {
                let email = extract_bare_email_lower(part);
                if !email.is_empty() {
                    set.insert(email);
                }
            }
        }
        set
    }

    fn chips_and_live_mut(&mut self, field: RecipientField) -> (&mut Vec<String>, &mut String) {
        match field {
            RecipientField::To => (&mut self.to_chips, &mut self.to_addrs),
            RecipientField::Cc => (&mut self.cc_chips, &mut self.cc_addrs),
            RecipientField::Bcc => (&mut self.bcc_chips, &mut self.bcc_addrs),
        }
    }

    pub fn commit_delimited_recipients(&mut self, field: RecipientField) -> bool {
        let live_has_delim = match field {
            RecipientField::To => self.to_addrs.contains(',') || self.to_addrs.contains(';'),
            RecipientField::Cc => self.cc_addrs.contains(',') || self.cc_addrs.contains(';'),
            RecipientField::Bcc => self.bcc_addrs.contains(',') || self.bcc_addrs.contains(';'),
        };
        if !live_has_delim {
            return false;
        }
        let mut existing = self.existing_chips_email_set();
        for (f, raw) in [
            (RecipientField::To, &self.to_addrs),
            (RecipientField::Cc, &self.cc_addrs),
            (RecipientField::Bcc, &self.bcc_addrs),
        ] {
            if f != field {
                for part in raw.split([',', ';']) {
                    let email = extract_bare_email_lower(part);
                    if !email.is_empty() {
                        existing.insert(email);
                    }
                }
            }
        }

        let (chips, live) = self.chips_and_live_mut(field);
        let raw = std::mem::take(live);
        let mut parts: Vec<&str> = raw.split([',', ';']).collect();
        let trailing = parts.pop().unwrap_or("").trim_start().to_string();
        for seg in parts {
            let trimmed = seg.trim();
            if trimmed.is_empty() {
                continue;
            }
            let email = extract_bare_email_lower(trimmed);
            if !email.is_empty() && existing.insert(email) {
                chips.push(trimmed.to_string());
            }
        }
        *live = trailing;
        let target = focus_target_for_recipient(field);
        self.pending_caret_end = Some(target);
        true
    }

    pub fn commit_live_recipient(&mut self, field: RecipientField) -> bool {
        let trimmed = match field {
            RecipientField::To => self.to_addrs.trim().to_string(),
            RecipientField::Cc => self.cc_addrs.trim().to_string(),
            RecipientField::Bcc => self.bcc_addrs.trim().to_string(),
        };
        if !trimmed.contains('@') {
            return false;
        }
        let existing = self.existing_chips_email_set();
        let email = extract_bare_email_lower(&trimmed);
        let (chips, live) = self.chips_and_live_mut(field);
        if !email.is_empty() && !existing.contains(&email) {
            chips.push(trimmed);
        }
        live.clear();
        let target = focus_target_for_recipient(field);
        self.pending_focus = Some(target);
        self.pending_caret_end = Some(target);
        true
    }

    pub fn pop_last_chip(&mut self, field: RecipientField) -> bool {
        let (chips, live) = self.chips_and_live_mut(field);
        if !live.is_empty() || chips.is_empty() {
            return false;
        }
        chips.pop();
        self.restore_recipient_focus_and_caret(field);
        true
    }

    pub fn remove_chip_at(&mut self, field: RecipientField, idx: usize) -> bool {
        let (chips, _) = self.chips_and_live_mut(field);
        if idx >= chips.len() {
            return false;
        }
        chips.remove(idx);
        self.restore_recipient_focus_and_caret(field);
        true
    }

    fn restore_recipient_focus_and_caret(&mut self, field: RecipientField) {
        let target = focus_target_for_recipient(field);
        self.vim_mode = ComposeVimMode::Insert;
        self.active_recipient_field = field;
        self.normal_selected_field = target;
        self.pending_focus = Some(target);
        self.pending_caret_end = Some(target);
        self.pending_blur = false;
    }

    pub fn recommended_initial_focus(&self) -> ComposeFocusTarget {
        if self.to_chips.is_empty() && self.to_addrs.trim().is_empty() {
            ComposeFocusTarget::To
        } else if self.subject.trim().is_empty() {
            ComposeFocusTarget::Subject
        } else {
            ComposeFocusTarget::Body
        }
    }

    pub fn refresh_initial_focus(&mut self) {
        let target = self.recommended_initial_focus();
        self.pending_focus = Some(target);
        self.normal_selected_field = target;
        self.vim_mode = ComposeVimMode::Insert;
        self.pending_blur = false;
    }

    pub fn enter_normal_mode(&mut self) {
        if let Some(focused) = self.focused_field {
            if focused != ComposeFocusTarget::ContactPicker {
                self.normal_selected_field = focused;
            }
        }
        self.vim_mode = ComposeVimMode::Normal;
        self.pending_blur = true;
        self.pending_focus = None;
        self.pending_discard_at = None;
    }

    pub fn enter_insert_mode(&mut self, target: ComposeFocusTarget) {
        self.vim_mode = ComposeVimMode::Insert;
        match target {
            ComposeFocusTarget::To => {
                self.active_recipient_field = RecipientField::To;
                self.normal_selected_field = ComposeFocusTarget::To;
                self.show_contact_picker = false;
            }
            ComposeFocusTarget::Cc => {
                self.show_cc = true;
                self.active_recipient_field = RecipientField::Cc;
                self.normal_selected_field = ComposeFocusTarget::Cc;
                self.show_contact_picker = false;
            }
            ComposeFocusTarget::Bcc => {
                self.show_bcc = true;
                self.active_recipient_field = RecipientField::Bcc;
                self.normal_selected_field = ComposeFocusTarget::Bcc;
                self.show_contact_picker = false;
            }
            ComposeFocusTarget::Subject | ComposeFocusTarget::Body => {
                self.normal_selected_field = target;
                self.show_contact_picker = false;
            }
            ComposeFocusTarget::ContactPicker => {
                self.show_contact_picker = true;
            }
        }
        self.pending_focus = Some(target);
        self.pending_blur = false;
        self.pending_discard_at = None;
    }

    pub fn step_normal_selection(&mut self, delta: i32, show_cc: bool, show_bcc: bool) {
        let mut fields = vec![ComposeFocusTarget::To];
        if show_cc {
            fields.push(ComposeFocusTarget::Cc);
        }
        if show_bcc {
            fields.push(ComposeFocusTarget::Bcc);
        }
        fields.push(ComposeFocusTarget::Subject);
        fields.push(ComposeFocusTarget::Body);

        let cur_idx = fields
            .iter()
            .position(|&f| f == self.normal_selected_field)
            .unwrap_or(0);
        let next_idx = if delta > 0 {
            (cur_idx + 1).min(fields.len() - 1)
        } else if delta < 0 {
            cur_idx.saturating_sub(1)
        } else {
            cur_idx
        };
        self.normal_selected_field = fields[next_idx];
    }

    pub fn is_pending_discard(&self, now: std::time::Instant) -> bool {
        self.pending_discard_at
            .map(|t| now.duration_since(t) <= std::time::Duration::from_millis(1200))
            .unwrap_or(false)
    }

    pub fn handle_normal_discard_key(&mut self, now: std::time::Instant) -> bool {
        if self.is_pending_discard(now) {
            self.pending_discard_at = None;
            true
        } else {
            self.pending_discard_at = Some(now);
            false
        }
    }

    pub fn cycle_signature(&mut self, signatures: &[EmailSignature]) {
        if signatures.is_empty() {
            self.apply_signature(None);
            return;
        }
        let next_idx = match self
            .selected_signature_id
            .as_deref()
            .and_then(|id| signatures.iter().position(|s| s.id == id))
        {
            None => Some(0),
            Some(idx) if idx + 1 < signatures.len() => Some(idx + 1),
            Some(_) => None,
        };
        match next_idx {
            Some(i) => self.apply_signature(Some(&signatures[i])),
            None => self.apply_signature(None),
        }
    }

    pub fn apply_signature(&mut self, sig: Option<&EmailSignature>) {
        // 1. Strip previously applied signature block if present
        if let Some(old_sig) = self.applied_signature_text.take() {
            let trimmed_old = old_sig.trim_end();
            if !trimmed_old.is_empty() {
                let block = format!("-- \n{trimmed_old}");
                let variants = [
                    format!("\n\n{block}\n\n"),
                    format!("\n\n{block}"),
                    format!("{block}\n\n"),
                    block,
                ];
                for variant in &variants {
                    if let Some(pos) = self.body.find(variant.as_str()) {
                        let replacement = if variant.starts_with("\n\n") && variant.ends_with("\n\n")
                        {
                            "\n\n"
                        } else {
                            ""
                        };
                        self.body.replace_range(pos..pos + variant.len(), replacement);
                        break;
                    }
                }
            }
        }

        // 2. Insert new signature above quoted text if present, otherwise at end
        let Some(new_sig) = sig else {
            self.selected_signature_id = None;
            return;
        };
        self.selected_signature_id = Some(new_sig.id.clone());
        if new_sig.is_rich() {
            self.applied_signature_text = None;
            return;
        }
        let sig_body = new_sig.body.trim_end();
        if sig_body.is_empty() {
            self.applied_signature_text = None;
            return;
        }
        self.applied_signature_text = Some(sig_body.to_string());
        let block = format!("-- \n{sig_body}");

        if let Some(quote_idx) = find_quoted_reply_offset(&self.body) {
            let before = self.body[..quote_idx].trim_end_matches('\n');
            let quoted = self.body[quote_idx..].trim_start_matches('\n');
            if before.is_empty() {
                self.body = format!("\n\n{block}\n\n{quoted}");
            } else {
                self.body = format!("{before}\n\n{block}\n\n{quoted}");
            }
        } else {
            let trimmed = self.body.trim_end_matches('\n');
            if trimmed.is_empty() {
                self.body = format!("\n\n{block}");
            } else {
                self.body = format!("{trimmed}\n\n{block}");
            }
        }
    }

    fn active_field_mut(&mut self) -> &mut String {
        match self.active_recipient_field {
            RecipientField::To => &mut self.to_addrs,
            RecipientField::Cc => &mut self.cc_addrs,
            RecipientField::Bcc => &mut self.bcc_addrs,
        }
    }

    fn active_field_str(&self) -> &str {
        match self.active_recipient_field {
            RecipientField::To => &self.to_addrs,
            RecipientField::Cc => &self.cc_addrs,
            RecipientField::Bcc => &self.bcc_addrs,
        }
    }

    fn active_recipient_focus_target(&self) -> ComposeFocusTarget {
        match self.active_recipient_field {
            RecipientField::To => ComposeFocusTarget::To,
            RecipientField::Cc => ComposeFocusTarget::Cc,
            RecipientField::Bcc => ComposeFocusTarget::Bcc,
        }
    }
}

fn next_focus_field(
    current: ComposeFocusTarget,
    show_cc: bool,
    show_bcc: bool,
) -> ComposeFocusTarget {
    match current {
        ComposeFocusTarget::To => {
            if show_cc {
                ComposeFocusTarget::Cc
            } else if show_bcc {
                ComposeFocusTarget::Bcc
            } else {
                ComposeFocusTarget::Subject
            }
        }
        ComposeFocusTarget::Cc => {
            if show_bcc {
                ComposeFocusTarget::Bcc
            } else {
                ComposeFocusTarget::Subject
            }
        }
        ComposeFocusTarget::Bcc => ComposeFocusTarget::Subject,
        ComposeFocusTarget::Subject | ComposeFocusTarget::Body | ComposeFocusTarget::ContactPicker => {
            ComposeFocusTarget::Body
        }
    }
}

fn prev_focus_field(
    current: ComposeFocusTarget,
    show_cc: bool,
    show_bcc: bool,
) -> ComposeFocusTarget {
    match current {
        ComposeFocusTarget::Body => ComposeFocusTarget::Subject,
        ComposeFocusTarget::Subject => {
            if show_bcc {
                ComposeFocusTarget::Bcc
            } else if show_cc {
                ComposeFocusTarget::Cc
            } else {
                ComposeFocusTarget::To
            }
        }
        ComposeFocusTarget::Bcc => {
            if show_cc {
                ComposeFocusTarget::Cc
            } else {
                ComposeFocusTarget::To
            }
        }
        ComposeFocusTarget::Cc | ComposeFocusTarget::To | ComposeFocusTarget::ContactPicker => {
            ComposeFocusTarget::To
        }
    }
}

fn find_quoted_reply_offset(body: &str) -> Option<usize> {
    let markers = [
        "\nOn ",
        "\nVào ",
        "\n-----Original Message-----",
        "\n----- Forwarded",
        "\n> ",
    ];
    markers
        .iter()
        .filter_map(|m| body.find(m))
        .min()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeModalAction {
    None,
    Close,
    Send,
    SaveDraft,
    Discard,
    PickFiles,
}

pub fn format_attachment_size(bytes: usize) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
}

pub fn guess_mime_type(filename: &str) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "txt" | "log" => "text/plain; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "json" => "application/json",
        "html" | "htm" => "text/html; charset=utf-8",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "eml" => "message/rfc822",
        _ => "application/octet-stream",
    }
}

pub fn load_outgoing_attachments_with_paths(
    paths: &[PathBuf],
) -> (Vec<(OutgoingAttachment, String)>, Vec<String>) {
    let mut loaded = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment.bin")
            .to_string();
        match fs::read(path) {
            Ok(bytes) => {
                let content_type = guess_mime_type(&filename).to_string();
                loaded.push((
                    OutgoingAttachment {
                        filename,
                        content_type,
                        bytes,
                    },
                    path.to_string_lossy().to_string(),
                ));
            }
            Err(err) => {
                errors.push(format!("{filename}: {err}"));
            }
        }
    }
    (loaded, errors)
}

pub fn load_outgoing_attachments(paths: &[PathBuf]) -> (Vec<OutgoingAttachment>, Vec<String>) {
    let (with_paths, errors) = load_outgoing_attachments_with_paths(paths);
    let loaded = with_paths.into_iter().map(|(att, _)| att).collect();
    (loaded, errors)
}

pub fn spawn_pick_files_dialog(waker: Waker) -> Receiver<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("snapmail-file-picker".into())
        .spawn(move || {
            let paths = rfd::FileDialog::new().pick_files().unwrap_or_default();
            let _ = tx.send(paths);
            waker.wake();
        })
        .expect("spawn file picker thread");
    rx
}

pub fn spawn_save_file_dialog(default_name: String, waker: Waker) -> Receiver<Option<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("snapmail-save-dialog".into())
        .spawn(move || {
            let path = rfd::FileDialog::new()
                .set_file_name(&default_name)
                .save_file();
            let _ = tx.send(path);
            waker.wake();
        })
        .expect("spawn save file dialog thread");
    rx
}

fn format_contact_recipient(contact: &Contact) -> String {
    let name = contact.name.trim();
    let email = contact.email.trim();
    if name.is_empty() {
        email.to_string()
    } else {
        format!("{name} <{email}>")
    }
}

fn extract_active_token(raw: &str) -> &str {
    raw.rsplit(',').next().map(str::trim).unwrap_or("")
}

#[cfg(test)]
pub fn replace_last_recipient_token(raw: &str, formatted: &str) -> String {
    match raw.rfind(',') {
        Some(idx) => {
            let prefix = raw[..=idx].trim_end();
            format!("{prefix} {formatted}, ")
        }
        None => format!("{formatted}, "),
    }
}

fn extract_bare_email_lower(raw: &str) -> String {
    let trimmed = raw.trim();
    let candidate = if let Some((_, rest)) = trimmed.rsplit_once('<') {
        if let Some((addr, _)) = rest.split_once('>') {
            addr.trim()
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    candidate.to_ascii_lowercase()
}

#[cfg(test)]
pub fn existing_recipient_emails(to: &str, cc: &str, bcc: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for raw in [to, cc, bcc] {
        for part in raw.split(',') {
            let email = extract_bare_email_lower(part);
            if !email.is_empty() {
                set.insert(email);
            }
        }
    }
    set
}

pub fn deduplicate_recipients(
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut seen = HashSet::new();
    let filter_vec = |items: Vec<String>, seen: &mut HashSet<String>| -> Vec<String> {
        let mut out = Vec::new();
        for item in items {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let key = extract_bare_email_lower(trimmed);
            if !key.is_empty() && seen.insert(key) {
                out.push(trimmed.to_string());
            }
        }
        out
    };
    let to_out = filter_vec(to, &mut seen);
    let cc_out = filter_vec(cc, &mut seen);
    let bcc_out = filter_vec(bcc, &mut seen);
    (to_out, cc_out, bcc_out)
}

fn strip_last_recipient_token(raw: &str) -> String {
    match raw.rfind(',') {
        Some(idx) => {
            let prefix = raw[..=idx].trim_end();
            format!("{prefix} ")
        }
        None => String::new(),
    }
}

pub fn insert_contact_into_recipient_field(
    state: &mut ComposeModalState,
    contact: &Contact,
    replace_token: bool,
) -> bool {
    let existing = state.existing_recipient_emails();
    let email_lower = contact.email.trim().to_ascii_lowercase();
    let target = state.active_recipient_focus_target();
    if email_lower.is_empty() || existing.contains(&email_lower) {
        if replace_token {
            let field = state.active_field_mut();
            *field = strip_last_recipient_token(field);
            state.pending_caret_end = Some(target);
        }
        return false;
    }
    let formatted = format_contact_recipient(contact);
    let active_field = state.active_recipient_field;
    let (chips, live) = state.chips_and_live_mut(active_field);
    chips.push(formatted);
    if replace_token {
        *live = strip_last_recipient_token(live);
        if live.trim().is_empty() {
            live.clear();
        }
    }
    state.pending_focus = Some(target);
    state.pending_caret_end = Some(target);
    true
}

fn focus_target_for_recipient(field: RecipientField) -> ComposeFocusTarget {
    match field {
        RecipientField::To => ComposeFocusTarget::To,
        RecipientField::Cc => ComposeFocusTarget::Cc,
        RecipientField::Bcc => ComposeFocusTarget::Bcc,
    }
}

fn combine_chips_and_live(chips: &[String], live: &str) -> String {
    let mut parts: Vec<&str> = chips
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let trimmed_live = live.trim();
    if !trimmed_live.is_empty() {
        parts.push(trimmed_live);
    }
    parts.join(", ")
}

fn chip_display_label(entry: &str) -> &str {
    let trimmed = entry.trim();
    if let Some((name, _)) = trimmed.rsplit_once('<') {
        let name = name.trim().trim_matches('"');
        if !name.is_empty() {
            return name;
        }
    }
    trimmed
}

fn step_selection_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = current.min(len - 1) as isize;
    (cur + delta).rem_euclid(len as isize) as usize
}

fn matching_contacts<'a>(
    contacts: &'a [Contact],
    query: &str,
    excluded_emails: &HashSet<String>,
    limit: usize,
) -> Vec<&'a Contact> {
    let q = query.trim().to_lowercase();
    let include_all = q.is_empty();
    let mut matches: Vec<&Contact> = contacts
        .iter()
        .filter(|c| !excluded_emails.contains(&c.email.trim().to_ascii_lowercase()))
        .filter(|c| {
            include_all
                || c.name.to_lowercase().contains(&q)
                || c.email.to_lowercase().contains(&q)
                || c.company.to_lowercase().contains(&q)
        })
        .collect();
    matches.sort_by(|a, b| {
        b.is_favorite
            .cmp(&a.is_favorite)
            .then_with(|| b.use_count.cmp(&a.use_count))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    matches.truncate(limit);
    matches
}

fn attachment_badge_style(t: Theme, filename: &str) -> (&'static str, Color, Color) {
    let ext = filename
        .rsplit('.')
        .next()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => ("PDF", t.badge_pdf_bg, t.badge_pdf_fg),
        "xls" | "xlsx" => ("XLS", t.badge_xls_bg, t.badge_xls_fg),
        "csv" => ("CSV", t.badge_xls_bg, t.badge_xls_fg),
        "doc" | "docx" => ("DOC", t.badge_doc_bg, t.badge_doc_fg),
        "txt" | "md" | "log" | "rtf" => ("TXT", t.badge_doc_bg, t.badge_doc_fg),
        _ => ("FILE", t.badge_generic_bg, t.badge_generic_fg),
    }
}

fn glass_divider(ui: &mut Ui<'_>, t: Theme) {
    ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));
}

fn field_label(ui: &mut Ui<'_>, t: Theme, text: &str) {
    ui.container(Style::row().w(56.0).justify_end().items_center())
        .children(|ui| {
            ui.text(text)
                .text_size(12.0)
                .font_medium()
                .text_color(t.on_surface_muted);
        });
}

#[allow(clippy::too_many_arguments)]
pub fn render_compose_modal(
    ui: &mut Ui<'_>,
    t: Theme,
    lang: Lang,
    account_display_name: &str,
    account_email: &str,
    contacts: &[Contact],
    signatures: &[EmailSignature],
    state: &mut ComposeModalState,
    is_sending: bool,
) -> ComposeModalAction {
    let mut action = ComposeModalAction::None;

    let existing_emails = state.existing_recipient_emails();
    let active_token = extract_active_token(state.active_field_str()).to_string();
    if state.autocomplete_last_token != active_token {
        state.autocomplete_last_token = active_token.clone();
        state.autocomplete_selected_idx = 0;
        state.autocomplete_dismissed_token = None;
    }
    let autocomplete_matches = if !state.show_contact_picker
        && !active_token.is_empty()
        && state.autocomplete_dismissed_token.as_deref() != Some(active_token.as_str())
    {
        matching_contacts(contacts, &active_token, &existing_emails, 5)
    } else {
        Vec::new()
    };
    if !autocomplete_matches.is_empty() {
        state.autocomplete_selected_idx =
            state.autocomplete_selected_idx.min(autocomplete_matches.len() - 1);
    } else {
        state.autocomplete_selected_idx = 0;
    }

    if state.picker_last_query != state.contact_picker_query {
        state.picker_last_query = state.contact_picker_query.clone();
        state.picker_selected_idx = 0;
    }
    let picker_matches = if state.show_contact_picker {
        matching_contacts(contacts, &state.contact_picker_query, &existing_emails, 50)
    } else {
        Vec::new()
    };
    if !picker_matches.is_empty() {
        state.picker_selected_idx = state.picker_selected_idx.min(picker_matches.len() - 1);
    } else {
        state.picker_selected_idx = 0;
    }

    let show_cc_row =
        state.show_cc || !state.cc_chips.is_empty() || !state.cc_addrs.trim().is_empty();
    let show_bcc_row =
        state.show_bcc || !state.bcc_chips.is_empty() || !state.bcc_addrs.trim().is_empty();

    let mut just_blurred = false;
    if state.pending_blur {
        ui.clear_focus();
        state.pending_blur = false;
        state.focused_field = None;
        just_blurred = true;
    }
    if state.vim_mode == ComposeVimMode::Normal && state.pending_focus.is_none() {
        ui.clear_focus();
    }

    if ui.shortcut_pressed(Shortcut::new(Key::Enter).ctrl())
        || ui.shortcut_pressed(Shortcut::command(Key::Enter))
    {
        if !is_sending {
            return ComposeModalAction::Send;
        }
    } else if ui.shortcut_pressed(Shortcut::new('s').ctrl())
        || ui.shortcut_pressed(Shortcut::command('s'))
    {
        state.draft_saved_indicator = true;
        return ComposeModalAction::SaveDraft;
    } else if ui.take_key(Key::F1) {
        state.show_shortcuts_help = !state.show_shortcuts_help;
    } else if state.vim_mode == ComposeVimMode::Normal {
        let now = std::time::Instant::now();
        if ui.shortcut_pressed(Shortcut::new('d')) {
            if state.handle_normal_discard_key(now) {
                return ComposeModalAction::Discard;
            }
        } else {
            let mut handled_other = true;
            if ui.shortcut_pressed(Shortcut::new('t')) {
                state.enter_insert_mode(ComposeFocusTarget::To);
            } else if ui.shortcut_pressed(Shortcut::new('c')) {
                state.enter_insert_mode(ComposeFocusTarget::Cc);
            } else if ui.shortcut_pressed(Shortcut::new('b')) {
                state.enter_insert_mode(ComposeFocusTarget::Bcc);
            } else if ui.shortcut_pressed(Shortcut::new('s')) {
                state.enter_insert_mode(ComposeFocusTarget::Subject);
            } else if ui.shortcut_pressed(Shortcut::new('i'))
                || ui.shortcut_pressed(Shortcut::new('o'))
            {
                state.enter_insert_mode(ComposeFocusTarget::Body);
            } else if ui.shortcut_pressed(Shortcut::new('j')) || ui.take_key(Key::Down) {
                state.step_normal_selection(1, show_cc_row, show_bcc_row);
            } else if ui.shortcut_pressed(Shortcut::new('k')) || ui.take_key(Key::Up) {
                state.step_normal_selection(-1, show_cc_row, show_bcc_row);
            } else if ui.take_key(Key::Enter) {
                let target = state.normal_selected_field;
                state.enter_insert_mode(target);
            } else if ui.shortcut_pressed(Shortcut::new('p'))
                || ui.shortcut_pressed(Shortcut::new('@'))
            {
                state.enter_insert_mode(ComposeFocusTarget::ContactPicker);
            } else if ui.shortcut_pressed(Shortcut::new('a')) {
                state.pending_discard_at = None;
                return ComposeModalAction::PickFiles;
            } else if ui.shortcut_pressed(Shortcut::new('g')) {
                state.cycle_signature(signatures);
            } else if ui.shortcut_pressed(Shortcut::new('w')) {
                state.pending_discard_at = None;
                state.draft_saved_indicator = true;
                return ComposeModalAction::SaveDraft;
            } else if ui.shortcut_pressed(Shortcut::new('?')) {
                state.show_shortcuts_help = !state.show_shortcuts_help;
            } else if ui.shortcut_pressed(Shortcut::new('q')) || ui.take_key(Key::Escape) {
                state.pending_discard_at = None;
                if state.show_shortcuts_help {
                    state.show_shortcuts_help = false;
                    return ComposeModalAction::None;
                }
                if state.show_signature_menu {
                    state.show_signature_menu = false;
                    return ComposeModalAction::None;
                }
                return ComposeModalAction::Close;
            } else {
                handled_other = false;
            }
            if handled_other {
                state.pending_discard_at = None;
            } else if state.pending_discard_at.is_some() && !state.is_pending_discard(now) {
                state.pending_discard_at = None;
            }
        }
    } else if state.show_contact_picker {
        if ui.take_key(Key::Down) {
            state.picker_selected_idx =
                step_selection_index(state.picker_selected_idx, picker_matches.len(), 1);
        } else if ui.take_key(Key::Up) {
            state.picker_selected_idx =
                step_selection_index(state.picker_selected_idx, picker_matches.len(), -1);
        } else if ui.take_key(Key::Enter) || ui.take_key(Key::Tab) {
            if let Some(contact) = picker_matches.get(state.picker_selected_idx).copied() {
                insert_contact_into_recipient_field(state, contact, false);
                state.contact_picker_query.clear();
                state.picker_selected_idx = 0;
            }
        } else if ui.take_key(Key::Escape)
            || ui.shortcut_pressed(Shortcut::new('[').ctrl())
        {
            state.show_contact_picker = false;
            state.enter_normal_mode();
            ui.clear_focus();
            return ComposeModalAction::None;
        }
    } else if !autocomplete_matches.is_empty() {
        if ui.take_key(Key::Down) {
            state.autocomplete_selected_idx = step_selection_index(
                state.autocomplete_selected_idx,
                autocomplete_matches.len(),
                1,
            );
        } else if ui.take_key(Key::Up) {
            state.autocomplete_selected_idx = step_selection_index(
                state.autocomplete_selected_idx,
                autocomplete_matches.len(),
                -1,
            );
        } else if ui.take_key(Key::Enter) || ui.take_key(Key::Tab) {
            if let Some(contact) = autocomplete_matches
                .get(state.autocomplete_selected_idx)
                .copied()
            {
                insert_contact_into_recipient_field(state, contact, true);
                state.autocomplete_selected_idx = 0;
            }
        } else if ui.take_key(Key::Escape)
            || ui.shortcut_pressed(Shortcut::new('[').ctrl())
        {
            state.autocomplete_dismissed_token = Some(active_token.clone());
            return ComposeModalAction::None;
        }
    } else if ui.take_key(Key::Escape) || ui.shortcut_pressed(Shortcut::new('[').ctrl()) {
        if state.show_shortcuts_help {
            state.show_shortcuts_help = false;
            return ComposeModalAction::None;
        }
        if state.show_signature_menu {
            state.show_signature_menu = false;
            return ComposeModalAction::None;
        }
        state.enter_normal_mode();
        just_blurred = true;
        ui.clear_focus();
        state.focused_field = None;
    } else if let Some(cur_focus) = state.focused_field {
        if ui.shortcut_pressed(Shortcut::new(Key::Tab).shift()) {
            let _ = ui.take_key(Key::Tab);
            state.pending_focus = Some(prev_focus_field(cur_focus, show_cc_row, show_bcc_row));
        } else if cur_focus != ComposeFocusTarget::Body && ui.take_key(Key::Tab) {
            state.pending_focus = Some(next_focus_field(cur_focus, show_cc_row, show_bcc_row));
        }
    }

    let (win_w, win_h) = ui.window_size();
    let modal_w = 760.0_f32.min(win_w - 48.0).max(480.0);
    let modal_h = 680.0_f32.min(win_h - 48.0).max(440.0);

    let from_display = if account_display_name.trim().is_empty() {
        account_email.to_string()
    } else {
        format!("{} <{}>", account_display_name.trim(), account_email)
    };

    let has_error = matches!(state.status, Some((true, _)));

    let mut remove_att_idx: Option<usize> = None;

    ui.container(
        Style::column()
            .absolute()
            .top(0.0)
            .left(0.0)
            .w(win_w)
            .h(win_h)
            .bg(t.scrim)
            .items_center()
            .justify_center(),
    )
    .children(|ui| {
        ui.container(
            Style::column()
                .w(modal_w)
                .h(modal_h)
                .bg(t.modal_surface)
                .border(1.0, t.modal_border)
                .rounded(RADIUS_XL)
                .p(1.0)
                .overflow_hidden(),
        )
        .children(|ui| {
            ui.container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .rounded(RADIUS_XL - 1.0)
                    .overflow_hidden(),
            )
            .children(|ui| {
                // 1. Frosted Modal Header
                ui.container(
                    Style::row()
                        .w_fill()
                        .bg(t.modal_sidebar)
                        .rounded_t(RADIUS_XL - 1.0)
                        .px(LG)
                        .py(MD)
                        .items_center()
                        .justify_between()
                        .gap(MD),
                )
                .children(|ui| {
                    ui.row().items_center().gap(SM).children(|ui| {
                        let icons = soft_icons();
                        ui.container(
                            Style::row()
                                .size(26.0, 26.0)
                                .rounded(8.0)
                                .bg(t.compose_btn_bg)
                                .items_center()
                                .justify_center(),
                        )
                        .children(|ui| {
                            if let Some(bmp) = icons.compose_plus.as_ref().or(icons.sent.as_ref()) {
                                ui.image(bmp).size(18.0, 18.0).alt("Compose");
                            } else {
                                ui.icon(IconName::Send).size(14).text_color(t.on_primary);
                            }
                        });

                        ui.text(i18n::compose_title(lang))
                            .text_size(TITLE_MD)
                            .font_semibold()
                            .text_color(t.on_surface);

                        ui.container(
                            Style::row()
                                .bg(t.glass_pill)
                                .border(1.0, t.glass_border_subtle)
                                .rounded(RADIUS_FULL)
                                .px(SM)
                                .py(3.0)
                                .gap(6.0)
                                .items_center(),
                        )
                        .children(|ui| {
                            ui.container(
                                Style::row()
                                    .size(6.0, 6.0)
                                    .rounded(RADIUS_FULL)
                                    .bg(t.primary),
                            );
                            ui.text(i18n::compose_from_prefix(lang))
                                .text_size(11.0)
                                .text_color(t.on_surface_muted);
                            ui.text(from_display)
                                .text_size(11.0)
                                .mono()
                                .text_color(t.on_surface)
                                .truncate();
                        });
                    });

                    ui.row().items_center().gap(SM).children(|ui| {
                        match state.status {
                            Some((false, ref msg)) => {
                                ui.text(msg)
                                    .text_size(11.0)
                                    .text_color(t.on_surface_muted)
                                    .tabular_nums(true);
                            }
                            None => {
                                ui.text(i18n::compose_ready_label(lang))
                                    .text_size(11.0)
                                    .text_color(t.on_surface_muted);
                            }
                            Some((true, _)) => {}
                        }

                        // Vim Mode Badge (INSERT / NORMAL / NORMAL · d-)
                        let is_normal = state.vim_mode == ComposeVimMode::Normal;
                        let pending_dd =
                            is_normal && state.is_pending_discard(std::time::Instant::now());
                        let mode_label = if pending_dd {
                            "NORMAL · d-"
                        } else if is_normal {
                            "NORMAL"
                        } else {
                            "INSERT"
                        };
                        let (mode_bg, mode_border, mode_fg) = if is_normal {
                            (
                                t.modal_card_bg.mix(t.danger_text, if t.is_dark { 0.24 } else { 0.14 }),
                                t.danger_text,
                                t.danger_text,
                            )
                        } else {
                            (t.primary_tint, t.card_selected_border, t.on_primary_tint)
                        };
                        let ((), mode_pill_resp) = ui
                            .container(
                                Style::row()
                                    .h(24.0)
                                    .rounded(RADIUS_FULL)
                                    .bg(mode_bg)
                                    .border(1.0, mode_border)
                                    .px(SM)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.text(mode_label)
                                    .text_size(10.0)
                                    .mono()
                                    .font_semibold()
                                    .text_color(mode_fg);
                            });
                        ui.tooltip(&mode_pill_resp, i18n::compose_vim_mode_tip(lang));
                        if mode_pill_resp.clicked() {
                            if is_normal {
                                let target = state.normal_selected_field;
                                state.enter_insert_mode(target);
                            } else {
                                state.enter_normal_mode();
                            }
                        }

                        let ((), shortcuts_pill_resp) = ui
                            .container(
                                Style::row()
                                    .h(26.0)
                                    .rounded(RADIUS_FULL)
                                    .bg(if state.show_shortcuts_help {
                                        t.primary_tint
                                    } else {
                                        t.glass_pill
                                    })
                                    .border(
                                        1.0,
                                        if state.show_shortcuts_help {
                                            t.card_selected_border
                                        } else {
                                            t.glass_border_subtle
                                        },
                                    )
                                    .px(SM)
                                    .gap(4.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.text("?")
                                    .text_size(11.0)
                                    .font_semibold()
                                    .text_color(if state.show_shortcuts_help {
                                        t.on_primary_tint
                                    } else {
                                        t.on_surface_muted
                                    });
                                ui.text(i18n::compose_shortcuts_btn(lang))
                                    .text_size(11.0)
                                    .font_medium()
                                    .text_color(if state.show_shortcuts_help {
                                        t.on_primary_tint
                                    } else {
                                        t.on_surface_muted
                                    });
                            });
                        ui.tooltip(&shortcuts_pill_resp, i18n::compose_shortcuts_tip(lang));
                        if shortcuts_pill_resp.clicked() {
                            state.show_shortcuts_help = !state.show_shortcuts_help;
                        }

                        ui.container(
                            Style::row()
                                .size(28.0, 28.0)
                                .rounded(RADIUS_FULL)
                                .bg(t.glass_pill)
                                .border(1.0, t.glass_border_subtle)
                                .items_center()
                                .justify_center(),
                        )
                        .children(|ui| {
                            if ui
                                .button("")
                                .icon(IconName::Close)
                                .icon_only()
                                .tooltip(i18n::compose_close_tip(lang))
                                .ghost()
                                .small()
                                .clicked()
                            {
                                action = ComposeModalAction::Close;
                            }
                        });
                    });
                });

                glass_divider(ui, t);

                if state.show_shortcuts_help {
                    render_compose_shortcuts_strip(ui, t, lang, state);
                    glass_divider(ui, t);
                }

                // Main content stack
                let shortcuts_h = if state.show_shortcuts_help { 176.0 } else { 0.0 };
                let error_h = if has_error { 44.0 } else { 0.0 };
                let chip_row_extra = |chips: &[String]| -> f32 {
                    if chips.is_empty() {
                        0.0
                    } else {
                        (((chips.len() + 1) / 3) as f32) * 28.0
                    }
                };
                let fields_card_h = 78.0
                    + chip_row_extra(&state.to_chips)
                    + if show_cc_row {
                        39.0 + chip_row_extra(&state.cc_chips)
                    } else {
                        0.0
                    }
                    + if show_bcc_row {
                        39.0 + chip_row_extra(&state.bcc_chips)
                    } else {
                        0.0
                    };
                let autocomplete_h = if autocomplete_matches.is_empty() {
                    0.0
                } else {
                    (autocomplete_matches.len() as f32 * 34.0) + 12.0
                };
                let picker_h = if state.show_contact_picker { 176.0 } else { 0.0 };
                let att_strip_h = if state.attachments.is_empty() {
                    0.0
                } else {
                    60.0
                };
                let sig_menu_h = if state.show_signature_menu { 120.0 } else { 0.0 };
                let body_h = (modal_h
                    - 54.0
                    - 60.0
                    - shortcuts_h
                    - error_h
                    - fields_card_h
                    - autocomplete_h
                    - picker_h
                    - att_strip_h
                    - sig_menu_h
                    - 44.0)
                    .max(96.0);

                ui.container(
                    Style::column()
                        .w_fill()
                        .h_fill()
                        .px(LG)
                        .py(MD)
                        .gap(SM),
                )
                .children(|ui| {
                    if let Some((true, ref msg)) = state.status {
                        ui.container(
                            Style::row()
                                .w_fill()
                                .bg(t.danger_hover_bg)
                                .border(1.0, t.danger_text)
                                .rounded(RADIUS_LG)
                                .px(MD)
                                .py(SM)
                                .items_center()
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.text(msg)
                                .text_size(LABEL_SM)
                                .font_medium()
                                .text_color(t.danger_text)
                                .tabular_nums(true);
                        });
                    }

                    // 2. Header Input Fields Card (To, Cc, Bcc, Subject)
                    ui.container(
                        Style::column()
                            .w_fill()
                            .min_h(fields_card_h)
                            .bg(t.modal_card_bg)
                            .border(1.0, t.glass_border_subtle)
                            .rounded(RADIUS_LG),
                    )
                    .children(|ui| {
                        let allow_enter_commit = autocomplete_matches.is_empty()
                            && !state.show_contact_picker
                            && state.vim_mode == ComposeVimMode::Insert;

                        // To row + Contacts picker button + Cc/Bcc toggles
                        let to_normal_sel = state.vim_mode == ComposeVimMode::Normal
                            && state.normal_selected_field == ComposeFocusTarget::To;
                        ui.container(
                            Style::row()
                                .w_fill()
                                .min_h(38.0)
                                .px(MD)
                                .py(6.0)
                                .when(to_normal_sel, |s| s.bg(t.nav_active_bg))
                                .items_center()
                                .justify_between()
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.row().w_fill().min_w(0.0).items_center().gap(MD).children(|ui| {
                                field_label(ui, t, i18n::compose_to_label(lang));
                                render_recipient_chips_and_input(
                                    ui,
                                    t,
                                    lang,
                                    state,
                                    RecipientField::To,
                                    just_blurred,
                                    allow_enter_commit,
                                );
                            });

                            ui.row().items_center().gap(XS).children(|ui| {
                                let contacts_btn = ui
                                    .button(i18n::compose_contacts_btn(lang))
                                    .small()
                                    .tooltip(i18n::compose_contacts_tip(lang));
                                if if state.show_contact_picker {
                                    contacts_btn.outline().clicked()
                                } else {
                                    contacts_btn.ghost().clicked()
                                } {
                                    state.show_contact_picker = !state.show_contact_picker;
                                    if state.show_contact_picker {
                                        state.pending_focus = Some(ComposeFocusTarget::ContactPicker);
                                    } else {
                                        state.pending_focus = Some(state.active_recipient_focus_target());
                                    }
                                }

                                let cc_btn = ui
                                    .button("Cc")
                                    .small()
                                    .tooltip(i18n::compose_cc_tip(lang));
                                if if show_cc_row {
                                    cc_btn.outline().clicked()
                                } else {
                                    cc_btn.ghost().clicked()
                                } {
                                    state.show_cc = !state.show_cc;
                                    if state.show_cc {
                                        state.active_recipient_field = RecipientField::Cc;
                                        state.pending_focus = Some(ComposeFocusTarget::Cc);
                                    }
                                }

                                let bcc_btn = ui
                                    .button("Bcc")
                                    .small()
                                    .tooltip(i18n::compose_bcc_tip(lang));
                                if if show_bcc_row {
                                    bcc_btn.outline().clicked()
                                } else {
                                    bcc_btn.ghost().clicked()
                                } {
                                    state.show_bcc = !state.show_bcc;
                                    if state.show_bcc {
                                        state.active_recipient_field = RecipientField::Bcc;
                                        state.pending_focus = Some(ComposeFocusTarget::Bcc);
                                    }
                                }
                            });
                        });

                        if show_cc_row {
                            glass_divider(ui, t);
                            let cc_normal_sel = state.vim_mode == ComposeVimMode::Normal
                                && state.normal_selected_field == ComposeFocusTarget::Cc;
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .min_h(38.0)
                                    .px(MD)
                                    .py(6.0)
                                    .when(cc_normal_sel, |s| s.bg(t.nav_active_bg))
                                    .items_center()
                                    .gap(MD),
                            )
                            .children(|ui| {
                                field_label(ui, t, "Cc");
                                render_recipient_chips_and_input(
                                    ui,
                                    t,
                                    lang,
                                    state,
                                    RecipientField::Cc,
                                    just_blurred,
                                    allow_enter_commit,
                                );
                            });
                        }

                        if show_bcc_row {
                            glass_divider(ui, t);
                            let bcc_normal_sel = state.vim_mode == ComposeVimMode::Normal
                                && state.normal_selected_field == ComposeFocusTarget::Bcc;
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .min_h(38.0)
                                    .px(MD)
                                    .py(6.0)
                                    .when(bcc_normal_sel, |s| s.bg(t.nav_active_bg))
                                    .items_center()
                                    .gap(MD),
                            )
                            .children(|ui| {
                                field_label(ui, t, "Bcc");
                                render_recipient_chips_and_input(
                                    ui,
                                    t,
                                    lang,
                                    state,
                                    RecipientField::Bcc,
                                    just_blurred,
                                    allow_enter_commit,
                                );
                            });
                        }

                        glass_divider(ui, t);

                        // Subject row
                        let subject_normal_sel = state.vim_mode == ComposeVimMode::Normal
                            && state.normal_selected_field == ComposeFocusTarget::Subject;
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(38.0)
                                .px(MD)
                                .when(subject_normal_sel, |s| s.bg(t.nav_active_bg))
                                .items_center()
                                .gap(MD),
                        )
                        .children(|ui| {
                            field_label(ui, t, i18n::compose_subject_label(lang));
                            let subject_resp = ui
                                .text_input(&mut state.subject)
                                .unframed()
                                .w_fill()
                                .placeholder(i18n::compose_subject_placeholder(lang))
                                .response();
                            if state.pending_focus == Some(ComposeFocusTarget::Subject) {
                                ui.focus(&subject_resp);
                                state.pending_focus = None;
                            }
                            if !just_blurred && subject_resp.focused() {
                                state.focused_field = Some(ComposeFocusTarget::Subject);
                                state.normal_selected_field = ComposeFocusTarget::Subject;
                                state.vim_mode = ComposeVimMode::Insert;
                            }
                        });
                    });

                    // Autocomplete dropdown card directly below recipient rows
                    if !autocomplete_matches.is_empty() {
                        ui.container(
                            Style::column()
                                .w_fill()
                                .bg(t.modal_surface)
                                .border(1.0, t.card_selected_border)
                                .rounded(RADIUS_LG)
                                .p(XS)
                                .gap(2.0),
                        )
                        .children(|ui| {
                            let mut clicked_contact: Option<&Contact> = None;
                            for (idx, contact) in autocomplete_matches.iter().enumerate() {
                                let is_sel = idx == state.autocomplete_selected_idx;
                                let ((), row_resp) = ui
                                    .container(
                                        Style::row()
                                            .w_fill()
                                            .h(32.0)
                                            .when(is_sel, |s| {
                                                s.bg(t.card_selected_bg).border(
                                                    1.0,
                                                    t.card_selected_border,
                                                )
                                            })
                                            .rounded(RADIUS_MD)
                                            .px(SM)
                                            .items_center()
                                            .justify_between()
                                            .gap(SM),
                                    )
                                    .hover(|s| {
                                        if is_sel {
                                            s.bg(t.card_selected_bg)
                                        } else {
                                            s.bg(t.nav_hover_bg)
                                        }
                                    })
                                    .children_with_response(|ui| {
                                        ui.row().items_center().gap(SM).children(|ui| {
                                            if contact.is_favorite {
                                                ui.icon(IconName::Star)
                                                    .size(12.0)
                                                    .text_color(t.primary);
                                            }
                                            let primary = if contact.name.trim().is_empty() {
                                                contact.email.as_str()
                                            } else {
                                                contact.name.as_str()
                                            };
                                            ui.text(primary)
                                                .text_size(LABEL_SM)
                                                .font_semibold()
                                                .text_color(t.on_surface);
                                            ui.text(&contact.email)
                                                .text_size(11.0)
                                                .mono()
                                                .text_color(t.on_surface_muted);
                                        });

                                        ui.row().items_center().gap(SM).children(|ui| {
                                            if !contact.company.trim().is_empty() {
                                                ui.text(&contact.company)
                                                    .text_size(11.0)
                                                    .text_color(t.on_surface_muted);
                                            }
                                            if is_sel {
                                                ui.container(
                                                    Style::row()
                                                        .bg(t.primary_tint)
                                                        .rounded(RADIUS_SM)
                                                        .px(5.0)
                                                        .py(1.0),
                                                )
                                                .children(|ui| {
                                                    ui.text("↵")
                                                        .text_size(10.0)
                                                        .font_semibold()
                                                        .text_color(t.on_primary_tint);
                                                });
                                            }
                                        });
                                    });
                                if row_resp.clicked() {
                                    clicked_contact = Some(*contact);
                                }
                            }
                            if let Some(c) = clicked_contact {
                                insert_contact_into_recipient_field(state, c, true);
                                state.autocomplete_selected_idx = 0;
                            }
                        });
                    }

                    // Quick Contact Picker Panel
                    if state.show_contact_picker {
                        render_quick_contact_picker(ui, t, lang, &picker_matches, state);
                    }

                    // 3. Tactile Glass Attachment Chips
                    if !state.attachments.is_empty() {
                        ui.row().w_fill().items_center().gap(SM).flex_wrap().children(|ui| {
                            for (idx, att) in state.attachments.iter().enumerate() {
                                let size_str = format_attachment_size(att.bytes.len());
                                let (badge_tag, badge_bg, badge_fg) =
                                    attachment_badge_style(t, &att.filename);

                                ui.container(
                                    Style::row()
                                        .bg(t.card_idle_bg)
                                        .border(1.0, t.card_idle_border)
                                        .rounded(RADIUS_LG)
                                        .px(10.0)
                                        .py(6.0)
                                        .gap(8.0)
                                        .items_center(),
                                )
                                .children(|ui| {
                                    ui.container(
                                        Style::row()
                                            .size(26.0, 26.0)
                                            .rounded(RADIUS_MD)
                                            .bg(badge_bg)
                                            .items_center()
                                            .justify_center(),
                                    )
                                    .children(|ui| {
                                        ui.text(badge_tag)
                                            .text_size(9.0)
                                            .font_bold()
                                            .text_color(badge_fg);
                                    });

                                    ui.column().gap(1.0).children(|ui| {
                                        ui.text(&att.filename)
                                            .text_size(12.0)
                                            .font_semibold()
                                            .text_color(t.on_surface);
                                        ui.text(size_str)
                                            .text_size(11.0)
                                            .mono()
                                            .text_color(t.on_surface_muted)
                                            .tabular_nums(true);
                                    });

                                    let ((), remove_resp) = ui
                                        .container(
                                            Style::row()
                                                .size(20.0, 20.0)
                                                .rounded(RADIUS_FULL)
                                                .items_center()
                                                .justify_center(),
                                        )
                                        .children_with_response(|ui| {
                                            ui.text("×")
                                                .text_size(14.0)
                                                .font_semibold()
                                                .text_color(t.danger_text);
                                        });
                                    if remove_resp.clicked() {
                                        remove_att_idx = Some(idx);
                                    }
                                });
                            }
                        });
                    }

                    // 4. Spacious Scrollable Body Editor
                    let active_rich_sig = state
                        .selected_signature_id
                        .as_deref()
                        .and_then(|id| signatures.iter().find(|s| s.id == id && s.is_rich()));
                    let mut extra_h = 0.0_f32;
                    if active_rich_sig.is_some() {
                        extra_h += 146.0;
                    }
                    if !autocomplete_matches.is_empty() {
                        extra_h += (autocomplete_matches.len() as f32 * 34.0 + 16.0).min(120.0);
                    }
                    if state.show_contact_picker {
                        extra_h += 176.0;
                    }
                    let effective_body_h = (body_h - extra_h).max(68.0);
                    let body_normal_sel = state.vim_mode == ComposeVimMode::Normal
                        && state.normal_selected_field == ComposeFocusTarget::Body;
                    ui.container(
                        Style::column()
                            .w_fill()
                            .h(effective_body_h)
                            .bg(t.modal_card_bg)
                            .border(
                                1.0,
                                if body_normal_sel {
                                    t.card_selected_border
                                } else {
                                    t.glass_border_subtle
                                },
                            )
                            .rounded(RADIUS_LG)
                            .p(SM)
                            .overflow_hidden(),
                    )
                    .children(|ui| {
                        ui.scroll()
                            .scrollbar(Scrollbar::Auto)
                            .w_fill()
                            .h_fill()
                            .children(|ui| {
                                let body_resp = ui
                                    .textarea(&mut state.body)
                                    .unframed()
                                    .multiline(12)
                                    .max_rows(30)
                                    .w_fill()
                                    .placeholder(i18n::compose_body_placeholder(lang))
                                    .response();
                                if state.pending_focus == Some(ComposeFocusTarget::Body) {
                                    ui.focus(&body_resp);
                                    state.pending_focus = None;
                                }
                                if !just_blurred && body_resp.focused() {
                                    state.focused_field = Some(ComposeFocusTarget::Body);
                                    state.normal_selected_field = ComposeFocusTarget::Body;
                                    state.vim_mode = ComposeVimMode::Insert;
                                }
                            });
                    });

                    // Live Rich Signature Preview Card (when 2-col or image signature is selected)
                    if let Some(rich_sig) = active_rich_sig {
                        let mut detach_sig = false;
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
                                .children(|ui| {
                                    ui.text(format!(
                                        "{} · {}",
                                        i18n::signatures_rich_badge(lang),
                                        rich_sig.name
                                    ))
                                    .text_size(11.0)
                                    .font_semibold()
                                    .text_color(t.on_surface_muted);

                                    if ui
                                        .button("")
                                        .icon(IconName::Close)
                                        .icon_only()
                                        .tooltip(i18n::signatures_detach_tooltip(lang))
                                        .ghost()
                                        .small()
                                        .clicked()
                                    {
                                        detach_sig = true;
                                    }
                                });
                            render_rich_signature_preview(ui, t, rich_sig);
                        });
                        if detach_sig {
                            state.apply_signature(None);
                        }
                    }

                    // Inline Signature Menu (when open)
                    if state.show_signature_menu {
                        render_signature_selector_panel(ui, t, lang, signatures, state);
                    }
                });

                glass_divider(ui, t);

                // 5. Frosted Footer Action Bar
                ui.container(
                    Style::row()
                        .w_fill()
                        .bg(t.modal_sidebar)
                        .rounded_b(RADIUS_XL - 1.0)
                        .px(LG)
                        .py(MD)
                        .items_center()
                        .justify_between()
                        .gap(SM),
                )
                .children(|ui| {
                    // Left: Attach Files + Signature selector
                    ui.row().items_center().gap(SM).children(|ui| {
                        let ((), attach_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border)
                                    .rounded(RADIUS_LG)
                                    .px(MD)
                                    .gap(6.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.icon(IconName::Paperclip)
                                    .size(13)
                                    .text_color(t.on_surface_muted);
                                ui.text(i18n::compose_attach_btn(lang))
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.on_surface);
                                if !state.attachments.is_empty() {
                                    ui.container(
                                        Style::row()
                                            .bg(t.primary_tint)
                                            .rounded(RADIUS_FULL)
                                            .px(6.0)
                                            .py(1.0)
                                            .items_center()
                                            .justify_center(),
                                    )
                                    .children(|ui| {
                                        ui.text(format!("{}", state.attachments.len()))
                                            .text_size(11.0)
                                            .font_semibold()
                                            .text_color(t.on_primary_tint)
                                            .tabular_nums(true);
                                    });
                                }
                            });
                        ui.tooltip(&attach_resp, i18n::compose_attach_tip(lang));
                        if attach_resp.clicked() {
                            action = ComposeModalAction::PickFiles;
                        }

                        // Signature selector pill
                        let active_sig_name = state
                            .selected_signature_id
                            .as_deref()
                            .and_then(|id| signatures.iter().find(|s| s.id == id))
                            .map(|s| s.name.as_str())
                            .unwrap_or_else(|| i18n::compose_signature_none(lang));
                        let ((), sig_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border)
                                    .rounded(RADIUS_LG)
                                    .px(MD)
                                    .gap(6.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.icon(IconName::Edit)
                                    .size(12)
                                    .text_color(t.on_surface_muted);
                                ui.text(format!(
                                    "{} {}",
                                    i18n::compose_signature_prefix(lang),
                                    active_sig_name
                                ))
                                .text_size(LABEL_SM)
                                .font_medium()
                                .text_color(t.on_surface);
                                ui.icon(IconName::ChevronDown)
                                    .size(12)
                                    .text_color(t.on_surface_muted);
                            });
                        ui.tooltip(&sig_resp, i18n::compose_signature_tip(lang));
                        if sig_resp.clicked() {
                            state.show_signature_menu = !state.show_signature_menu;
                        }
                    });

                    // Right: Discard + Save Draft + Luminous Indigo Send CTA
                    ui.row().items_center().gap(SM).children(|ui| {
                        let ((), discard_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .rounded(RADIUS_LG)
                                    .px(MD)
                                    .gap(5.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.icon(IconName::Trash)
                                    .size(13)
                                    .text_color(t.danger_text);
                                ui.text(i18n::compose_discard_btn(lang))
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.danger_text);
                            });
                        ui.tooltip(&discard_resp, i18n::compose_discard_tip(lang));
                        if discard_resp.clicked() {
                            action = ComposeModalAction::Discard;
                        }

                        let ((), draft_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border)
                                    .rounded(RADIUS_LG)
                                    .px(MD)
                                    .gap(6.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.text(i18n::compose_save_draft_btn(lang))
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.on_surface);
                                if state.draft_saved_indicator {
                                    ui.container(
                                        Style::row()
                                            .bg(t.primary_tint)
                                            .rounded(RADIUS_FULL)
                                            .px(6.0)
                                            .py(1.0),
                                    )
                                    .children(|ui| {
                                        ui.text(i18n::compose_draft_saved_badge(lang))
                                            .text_size(10.0)
                                            .font_semibold()
                                            .text_color(t.on_primary_tint);
                                    });
                                }
                            });
                        ui.tooltip(&draft_resp, i18n::compose_save_draft_tip(lang));
                        if draft_resp.clicked() {
                            state.draft_saved_indicator = true;
                            action = ComposeModalAction::SaveDraft;
                        }

                        let send_bg = if is_sending {
                            t.compose_btn_hover
                        } else {
                            t.compose_btn_bg
                        };
                        let ((), send_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .bg(send_bg)
                                    .rounded(RADIUS_LG)
                                    .px(14.0)
                                    .gap(8.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                ui.icon(IconName::Send)
                                    .size(13)
                                    .text_color(t.on_primary);
                                ui.text(i18n::compose_send_btn(lang, is_sending))
                                    .text_size(LABEL_SM)
                                    .font_semibold()
                                    .text_color(t.on_primary);
                                if !is_sending {
                                    ui.container(
                                        Style::row()
                                            .bg(t.compose_kbd_bg)
                                            .rounded(RADIUS_SM)
                                            .px(6.0)
                                            .py(2.0)
                                            .items_center(),
                                    )
                                    .children(|ui| {
                                        ui.text("Ctrl+↵")
                                            .text_size(10.0)
                                            .mono()
                                            .text_color(t.on_primary);
                                    });
                                }
                            });
                        if send_resp.clicked() && !is_sending {
                            action = ComposeModalAction::Send;
                        }
                    });
                });
            });
        });
    });

    if let Some(idx) = remove_att_idx {
        if idx < state.attachments.len() {
            state.attachments.remove(idx);
        }
        if idx < state.attachment_paths.len() {
            state.attachment_paths.remove(idx);
        }
    }

    action
}

fn render_quick_contact_picker(
    ui: &mut Ui<'_>,
    t: Theme,
    lang: Lang,
    list: &[&Contact],
    state: &mut ComposeModalState,
) {

    ui.container(
        Style::column()
            .w_fill()
            .h(168.0)
            .bg(t.modal_surface)
            .border(1.0, t.card_selected_border)
            .rounded(RADIUS_LG)
            .p(SM)
            .gap(XS),
    )
    .children(|ui| {
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .gap(SM)
            .children(|ui| {
                ui.container(
                    Style::row()
                        .w_fill()
                        .h(30.0)
                        .bg(t.glass_pill)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(RADIUS_MD)
                        .px(SM)
                        .gap(6.0)
                        .items_center(),
                )
                .children(|ui| {
                    ui.icon(IconName::Search)
                        .size(12.0)
                        .text_color(t.on_surface_muted);
                    ui.key("compose_picker_search", |ui| {
                        let picker_resp = ui
                            .text_input(&mut state.contact_picker_query)
                            .unframed()
                            .w_fill()
                            .placeholder(i18n::compose_picker_placeholder(lang))
                            .response();
                        if state.pending_focus == Some(ComposeFocusTarget::ContactPicker) {
                            ui.focus(&picker_resp);
                            state.pending_focus = None;
                        }
                        if picker_resp.focused() {
                            state.focused_field = Some(ComposeFocusTarget::ContactPicker);
                            state.vim_mode = ComposeVimMode::Insert;
                        }
                    });
                });

                if ui
                    .button("")
                    .icon(IconName::Close)
                    .icon_only()
                    .tooltip(i18n::compose_contacts_tip(lang))
                    .ghost()
                    .small()
                    .clicked()
                {
                    state.show_contact_picker = false;
                    state.pending_focus = Some(state.active_recipient_focus_target());
                }
            });

        ui.scroll()
            .scrollbar(Scrollbar::Auto)
            .w_fill()
            .h_fill()
            .children(|ui| {
                if list.is_empty() {
                    ui.text(i18n::compose_picker_empty(lang))
                        .text_size(LABEL_SM)
                        .text_color(t.on_surface_muted);
                } else {
                    ui.column().w_fill().pr(12.0).gap(2.0).children(|ui| {
                        let mut clicked_contact: Option<&Contact> = None;
                        for (idx, contact) in list.iter().enumerate() {
                            let is_sel = idx == state.picker_selected_idx;
                            let ((), row_resp) = ui
                                .container(
                                    Style::row()
                                        .w_fill()
                                        .h(30.0)
                                        .when(is_sel, |s| {
                                            s.bg(t.card_selected_bg).border(
                                                1.0,
                                                t.card_selected_border,
                                            )
                                        })
                                        .rounded(RADIUS_MD)
                                        .px(SM)
                                        .items_center()
                                        .justify_between()
                                        .gap(SM),
                                )
                                .hover(|s| {
                                    if is_sel {
                                        s.bg(t.card_selected_bg)
                                    } else {
                                        s.bg(t.nav_hover_bg)
                                    }
                                })
                                .children_with_response(|ui| {
                                    ui.row().items_center().gap(SM).children(|ui| {
                                        if contact.is_favorite {
                                            ui.icon(IconName::Star)
                                                .size(11.0)
                                                .text_color(t.primary);
                                        }
                                        let label = if contact.name.trim().is_empty() {
                                            contact.email.as_str()
                                        } else {
                                            contact.name.as_str()
                                        };
                                        ui.text(label)
                                            .text_size(LABEL_SM)
                                            .font_medium()
                                            .text_color(t.on_surface);
                                        ui.text(&contact.email)
                                            .text_size(11.0)
                                            .mono()
                                            .text_color(t.on_surface_muted);
                                    });
                                    ui.row().items_center().gap(SM).children(|ui| {
                                        if !contact.company.trim().is_empty() {
                                            ui.text(&contact.company)
                                                .text_size(11.0)
                                                .text_color(t.on_surface_muted);
                                        }
                                        if is_sel {
                                            ui.container(
                                                Style::row()
                                                    .bg(t.primary_tint)
                                                    .rounded(RADIUS_SM)
                                                    .px(5.0)
                                                    .py(1.0),
                                            )
                                            .children(|ui| {
                                                ui.text("↵")
                                                    .text_size(10.0)
                                                    .font_semibold()
                                                    .text_color(t.on_primary_tint);
                                            });
                                        }
                                    });
                                });
                            if row_resp.clicked() {
                                clicked_contact = Some(*contact);
                            }
                        }
                        if let Some(c) = clicked_contact {
                            insert_contact_into_recipient_field(state, c, false);
                            state.contact_picker_query.clear();
                            state.picker_selected_idx = 0;
                        }
                    });
                }
            });
    });
}

fn render_signature_selector_panel(
    ui: &mut Ui<'_>,
    t: Theme,
    lang: Lang,
    signatures: &[EmailSignature],
    state: &mut ComposeModalState,
) {
    ui.container(
        Style::column()
            .w_fill()
            .h(112.0)
            .bg(t.modal_surface)
            .border(1.0, t.card_selected_border)
            .rounded(RADIUS_LG)
            .p(SM)
            .gap(XS),
    )
    .children(|ui| {
        ui.scroll()
            .scrollbar(Scrollbar::Auto)
            .w_fill()
            .h_fill()
            .children(|ui| {
                ui.column().w_fill().pr(12.0).gap(2.0).children(|ui| {
                    let none_selected = state.selected_signature_id.is_none();
                    let ((), none_resp) = ui
                        .container(
                            Style::row()
                                .w_fill()
                                .h(30.0)
                                .when(none_selected, |s| s.bg(t.nav_active_bg))
                                .rounded(RADIUS_MD)
                                .px(SM)
                                .items_center(),
                        )
                        .hover(|s| s.bg(t.nav_hover_bg))
                        .children_with_response(|ui| {
                            ui.text(i18n::compose_signature_none(lang))
                                .text_size(LABEL_SM)
                                .text_color(t.on_surface_muted);
                        });
                    if none_resp.clicked() {
                        state.apply_signature(None);
                        state.show_signature_menu = false;
                    }

                    for sig in signatures {
                        let active = state.selected_signature_id.as_deref() == Some(sig.id.as_str());
                        let ((), sig_resp) = ui
                            .container(
                                Style::row()
                                    .w_fill()
                                    .h(30.0)
                                    .when(active, |s| s.bg(t.nav_active_bg))
                                    .rounded(RADIUS_MD)
                                    .px(SM)
                                    .items_center()
                                    .justify_between(),
                            )
                            .hover(|s| s.bg(t.nav_hover_bg))
                            .children_with_response(|ui| {
                                ui.text(&sig.name)
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.on_surface);
                                if sig.is_default {
                                    ui.text(i18n::signatures_default_badge(lang))
                                        .text_size(10.0)
                                        .text_color(t.primary);
                                }
                            });
                        if sig_resp.clicked() {
                            state.apply_signature(Some(sig));
                            state.show_signature_menu = false;
                        }
                    }
                });
            });
    });
}

#[allow(clippy::too_many_arguments)]
fn render_recipient_chips_and_input(
    ui: &mut Ui<'_>,
    t: Theme,
    lang: Lang,
    state: &mut ComposeModalState,
    field: RecipientField,
    just_blurred: bool,
    allow_enter_commit: bool,
) {
    let target = focus_target_for_recipient(field);
    let field_tag = match field {
        RecipientField::To => "to",
        RecipientField::Cc => "cc",
        RecipientField::Bcc => "bcc",
    };
    let mut remove_idx: Option<usize> = None;
    let mut input_resp: Option<cpui::Response> = None;

    ui.row()
        .w_fill()
        .min_w(0.0)
        .flex_wrap()
        .items_center()
        .gap(XS)
        .children(|ui| {
            let chips = match field {
                RecipientField::To => &state.to_chips,
                RecipientField::Cc => &state.cc_chips,
                RecipientField::Bcc => &state.bcc_chips,
            };
            for (idx, chip) in chips.iter().enumerate() {
                let label = chip_display_label(chip);
                ui.key(("compose_chip", field_tag, chip.as_str()), |ui| {
                    let ((), chip_resp) = ui
                        .container(
                            Style::row()
                                .h(24.0)
                                .bg(t.primary_tint)
                                .border(1.0, t.card_selected_border)
                                .rounded(RADIUS_FULL)
                                .pl(8.0)
                                .pr(4.0)
                                .gap(4.0)
                                .items_center(),
                        )
                        .children_with_response(|ui| {
                            ui.text(label)
                                .text_size(11.0)
                                .font_medium()
                                .text_color(t.on_primary_tint);
                            if ui
                                .button("")
                                .icon(IconName::Close)
                                .icon_only()
                                .tooltip(i18n::compose_remove_chip_tip(lang))
                                .ghost()
                                .small()
                                .clicked()
                            {
                                remove_idx = Some(idx);
                            }
                        });
                    ui.tooltip(&chip_resp, chip.as_str());
                });
            }

            let placeholder = match field {
                RecipientField::To if state.to_chips.is_empty() => i18n::compose_to_placeholder(lang),
                RecipientField::Cc if state.cc_chips.is_empty() => i18n::compose_to_placeholder(lang),
                RecipientField::Bcc if state.bcc_chips.is_empty() => i18n::compose_to_placeholder(lang),
                _ => "",
            };
            let (prev_val, resp) = ui.key(("compose_recipient_input", field_tag), |ui| {
                let live = match field {
                    RecipientField::To => &mut state.to_addrs,
                    RecipientField::Cc => &mut state.cc_addrs,
                    RecipientField::Bcc => &mut state.bcc_addrs,
                };
                let prev = live.clone();
                let resp = ui
                    .container(Style::row().w_fill().min_w(120.0))
                    .children(|ui| {
                        ui.text_input(live)
                            .unframed()
                            .w_fill()
                            .placeholder(placeholder)
                            .response()
                    });
                (prev, resp)
            });

            let live_len = match field {
                RecipientField::To => state.to_addrs.len(),
                RecipientField::Cc => state.cc_addrs.len(),
                RecipientField::Bcc => state.bcc_addrs.len(),
            };
            if state.pending_focus == Some(target) {
                ui.focus(&resp);
                ui.select_text(&resp, live_len..live_len);
                state.pending_focus = None;
                if state.pending_caret_end == Some(target) {
                    state.pending_caret_end = None;
                }
            } else if state.pending_caret_end == Some(target) {
                ui.select_text(&resp, live_len..live_len);
                state.pending_caret_end = None;
            }

            if !just_blurred && resp.focused() {
                state.focused_field = Some(target);
                state.normal_selected_field = target;
                state.vim_mode = ComposeVimMode::Insert;
            }

            let changed = match field {
                RecipientField::To => state.to_addrs != prev_val,
                RecipientField::Cc => state.cc_addrs != prev_val,
                RecipientField::Bcc => state.bcc_addrs != prev_val,
            };
            if resp.clicked() || changed {
                state.active_recipient_field = field;
            }

            if changed {
                state.commit_delimited_recipients(field);
            }

            if resp.focused() && allow_enter_commit {
                let is_live_empty = match field {
                    RecipientField::To => state.to_addrs.is_empty(),
                    RecipientField::Cc => state.cc_addrs.is_empty(),
                    RecipientField::Bcc => state.bcc_addrs.is_empty(),
                };
                let has_chips = match field {
                    RecipientField::To => !state.to_chips.is_empty(),
                    RecipientField::Cc => !state.cc_chips.is_empty(),
                    RecipientField::Bcc => !state.bcc_chips.is_empty(),
                };
                if is_live_empty && has_chips && ui.take_key(Key::Backspace) {
                    if state.pop_last_chip(field) {
                        ui.focus(&resp);
                        ui.select_text(&resp, live_len..live_len);
                    }
                } else if ui.take_key(Key::Enter) {
                    if state.commit_live_recipient(field) {
                        ui.focus(&resp);
                        ui.select_text(&resp, 0..0);
                    }
                }
            }
            input_resp = Some(resp);
        });

    if let Some(idx) = remove_idx {
        if state.remove_chip_at(field, idx) {
            if let Some(ref resp) = input_resp {
                let live_len = match field {
                    RecipientField::To => state.to_addrs.len(),
                    RecipientField::Cc => state.cc_addrs.len(),
                    RecipientField::Bcc => state.bcc_addrs.len(),
                };
                ui.focus(resp);
                ui.select_text(resp, live_len..live_len);
            }
        }
    }
}

fn render_compose_shortcuts_strip(
    ui: &mut Ui<'_>,
    t: Theme,
    lang: Lang,
    state: &mut ComposeModalState,
) {
    let rows = i18n::compose_shortcut_rows(lang);
    let mid = rows.len().div_ceil(2);
    ui.container(
        Style::column()
            .w_fill()
            .bg(t.modal_sidebar)
            .px(LG)
            .py(SM)
            .gap(6.0),
    )
    .children(|ui| {
        ui.row()
            .w_fill()
            .items_center()
            .justify_between()
            .children(|ui| {
                ui.text(i18n::compose_shortcuts_title(lang))
                    .text_size(11.0)
                    .font_semibold()
                    .text_color(t.on_surface);

                if ui
                    .button("")
                    .icon(IconName::Close)
                    .icon_only()
                    .tooltip(i18n::compose_close_tip(lang))
                    .ghost()
                    .small()
                    .clicked()
                {
                    state.show_shortcuts_help = false;
                }
            });

        ui.row().w_fill().gap(LG).items_start().children(|ui| {
            for col in [&rows[..mid], &rows[mid..]] {
                ui.column().w_fill().gap(4.0).children(|ui| {
                    for (keys, desc) in col {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .justify_between()
                            .gap(SM)
                            .children(|ui| {
                                ui.text(*desc)
                                    .text_size(11.0)
                                    .text_color(t.on_surface_muted);
                                ui.container(
                                    Style::row()
                                        .bg(t.glass_pill)
                                        .border(1.0, t.glass_border_subtle)
                                        .rounded(RADIUS_SM)
                                        .px(6.0)
                                        .py(1.0),
                                )
                                .children(|ui| {
                                    ui.text(*keys)
                                        .text_size(10.0)
                                        .mono()
                                        .font_semibold()
                                        .text_color(t.on_surface);
                                });
                            });
                    }
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_attachment_size_formats_bytes_kb_and_mb() {
        assert_eq!(format_attachment_size(0), "0 B");
        assert_eq!(format_attachment_size(512), "512 B");
        assert_eq!(format_attachment_size(1024), "1 KB");
        assert_eq!(format_attachment_size(430_080), "420 KB");
        assert_eq!(format_attachment_size(1_887_437), "1.8 MB");
    }

    #[test]
    fn guess_mime_type_maps_common_extensions_and_falls_back() {
        assert_eq!(guess_mime_type("proposal-v2.pdf"), "application/pdf");
        assert_eq!(guess_mime_type("ARCH.PNG"), "image/png");
        assert_eq!(guess_mime_type("photo.jpeg"), "image/jpeg");
        assert_eq!(
            guess_mime_type("report.xlsx"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        );
        assert_eq!(guess_mime_type("notes.txt"), "text/plain; charset=utf-8");
        assert_eq!(guess_mime_type("bundle.zip"), "application/zip");
        assert_eq!(guess_mime_type("unknown.xyz"), "application/octet-stream");
        assert_eq!(guess_mime_type("noext"), "application/octet-stream");
    }

    #[test]
    fn apply_signature_inserts_swaps_and_removes_cleanly() {
        let sig1 = EmailSignature {
            id: "s1".to_string(),
            name: "Work".to_string(),
            body: "Regards,\nAlice".to_string(),
            ..Default::default()
        };
        let sig2 = EmailSignature {
            id: "s2".to_string(),
            name: "Short".to_string(),
            body: "Best,\nA.".to_string(),
            ..Default::default()
        };

        let mut state = ComposeModalState::new("acc1".to_string());
        state.body = "Hello team,".to_string();
        state.apply_signature(Some(&sig1));
        assert_eq!(state.body, "Hello team,\n\n-- \nRegards,\nAlice");

        state.apply_signature(Some(&sig2));
        assert_eq!(state.body, "Hello team,\n\n-- \nBest,\nA.");

        state.apply_signature(None);
        assert_eq!(state.body, "Hello team,");
    }

    #[test]
    fn apply_signature_places_above_quoted_reply() {
        let sig = EmailSignature {
            id: "s1".to_string(),
            name: "Work".to_string(),
            body: "Alice".to_string(),
            ..Default::default()
        };
        let mut state = ComposeModalState::new("acc1".to_string());
        state.body = "Sounds good.\n\nOn Mon, Bob wrote:\n> Hi".to_string();
        state.apply_signature(Some(&sig));
        assert_eq!(
            state.body,
            "Sounds good.\n\n-- \nAlice\n\nOn Mon, Bob wrote:\n> Hi"
        );
    }

    #[test]
    fn replace_last_recipient_token_preserves_previous_entries() {
        assert_eq!(
            replace_last_recipient_token("ali", "Alice <alice@example.com>"),
            "Alice <alice@example.com>, "
        );
        assert_eq!(
            replace_last_recipient_token("Bob <bob@x.com>, ali", "Alice <alice@example.com>"),
            "Bob <bob@x.com>, Alice <alice@example.com>, "
        );
    }

    #[test]
    fn recipient_deduplication_across_to_cc_bcc_and_keyboard_stepping() {
        let alice = Contact {
            id: "c1".into(),
            name: "Alice".into(),
            email: "Alice@Example.com".into(),
            ..Default::default()
        };
        let bob = Contact {
            id: "c2".into(),
            name: "Bob".into(),
            email: "bob@example.com".into(),
            ..Default::default()
        };
        let contacts = vec![alice.clone(), bob.clone()];

        let mut state = ComposeModalState::new("acc1".into());
        state.to_addrs = "alice@example.com, ".into();
        state.cc_addrs = "Bob <BOB@EXAMPLE.COM>".into();
        state.active_recipient_field = RecipientField::Bcc;

        let existing =
            existing_recipient_emails(&state.to_addrs, &state.cc_addrs, &state.bcc_addrs);
        assert!(existing.contains("alice@example.com"));
        assert!(existing.contains("bob@example.com"));

        assert!(matching_contacts(&contacts, "a", &existing, 5).is_empty());
        assert!(!insert_contact_into_recipient_field(&mut state, &alice, false));
        assert!(state.bcc_addrs.is_empty());

        let (to, cc, bcc) = deduplicate_recipients(
            vec!["Alice <alice@example.com>".into(), "ALICE@example.com".into()],
            vec!["alice@example.com".into(), "bob@example.com".into()],
            vec!["BOB@EXAMPLE.COM".into(), "carol@example.com".into()],
        );
        assert_eq!(to, vec!["Alice <alice@example.com>"]);
        assert_eq!(cc, vec!["bob@example.com"]);
        assert_eq!(bcc, vec!["carol@example.com"]);

        assert_eq!(step_selection_index(0, 3, 1), 1);
        assert_eq!(step_selection_index(2, 3, 1), 0);
        assert_eq!(step_selection_index(0, 3, -1), 2);
    }

    #[test]
    fn switching_from_plain_to_rich_signature_strips_plain_block() {
        let plain = EmailSignature {
            id: "s1".into(),
            name: "Plain".into(),
            body: "Regards,\nAlice".into(),
            ..Default::default()
        };
        let rich = EmailSignature {
            id: "s2".into(),
            name: "Rich".into(),
            layout: snapmail_core::SignatureLayout::TwoColumn,
            left_column: "Alice".into(),
            right_column: "SnapMail".into(),
            ..Default::default()
        };
        let mut state = ComposeModalState::new("acc1".into());
        state.body = "Hello".into();
        state.apply_signature(Some(&plain));
        assert_eq!(state.body, "Hello\n\n-- \nRegards,\nAlice");

        state.apply_signature(Some(&rich));
        assert_eq!(state.body, "Hello");
        assert_eq!(state.selected_signature_id.as_deref(), Some("s2"));
        assert!(state.applied_signature_text.is_none());
    }

    #[test]
    fn smart_initial_pending_focus_selects_first_empty_field() {
        let mut state = ComposeModalState::new("acc1".into());
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::To));
        assert_eq!(state.recommended_initial_focus(), ComposeFocusTarget::To);

        state.to_addrs = "alice@example.com".into();
        state.refresh_initial_focus();
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::Subject));

        state.subject = "Quarterly Sync".into();
        state.refresh_initial_focus();
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::Body));
    }

    #[test]
    fn cycle_signature_rotates_and_updates_body() {
        let sig1 = EmailSignature {
            id: "s1".into(),
            name: "First".into(),
            body: "Cheers,\nAlice".into(),
            ..Default::default()
        };
        let sig2 = EmailSignature {
            id: "s2".into(),
            name: "Second".into(),
            body: "Best,\nAlice Corp".into(),
            ..Default::default()
        };
        let sigs = vec![sig1, sig2];

        let mut state = ComposeModalState::new("acc1".into());
        state.body = "Hello".into();

        state.cycle_signature(&sigs);
        assert_eq!(state.selected_signature_id.as_deref(), Some("s1"));
        assert_eq!(state.body, "Hello\n\n-- \nCheers,\nAlice");

        state.cycle_signature(&sigs);
        assert_eq!(state.selected_signature_id.as_deref(), Some("s2"));
        assert_eq!(state.body, "Hello\n\n-- \nBest,\nAlice Corp");

        state.cycle_signature(&sigs);
        assert!(state.selected_signature_id.is_none());
        assert_eq!(state.body, "Hello");
    }

    #[test]
    fn vim_esc_enters_normal_and_navigation_keys_enter_insert() {
        let mut state = ComposeModalState::new("acc1".into());
        assert_eq!(state.vim_mode, ComposeVimMode::Insert);

        state.focused_field = Some(ComposeFocusTarget::Subject);
        state.enter_normal_mode();
        assert_eq!(state.vim_mode, ComposeVimMode::Normal);
        assert!(state.pending_blur);
        assert!(state.pending_focus.is_none());
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::Subject);

        state.enter_insert_mode(ComposeFocusTarget::To);
        assert_eq!(state.vim_mode, ComposeVimMode::Insert);
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::To));
        assert!(!state.pending_blur);

        state.enter_normal_mode();
        state.enter_insert_mode(ComposeFocusTarget::Cc);
        assert!(state.show_cc);
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::Cc));

        state.enter_normal_mode();
        state.enter_insert_mode(ComposeFocusTarget::Bcc);
        assert!(state.show_bcc);
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::Bcc));

        state.enter_normal_mode();
        state.enter_insert_mode(ComposeFocusTarget::Body);
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::Body));

        state.enter_normal_mode();
        state.enter_insert_mode(ComposeFocusTarget::ContactPicker);
        assert!(state.show_contact_picker);
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::ContactPicker));
    }

    #[test]
    fn vim_double_d_discards_and_other_key_cancels() {
        let mut state = ComposeModalState::new("acc1".into());
        state.enter_normal_mode();
        let t0 = std::time::Instant::now();

        assert!(!state.handle_normal_discard_key(t0));
        assert!(state.is_pending_discard(t0));

        // Another key clears pending_discard_at
        state.pending_discard_at = None;
        assert!(!state.is_pending_discard(t0));

        // Double 'd' within 1.2s triggers discard
        assert!(!state.handle_normal_discard_key(t0));
        assert!(state.handle_normal_discard_key(t0 + std::time::Duration::from_millis(250)));
        assert!(state.pending_discard_at.is_none());
    }

    #[test]
    fn vim_jk_steps_across_visible_fields() {
        let mut state = ComposeModalState::new("acc1".into());
        state.enter_normal_mode();
        state.normal_selected_field = ComposeFocusTarget::To;

        // Without Cc/Bcc: To -> Subject -> Body
        state.step_normal_selection(1, false, false);
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::Subject);
        state.step_normal_selection(1, false, false);
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::Body);
        state.step_normal_selection(1, false, false);
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::Body);

        // With Cc & Bcc stepping up: Body -> Subject -> Bcc -> Cc -> To
        state.step_normal_selection(-1, true, true);
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::Subject);
        state.step_normal_selection(-1, true, true);
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::Bcc);
        state.step_normal_selection(-1, true, true);
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::Cc);
        state.step_normal_selection(-1, true, true);
        assert_eq!(state.normal_selected_field, ComposeFocusTarget::To);
    }

    #[test]
    fn chips_commit_deduplicate_across_fields_and_combine() {
        let mut state = ComposeModalState::new("acc1".into());
        let c1 = Contact {
            id: "1".into(),
            name: "Alice".into(),
            email: "alice@example.com".into(),
            ..Default::default()
        };
        let c2 = Contact {
            id: "2".into(),
            name: "Bob".into(),
            email: "bob@example.com".into(),
            ..Default::default()
        };

        state.active_recipient_field = RecipientField::To;
        state.to_addrs = "ali".into();
        assert!(insert_contact_into_recipient_field(&mut state, &c1, true));
        assert_eq!(state.to_chips, vec!["Alice <alice@example.com>"]);
        assert!(state.to_addrs.is_empty());
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::To));
        assert_eq!(state.pending_caret_end, Some(ComposeFocusTarget::To));

        // Duplicate across Cc is rejected
        state.active_recipient_field = RecipientField::Cc;
        assert!(!insert_contact_into_recipient_field(&mut state, &c1, false));
        assert!(state.cc_chips.is_empty());

        // Second contact in Cc succeeds
        assert!(insert_contact_into_recipient_field(&mut state, &c2, false));
        state.cc_addrs = "charlie@example.com".into();
        assert_eq!(
            state.combined_to(),
            "Alice <alice@example.com>"
        );
        assert_eq!(
            state.combined_cc(),
            "Bob <bob@example.com>, charlie@example.com"
        );
    }

    #[test]
    fn manual_comma_semicolon_commit_and_backspace_pop() {
        let mut state = ComposeModalState::new("acc1".into());
        state.to_addrs = "a@b.com, c@d.com; ".into();
        assert!(state.commit_delimited_recipients(RecipientField::To));
        assert_eq!(state.to_chips, vec!["a@b.com", "c@d.com"]);
        assert!(state.to_addrs.is_empty());
        assert_eq!(state.pending_caret_end, Some(ComposeFocusTarget::To));

        assert!(state.pop_last_chip(RecipientField::To));
        assert_eq!(state.to_chips, vec!["a@b.com"]);

        // Does not pop when live input is non-empty
        state.to_addrs = "x".into();
        assert!(!state.pop_last_chip(RecipientField::To));
        assert_eq!(state.to_chips, vec!["a@b.com"]);
    }

    #[test]
    fn removing_chip_restores_focus_caret_and_insert_mode() {
        let mut state = ComposeModalState::new("acc1".into());
        state.to_chips = vec![
            "Alice <alice@example.com>".into(),
            "Bob <bob@example.com>".into(),
        ];
        state.pending_focus = None;
        state.pending_caret_end = None;
        state.vim_mode = ComposeVimMode::Normal;

        // Removing via × click (`remove_chip_at`) restores Insert + focus + caret
        assert!(state.remove_chip_at(RecipientField::To, 0));
        assert_eq!(state.to_chips, vec!["Bob <bob@example.com>"]);
        assert_eq!(state.vim_mode, ComposeVimMode::Insert);
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::To));
        assert_eq!(state.pending_caret_end, Some(ComposeFocusTarget::To));

        // Reset and remove via Backspace (`pop_last_chip`)
        state.pending_focus = None;
        state.pending_caret_end = None;
        state.vim_mode = ComposeVimMode::Normal;
        assert!(state.pop_last_chip(RecipientField::To));
        assert!(state.to_chips.is_empty());
        assert_eq!(state.vim_mode, ComposeVimMode::Insert);
        assert_eq!(state.pending_focus, Some(ComposeFocusTarget::To));
        assert_eq!(state.pending_caret_end, Some(ComposeFocusTarget::To));
    }
}
