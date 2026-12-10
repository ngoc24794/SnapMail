use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use chrono::{DateTime, Local};
use cpui::{
    Align, App, AppControl, Bitmap, Color, IconName, Key, Scrollbar, Shortcut, Side, Style, Ui,
    Waker,
};
use snapmail_core::{
    AppCommand, AppEvent, Draft, Folder, Label, MailRule, MessageDetail, MessageFilter,
    MessageHeader, OutgoingAttachment, OutgoingMessage, FOLDER_ARCHIVE, FOLDER_DRAFTS,
    FOLDER_INBOX, FOLDER_SENT, FOLDER_TRASH,
};
use snapmail_mime::{
    clean_snippet_text, RichBlock, RichParagraph, RichSpan, RichTable, RichTableCell,
};

use crate::compose_modal::{
    format_attachment_size, load_outgoing_attachments, render_compose_modal,
    spawn_pick_files_dialog, spawn_save_file_dialog, ComposeModalAction, ComposeModalState,
};
use crate::settings_modal::{
    render_settings_modal, SettingsModalState, SettingsRenderCtx, SettingsTab,
};
use crate::theme::{
    parse_hex_color, Theme, BODY_MD, BODY_SM, HEADLINE_LG, LABEL_MD, LABEL_PALETTE, LABEL_SM, LG,
    LIST_PANE_WIDTH, MD, MONO_SM, RADIUS_DEFAULT, RADIUS_FULL, RADIUS_SM, SIDEBAR_WIDTH, SM,
    TITLE_MD, TITLE_SM, XL, XS,
};
use crate::threading::build_threaded_rows;
use crate::worker::{
    load_startup_account_info, LoadedMessagePayload, WorkerEvent, WorkerHandle,
};

const VIEW_CACHE_CAPACITY: usize = 64;

#[derive(Clone)]
struct CachedBitmap {
    cid: String,
    label: String,
    bitmap: Bitmap,
}

struct CachedMessageView {
    detail: MessageDetail,
    primary_blocks: Vec<RichBlock>,
    quoted_blocks: Vec<RichBlock>,
    bitmaps: Vec<CachedBitmap>,
}

struct MessageViewCache {
    capacity: usize,
    entries: HashMap<String, Rc<CachedMessageView>>,
    order: VecDeque<String>,
}

impl MessageViewCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&mut self, id: &str) -> Option<Rc<CachedMessageView>> {
        let view = self.entries.get(id).cloned()?;
        if let Some(pos) = self.order.iter().position(|k| k == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id.to_string());
        Some(view)
    }

    fn contains(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }

    fn insert(&mut self, id: String, view: Rc<CachedMessageView>) {
        if self.entries.contains_key(&id) {
            if let Some(pos) = self.order.iter().position(|k| k == &id) {
                self.order.remove(pos);
            }
        } else if self.entries.len() >= self.capacity {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(id.clone());
        self.entries.insert(id, view);
    }
}

fn load_brand_logo() -> Option<Bitmap> {
    let dyn_img = image::load_from_memory(include_bytes!("../assets/snapmail-icon-64.png")).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Bitmap::from_rgba(w, h, rgba.into_raw())
}

fn build_cached_view(payload: LoadedMessagePayload) -> Rc<CachedMessageView> {
    let bitmaps = payload
        .inline_images
        .into_iter()
        .filter(|img| img.width > 0 && img.height > 0)
        .filter_map(|img| {
            Bitmap::from_rgba(img.width, img.height, img.rgba).map(|bitmap| CachedBitmap {
                cid: img.cid,
                label: img.label,
                bitmap,
            })
        })
        .collect();
    Rc::new(CachedMessageView {
        detail: payload.detail,
        primary_blocks: payload.primary_blocks,
        quoted_blocks: payload.quoted_blocks,
        bitmaps,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NavTarget {
    Folder(String),
    Starred,
    Label(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ListFilterPill {
    All,
    Unread,
    Attachments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    En,
    Vi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickFilesTarget {
    ComposeModal,
    InlineComposer,
}

pub(crate) fn build_message_filter(
    account_id: Option<String>,
    nav: &NavTarget,
    pill: ListFilterPill,
    query: &str,
) -> MessageFilter {
    MessageFilter {
        account_id,
        query: (!query.trim().is_empty()).then(|| query.to_string()),
        folder: match nav {
            NavTarget::Folder(f) => Some(f.clone()),
            _ => None,
        },
        label_id: match nav {
            NavTarget::Label(id) => Some(id.clone()),
            _ => None,
        },
        starred_only: matches!(nav, NavTarget::Starred),
        include_trash: matches!(nav, NavTarget::Folder(f) if f == FOLDER_TRASH),
        unread_only: matches!(pill, ListFilterPill::Unread),
        with_attachments_only: matches!(pill, ListFilterPill::Attachments),
        limit: None,
        offset: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerMode {
    Reply,
    ReplyAll,
    Forward,
}

impl ComposerMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Reply => "reply",
            Self::ReplyAll => "reply_all",
            Self::Forward => "forward",
        }
    }

    fn from_str(s: &str) -> Self {
        match s {
            "reply_all" => Self::ReplyAll,
            "forward" => Self::Forward,
            _ => Self::Reply,
        }
    }
}

struct ComposerState {
    draft_id: Option<String>,
    account_id: String,
    reply_to_message_id: String,
    mode: ComposerMode,
    to_addrs: String,
    cc_addrs: String,
    bcc_addrs: String,
    show_cc: bool,
    show_bcc: bool,
    subject: String,
    body: String,
    attachments: Vec<OutgoingAttachment>,
    show_quoted: bool,
    original_sender: String,
    original_date_ts: i64,
    original_plain_body: String,
}

pub struct SnapMailApp {
    theme: Theme,
    lang: Lang,
    worker: Option<WorkerHandle>,
    account_id: String,
    account_email: String,
    folders: Vec<Folder>,
    labels: Vec<Label>,
    active_nav: NavTarget,
    list_pill: ListFilterPill,
    messages: Vec<MessageHeader>,
    selected_id: Option<String>,
    selected_view: Option<Rc<CachedMessageView>>,
    view_cache: MessageViewCache,
    search_query: String,
    last_sent_query: String,
    is_syncing: bool,
    status_error: Option<String>,
    last_synced_count: Option<usize>,
    drafts: HashMap<String, Draft>,
    composer: Option<ComposerState>,
    compose_modal: Option<ComposeModalState>,
    is_sending: bool,
    composer_status: Option<(bool, String)>,
    demo_reply_seeded: bool,
    collapsed_threads: HashSet<String>,
    show_quoted_history: bool,
    show_new_folder_input: bool,
    focus_new_folder_input: bool,
    new_folder_name: String,
    show_new_label_input: bool,
    focus_new_label_input: bool,
    new_label_name: String,
    new_label_color_idx: usize,
    pending_pick_target: Option<PickFilesTarget>,
    pick_files_rx: Option<Receiver<Vec<PathBuf>>>,
    pending_save_target: Option<(String, usize)>,
    save_file_rx: Option<Receiver<Option<PathBuf>>>,
    pending_toasts: Vec<String>,
    pub(crate) pending_open_settings: Option<u8>,
    pub(crate) pending_rule_for_sender: Option<String>,
    rules: Vec<MailRule>,
    settings_modal: SettingsModalState,
    brand_logo: Option<Bitmap>,
}

impl SnapMailApp {
    pub fn new() -> Self {
        let startup_acc = load_startup_account_info();
        let account_id = startup_acc
            .as_ref()
            .map(|a| a.id.clone())
            .unwrap_or_default();
        let account_email = startup_acc
            .map(|a| a.email)
            .unwrap_or_else(|| "demo@snapmail.local".to_string());

        Self {
            theme: Theme::light(),
            lang: Lang::En,
            worker: None,
            account_id,
            account_email,
            folders: Vec::new(),
            labels: Vec::new(),
            active_nav: NavTarget::Folder(FOLDER_INBOX.to_string()),
            list_pill: ListFilterPill::All,
            messages: Vec::new(),
            selected_id: None,
            selected_view: None,
            view_cache: MessageViewCache::new(VIEW_CACHE_CAPACITY),
            search_query: String::new(),
            last_sent_query: String::new(),
            is_syncing: false,
            status_error: None,
            last_synced_count: None,
            drafts: HashMap::new(),
            composer: None,
            compose_modal: None,
            is_sending: false,
            composer_status: None,
            demo_reply_seeded: false,
            collapsed_threads: HashSet::new(),
            show_quoted_history: false,
            show_new_folder_input: false,
            focus_new_folder_input: false,
            new_folder_name: String::new(),
            show_new_label_input: false,
            focus_new_label_input: false,
            new_label_name: String::new(),
            new_label_color_idx: 0,
            pending_pick_target: None,
            pick_files_rx: None,
            pending_save_target: None,
            save_file_rx: None,
            pending_toasts: Vec::new(),
            pending_open_settings: None,
            pending_rule_for_sender: None,
            rules: Vec::new(),
            settings_modal: SettingsModalState::new(),
            brand_logo: load_brand_logo(),
        }
    }

    fn send_cmd(&self, cmd: AppCommand) {
        if let Some(ref w) = self.worker {
            w.send(cmd);
        }
    }

    fn dispatch_current_filter(&self) {
        if matches!(&self.active_nav, NavTarget::Folder(f) if f == FOLDER_DRAFTS) {
            return;
        }
        let account_opt = (!self.account_id.is_empty()).then(|| self.account_id.clone());
        let filter = build_message_filter(
            account_opt,
            &self.active_nav,
            self.list_pill,
            &self.search_query,
        );
        self.send_cmd(AppCommand::SetFilter(filter));
    }

    fn select_nav(&mut self, nav: NavTarget) {
        self.active_nav = nav;
        self.selected_id = None;
        self.selected_view = None;
        self.composer = None;
        self.dispatch_current_filter();
    }

    fn apply_messages_loaded(&mut self, list: Vec<MessageHeader>) {
        self.messages = list;
        if let Some(ref sel_id) = self.selected_id {
            if let Some(updated_hdr) = self.messages.iter().find(|m| &m.id == sel_id).cloned() {
                if let Some(ref mut view_rc) = self.selected_view {
                    let mut cloned = CachedMessageView {
                        detail: view_rc.detail.clone(),
                        primary_blocks: view_rc.primary_blocks.clone(),
                        quoted_blocks: view_rc.quoted_blocks.clone(),
                        bitmaps: view_rc.bitmaps.clone(),
                    };
                    cloned.detail.header = updated_hdr;
                    let new_rc = Rc::new(cloned);
                    *view_rc = Rc::clone(&new_rc);
                    self.view_cache.insert(sel_id.clone(), new_rc);
                }
            } else {
                self.selected_id = None;
                self.selected_view = None;
            }
        }
        let is_drafts_nav =
            matches!(&self.active_nav, NavTarget::Folder(f) if f == FOLDER_DRAFTS);
        if is_drafts_nav {
            self.selected_id = None;
            self.selected_view = None;
        } else if self.selected_id.is_none() {
            if let Some(first) = self.messages.first() {
                let first_id = first.id.clone();
                self.selected_id = Some(first_id.clone());
                if let Some(cached) = self.view_cache.get(&first_id) {
                    self.selected_view = Some(cached);
                } else {
                    self.send_cmd(AppCommand::SelectMessage(first_id));
                }
            }
        }
    }

    fn open_compose_modal(&mut self) {
        self.compose_modal = Some(ComposeModalState::new(self.account_id.clone()));
    }

    fn open_draft_in_modal(&mut self, draft: &Draft) {
        self.compose_modal = Some(ComposeModalState {
            draft_id: Some(draft.id.clone()),
            account_id: draft.account_id.clone(),
            to_addrs: draft.to_addrs.clone(),
            cc_addrs: draft.cc_addrs.clone(),
            bcc_addrs: draft.bcc_addrs.clone(),
            show_cc: !draft.cc_addrs.trim().is_empty(),
            show_bcc: !draft.bcc_addrs.trim().is_empty(),
            subject: draft.subject.clone(),
            body: draft.body.clone(),
            attachments: Vec::new(),
            status: Some((
                false,
                match self.lang {
                    Lang::En => format!("Draft saved • {}", format_hhmm(draft.updated_ts)),
                    Lang::Vi => format!("Đã lưu nháp • {}", format_hhmm(draft.updated_ts)),
                },
            )),
        });
    }

    fn start_pick_files(&mut self, target: PickFilesTarget, waker: Waker) {
        self.pending_pick_target = Some(target);
        self.pick_files_rx = Some(spawn_pick_files_dialog(waker));
    }

    fn start_save_attachment(&mut self, message_id: String, idx: usize, filename: String, waker: Waker) {
        self.pending_save_target = Some((message_id, idx));
        self.save_file_rx = Some(spawn_save_file_dialog(filename, waker));
    }

    fn poll_file_dialogs(&mut self) {
        if let Some(ref rx) = self.pick_files_rx {
            if let Ok(paths) = rx.try_recv() {
                let target = self.pending_pick_target.take();
                self.pick_files_rx = None;
                if !paths.is_empty() {
                    let (loaded, errs) = load_outgoing_attachments(&paths);
                    match target {
                        Some(PickFilesTarget::ComposeModal) => {
                            if let Some(ref mut modal) = self.compose_modal {
                                modal.attachments.extend(loaded);
                                if let Some(first_err) = errs.into_iter().next() {
                                    modal.status = Some((true, first_err));
                                }
                            }
                        }
                        Some(PickFilesTarget::InlineComposer) => {
                            if let Some(ref mut comp) = self.composer {
                                comp.attachments.extend(loaded);
                                if let Some(first_err) = errs.into_iter().next() {
                                    self.composer_status = Some((true, first_err));
                                }
                            }
                        }
                        None => {}
                    }
                }
            }
        }

        if let Some(ref rx) = self.save_file_rx {
            if let Ok(maybe_path) = rx.try_recv() {
                let target = self.pending_save_target.take();
                self.save_file_rx = None;
                if let (Some(dest_path), Some((message_id, attachment_index))) = (maybe_path, target) {
                    self.send_cmd(AppCommand::SaveAttachment {
                        message_id,
                        attachment_index,
                        dest_path,
                    });
                }
            }
        }
    }

    fn save_current_draft_if_nonempty(&mut self) {
        let Some(ref c) = self.composer else {
            return;
        };
        if c.body.trim().is_empty() {
            return;
        }
        let draft = Draft {
            id: c.draft_id.clone().unwrap_or_default(),
            account_id: c.account_id.clone(),
            reply_to_message_id: Some(c.reply_to_message_id.clone()),
            mode: c.mode.as_str().to_string(),
            to_addrs: c.to_addrs.clone(),
            cc_addrs: c.cc_addrs.clone(),
            bcc_addrs: c.bcc_addrs.clone(),
            subject: c.subject.clone(),
            body: c.body.clone(),
            updated_ts: Local::now().timestamp(),
        };
        self.send_cmd(AppCommand::SaveDraft(draft));
    }

    fn open_composer(&mut self, mode: ComposerMode) {
        let Some(view) = self.selected_view.clone() else {
            return;
        };
        let detail = &view.detail;
        let msg_id = detail.header.id.clone();

        if let Some(ref mut current) = self.composer {
            if current.reply_to_message_id == msg_id {
                current.mode = mode;
                if mode == ComposerMode::Forward {
                    current.to_addrs.clear();
                    current.subject = prefix_subject("Fwd: ", &detail.header.subject);
                } else {
                    if current.to_addrs.trim().is_empty() {
                        current.to_addrs = if mode == ComposerMode::ReplyAll {
                            combine_reply_all(
                                &detail.header.from_addr,
                                &detail.header.to_addr,
                                &self.account_email,
                            )
                        } else {
                            simplify_sender_addr(&detail.header.from_addr)
                        };
                    }
                    current.subject = prefix_subject("Re: ", &detail.header.subject);
                }
                return;
            }
        }

        self.save_current_draft_if_nonempty();
        self.composer_status = None;

        if let Some(draft) = self.drafts.get(&msg_id).cloned() {
            let show_cc = !draft.cc_addrs.trim().is_empty();
            let show_bcc = !draft.bcc_addrs.trim().is_empty();
            self.composer = Some(ComposerState {
                draft_id: Some(draft.id),
                account_id: draft.account_id,
                reply_to_message_id: msg_id,
                mode: ComposerMode::from_str(&draft.mode),
                to_addrs: draft.to_addrs,
                cc_addrs: draft.cc_addrs,
                bcc_addrs: draft.bcc_addrs,
                show_cc,
                show_bcc,
                subject: draft.subject,
                body: draft.body,
                attachments: Vec::new(),
                show_quoted: false,
                original_sender: detail.header.from_addr.clone(),
                original_date_ts: detail.header.date_ts,
                original_plain_body: detail.text_body.clone(),
            });
            return;
        }

        let (to_addrs, subject) = match mode {
            ComposerMode::Reply => (
                simplify_sender_addr(&detail.header.from_addr),
                prefix_subject("Re: ", &detail.header.subject),
            ),
            ComposerMode::ReplyAll => (
                combine_reply_all(
                    &detail.header.from_addr,
                    &detail.header.to_addr,
                    &self.account_email,
                ),
                prefix_subject("Re: ", &detail.header.subject),
            ),
            ComposerMode::Forward => (
                String::new(),
                prefix_subject("Fwd: ", &detail.header.subject),
            ),
        };

        self.composer = Some(ComposerState {
            draft_id: None,
            account_id: detail.header.account_id.clone(),
            reply_to_message_id: msg_id,
            mode,
            to_addrs,
            cc_addrs: String::new(),
            bcc_addrs: String::new(),
            show_cc: false,
            show_bcc: false,
            subject,
            body: String::new(),
            attachments: Vec::new(),
            show_quoted: false,
            original_sender: detail.header.from_addr.clone(),
            original_date_ts: detail.header.date_ts,
            original_plain_body: detail.text_body.clone(),
        });
    }

    fn discard_composer(&mut self) {
        if let Some(c) = self.composer.take() {
            if let Some(id) = c.draft_id {
                self.drafts.retain(|_, d| d.id != id);
                self.send_cmd(AppCommand::DiscardDraft(id));
            } else {
                self.drafts.remove(&c.reply_to_message_id);
            }
        }
        self.composer_status = None;
    }

    fn send_composer(&mut self) {
        if self.is_sending {
            return;
        }
        let Some(ref c) = self.composer else {
            return;
        };
        let to = split_addrs(&c.to_addrs);
        if to.is_empty() {
            let msg = match self.lang {
                Lang::En => "Please enter at least one recipient.".to_string(),
                Lang::Vi => "Vui lòng nhập ít nhất một người nhận.".to_string(),
            };
            self.composer_status = Some((true, msg));
            return;
        }
        let cc = split_addrs(&c.cc_addrs);
        let bcc = split_addrs(&c.bcc_addrs);
        let full_body = format_outgoing_body(
            c.mode,
            &c.body,
            &c.original_sender,
            c.original_date_ts,
            &c.subject,
            &c.original_plain_body,
        );
        let in_reply_to = self
            .selected_view
            .as_ref()
            .and_then(|v| v.detail.header.message_id_header.clone());
        let references = self
            .selected_view
            .as_ref()
            .and_then(|v| v.detail.header.references_header.clone());
        let message = OutgoingMessage {
            from: self.account_email.clone(),
            to,
            cc,
            bcc,
            subject: c.subject.clone(),
            plain_body: full_body,
            in_reply_to,
            references,
            attachments: c.attachments.clone(),
        };
        self.is_sending = true;
        self.composer_status = Some((
            false,
            match self.lang {
                Lang::En => "Sending...".to_string(),
                Lang::Vi => "Đang gửi...".to_string(),
            },
        ));
        self.send_cmd(AppCommand::SendMessage {
            draft_id: c.draft_id.clone(),
            message,
        });
    }

    fn select_message_by_id(&mut self, msg_id: String) {
        if self.selected_id.as_deref() != Some(msg_id.as_str()) {
            self.save_current_draft_if_nonempty();
            self.composer = None;
            self.composer_status = None;
            self.show_quoted_history = false;
        }
        let mut was_unread = false;
        if let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id) {
            was_unread = !m.is_read;
            m.is_read = true;
        }
        self.selected_id = Some(msg_id.clone());

        if let Some(cached) = self.view_cache.get(&msg_id) {
            self.selected_view = Some(cached);
            if was_unread {
                self.send_cmd(AppCommand::SelectMessage(msg_id.clone()));
            }
            if self.drafts.contains_key(&msg_id) {
                self.open_composer(ComposerMode::Reply);
            }
        } else {
            self.send_cmd(AppCommand::SelectMessage(msg_id));
        }
    }

    fn visible_message_indices(&self) -> Vec<usize> {
        self.messages
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| match self.list_pill {
                ListFilterPill::All => Some(idx),
                ListFilterPill::Unread => (!m.is_read).then_some(idx),
                ListFilterPill::Attachments => m.has_attachments.then_some(idx),
            })
            .collect()
    }

    fn handle_events(&mut self) {
        let Some(ref mut w) = self.worker else {
            return;
        };
        let events = w.drain_events();
        for wev in events {
            match wev {
                WorkerEvent::App(ev) => match ev {
                    AppEvent::SyncStarted => {
                        self.is_syncing = true;
                        self.status_error = None;
                    }
                    AppEvent::NewMessage(header) => {
                        if !self.messages.iter().any(|m| m.id == header.id) {
                            self.messages.insert(0, header);
                        }
                    }
                    AppEvent::SyncFinished(count) => {
                        self.is_syncing = false;
                        self.status_error = None;
                        self.last_synced_count = Some(count);
                    }
                    AppEvent::MessagesLoaded(list) => {
                        self.apply_messages_loaded(list);
                    }
                    AppEvent::MessageBodyLoaded(_) => {}
                    AppEvent::FoldersLoaded(folders) => {
                        self.folders = folders;
                    }
                    AppEvent::LabelsLoaded(labels) => {
                        self.labels = labels;
                    }
                    AppEvent::AccountSettingsLoaded(settings) => {
                        if !settings.id.is_empty() {
                            self.account_id = settings.id.clone();
                        }
                        if !settings.email.is_empty() {
                            self.account_email = settings.email.clone();
                        }
                        self.settings_modal.on_account_settings_loaded(settings);
                    }
                    AppEvent::AccountSettingsSaved(settings) => {
                        if !settings.id.is_empty() {
                            self.account_id = settings.id.clone();
                        }
                        if !settings.email.is_empty() {
                            self.account_email = settings.email.clone();
                        }
                        self.settings_modal.on_account_settings_saved(settings);
                    }
                    AppEvent::ConnectionTestFinished(res) => {
                        self.settings_modal.on_connection_test_finished(res);
                    }
                    AppEvent::RulesLoaded(rules) => {
                        self.rules = rules;
                        self.settings_modal.on_rules_loaded(&self.rules);
                    }
                    AppEvent::DraftsLoaded(list) => {
                        self.drafts.clear();
                        for d in list {
                            let key = d
                                .reply_to_message_id
                                .clone()
                                .unwrap_or_else(|| d.id.clone());
                            self.drafts.insert(key, d);
                        }
                    }
                    AppEvent::DraftSaved(draft) => {
                        let key = draft
                            .reply_to_message_id
                            .clone()
                            .unwrap_or_else(|| draft.id.clone());
                        let hhmm = format_hhmm(draft.updated_ts);
                        let status = match self.lang {
                            Lang::En => format!("Draft saved • {hhmm}"),
                            Lang::Vi => format!("Đã lưu nháp • {hhmm}"),
                        };
                        if draft.reply_to_message_id.is_none() {
                            if let Some(ref mut modal) = self.compose_modal {
                                modal.draft_id = Some(draft.id.clone());
                                modal.status = Some((false, status.clone()));
                            }
                        } else if let Some(ref mut c) = self.composer {
                            if c.reply_to_message_id == key {
                                c.draft_id = Some(draft.id.clone());
                            }
                        }
                        self.composer_status = Some((false, status));
                        self.drafts.insert(key, draft);
                    }
                    AppEvent::DraftDiscarded(id) => {
                        self.drafts.retain(|_, d| d.id != id);
                    }
                    AppEvent::SendStarted => {
                        self.is_sending = true;
                        let sending_msg = match self.lang {
                            Lang::En => "Sending...".to_string(),
                            Lang::Vi => "Đang gửi...".to_string(),
                        };
                        self.composer_status = Some((false, sending_msg.clone()));
                        if let Some(ref mut modal) = self.compose_modal {
                            modal.status = Some((false, sending_msg));
                        }
                    }
                    AppEvent::SendFinished(summary) => {
                        self.is_sending = false;
                        self.composer = None;
                        self.compose_modal = None;
                        self.composer_status = Some((
                            false,
                            match self.lang {
                                Lang::En => "Sent".to_string(),
                                Lang::Vi => "Đã gửi".to_string(),
                            },
                        ));
                        self.pending_toasts.push(summary);
                    }
                    AppEvent::TrashEmptied(count) => {
                        let msg = match self.lang {
                            Lang::En => format!("Emptied Trash ({count} deleted)"),
                            Lang::Vi => format!("Đã dọn Thùng rác ({count} thư)"),
                        };
                        self.pending_toasts.push(msg);
                    }
                    AppEvent::MessageDeleted(_) => {
                        let msg = match self.lang {
                            Lang::En => "Message permanently deleted".to_string(),
                            Lang::Vi => "Đã xóa vĩnh viễn thư".to_string(),
                        };
                        self.pending_toasts.push(msg);
                    }
                    AppEvent::RulesRunFinished {
                        folder,
                        modified_count,
                    } => {
                        self.settings_modal
                            .on_rules_run_finished(&folder, modified_count);
                        self.send_cmd(AppCommand::LoadMessages);
                        self.send_cmd(AppCommand::LoadFolders);
                        self.send_cmd(AppCommand::LoadLabels);
                        let msg = match self.lang {
                            Lang::En => format!("Rules applied to {modified_count} messages"),
                            Lang::Vi => format!("Đã áp dụng quy tắc cho {modified_count} thư"),
                        };
                        self.pending_toasts.push(msg);
                    }
                    AppEvent::AttachmentSaved { filename, path } => {
                        let msg = match self.lang {
                            Lang::En => format!("Saved {filename} to {path}"),
                            Lang::Vi => format!("Đã lưu {filename} vào {path}"),
                        };
                        self.pending_toasts.push(msg);
                    }
                    AppEvent::AttachmentOpened { filename, .. } => {
                        let msg = match self.lang {
                            Lang::En => format!("Opened {filename}"),
                            Lang::Vi => format!("Đã mở {filename}"),
                        };
                        self.pending_toasts.push(msg);
                    }
                    AppEvent::Error(msg) => {
                        self.is_syncing = false;
                        self.is_sending = false;
                        self.status_error = Some(msg.clone());
                        self.composer_status = Some((true, msg.clone()));
                        if self.settings_modal.is_open {
                            self.settings_modal.on_error(&msg);
                        }
                        if let Some(ref mut modal) = self.compose_modal {
                            modal.status = Some((true, msg));
                        }
                    }
                },
                WorkerEvent::MessageLoaded(payload) => {
                    let msg_id = payload.detail.header.id.clone();
                    let is_active =
                        self.selected_id.is_none() || self.selected_id.as_deref() == Some(&msg_id);
                    if let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id) {
                        m.is_read = payload.detail.header.is_read;
                    }
                    let view = build_cached_view(payload);
                    self.view_cache.insert(msg_id.clone(), Rc::clone(&view));
                    if is_active {
                        self.selected_id = Some(msg_id.clone());
                        self.selected_view = Some(view.clone());
                        if !self.demo_reply_seeded
                            && std::env::var("SNAPMAIL_DEMO_REPLY").ok().as_deref() == Some("1")
                        {
                            self.demo_reply_seeded = true;
                            let demo_body = match self.lang {
                                Lang::En => "Hi Minh,\n\nI've reviewed the Week 2 PoC report and checked architecture_spec.pdf. Keeping WAL batch writes under 45ms is solid — let's move forward with SMTP integration in Week 3.".to_string(),
                                Lang::Vi => "Chào Minh,\n\nMình đã xem báo cáo tuần 2 và kiểm tra file architecture_spec.pdf. Tốc độ WAL batch dưới 45ms rất ổn — team có thể chuyển sang bước tích hợp SMTP ở tuần 3 nhé.".to_string(),
                            };
                            let demo_draft = Draft {
                                id: format!("demo-draft-{msg_id}"),
                                account_id: view.detail.header.account_id.clone(),
                                reply_to_message_id: Some(msg_id.clone()),
                                mode: "reply".to_string(),
                                to_addrs: view.detail.header.from_addr.clone(),
                                cc_addrs: String::new(),
                                bcc_addrs: String::new(),
                                subject: prefix_subject("Re: ", &view.detail.header.subject),
                                body: demo_body,
                                updated_ts: Local::now().timestamp(),
                            };
                            self.drafts.insert(msg_id.clone(), demo_draft);
                            self.open_composer(ComposerMode::Reply);
                            let hhmm = format_hhmm(Local::now().timestamp());
                            self.composer_status = Some((false, format!("Draft saved • {hhmm}")));
                        } else if self.drafts.contains_key(&msg_id) {
                            self.open_composer(ComposerMode::Reply);
                        }
                    }
                }
                WorkerEvent::MessagePrefetched(payload) => {
                    let msg_id = payload.detail.header.id.clone();
                    if !self.view_cache.contains(&msg_id) {
                        let view = build_cached_view(payload);
                        self.view_cache.insert(msg_id, view);
                    }
                }
            }
        }
    }

    fn system_folder_label(&self, slug: &str) -> &'static str {
        match (self.lang, slug) {
            (Lang::En, FOLDER_INBOX) => "Inbox",
            (Lang::En, FOLDER_SENT) => "Sent",
            (Lang::En, FOLDER_DRAFTS) => "Drafts",
            (Lang::En, FOLDER_ARCHIVE) => "Archive",
            (Lang::En, FOLDER_TRASH) => "Trash",
            (Lang::Vi, FOLDER_INBOX) => "Hộp thư đến",
            (Lang::Vi, FOLDER_SENT) => "Đã gửi",
            (Lang::Vi, FOLDER_DRAFTS) => "Thư nháp",
            (Lang::Vi, FOLDER_ARCHIVE) => "Lưu trữ",
            (Lang::Vi, FOLDER_TRASH) => "Thùng rác",
            _ => "Folder",
        }
    }

    fn folder_display_name(&self, folder_key: &str) -> String {
        match folder_key {
            FOLDER_INBOX | FOLDER_SENT | FOLDER_DRAFTS | FOLDER_ARCHIVE | FOLDER_TRASH => {
                self.system_folder_label(folder_key).to_string()
            }
            _ => self
                .folders
                .iter()
                .find(|f| f.id == folder_key || f.slug == folder_key)
                .map(|f| f.name.clone())
                .unwrap_or_else(|| folder_key.to_string()),
        }
    }

    fn active_nav_title(&self) -> String {
        match &self.active_nav {
            NavTarget::Starred => match self.lang {
                Lang::En => "Starred".to_string(),
                Lang::Vi => "Có gắn sao".to_string(),
            },
            NavTarget::Folder(slug) => {
                if let Some(f) = self
                    .folders
                    .iter()
                    .find(|f| f.slug == *slug || f.id == *slug)
                {
                    if f.is_system {
                        self.system_folder_label(&f.slug).to_string()
                    } else {
                        f.name.clone()
                    }
                } else {
                    self.system_folder_label(slug).to_string()
                }
            }
            NavTarget::Label(id) => self
                .labels
                .iter()
                .find(|l| l.id == *id)
                .map(|l| l.name.clone())
                .unwrap_or_else(|| "Label".to_string()),
        }
    }

    fn sync_status_label(&self) -> String {
        if self.is_syncing {
            return match self.lang {
                Lang::En => "Syncing POP3S...".to_string(),
                Lang::Vi => "Đang đồng bộ POP3S...".to_string(),
            };
        }
        if let Some(ref err) = self.status_error {
            return err.clone();
        }
        let n = self.messages.len();
        match self.lang {
            Lang::En => format!("Synced • {n} messages"),
            Lang::Vi => format!("Đã đồng bộ • {n} thư"),
        }
    }

    fn render_top_bar(&mut self, ui: &mut Ui<'_>) {
        let t = self.theme;
        let center_title = format!("SnapMail — {}", self.active_nav_title());

        ui.container(
            Style::row()
                .w_fill()
                .h(40.0)
                .bg(t.surface_sidebar)
                .px(MD)
                .items_center()
                .justify_between()
                .gap(MD),
        )
        .children(|ui| {
            // Draggable left + center title region
            let ((), drag_resp) = ui
                .container(
                    Style::row()
                        .w_fill()
                        .h_fill()
                        .items_center()
                        .justify_between()
                        .pr(MD),
                )
                .drag_window()
                .children_with_response(|ui| {
                    ui.row().items_center().gap(SM).children(|ui| {
                        if let Some(ref logo) = self.brand_logo {
                            ui.image(logo).size(22.0, 22.0).alt("SnapMail");
                        } else {
                            ui.icon(IconName::Mail).size(16).text_color(t.primary);
                        }
                        ui.text("SnapMail").text_size(14.0).font_semibold();
                        ui.container(
                            Style::row()
                                .bg(t.surface)
                                .border(1.0, t.outline)
                                .rounded(RADIUS_SM)
                                .px(6.0)
                                .py(2.0),
                        )
                        .children(|ui| {
                            ui.text("v0.9").text_size(11.0).mono().muted();
                        });
                    });

                    ui.text(center_title).text_size(LABEL_SM).muted();

                    // Spacer so center title stays centered relative to the window
                    ui.container(Style::row().w(60.0));
                });

            if drag_resp.double_clicked() {
                ui.set_window_maximized(!ui.window_maximized());
            }

            // Interactive right controls (outside drag_window)
            ui.row().items_center().gap(SM).children(|ui| {
                ui.container(
                    Style::row()
                        .bg(t.surface)
                        .border(1.0, t.outline)
                        .rounded(RADIUS_DEFAULT)
                        .p(2.0)
                        .gap(2.0)
                        .items_center(),
                )
                .children(|ui| {
                    ui.icon(IconName::Globe)
                        .size(13)
                        .text_color(t.on_surface_muted);

                    for (lang_val, label) in [(Lang::En, "EN"), (Lang::Vi, "VI")] {
                        let active = self.lang == lang_val;
                        let bg = if active { t.primary_tint } else { t.surface };
                        let fg = if active {
                            t.primary
                        } else {
                            t.on_surface_muted
                        };
                        let ((), resp) = ui
                            .container(
                                Style::row()
                                    .bg(bg)
                                    .rounded(RADIUS_SM)
                                    .px(6.0)
                                    .py(2.0)
                                    .items_center(),
                            )
                            .children_with_response(|ui| {
                                let el = ui.text(label).text_size(11.0).text_color(fg);
                                if active {
                                    el.font_semibold();
                                } else {
                                    el.font_medium();
                                }
                            });
                        if resp.clicked() {
                            self.lang = lang_val;
                        }
                    }
                });

                let toggle_icon = if t.is_dark {
                    IconName::Sun
                } else {
                    IconName::Moon
                };
                let toggle_tooltip = if t.is_dark {
                    "Switch to Light Mode"
                } else {
                    "Switch to Dark Mode"
                };
                if ui
                    .button("")
                    .icon(toggle_icon)
                    .icon_only()
                    .tooltip(toggle_tooltip)
                    .ghost()
                    .small()
                    .clicked()
                {
                    self.theme = if t.is_dark {
                        Theme::light()
                    } else {
                        Theme::dark()
                    };
                    ui.set_theme(self.theme.to_cpui_theme());
                }

                // 1px vertical separator
                ui.container(Style::column().w(1.0).h(16.0).bg(t.outline));

                // Window controls: Minimize, Maximize/Restore, Close
                if ui
                    .button("")
                    .icon(IconName::Minus)
                    .icon_only()
                    .tooltip("Minimize")
                    .ghost()
                    .small()
                    .clicked()
                {
                    ui.minimize_window();
                }

                let is_max = ui.window_maximized();
                let max_icon = if is_max {
                    IconName::WindowRestore
                } else {
                    IconName::WindowMaximize
                };
                let max_tip = if is_max { "Restore" } else { "Maximize" };
                if ui
                    .button("")
                    .icon(max_icon)
                    .icon_only()
                    .tooltip(max_tip)
                    .ghost()
                    .small()
                    .clicked()
                {
                    ui.set_window_maximized(!is_max);
                }

                if ui
                    .button("")
                    .icon(IconName::Close)
                    .icon_only()
                    .tooltip("Close")
                    .ghost()
                    .small()
                    .clicked()
                {
                    ui.request_close();
                }
            });
        });
    }

    fn folder_counts(&self, slug: &str) -> (usize, usize) {
        self.folders
            .iter()
            .find(|f| f.slug == slug)
            .map(|f| (f.unread_count, f.total_count))
            .unwrap_or((0, 0))
    }

    fn render_sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = self.theme;
        let mut next_nav: Option<NavTarget> = None;
        let mut open_compose = false;
        let mut do_sync = false;
        let mut create_folder_name: Option<String> = None;
        let mut create_label_req: Option<(String, String)> = None;
        let mut open_settings = false;

        ui.container(
            Style::column()
                .w(SIDEBAR_WIDTH)
                .h_fill()
                .bg(t.surface_sidebar)
                .p(MD)
                .gap(SM),
        )
        .children(|ui| {
            // Primary + Compose button
            let compose_label = match self.lang {
                Lang::En => "Compose",
                Lang::Vi => "Soạn thư",
            };
            if ui
                .button(compose_label)
                .icon(IconName::Plus)
                .primary()
                .w_fill()
                .clicked()
            {
                open_compose = true;
            }

            // Compact Sync Now button + status line
            let sync_label = match (self.is_syncing, self.lang) {
                (true, Lang::En) => "Syncing...",
                (true, Lang::Vi) => "Đang đồng bộ...",
                (false, Lang::En) => "Sync Now",
                (false, Lang::Vi) => "Đồng bộ ngay",
            };
            let sync_btn = ui
                .button(sync_label)
                .icon(IconName::Refresh)
                .outline()
                .small()
                .w_fill()
                .loading(self.is_syncing);
            if sync_btn.clicked() && !self.is_syncing {
                do_sync = true;
            }

            let status_color = if self.status_error.is_some() {
                t.error
            } else {
                t.on_surface_muted
            };
            ui.text(self.sync_status_label())
                .text_size(11.0)
                .text_color(status_color)
                .tabular_nums(true)
                .truncate();

            ui.separator();

            // Scrollable navigation: System Folders, Custom Folders, Labels
            let inbox_unread = self.folder_counts(FOLDER_INBOX).0;
            let drafts_count = self.drafts.len();
            let trash_total = self.folder_counts(FOLDER_TRASH).1;
            let custom_folders: Vec<Folder> = self
                .folders
                .iter()
                .filter(|f| !f.is_system)
                .cloned()
                .collect();
            let labels_list = self.labels.clone();

            ui.scroll()
                .h_fill()
                .w_fill()
                .scrollbar(Scrollbar::Hover)
                .children(|ui| {
                    ui.container(Style::column().w_fill().px(6.0).py(4.0).gap(2.0)).children(|ui| {
                        let system_items: Vec<(NavTarget, IconName, &str, Option<usize>)> = vec![
                            (
                                NavTarget::Folder(FOLDER_INBOX.to_string()),
                                IconName::Inbox,
                                self.system_folder_label(FOLDER_INBOX),
                                (inbox_unread > 0).then_some(inbox_unread),
                            ),
                            (
                                NavTarget::Starred,
                                IconName::Star,
                                match self.lang {
                                    Lang::En => "Starred",
                                    Lang::Vi => "Có gắn sao",
                                },
                                None,
                            ),
                            (
                                NavTarget::Folder(FOLDER_SENT.to_string()),
                                IconName::Send,
                                self.system_folder_label(FOLDER_SENT),
                                None,
                            ),
                            (
                                NavTarget::Folder(FOLDER_DRAFTS.to_string()),
                                IconName::FileText,
                                self.system_folder_label(FOLDER_DRAFTS),
                                (drafts_count > 0).then_some(drafts_count),
                            ),
                            (
                                NavTarget::Folder(FOLDER_ARCHIVE.to_string()),
                                IconName::Archive,
                                self.system_folder_label(FOLDER_ARCHIVE),
                                None,
                            ),
                            (
                                NavTarget::Folder(FOLDER_TRASH.to_string()),
                                IconName::Trash,
                                self.system_folder_label(FOLDER_TRASH),
                                (trash_total > 0).then_some(trash_total),
                            ),
                        ];

                        for (target, icon, label, badge) in system_items {
                            let active = self.active_nav == target;
                            if sidebar_nav_row(ui, t, icon, None, label, badge, active) {
                                next_nav = Some(target);
                            }
                        }

                        // FOLDERS section
                        ui.container(
                            Style::row()
                                .w_fill()
                                .pt(MD)
                                .pb(XS)
                                .px(6.0)
                                .items_center()
                                .justify_between(),
                        )
                        .children(|ui| {
                            let hdr = match self.lang {
                                Lang::En => "FOLDERS",
                                Lang::Vi => "THƯ MỤC",
                            };
                            ui.text(hdr).text_size(11.0).font_semibold().muted();
                            let add_tip = match self.lang {
                                Lang::En => "New folder",
                                Lang::Vi => "Thư mục mới",
                            };
                            if ui
                                .button("")
                                .icon(IconName::Plus)
                                .icon_only()
                                .tooltip(add_tip)
                                .ghost()
                                .small()
                                .clicked()
                            {
                                self.show_new_folder_input = !self.show_new_folder_input;
                                self.new_folder_name.clear();
                                if self.show_new_folder_input {
                                    self.focus_new_folder_input = true;
                                    self.show_new_label_input = false;
                                    self.focus_new_label_input = false;
                                }
                            }
                        });

                        if self.show_new_folder_input {
                            let ph = match self.lang {
                                Lang::En => "Folder name...",
                                Lang::Vi => "Tên thư mục...",
                            };
                            ui.row().w_fill().gap(XS).items_center().children(|ui| {
                                let resp = ui
                                    .text_input(&mut self.new_folder_name)
                                    .small()
                                    .w_fill()
                                    .placeholder(ph)
                                    .response();
                                if self.focus_new_folder_input {
                                    ui.focus(&resp);
                                    self.focus_new_folder_input = false;
                                }
                                let ok_tip = match self.lang {
                                    Lang::En => "Create folder",
                                    Lang::Vi => "Tạo thư mục",
                                };
                                let cancelled = resp.focused() && ui.take_key(Key::Escape);
                                let submitted = resp.focused() && ui.take_key(Key::Enter);
                                if cancelled {
                                    self.show_new_folder_input = false;
                                    self.new_folder_name.clear();
                                } else if submitted
                                    || ui
                                        .button("")
                                        .icon(IconName::Check)
                                        .icon_only()
                                        .tooltip(ok_tip)
                                        .ghost()
                                        .small()
                                        .clicked()
                                {
                                    let trimmed = self.new_folder_name.trim().to_string();
                                    if !trimmed.is_empty() {
                                        create_folder_name = Some(trimmed);
                                    }
                                    self.show_new_folder_input = false;
                                    self.new_folder_name.clear();
                                }
                            });
                        }

                        for folder in &custom_folders {
                            let target = NavTarget::Folder(folder.slug.clone());
                            let active = self.active_nav == target;
                            let badge = (folder.unread_count > 0).then_some(folder.unread_count);
                            if sidebar_nav_row(
                                ui,
                                t,
                                IconName::Folder,
                                None,
                                &folder.name,
                                badge,
                                active,
                            ) {
                                next_nav = Some(target);
                            }
                        }

                        // LABELS section
                        ui.container(
                            Style::row()
                                .w_fill()
                                .pt(MD)
                                .pb(XS)
                                .px(6.0)
                                .items_center()
                                .justify_between(),
                        )
                        .children(|ui| {
                            let hdr = match self.lang {
                                Lang::En => "LABELS",
                                Lang::Vi => "NHÃN",
                            };
                            ui.text(hdr).text_size(11.0).font_semibold().muted();
                            let add_tip = match self.lang {
                                Lang::En => "New label",
                                Lang::Vi => "Nhãn mới",
                            };
                            if ui
                                .button("")
                                .icon(IconName::Plus)
                                .icon_only()
                                .tooltip(add_tip)
                                .ghost()
                                .small()
                                .clicked()
                            {
                                self.show_new_label_input = !self.show_new_label_input;
                                self.new_label_name.clear();
                                if self.show_new_label_input {
                                    self.focus_new_label_input = true;
                                    self.show_new_folder_input = false;
                                    self.focus_new_folder_input = false;
                                }
                            }
                        });

                        if self.show_new_label_input {
                            let ph = match self.lang {
                                Lang::En => "Label name...",
                                Lang::Vi => "Tên nhãn...",
                            };
                            ui.row().w_fill().gap(XS).items_center().children(|ui| {
                                let resp = ui
                                    .text_input(&mut self.new_label_name)
                                    .small()
                                    .w_fill()
                                    .placeholder(ph)
                                    .response();
                                if self.focus_new_label_input {
                                    ui.focus(&resp);
                                    self.focus_new_label_input = false;
                                }
                                let ok_tip = match self.lang {
                                    Lang::En => "Create label",
                                    Lang::Vi => "Tạo nhãn",
                                };
                                let cancelled = resp.focused() && ui.take_key(Key::Escape);
                                let submitted = resp.focused() && ui.take_key(Key::Enter);
                                if cancelled {
                                    self.show_new_label_input = false;
                                    self.new_label_name.clear();
                                } else if submitted
                                    || ui
                                        .button("")
                                        .icon(IconName::Check)
                                        .icon_only()
                                        .tooltip(ok_tip)
                                        .ghost()
                                        .small()
                                        .clicked()
                                {
                                    let trimmed = self.new_label_name.trim().to_string();
                                    if !trimmed.is_empty() {
                                        let color_hex = LABEL_PALETTE
                                            [self.new_label_color_idx % LABEL_PALETTE.len()]
                                        .to_string();
                                        self.new_label_color_idx =
                                            self.new_label_color_idx.wrapping_add(1);
                                        create_label_req = Some((trimmed, color_hex));
                                    }
                                    self.show_new_label_input = false;
                                    self.new_label_name.clear();
                                }
                            });
                        }

                        for lbl in &labels_list {
                            let target = NavTarget::Label(lbl.id.clone());
                            let active = self.active_nav == target;
                            let dot_color = parse_hex_color(&lbl.color_hex);
                            let badge = (lbl.message_count > 0).then_some(lbl.message_count);
                            if sidebar_nav_row(
                                ui,
                                t,
                                IconName::Tag,
                                Some(dot_color),
                                &lbl.name,
                                badge,
                                active,
                            ) {
                                next_nav = Some(target);
                            }
                        }
                    });
                });

            ui.separator();

            // Bottom pinned footer: account pill + Settings gear button
            ui.row()
                .w_fill()
                .items_center()
                .justify_between()
                .gap(XS)
                .children(|ui| {
                    ui.container(
                        Style::row()
                            .w(156.0)
                            .bg(t.surface)
                            .border(1.0, t.outline)
                            .rounded(RADIUS_DEFAULT)
                            .px(SM)
                            .py(6.0)
                            .gap(6.0)
                            .items_center(),
                    )
                    .children(|ui| {
                        ui.container(
                            Style::row()
                                .size(7.0, 7.0)
                                .rounded(RADIUS_FULL)
                                .bg(t.primary),
                        );
                        ui.text(&self.account_email)
                            .text_size(MONO_SM)
                            .mono()
                            .truncate();
                    });

                    let settings_tip = match self.lang {
                        Lang::En => "Settings",
                        Lang::Vi => "Cài đặt",
                    };
                    if ui
                        .button("")
                        .icon(IconName::Gear)
                        .icon_only()
                        .tooltip(settings_tip)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        open_settings = true;
                    }
                });
        });

        if open_compose {
            self.open_compose_modal();
        }
        if do_sync && !self.is_syncing {
            self.send_cmd(AppCommand::SyncAccount);
        }
        if let Some(name) = create_folder_name {
            self.send_cmd(AppCommand::CreateFolder(name));
        }
        if let Some((name, color_hex)) = create_label_req {
            self.send_cmd(AppCommand::CreateLabel { name, color_hex });
        }
        if let Some(target) = next_nav {
            self.select_nav(target);
        }
        if open_settings {
            self.pending_open_settings = Some(0);
        }
    }

    fn render_message_list(&mut self, ui: &mut Ui<'_>) {
        let t = self.theme;
        let is_drafts_view = matches!(&self.active_nav, NavTarget::Folder(f) if f == FOLDER_DRAFTS);
        let is_trash_view = matches!(&self.active_nav, NavTarget::Folder(f) if f == FOLDER_TRASH);
        let is_sent_view = matches!(&self.active_nav, NavTarget::Folder(f) if f == FOLDER_SENT);

        let mut next_pill: Option<ListFilterPill> = None;
        let mut do_empty_trash = false;
        let mut open_draft: Option<Draft> = None;
        let mut toggle_star: Option<(String, bool)> = None;

        ui.container(
            Style::column()
                .w(LIST_PANE_WIDTH)
                .h_fill()
                .bg(t.surface),
        )
        .children(|ui| {
            // Top search bar (48px height, aligned with Right Pane top toolbar)
            let placeholder = match self.lang {
                Lang::En => "Search emails (FTS5)...",
                Lang::Vi => "Tìm kiếm email (FTS5)...",
            };
            let search_resp = ui
                .container(
                    Style::row()
                        .w_fill()
                        .h(48.0)
                        .px(MD)
                        .items_center(),
                )
                .children(|ui| {
                    ui.text_input(&mut self.search_query)
                        .placeholder(placeholder)
                        .icon(IconName::Search)
                        .clearable()
                        .w_fill()
                        .response()
                });

            if self.search_query != self.last_sent_query {
                self.last_sent_query = self.search_query.clone();
                self.send_cmd(AppCommand::SearchMessages(self.search_query.clone()));
            }

            ui.separator();

            // Active folder/label title + count + Empty Trash button
            let visible_indices = self.visible_message_indices();
            let item_count = if is_drafts_view {
                self.drafts.len()
            } else {
                visible_indices.len()
            };
            let count_label = match self.lang {
                Lang::En => format!("{item_count} messages"),
                Lang::Vi => format!("{item_count} thư"),
            };

            ui.container(
                Style::row()
                    .w_fill()
                    .px(LG)
                    .py(SM)
                    .items_center()
                    .justify_between()
                    .gap(SM),
            )
            .children(|ui| {
                ui.text(self.active_nav_title())
                    .text_size(TITLE_MD)
                    .font_semibold()
                    .truncate();

                ui.row().items_center().gap(SM).children(|ui| {
                    if is_trash_view && !self.messages.is_empty() {
                        let empty_btn_label = match self.lang {
                            Lang::En => "Empty Trash",
                            Lang::Vi => "Dọn thùng rác",
                        };
                        if ui.button(empty_btn_label).outline().small().clicked() {
                            do_empty_trash = true;
                        }
                    }
                    ui.text(count_label)
                        .text_size(LABEL_SM)
                        .muted()
                        .tabular_nums(true);
                });
            });

            // Filter pills (All, Unread, Attachments)
            if !is_drafts_view {
                ui.container(
                    Style::row()
                        .w_fill()
                        .px(LG)
                        .pb(SM)
                        .items_center()
                        .gap(6.0),
                )
                .children(|ui| {
                    let pills = [
                        (
                            ListFilterPill::All,
                            match self.lang {
                                Lang::En => "All",
                                Lang::Vi => "Tất cả",
                            },
                        ),
                        (
                            ListFilterPill::Unread,
                            match self.lang {
                                Lang::En => "Unread",
                                Lang::Vi => "Chưa đọc",
                            },
                        ),
                        (
                            ListFilterPill::Attachments,
                            match self.lang {
                                Lang::En => "Attachments",
                                Lang::Vi => "Đính kèm",
                            },
                        ),
                    ];
                    for (pill, label) in pills {
                        let active = self.list_pill == pill;
                        let bg = if active {
                            t.primary_tint
                        } else {
                            t.surface_sidebar
                        };
                        let border = if active { t.primary } else { t.outline };
                        let fg = if active {
                            t.on_primary_tint
                        } else {
                            t.on_surface_muted
                        };
                        let ((), resp) = ui
                            .container(
                                Style::row()
                                    .bg(bg)
                                    .border(1.0, border)
                                    .rounded(RADIUS_FULL)
                                    .px(10.0)
                                    .py(3.0)
                                    .items_center(),
                            )
                            .hover(|s| {
                                if active {
                                    s.bg(t.primary_tint)
                                } else {
                                    s.bg(t.surface_hover)
                                }
                            })
                            .children_with_response(|ui| {
                                let el = ui.text(label).text_size(LABEL_SM).text_color(fg);
                                if active {
                                    el.font_semibold();
                                } else {
                                    el.font_medium();
                                }
                            });
                        if resp.clicked() && !active {
                            next_pill = Some(pill);
                        }
                    }
                });
            }

            ui.separator();

            if is_drafts_view {
                let mut draft_list: Vec<Draft> = self.drafts.values().cloned().collect();
                draft_list.sort_by(|a, b| b.updated_ts.cmp(&a.updated_ts));

                if draft_list.is_empty() {
                    let empty_msg = match self.lang {
                        Lang::En => "No drafts saved",
                        Lang::Vi => "Chưa có thư nháp",
                    };
                    ui.container(Style::column().fill().items_center().justify_center().p(XL))
                        .children(|ui| {
                            ui.text(empty_msg).text_size(BODY_SM).muted();
                        });
                } else {
                    ui.scroll()
                        .h_fill()
                        .w_fill()
                        .scrollbar(Scrollbar::Hover)
                        .children(|ui| {
                            for draft in &draft_list {
                                let to_disp = if draft.to_addrs.trim().is_empty() {
                                    match self.lang {
                                        Lang::En => "(No recipient)".to_string(),
                                        Lang::Vi => "(Chưa có người nhận)".to_string(),
                                    }
                                } else {
                                    format!("To: {}", draft.to_addrs)
                                };
                                let subj_disp = if draft.subject.trim().is_empty() {
                                    match self.lang {
                                        Lang::En => "(No subject)".to_string(),
                                        Lang::Vi => "(Không có tiêu đề)".to_string(),
                                    }
                                } else {
                                    draft.subject.clone()
                                };
                                let ((), resp) = ui.key(&draft.id, |ui| {
                                    ui.container(
                                        Style::column()
                                            .w_fill()
                                            .bg(t.surface)
                                            .px(LG)
                                            .py(MD)
                                            .gap(XS),
                                    )
                                    .hover(|s| s.bg(t.surface_hover))
                                    .children_with_response(|ui| {
                                        ui.row()
                                            .w_fill()
                                            .items_center()
                                            .justify_between()
                                            .gap(SM)
                                            .children(|ui| {
                                                ui.text(to_disp)
                                                    .text_size(TITLE_SM)
                                                    .font_semibold()
                                                    .truncate();
                                                ui.text(format_short_date(
                                                    draft.updated_ts,
                                                    self.lang,
                                                ))
                                                .text_size(LABEL_SM)
                                                .muted()
                                                .tabular_nums(true);
                                            });
                                        ui.text(subj_disp)
                                            .text_size(LABEL_MD)
                                            .font_medium()
                                            .truncate();
                                        ui.text(clean_snippet_text(&draft.body))
                                            .text_size(BODY_SM)
                                            .muted()
                                            .truncate();
                                    })
                                });
                                if resp.clicked() {
                                    open_draft = Some(draft.clone());
                                }
                                ui.separator();
                            }
                        });
                }
            } else {
                if visible_indices.is_empty() {
                    let empty_msg = match self.lang {
                        Lang::En => "No messages found",
                        Lang::Vi => "Không có thư nào",
                    };
                    ui.container(Style::column().fill().items_center().justify_center().p(XL))
                        .children(|ui| {
                            ui.text(empty_msg).text_size(BODY_SM).muted();
                        });
                } else {
                    let threaded_rows = build_threaded_rows(
                        &self.messages,
                        &visible_indices,
                        &self.collapsed_threads,
                    );

                    if !search_resp.focused() && !threaded_rows.is_empty() {
                        let step = if ui.take_key(Key::Down) {
                            Some(1isize)
                        } else if ui.take_key(Key::Up) {
                            Some(-1isize)
                        } else {
                            None
                        };
                        if let Some(delta) = step {
                            let cur_pos = self
                                .selected_id
                                .as_deref()
                                .and_then(|sel| {
                                    threaded_rows
                                        .iter()
                                        .position(|r| self.messages[r.msg_index].id == sel)
                                })
                                .unwrap_or(0);
                            let next_pos = (cur_pos as isize + delta)
                                .clamp(0, (threaded_rows.len() - 1) as isize)
                                as usize;
                            let next_id =
                                self.messages[threaded_rows[next_pos].msg_index].id.clone();
                            if self.selected_id.as_deref() != Some(next_id.as_str()) {
                                self.select_message_by_id(next_id);
                                ui.request_repaint();
                            }
                        }
                    }

                    let mut newly_selected: Option<String> = None;
                    let mut toggled_thread: Option<String> = None;
                    ui.scroll()
                        .h_fill()
                        .w_fill()
                        .scrollbar(Scrollbar::Hover)
                        .children(|ui| {
                            for row in &threaded_rows {
                                let msg = &self.messages[row.msg_index];
                                let is_selected = self.selected_id.as_deref() == Some(&msg.id);
                                let is_reply = row.depth >= 1;
                                let is_collapsed = row.is_thread_root
                                    && self.collapsed_threads.contains(&msg.id);
                                let show_unread_dot =
                                    !msg.is_read || (is_collapsed && row.has_unread_descendant);
                                let row_bg = if is_selected {
                                    t.primary_tint
                                } else {
                                    t.surface
                                };
                                let accent_bar_color = if is_selected {
                                    t.primary
                                } else {
                                    t.surface
                                };
                                let secondary_color = if is_selected {
                                    t.on_primary_tint
                                } else {
                                    t.on_surface_muted
                                };

                                let min_row_h = if is_reply { 60.0 } else { 80.0 };
                                let row_py = if is_reply { 8.0 } else { MD };
                                let indent_px = (row.depth.min(4) as f32) * 14.0;
                                let mut chevron_clicked = false;
                                let mut star_clicked = false;

                                let ((), resp) = ui.key(&msg.id, |ui| {
                                    ui.container(
                                        Style::row().w_fill().bg(row_bg).min_h(min_row_h),
                                    )
                                    .hover(|s| {
                                        if is_selected {
                                            s.bg(t.primary_tint)
                                        } else {
                                            s.bg(t.surface_hover)
                                        }
                                    })
                                    .children_with_response(|ui| {
                                        // 2px active left indicator bar
                                        ui.container(
                                            Style::column()
                                                .w(2.0)
                                                .h_fill()
                                                .bg(accent_bar_color),
                                        );

                                        if indent_px > 0.0 {
                                            ui.container(
                                                Style::row()
                                                    .w(indent_px)
                                                    .h_fill()
                                                    .justify_end(),
                                            )
                                            .children(|ui| {
                                                ui.container(
                                                    Style::column()
                                                        .w(1.0)
                                                        .h_fill()
                                                        .bg(t.outline),
                                                );
                                            });
                                        }

                                        ui.container(
                                            Style::column()
                                                .w_fill()
                                                .px(LG)
                                                .py(row_py)
                                                .gap(XS),
                                        )
                                        .children(|ui| {
                                            // Top row: chevron + unread dot + sender + badges + star + timestamp
                                            ui.row()
                                                .w_fill()
                                                .items_center()
                                                .justify_between()
                                                .gap(SM)
                                                .children(|ui| {
                                                    ui.row()
                                                        .items_center()
                                                        .gap(6.0)
                                                        .children(|ui| {
                                                            if row.is_thread_root
                                                                && row.child_count > 0
                                                            {
                                                                let chev_icon = if is_collapsed {
                                                                    IconName::ChevronRight
                                                                } else {
                                                                    IconName::ChevronDown
                                                                };
                                                                if ui
                                                                    .button("")
                                                                    .icon(chev_icon)
                                                                    .icon_only()
                                                                    .ghost()
                                                                    .small()
                                                                    .tooltip("Toggle thread")
                                                                    .clicked()
                                                                {
                                                                    chevron_clicked = true;
                                                                }
                                                            }
                                                            if show_unread_dot {
                                                                ui.container(
                                                                    Style::row()
                                                                        .size(7.0, 7.0)
                                                                        .rounded(RADIUS_FULL)
                                                                        .bg(t.primary),
                                                                );
                                                            }
                                                            let sender_text = if is_sent_view {
                                                                let raw_to = msg.to_addr.trim();
                                                                let recipient = if raw_to.is_empty() {
                                                                    match self.lang {
                                                                        Lang::En => "(No recipient)",
                                                                        Lang::Vi => "(Không có người nhận)",
                                                                    }
                                                                } else {
                                                                    short_sender(raw_to)
                                                                };
                                                                format!("To: {recipient}")
                                                            } else {
                                                                short_sender(&msg.from_addr)
                                                                    .to_string()
                                                            };
                                                            let sender_el = ui
                                                                .text(sender_text)
                                                                .text_size(TITLE_SM)
                                                                .truncate();
                                                            if !msg.is_read {
                                                                sender_el.font_semibold();
                                                            } else {
                                                                sender_el.font_medium();
                                                            }
                                                            if is_collapsed && row.child_count > 0 {
                                                                ui.container(
                                                                    Style::row()
                                                                        .bg(t.surface_sidebar)
                                                                        .border(1.0, t.outline)
                                                                        .rounded(RADIUS_FULL)
                                                                        .px(5.0)
                                                                        .py(1.0)
                                                                        .items_center(),
                                                                )
                                                                .children(|ui| {
                                                                    ui.text(
                                                                        (row.child_count + 1)
                                                                            .to_string(),
                                                                    )
                                                                    .text_size(11.0)
                                                                    .font_semibold()
                                                                    .text_color(secondary_color)
                                                                    .tabular_nums(true);
                                                                });
                                                            }
                                                            if self.drafts.contains_key(&msg.id) {
                                                                let draft_label = match self.lang {
                                                                    Lang::En => "Draft",
                                                                    Lang::Vi => "Nháp",
                                                                };
                                                                ui.container(
                                                                    Style::row()
                                                                        .bg(t.primary_tint)
                                                                        .border(1.0, t.primary)
                                                                        .rounded(4.0)
                                                                        .px(5.0)
                                                                        .py(1.0)
                                                                        .items_center(),
                                                                )
                                                                .children(|ui| {
                                                                    ui.text(draft_label)
                                                                        .text_size(11.0)
                                                                        .font_semibold()
                                                                        .text_color(t.primary);
                                                                });
                                                            }
                                                        });

                                                    ui.row()
                                                        .items_center()
                                                        .gap(XS)
                                                        .children(|ui| {
                                                            let star_tip = if msg.is_starred {
                                                                match self.lang {
                                                                    Lang::En => "Unstar",
                                                                    Lang::Vi => "Bỏ sao",
                                                                }
                                                            } else {
                                                                match self.lang {
                                                                    Lang::En => "Star",
                                                                    Lang::Vi => "Gắn sao",
                                                                }
                                                            };
                                                            let star_btn = ui
                                                                .button("")
                                                                .icon(IconName::Star)
                                                                .icon_only()
                                                                .tooltip(star_tip)
                                                                .small();
                                                            let star_clicked_now = if msg.is_starred {
                                                                star_btn.outline().clicked()
                                                            } else {
                                                                star_btn.ghost().clicked()
                                                            };
                                                            if star_clicked_now {
                                                                star_clicked = true;
                                                            }

                                                            ui.text(format_short_date(
                                                                msg.date_ts,
                                                                self.lang,
                                                            ))
                                                            .text_size(LABEL_SM)
                                                            .text_color(secondary_color)
                                                            .tabular_nums(true);
                                                        });
                                                });

                                            // Subject + attachment icon
                                            ui.row()
                                                .w_fill()
                                                .items_center()
                                                .justify_between()
                                                .gap(SM)
                                                .children(|ui| {
                                                    let subj_el = ui
                                                        .text(&msg.subject)
                                                        .text_size(LABEL_MD)
                                                        .truncate();
                                                    if msg.is_read && !is_selected {
                                                        subj_el.muted();
                                                    } else {
                                                        subj_el.font_medium();
                                                    }
                                                    if msg.has_attachments {
                                                        ui.icon(IconName::Paperclip)
                                                            .size(13)
                                                            .text_color(secondary_color);
                                                    }
                                                });

                                            if !is_reply {
                                                ui.text(clean_snippet_text(&msg.snippet))
                                                    .text_size(BODY_SM)
                                                    .text_color(secondary_color)
                                                    .truncate();
                                            }

                                            // Colored mini label pills
                                            if !msg.label_ids.is_empty() {
                                                ui.row()
                                                    .w_fill()
                                                    .gap(XS)
                                                    .flex_wrap()
                                                    .children(|ui| {
                                                        for lid in &msg.label_ids {
                                                            if let Some(lbl) = self
                                                                .labels
                                                                .iter()
                                                                .find(|l| &l.id == lid)
                                                            {
                                                                let base =
                                                                    parse_hex_color(&lbl.color_hex);
                                                                let (bg_tint, fg_col) =
                                                                    t.label_tint(base);
                                                                ui.container(
                                                                    Style::row()
                                                                        .bg(bg_tint)
                                                                        .border(1.0, base.alpha(0.35))
                                                                        .rounded(RADIUS_SM)
                                                                        .px(5.0)
                                                                        .py(1.0)
                                                                        .items_center(),
                                                                )
                                                                .children(|ui| {
                                                                    ui.text(&lbl.name)
                                                                        .text_size(10.0)
                                                                        .font_semibold()
                                                                        .text_color(fg_col);
                                                                });
                                                            }
                                                        }
                                                    });
                                            }
                                        });
                                    })
                                });

                                if chevron_clicked {
                                    toggled_thread = Some(msg.id.clone());
                                } else if star_clicked {
                                    toggle_star = Some((msg.id.clone(), !msg.is_starred));
                                } else if (resp.pressed() || resp.clicked()) && !is_selected {
                                    newly_selected = Some(msg.id.clone());
                                }

                                ui.separator();
                            }
                        });

                    if let Some(root_id) = toggled_thread {
                        if !self.collapsed_threads.remove(&root_id) {
                            self.collapsed_threads.insert(root_id);
                        }
                        ui.request_repaint();
                    } else if let Some(msg_id) = newly_selected {
                        self.select_message_by_id(msg_id);
                        ui.request_repaint();
                    }
                }
            }
        });

        if let Some(pill) = next_pill {
            self.list_pill = pill;
            self.dispatch_current_filter();
        }
        if do_empty_trash {
            self.send_cmd(AppCommand::EmptyTrash);
        }
        if let Some((msg_id, is_starred)) = toggle_star {
            if let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id) {
                m.is_starred = is_starred;
            }
            self.send_cmd(AppCommand::SetStarred {
                message_id: msg_id,
                is_starred,
            });
        }
        if let Some(draft) = open_draft {
            if let Some(ref reply_id) = draft.reply_to_message_id {
                if self.messages.iter().any(|m| &m.id == reply_id) {
                    self.select_message_by_id(reply_id.clone());
                } else {
                    self.open_draft_in_modal(&draft);
                }
            } else {
                self.open_draft_in_modal(&draft);
            }
        }
    }

    fn render_reading_pane(&mut self, ui: &mut Ui<'_>, pane_w: f32, pane_h: f32) {
        let t = self.theme;
        let content_w = (pane_w - 64.0).max(160.0);
        let mut set_read_cmd: Option<(String, bool)> = None;
        let mut set_star_cmd: Option<(String, bool)> = None;
        let mut move_folder_cmd: Option<(String, String)> = None;
        let mut set_labels_cmd: Option<(String, Vec<String>)> = None;
        let mut delete_perm_cmd: Option<String> = None;
        let mut create_rule_sender: Option<String> = None;
        let mut open_att_cmd: Option<(String, usize)> = None;
        let mut save_att_req: Option<(String, usize, String)> = None;

        ui.container(Style::column().w(pane_w).h(pane_h).bg(t.surface).overflow_hidden()).children(|ui| {
        let Some(view) = self.selected_view.clone() else {
                let is_drafts_view =
                    matches!(&self.active_nav, NavTarget::Folder(f) if f == FOLDER_DRAFTS);
                let empty_msg = if is_drafts_view {
                    if self.drafts.is_empty() {
                        match self.lang {
                            Lang::En => "No drafts",
                            Lang::Vi => "Chưa có thư nháp",
                        }
                    } else {
                        match self.lang {
                            Lang::En => "Select a draft to edit",
                            Lang::Vi => "Chọn một thư nháp để chỉnh sửa",
                        }
                    }
                } else {
                    match self.lang {
                        Lang::En => "Select a message to read",
                        Lang::Vi => "Chọn một email để đọc",
                    }
                };
                ui.container(Style::column().fill().items_center().justify_center().p(XL))
                    .children(|ui| {
                        ui.icon(IconName::Mail)
                            .size(32)
                            .text_color(t.on_surface_muted);
                        ui.text(empty_msg).text_size(BODY_MD).muted();
                    });
                return;
            };
            let detail = &view.detail;
            let msg_id = detail.header.id.clone();

            // Top toolbar (48px height, aligned with Search bar)
            ui.container(
                Style::row()
                    .w_fill()
                    .h(48.0)
                    .px(XL)
                    .items_center()
                    .justify_between()
                    .gap(SM),
            )
            .children(|ui| {
                ui.row().items_center().gap(SM).children(|ui| {
                    ui.container(
                        Style::row()
                            .bg(t.surface_sidebar)
                            .border(1.0, t.outline)
                            .rounded(RADIUS_SM)
                            .px(SM)
                            .py(XS),
                    )
                    .children(|ui| {
                        ui.text(self.folder_display_name(&detail.header.folder))
                            .text_size(LABEL_SM)
                            .font_medium()
                            .muted();
                    });

                    let (read_label, read_color) = match (detail.header.is_read, self.lang) {
                        (false, Lang::En) => ("Unread", t.primary),
                        (false, Lang::Vi) => ("Chưa đọc", t.primary),
                        (true, Lang::En) => ("Read", t.on_surface_muted),
                        (true, Lang::Vi) => ("Đã đọc", t.on_surface_muted),
                    };
                    ui.text(read_label)
                        .text_size(LABEL_SM)
                        .font_medium()
                        .text_color(read_color);
                });

                ui.row().items_center().gap(XS).children(|ui| {
                    let active_mode = self
                        .composer
                        .as_ref()
                        .filter(|c| c.reply_to_message_id == msg_id)
                        .map(|c| c.mode);

                    let reply_label = match self.lang {
                        Lang::En => "Reply",
                        Lang::Vi => "Trả lời",
                    };
                    let reply_all_label = match self.lang {
                        Lang::En => "Reply All",
                        Lang::Vi => "Trả lời tất cả",
                    };
                    let fwd_label = match self.lang {
                        Lang::En => "Forward",
                        Lang::Vi => "Chuyển tiếp",
                    };

                    if toolbar_action_btn(
                        ui,
                        t,
                        IconName::Undo,
                        reply_label,
                        Some("R"),
                        active_mode == Some(ComposerMode::Reply),
                    ) {
                        self.open_composer(ComposerMode::Reply);
                    }
                    if toolbar_action_btn(
                        ui,
                        t,
                        IconName::Undo,
                        reply_all_label,
                        None,
                        active_mode == Some(ComposerMode::ReplyAll),
                    ) {
                        self.open_composer(ComposerMode::ReplyAll);
                    }
                    if toolbar_action_btn(
                        ui,
                        t,
                        IconName::Redo,
                        fwd_label,
                        None,
                        active_mode == Some(ComposerMode::Forward),
                    ) {
                        self.open_composer(ComposerMode::Forward);
                    }

                    ui.container(Style::column().w(1.0).h(16.0).bg(t.outline));

                    // Mark Read / Unread
                    let read_tip = if detail.header.is_read {
                        match self.lang {
                            Lang::En => "Mark as unread",
                            Lang::Vi => "Đánh dấu chưa đọc",
                        }
                    } else {
                        match self.lang {
                            Lang::En => "Mark as read",
                            Lang::Vi => "Đánh dấu đã đọc",
                        }
                    };
                    let read_icon = if detail.header.is_read {
                        IconName::EyeOff
                    } else {
                        IconName::Eye
                    };
                    if ui
                        .button("")
                        .icon(read_icon)
                        .icon_only()
                        .tooltip(read_tip)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        set_read_cmd = Some((msg_id.clone(), !detail.header.is_read));
                    }

                    // Star / Unstar
                    let star_tip = if detail.header.is_starred {
                        match self.lang {
                            Lang::En => "Unstar",
                            Lang::Vi => "Bỏ gắn sao",
                        }
                    } else {
                        match self.lang {
                            Lang::En => "Star message",
                            Lang::Vi => "Gắn sao",
                        }
                    };
                    let star_btn = ui
                        .button("")
                        .icon(IconName::Star)
                        .icon_only()
                        .tooltip(star_tip)
                        .small();
                    if if detail.header.is_starred {
                        star_btn.outline().clicked()
                    } else {
                        star_btn.ghost().clicked()
                    } {
                        set_star_cmd = Some((msg_id.clone(), !detail.header.is_starred));
                    }

                    // Labels popover
                    let labels_tip = match self.lang {
                        Lang::En => "Labels",
                        Lang::Vi => "Nhãn",
                    };
                    let labels_resp = ui
                        .button("")
                        .icon(IconName::Tag)
                        .icon_only()
                        .tooltip(labels_tip)
                        .ghost()
                        .small()
                        .response();
                    let current_labels = detail.header.label_ids.clone();
                    let all_labels = self.labels.clone();
                    ui.popover(&labels_resp)
                        .side(Side::Bottom)
                        .align(Align::End)
                        .w(210.0)
                        .children(|ui| {
                            if all_labels.is_empty() {
                                let no_lbl = match self.lang {
                                    Lang::En => "No labels yet",
                                    Lang::Vi => "Chưa có nhãn",
                                };
                                ui.text(no_lbl).text_size(LABEL_SM).muted();
                            } else {
                                ui.column().w_fill().gap(XS).children(|ui| {
                                    for lbl in &all_labels {
                                        let has_lbl = current_labels.contains(&lbl.id);
                                        let dot = parse_hex_color(&lbl.color_hex);
                                        let ((), row_resp) = ui
                                            .container(
                                                Style::row()
                                                    .w_fill()
                                                    .rounded(RADIUS_SM)
                                                    .px(SM)
                                                    .py(5.0)
                                                    .items_center()
                                                    .justify_between(),
                                            )
                                            .hover(|s| s.bg(t.surface_hover))
                                            .children_with_response(|ui| {
                                                ui.row().items_center().gap(SM).children(|ui| {
                                                    ui.container(
                                                        Style::row()
                                                            .size(8.0, 8.0)
                                                            .rounded(RADIUS_FULL)
                                                            .bg(dot),
                                                    );
                                                    ui.text(&lbl.name).text_size(LABEL_SM);
                                                });
                                                if has_lbl {
                                                    ui.icon(IconName::Check)
                                                        .size(13)
                                                        .text_color(t.primary);
                                                }
                                            });
                                        if row_resp.clicked() {
                                            let mut next = current_labels.clone();
                                            if has_lbl {
                                                next.retain(|id| id != &lbl.id);
                                            } else {
                                                next.push(lbl.id.clone());
                                            }
                                            set_labels_cmd = Some((msg_id.clone(), next));
                                        }
                                    }
                                });
                            }
                        });

                    // Move to Folder popover
                    let move_tip = match self.lang {
                        Lang::En => "Move to folder",
                        Lang::Vi => "Chuyển vào thư mục",
                    };
                    let move_resp = ui
                        .button("")
                        .icon(IconName::Folder)
                        .icon_only()
                        .tooltip(move_tip)
                        .ghost()
                        .small()
                        .response();
                    let move_targets: Vec<(String, String)> = {
                        let mut list = vec![
                            (
                                FOLDER_INBOX.to_string(),
                                self.system_folder_label(FOLDER_INBOX).to_string(),
                            ),
                            (
                                FOLDER_ARCHIVE.to_string(),
                                self.system_folder_label(FOLDER_ARCHIVE).to_string(),
                            ),
                            (
                                FOLDER_TRASH.to_string(),
                                self.system_folder_label(FOLDER_TRASH).to_string(),
                            ),
                        ];
                        for f in &self.folders {
                            if !f.is_system {
                                list.push((f.slug.clone(), f.name.clone()));
                            }
                        }
                        list
                    };
                    let current_folder = detail.header.folder.clone();
                    let mut close_move_pop = false;
                    ui.popover(&move_resp)
                        .side(Side::Bottom)
                        .align(Align::End)
                        .w(210.0)
                        .children(|ui| {
                            ui.column().w_fill().gap(XS).children(|ui| {
                                for (slug, name) in &move_targets {
                                    let is_cur = &current_folder == slug;
                                    let ((), row_resp) = ui
                                        .container(
                                            Style::row()
                                                .w_fill()
                                                .rounded(RADIUS_SM)
                                                .px(SM)
                                                .py(5.0)
                                                .items_center()
                                                .justify_between(),
                                        )
                                        .hover(|s| s.bg(t.surface_hover))
                                        .children_with_response(|ui| {
                                            ui.row().items_center().gap(SM).children(|ui| {
                                                ui.icon(IconName::Folder)
                                                    .size(13)
                                                    .text_color(t.on_surface_muted);
                                                ui.text(name).text_size(LABEL_SM);
                                            });
                                            if is_cur {
                                                ui.icon(IconName::Check)
                                                    .size(13)
                                                    .text_color(t.primary);
                                            }
                                        });
                                    if row_resp.clicked() && !is_cur {
                                        move_folder_cmd = Some((msg_id.clone(), slug.clone()));
                                        close_move_pop = true;
                                    }
                                }
                            });
                        });
                    if close_move_pop {
                        ui.close_popover();
                    }

                    // Create Filter Rule
                    let rule_tip = match self.lang {
                        Lang::En => "Create filter rule from sender",
                        Lang::Vi => "Tạo quy tắc lọc từ người gửi",
                    };
                    if ui
                        .button("")
                        .icon(IconName::Filter)
                        .icon_only()
                        .tooltip(rule_tip)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        create_rule_sender = Some(simplify_sender_addr(&detail.header.from_addr));
                    }

                    // Archive
                    let archive_tip = match self.lang {
                        Lang::En => "Archive",
                        Lang::Vi => "Lưu trữ",
                    };
                    if ui
                        .button("")
                        .icon(IconName::Archive)
                        .icon_only()
                        .tooltip(archive_tip)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        move_folder_cmd = Some((msg_id.clone(), FOLDER_ARCHIVE.to_string()));
                    }

                    // Trash / Delete Permanently
                    let in_trash = detail.header.folder == FOLDER_TRASH;
                    let trash_tip = if in_trash {
                        match self.lang {
                            Lang::En => "Delete permanently",
                            Lang::Vi => "Xóa vĩnh viễn",
                        }
                    } else {
                        match self.lang {
                            Lang::En => "Move to Trash",
                            Lang::Vi => "Chuyển vào thùng rác",
                        }
                    };
                    if ui
                        .button("")
                        .icon(IconName::Trash)
                        .icon_only()
                        .tooltip(trash_tip)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        if in_trash {
                            delete_perm_cmd = Some(msg_id.clone());
                        } else {
                            move_folder_cmd = Some((msg_id.clone(), FOLDER_TRASH.to_string()));
                        }
                    }

                    if detail.html_body.is_some() {
                        ui.container(Style::column().w(1.0).h(16.0).bg(t.outline));
                        let open_label = match self.lang {
                            Lang::En => "Open HTML in Browser",
                            Lang::Vi => "Mở HTML trong trình duyệt",
                        };
                        if ui
                            .button(open_label)
                            .icon(IconName::ExternalLink)
                            .outline()
                            .small()
                            .clicked()
                        {
                            self.send_cmd(AppCommand::OpenHtmlInBrowser(msg_id.clone()));
                        }
                    }
                });
            });

            if ui.shortcut_pressed(Shortcut::new('r')) {
                self.open_composer(ComposerMode::Reply);
            } else if ui.shortcut_pressed(Shortcut::new('a')) {
                self.open_composer(ComposerMode::ReplyAll);
            } else if ui.shortcut_pressed(Shortcut::new('f')) {
                self.open_composer(ComposerMode::Forward);
            }

            ui.separator();

            // Scrollable message header + attachments strip + body
            let composer_h = if let Some(ref c) = self.composer {
                222.0
                    + if c.show_cc { 34.0 } else { 0.0 }
                    + if c.show_bcc { 34.0 } else { 0.0 }
                    + if !c.attachments.is_empty() { 40.0 } else { 0.0 }
                    + if c.show_quoted { 74.0 } else { 0.0 }
            } else {
                0.0
            };
            let scroll_h = (pane_h - 49.0 - composer_h).max(100.0);
            ui.scroll()
                .h(scroll_h)
                .w_fill()
                .scrollbar(Scrollbar::Hover)
                .children(|ui| {
                    ui.container(
                        Style::column()
                            .w_fill()
                            .px(32.0)
                            .py(24.0)
                            .gap(LG),
                    )
                    .children(|ui| {
                        // Email header block
                        ui.container(Style::column().w_fill().gap(MD)).children(|ui| {
                            ui.text(&detail.header.subject)
                                .text_size(HEADLINE_LG)
                                .font_semibold()
                                .selectable();

                            let (sender_name, sender_email) = split_sender(&detail.header.from_addr);
                            ui.row()
                                .w_fill()
                                .items_center()
                                .justify_between()
                                .gap(MD)
                                .children(|ui| {
                                    ui.row().items_center().gap(SM).children(|ui| {
                                        ui.text(sender_name)
                                            .text_size(BODY_SM)
                                            .font_semibold()
                                            .selectable();
                                        if let Some(email) = sender_email {
                                            ui.text(format!("<{email}>"))
                                                .text_size(MONO_SM)
                                                .mono()
                                                .muted()
                                                .selectable();
                                        }
                                    });

                                    ui.text(format_full_date(detail.header.date_ts, self.lang))
                                        .text_size(LABEL_SM)
                                        .muted()
                                        .tabular_nums(true);
                                });

                            if !detail.header.to_addr.trim().is_empty() {
                                let to_prefix = match self.lang {
                                    Lang::En => "To:",
                                    Lang::Vi => "Đến:",
                                };
                                ui.text(format!("{to_prefix} {}", detail.header.to_addr.trim()))
                                    .text_size(LABEL_SM)
                                    .muted()
                                    .selectable();
                            }
                        });

                        // Attachments Strip directly below email header
                        if !detail.attachments.is_empty() {
                            let open_att_tip = match self.lang {
                                Lang::En => "Open attachment",
                                Lang::Vi => "Mở tệp đính kèm",
                            };
                            let save_att_tip = match self.lang {
                                Lang::En => "Save attachment",
                                Lang::Vi => "Lưu tệp đính kèm",
                            };
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .bg(t.surface_sidebar)
                                    .border(1.0, t.outline)
                                    .rounded(RADIUS_DEFAULT)
                                    .p(SM)
                                    .gap(SM)
                                    .flex_wrap(),
                            )
                            .children(|ui| {
                                for (idx, att) in detail.attachments.iter().enumerate() {
                                    let name = att.filename.as_deref().unwrap_or("attachment.bin");
                                    let size_label = format_attachment_size(att.size_bytes);
                                    ui.container(
                                        Style::row()
                                            .bg(t.surface)
                                            .border(1.0, t.outline)
                                            .rounded(RADIUS_DEFAULT)
                                            .px(10.0)
                                            .py(5.0)
                                            .gap(6.0)
                                            .items_center(),
                                    )
                                    .children(|ui| {
                                        ui.icon(IconName::Paperclip)
                                            .size(13)
                                            .text_color(t.on_surface_muted);
                                        ui.text(name).text_size(LABEL_SM).font_medium();
                                        ui.text(format!("· {size_label}"))
                                            .text_size(MONO_SM)
                                            .mono()
                                            .muted()
                                            .tabular_nums(true);

                                        if ui
                                            .button("")
                                            .icon(IconName::FileOpen)
                                            .icon_only()
                                            .tooltip(open_att_tip)
                                            .ghost()
                                            .small()
                                            .clicked()
                                        {
                                            open_att_cmd = Some((msg_id.clone(), idx));
                                        }
                                        if ui
                                            .button("")
                                            .icon(IconName::Download)
                                            .icon_only()
                                            .tooltip(save_att_tip)
                                            .ghost()
                                            .small()
                                            .clicked()
                                        {
                                            save_att_req =
                                                Some((msg_id.clone(), idx, name.to_string()));
                                        }
                                    });
                                }
                            });
                        }

                        ui.separator();

                        // Pre-computed rich blocks (zero per-frame HTML parsing or block cloning)
                        let mut rendered_bitmap_indices: HashSet<usize> = HashSet::new();
                        ui.key(&detail.header.id, |ui| {
                            ui.container(Style::column().w(content_w).gap(10.0))
                                .children(|ui| {
                                    render_rich_block_list(
                                        ui,
                                        &view.primary_blocks,
                                        content_w,
                                        t,
                                        &view.bitmaps,
                                        &mut rendered_bitmap_indices,
                                    );

                                    if !view.quoted_blocks.is_empty() {
                                        let toggle_label = match (self.show_quoted_history, self.lang) {
                                            (false, Lang::En) => "[•••] Show quoted history",
                                            (true, Lang::En) => "[•••] Hide quoted history",
                                            (false, Lang::Vi) => "[•••] Hiện lịch sử trích dẫn",
                                            (true, Lang::Vi) => "[•••] Ẩn lịch sử trích dẫn",
                                        };
                                        let ((), pill_resp) = ui
                                            .container(
                                                Style::row()
                                                    .bg(t.surface_sidebar)
                                                    .border(1.0, t.outline)
                                                    .rounded(4.0)
                                                    .px(SM)
                                                    .py(3.0)
                                                    .items_center(),
                                            )
                                            .hover(|s| s.bg(t.surface_hover))
                                            .children_with_response(|ui| {
                                                ui.text(toggle_label).text_size(LABEL_SM).muted();
                                            });
                                        if pill_resp.clicked() {
                                            self.show_quoted_history = !self.show_quoted_history;
                                        }

                                        if self.show_quoted_history {
                                            render_rich_block_list(
                                                ui,
                                                &view.quoted_blocks,
                                                content_w,
                                                t,
                                                &view.bitmaps,
                                                &mut rendered_bitmap_indices,
                                            );
                                        }
                                    }
                                });
                        });

                        // Remaining inline CID images not already placed inside layout tables
                        let remaining_bitmaps: Vec<&CachedBitmap> = view
                            .bitmaps
                            .iter()
                            .enumerate()
                            .filter(|(idx, _)| !rendered_bitmap_indices.contains(idx))
                            .map(|(_, b)| b)
                            .collect();
                        if !remaining_bitmaps.is_empty() {
                            ui.row().w_fill().gap(SM).flex_wrap().children(|ui| {
                                for bmp in remaining_bitmaps {
                                    let (w, h) = bmp.bitmap.size();
                                    let (disp_w, disp_h) =
                                        fit_inline_image(w, h, content_w.min(520.0), 220.0);
                                    ui.image(&bmp.bitmap)
                                        .size(disp_w, disp_h)
                                        .alt(&bmp.label);
                                }
                            });
                        }
                    });
                });

            // Docked Inline Reply Composer
            if self.composer.is_some() {
                self.render_reply_composer(ui, composer_h);
            }
        });

        if let Some((message_id, is_read)) = set_read_cmd {
            if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                m.is_read = is_read;
            }
            self.send_cmd(AppCommand::SetRead {
                message_id,
                is_read,
            });
        }
        if let Some((message_id, is_starred)) = set_star_cmd {
            if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                m.is_starred = is_starred;
            }
            self.send_cmd(AppCommand::SetStarred {
                message_id,
                is_starred,
            });
        }
        if let Some((message_id, label_ids)) = set_labels_cmd {
            if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                m.label_ids = label_ids.clone();
            }
            self.send_cmd(AppCommand::SetMessageLabels {
                message_id,
                label_ids,
            });
        }
        if let Some((message_id, folder)) = move_folder_cmd {
            self.send_cmd(AppCommand::MoveToFolder { message_id, folder });
        }
        if let Some(message_id) = delete_perm_cmd {
            self.send_cmd(AppCommand::DeletePermanently(message_id));
        }
        if let Some(sender) = create_rule_sender {
            self.pending_rule_for_sender = Some(sender);
            self.pending_open_settings = Some(1);
        }
        if let Some((message_id, attachment_index)) = open_att_cmd {
            self.send_cmd(AppCommand::OpenAttachment {
                message_id,
                attachment_index,
            });
        }
        if let Some((message_id, idx, filename)) = save_att_req {
            self.start_save_attachment(message_id, idx, filename, ui.waker());
        }
    }

    fn render_reply_composer(&mut self, ui: &mut Ui<'_>, composer_h: f32) {
        let t = self.theme;
        let lang = self.lang;
        let is_sending = self.is_sending;
        let status = self.composer_status.clone();
        let mut do_send = false;
        let mut do_discard = false;
        let mut do_close = false;
        let mut do_attach = false;
        let mut remove_att_idx: Option<usize> = None;

        if ui.shortcut_pressed(Shortcut::new(Key::Enter).ctrl())
            || ui.shortcut_pressed(Shortcut::command(Key::Enter))
        {
            do_send = true;
        } else if ui.take_key(Key::Escape) {
            do_close = true;
        }

        if let Some(ref mut c) = self.composer {
            let to_label = match lang {
                Lang::En => "To:",
                Lang::Vi => "Đến:",
            };
            let to_placeholder = match lang {
                Lang::En => "recipient@example.com",
                Lang::Vi => "nguoinhan@example.com",
            };
            let subj_placeholder = match lang {
                Lang::En => "Subject",
                Lang::Vi => "Tiêu đề",
            };
            let body_placeholder = match lang {
                Lang::En => "Write your reply...",
                Lang::Vi => "Nhập nội dung trả lời...",
            };
            let quote_label = match (c.show_quoted, lang) {
                (false, Lang::En) => "[ • • • ]  Show quoted text",
                (true, Lang::En) => "[ • • • ]  Hide quoted text",
                (false, Lang::Vi) => "[ • • • ]  Hiện nội dung trích dẫn",
                (true, Lang::Vi) => "[ • • • ]  Ẩn nội dung trích dẫn",
            };
            let discard_label = match lang {
                Lang::En => "Discard",
                Lang::Vi => "Hủy nháp",
            };
            let send_label = match lang {
                Lang::En => "Send",
                Lang::Vi => "Gửi",
            };
            let attach_label = match lang {
                Lang::En => "+ Attach",
                Lang::Vi => "+ Đính kèm",
            };
            let remove_att_tip = match lang {
                Lang::En => "Remove attachment",
                Lang::Vi => "Xóa tệp đính kèm",
            };

            ui.container(Style::column().w_fill().h(composer_h).px(LG).pb(MD)).children(|ui| {
                ui.container(
                    Style::column()
                        .w_fill()
                        .border(1.0, t.primary)
                        .rounded(RADIUS_DEFAULT)
                        .bg(t.surface)
                        .p(1.0),
                )
                .children(|ui| {
                    // Header row (36px)
                    ui.container(
                        Style::row()
                            .w_fill()
                            .h(36.0)
                            .bg(t.surface_sidebar)
                            .rounded_t(RADIUS_DEFAULT - 1.0)
                            .px(MD)
                            .items_center()
                            .justify_between()
                            .gap(SM),
                    )
                    .children(|ui| {
                        ui.row()
                            .items_center()
                            .gap(SM)
                            .children(|ui| {
                                ui.text(to_label).text_size(LABEL_SM).muted();
                                ui.container(
                                    Style::row()
                                        .bg(t.surface)
                                        .border(1.0, t.outline)
                                        .rounded(RADIUS_SM)
                                        .px(SM)
                                        .py(2.0)
                                        .w(290.0)
                                        .items_center(),
                                )
                                .children(|ui| {
                                    ui.text_input(&mut c.to_addrs)
                                        .unframed()
                                        .small()
                                        .w_fill()
                                        .placeholder(to_placeholder);
                                });

                                if c.mode == ComposerMode::Forward {
                                    ui.text_input(&mut c.subject)
                                        .unframed()
                                        .small()
                                        .w(240.0)
                                        .placeholder(subj_placeholder);
                                } else {
                                    ui.text(&c.subject)
                                        .text_size(LABEL_SM)
                                        .muted()
                                        .truncate();
                                }
                            });

                        ui.row().items_center().gap(SM).children(|ui| {
                            if ui.button("Cc").ghost().small().clicked() {
                                c.show_cc = !c.show_cc;
                            }
                            if ui.button("Bcc").ghost().small().clicked() {
                                c.show_bcc = !c.show_bcc;
                            }
                        });
                    });

                    ui.separator();

                    if c.show_cc {
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(32.0)
                                .bg(t.surface_sidebar)
                                .px(MD)
                                .items_center()
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.text("Cc:").text_size(LABEL_SM).muted().w(28.0);
                            ui.text_input(&mut c.cc_addrs)
                                .unframed()
                                .small()
                                .w_fill()
                                .placeholder(to_placeholder);
                        });
                        ui.separator();
                    }

                    if c.show_bcc {
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(32.0)
                                .bg(t.surface_sidebar)
                                .px(MD)
                                .items_center()
                                .gap(SM),
                        )
                        .children(|ui| {
                            ui.text("Bcc:").text_size(LABEL_SM).muted().w(28.0);
                            ui.text_input(&mut c.bcc_addrs)
                                .unframed()
                                .small()
                                .w_fill()
                                .placeholder(to_placeholder);
                        });
                        ui.separator();
                    }

                    // Body editor + quoted toggle pill
                    ui.container(Style::column().w_fill().px(MD).py(SM).gap(XS))
                        .children(|ui| {
                            ui.textarea(&mut c.body)
                                .unframed()
                                .multiline(4)
                                .max_rows(4)
                                .w_fill()
                                .placeholder(body_placeholder);

                            let ((), q_resp) = ui
                                .container(
                                    Style::row()
                                        .bg(t.surface_sidebar)
                                        .border(1.0, t.outline)
                                        .rounded(4.0)
                                        .px(SM)
                                        .py(2.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.surface_hover))
                                .children_with_response(|ui| {
                                    ui.text(quote_label).text_size(LABEL_SM).muted();
                                });
                            if q_resp.clicked() {
                                c.show_quoted = !c.show_quoted;
                            }

                            if c.show_quoted {
                                ui.scroll()
                                    .h(62.0)
                                    .w_fill()
                                    .scrollbar(Scrollbar::Hover)
                                    .children(|ui| {
                                        let preview = c
                                            .original_plain_body
                                            .lines()
                                            .take(8)
                                            .collect::<Vec<_>>()
                                            .join("\n");
                                        ui.text(preview)
                                            .text_size(BODY_SM)
                                            .muted();
                                    });
                            }
                        });

                    if !c.attachments.is_empty() {
                        ui.separator();
                        ui.container(
                            Style::row()
                                .w_fill()
                                .bg(t.surface_sidebar)
                                .px(MD)
                                .py(4.0)
                                .gap(6.0)
                                .flex_wrap(),
                        )
                        .children(|ui| {
                            for (idx, att) in c.attachments.iter().enumerate() {
                                let size_str = format_attachment_size(att.bytes.len());
                                ui.container(
                                    Style::row()
                                        .bg(t.surface)
                                        .border(1.0, t.outline)
                                        .rounded(RADIUS_SM)
                                        .px(6.0)
                                        .py(2.0)
                                        .gap(4.0)
                                        .items_center(),
                                )
                                .children(|ui| {
                                    ui.icon(IconName::Paperclip)
                                        .size(12)
                                        .text_color(t.on_surface_muted);
                                    ui.text(&att.filename).text_size(11.0).font_medium();
                                    ui.text(format!("· {size_str}"))
                                        .text_size(11.0)
                                        .mono()
                                        .muted()
                                        .tabular_nums(true);
                                    if ui
                                        .button("")
                                        .icon(IconName::Close)
                                        .icon_only()
                                        .tooltip(remove_att_tip)
                                        .ghost()
                                        .small()
                                        .clicked()
                                    {
                                        remove_att_idx = Some(idx);
                                    }
                                });
                            }
                        });
                    }

                    ui.separator();

                    // Footer bar (40px)
                    ui.container(
                        Style::row()
                            .w_fill()
                            .h(40.0)
                            .bg(t.surface_sidebar)
                            .rounded_b(RADIUS_DEFAULT - 1.0)
                            .px(MD)
                            .items_center()
                            .justify_between()
                            .gap(SM),
                    )
                    .children(|ui| {
                        ui.row().items_center().gap(SM).children(|ui| {
                            if ui
                                .button(attach_label)
                                .icon(IconName::Paperclip)
                                .outline()
                                .small()
                                .clicked()
                            {
                                do_attach = true;
                            }

                            let status_el = if let Some((is_err, ref msg)) = status {
                                let color = if is_err {
                                    Color::hex(0xBA1A1A)
                                } else {
                                    t.on_surface_muted
                                };
                                ui.text(msg).text_size(LABEL_SM).text_color(color)
                            } else {
                                let hint = match lang {
                                    Lang::En => "Draft ready",
                                    Lang::Vi => "Sẵn sàng soạn thư",
                                };
                                ui.text(hint).text_size(LABEL_SM).muted()
                            };
                            status_el.tabular_nums(true);
                        });

                        ui.row().items_center().gap(SM).children(|ui| {
                            if ui
                                .button(discard_label)
                                .icon(IconName::Trash)
                                .ghost()
                                .small()
                                .clicked()
                            {
                                do_discard = true;
                            }

                            let send_text = format!("{send_label} Ctrl+↵");
                            if ui
                                .button(send_text)
                                .icon(IconName::Send)
                                .primary()
                                .small()
                                .loading(is_sending)
                                .clicked()
                                && !is_sending
                            {
                                do_send = true;
                            }
                        });
                    });
                });
            });

            if let Some(idx) = remove_att_idx {
                if idx < c.attachments.len() {
                    c.attachments.remove(idx);
                }
            }
        }

        if do_attach {
            self.start_pick_files(PickFilesTarget::InlineComposer, ui.waker());
        } else if do_discard {
            self.discard_composer();
        } else if do_send {
            self.send_composer();
        } else if do_close {
            self.save_current_draft_if_nonempty();
            self.composer = None;
            self.composer_status = None;
        }
    }

    fn handle_compose_modal(&mut self, ui: &mut Ui<'_>) {
        let Some(mut modal) = self.compose_modal.take() else {
            return;
        };
        let action = render_compose_modal(
            ui,
            self.theme,
            self.lang,
            &self.account_email,
            &mut modal,
            self.is_sending,
        );

        match action {
            ComposeModalAction::None => {
                self.compose_modal = Some(modal);
            }
            ComposeModalAction::Close => {
                if !modal.to_addrs.trim().is_empty()
                    || !modal.subject.trim().is_empty()
                    || !modal.body.trim().is_empty()
                {
                    let draft = Draft {
                        id: modal.draft_id.clone().unwrap_or_default(),
                        account_id: modal.account_id.clone(),
                        reply_to_message_id: None,
                        mode: "compose".to_string(),
                        to_addrs: modal.to_addrs.clone(),
                        cc_addrs: modal.cc_addrs.clone(),
                        bcc_addrs: modal.bcc_addrs.clone(),
                        subject: modal.subject.clone(),
                        body: modal.body.clone(),
                        updated_ts: Local::now().timestamp(),
                    };
                    self.send_cmd(AppCommand::SaveDraft(draft));
                }
            }
            ComposeModalAction::SaveDraft => {
                let draft = Draft {
                    id: modal.draft_id.clone().unwrap_or_default(),
                    account_id: modal.account_id.clone(),
                    reply_to_message_id: None,
                    mode: "compose".to_string(),
                    to_addrs: modal.to_addrs.clone(),
                    cc_addrs: modal.cc_addrs.clone(),
                    bcc_addrs: modal.bcc_addrs.clone(),
                    subject: modal.subject.clone(),
                    body: modal.body.clone(),
                    updated_ts: Local::now().timestamp(),
                };
                self.send_cmd(AppCommand::SaveDraft(draft));
                self.compose_modal = Some(modal);
            }
            ComposeModalAction::Discard => {
                if let Some(id) = modal.draft_id {
                    self.drafts.retain(|_, d| d.id != id);
                    self.send_cmd(AppCommand::DiscardDraft(id));
                }
            }
            ComposeModalAction::PickFiles => {
                self.compose_modal = Some(modal);
                self.start_pick_files(PickFilesTarget::ComposeModal, ui.waker());
            }
            ComposeModalAction::Send => {
                let to = split_addrs(&modal.to_addrs);
                if to.is_empty() {
                    let msg = match self.lang {
                        Lang::En => "Please enter at least one recipient.".to_string(),
                        Lang::Vi => "Vui lòng nhập ít nhất một người nhận.".to_string(),
                    };
                    modal.status = Some((true, msg));
                    self.compose_modal = Some(modal);
                    return;
                }
                let message = OutgoingMessage {
                    from: self.account_email.clone(),
                    to,
                    cc: split_addrs(&modal.cc_addrs),
                    bcc: split_addrs(&modal.bcc_addrs),
                    subject: modal.subject.clone(),
                    plain_body: modal.body.clone(),
                    in_reply_to: None,
                    references: None,
                    attachments: modal.attachments.clone(),
                };
                self.is_sending = true;
                modal.status = Some((
                    false,
                    match self.lang {
                        Lang::En => "Sending...".to_string(),
                        Lang::Vi => "Đang gửi...".to_string(),
                    },
                ));
                let draft_id = modal.draft_id.clone();
                self.compose_modal = Some(modal);
                self.send_cmd(AppCommand::SendMessage { draft_id, message });
            }
        }
    }
}

impl App for SnapMailApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.worker.is_none() {
            self.worker = Some(WorkerHandle::spawn(app.waker()));
        }
        self.handle_events();
        self.poll_file_dialogs();
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.worker.is_none() {
            self.worker = Some(WorkerHandle::spawn(ui.waker()));
            ui.set_theme(self.theme.to_cpui_theme());
        }
        self.handle_events();
        self.poll_file_dialogs();

        for msg in self.pending_toasts.drain(..) {
            ui.toast(msg);
        }

        let (win_w, win_h) = ui.window_size();
        let body_h = (win_h - 41.0).max(100.0);
        let reading_pane_w = (win_w - SIDEBAR_WIDTH - LIST_PANE_WIDTH - 2.0).max(200.0);

        ui.column().fill().bg(self.theme.surface).children(|ui| {
            self.render_top_bar(ui);
            ui.separator();
            ui.row().w_fill().h(body_h).children(|ui| {
                self.render_sidebar(ui);
                ui.vertical_separator();
                self.render_message_list(ui);
                ui.vertical_separator();
                self.render_reading_pane(ui, reading_pane_w, body_h);
            });
        });

        self.handle_compose_modal(ui);

        if let Some(sender) = self.pending_rule_for_sender.take() {
            self.pending_open_settings = None;
            self.settings_modal.open_new_rule_for_sender(&sender);
            self.send_cmd(AppCommand::LoadRules);
            self.send_cmd(AppCommand::LoadFolders);
            self.send_cmd(AppCommand::LoadLabels);
        } else if let Some(tab_idx) = self.pending_open_settings.take() {
            let tab = match tab_idx {
                0 => SettingsTab::Accounts,
                1 => SettingsTab::MailRules,
                2 => SettingsTab::FoldersLabels,
                _ => SettingsTab::General,
            };
            self.settings_modal.open(tab);
            self.send_cmd(AppCommand::LoadAccountSettings);
            self.send_cmd(AppCommand::LoadRules);
        }

        if let Some(ref worker) = self.worker {
            render_settings_modal(
                ui,
                &mut self.settings_modal,
                &SettingsRenderCtx {
                    theme: &self.theme,
                    is_vi: self.lang == Lang::Vi,
                    folders: &self.folders,
                    labels: &self.labels,
                    rules: &self.rules,
                    worker,
                },
            );
        }
    }
}

fn short_sender(from: &str) -> &str {
    match from.split('<').next() {
        Some(name) if !name.trim().is_empty() => name.trim(),
        _ => from,
    }
}

fn split_sender(from: &str) -> (&str, Option<&str>) {
    if let Some((name, rest)) = from.split_once('<') {
        let email = rest.trim().trim_end_matches('>');
        let clean_name = name.trim();
        if clean_name.is_empty() {
            (email, None)
        } else {
            (clean_name, Some(email))
        }
    } else {
        (from.trim(), None)
    }
}

fn format_short_date(ts: i64, lang: Lang) -> String {
    if ts <= 0 {
        return "—".to_string();
    }
    let Some(dt) = DateTime::from_timestamp(ts, 0) else {
        return "—".to_string();
    };
    let local: DateTime<Local> = dt.into();
    let now = Local::now();
    let days_ago = (now.date_naive() - local.date_naive()).num_days();

    if days_ago == 0 {
        local.format("%I:%M %p").to_string().trim_start_matches('0').to_string()
    } else if days_ago == 1 {
        match lang {
            Lang::En => "Yesterday".to_string(),
            Lang::Vi => "Hôm qua".to_string(),
        }
    } else {
        match lang {
            Lang::En => local.format("%b %-d").to_string(),
            Lang::Vi => local.format("%-d Th%-m").to_string(),
        }
    }
}

fn format_full_date(ts: i64, lang: Lang) -> String {
    if ts <= 0 {
        return match lang {
            Lang::En => "Unknown date".to_string(),
            Lang::Vi => "Không rõ thời gian".to_string(),
        };
    }
    DateTime::from_timestamp(ts, 0)
        .map(|dt| {
            let local: DateTime<Local> = dt.into();
            match lang {
                Lang::En => local.format("%b %-d, %Y at %I:%M %p").to_string(),
                Lang::Vi => local.format("%-d Th%-m, %Y lúc %I:%M %p").to_string(),
            }
        })
        .unwrap_or_else(|| "Unknown date".to_string())
}

fn render_paragraph_block(ui: &mut Ui<'_>, para: &RichParagraph, width: f32) {
    ui.container(Style::column().w(width).gap(3.0))
        .children(|ui| {
            for line in &para.lines {
                if line.spans.is_empty() && !line.is_bullet {
                    continue;
                }
                let left_pad = if line.is_bullet { 14.0 } else { 0.0 };
                let text_w = (width - left_pad).max(80.0);
                let clicked = ui
                    .container(Style::row().w(width).pl(left_pad))
                    .children(|ui| {
                        render_rich_spans(
                            ui,
                            &line.spans,
                            line.is_bullet,
                            text_w,
                            BODY_MD,
                            20.0,
                        )
                    });
                if let Some(target_url) = clicked {
                    open_external_url(&target_url);
                }
            }
        });
}

fn render_quote_block(
    ui: &mut Ui<'_>,
    depth: u8,
    paragraphs: &[RichParagraph],
    content_w: f32,
    t: Theme,
) {
    let bars = depth.clamp(1, 4) as usize;
    let bars_w = (bars as f32) * 2.0 + ((bars.saturating_sub(1)) as f32) * 6.0;
    let left_total_w = bars_w + 12.0;
    let inner_w = (content_w - left_total_w).max(120.0);

    ui.container(Style::row().w(content_w).py(XS))
        .children(|ui| {
            ui.container(Style::row().gap(6.0).h_fill().pr(12.0))
                .children(|ui| {
                    for bar_idx in 0..bars {
                        let bar_color = if bar_idx == 0 {
                            t.outline_strong
                        } else {
                            t.primary
                        };
                        ui.container(
                            Style::column()
                                .w(2.0)
                                .h_fill()
                                .bg(bar_color)
                                .rounded(1.0),
                        );
                    }
                });

            ui.container(Style::column().w(inner_w).gap(10.0))
                .children(|ui| {
                    for para in paragraphs {
                        render_paragraph_block(ui, para, inner_w);
                    }
                });
        });
}

fn render_rich_spans(
    ui: &mut Ui<'_>,
    spans: &[RichSpan],
    bullet_prefix: bool,
    width: f32,
    text_size: f32,
    line_height: f32,
) -> Option<String> {
    ui.rich_text(|rt| {
        if bullet_prefix {
            rt.text("• ");
        }
        for span in spans {
            if let Some(ref url) = span.link {
                rt.link(&span.text, url.clone());
            } else if span.bold && span.italic {
                rt.bold(&span.text).italic();
            } else if span.bold {
                rt.bold(&span.text);
            } else if span.italic {
                rt.italic(&span.text);
            } else {
                rt.text(&span.text);
            }
        }
    })
    .w(width)
    .text_size(text_size)
    .line_height(line_height)
    .selectable()
    .clicked_key()
}

fn find_bitmap_for_cid(cid: &str, bitmaps: &[CachedBitmap]) -> Option<usize> {
    let target = cid.trim().to_ascii_lowercase();
    if target.is_empty() {
        return None;
    }
    let target_prefix = target.split('@').next().unwrap_or("");
    bitmaps.iter().position(|bmp| {
        if bmp.cid == target || bmp.label.eq_ignore_ascii_case(&target) {
            return true;
        }
        let bmp_prefix = bmp.cid.split('@').next().unwrap_or("");
        !target_prefix.is_empty()
            && (bmp_prefix == target_prefix || bmp.label.eq_ignore_ascii_case(target_prefix))
    })
}

fn render_table_cell_contents(
    ui: &mut Ui<'_>,
    cell: &RichTableCell,
    cell_text_w: f32,
    bitmaps: &[CachedBitmap],
    rendered_bitmap_indices: &mut HashSet<usize>,
    max_img_w: f32,
    max_img_h: f32,
) -> Option<String> {
    let mut clicked_url: Option<String> = None;

    for cid in &cell.cids {
        if let Some(idx) = find_bitmap_for_cid(cid, bitmaps) {
            rendered_bitmap_indices.insert(idx);
            let bmp = &bitmaps[idx];
            let (w, h) = bmp.bitmap.size();
            let (disp_w, disp_h) = fit_inline_image(w, h, max_img_w, max_img_h);
            ui.image(&bmp.bitmap).size(disp_w, disp_h).alt(&bmp.label);
        }
    }

    for line in &cell.lines {
        if let Some(url) = render_rich_spans(ui, line, false, cell_text_w, BODY_SM, 18.0) {
            clicked_url = Some(url);
        }
    }

    clicked_url
}

fn render_native_table(
    ui: &mut Ui<'_>,
    table: &RichTable,
    content_w: f32,
    t: Theme,
    bitmaps: &[CachedBitmap],
    rendered_bitmap_indices: &mut HashSet<usize>,
) {
    let num_cols = table.rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
    if num_cols == 0 {
        return;
    }

    if table.is_layout {
        let mut fixed_img_w: Vec<Option<f32>> = vec![None; num_cols];
        for col_idx in 0..num_cols {
            let mut has_text = false;
            let mut max_w: f32 = 0.0;
            for row in &table.rows {
                if let Some(cell) = row.cells.get(col_idx) {
                    if !cell.lines.is_empty() {
                        has_text = true;
                    }
                    for cid in &cell.cids {
                        if let Some(idx) = find_bitmap_for_cid(cid, bitmaps) {
                            let (w, h) = bitmaps[idx].bitmap.size();
                            let (disp_w, _) = fit_inline_image(w, h, 220.0, 140.0);
                            max_w = max_w.max(disp_w);
                        }
                    }
                }
            }
            if !has_text && max_w > 0.0 {
                fixed_img_w[col_idx] = Some((max_w + 16.0).clamp(32.0, (content_w * 0.45).max(32.0)));
            }
        }

        let used_fixed: f32 = fixed_img_w.iter().flatten().sum();
        let flex_cols = fixed_img_w.iter().filter(|w| w.is_none()).count().max(1);
        let flex_w = ((content_w - used_fixed) / flex_cols as f32).max(40.0);
        let col_widths: Vec<f32> = fixed_img_w
            .into_iter()
            .map(|w| w.unwrap_or(flex_w))
            .collect();

        ui.container(Style::column().w(content_w).gap(XS))
            .children(|ui| {
                for row in &table.rows {
                    ui.container(Style::row().w_fill().items_start())
                        .children(|ui| {
                            for (col_idx, cell) in row.cells.iter().enumerate() {
                                let col_w = col_widths[col_idx];
                                let cell_w = (col_w - 8.0).max(24.0);
                                let clicked = ui
                                    .container(Style::column().w(col_w).pr(MD).py(XS).gap(2.0))
                                    .children(|ui| {
                                        render_table_cell_contents(
                                            ui,
                                            cell,
                                            cell_w,
                                            bitmaps,
                                            rendered_bitmap_indices,
                                            220.0,
                                            140.0,
                                        )
                                    });
                                if let Some(target_url) = clicked {
                                    open_external_url(&target_url);
                                }
                            }
                        });
                }
            });
        return;
    }

    let inner_w = (content_w - 2.0 - (num_cols as f32 - 1.0)).max(80.0);
    let col_widths: Vec<f32> = if num_cols == 2 {
        let w0 = (inner_w * (2.5 / 3.5)).round();
        let w1 = (inner_w - w0).max(40.0);
        vec![w0, w1]
    } else {
        let w = (inner_w / num_cols as f32).max(40.0);
        vec![w; num_cols]
    };

    ui.container(
        Style::column()
            .w(content_w)
            .border(1.0, t.outline)
            .rounded(RADIUS_DEFAULT)
            .bg(t.surface),
    )
    .children(|ui| {
        for (row_idx, row) in table.rows.iter().enumerate() {
            if row_idx > 0 {
                ui.container(Style::row().w_fill().h(1.0).bg(t.outline));
            }
            let row_bg = if row.is_header {
                t.surface_sidebar
            } else {
                t.surface
            };
            ui.container(Style::row().w_fill().bg(row_bg))
                .children(|ui| {
                    for (col_idx, cell) in row.cells.iter().enumerate() {
                        if col_idx > 0 {
                            ui.container(Style::column().w(1.0).h_fill().bg(t.outline));
                        }
                        let col_w = col_widths[col_idx];
                        let cell_text_w = (col_w - 24.0).max(24.0);
                        let clicked = ui
                            .container(Style::column().w(col_w).px(MD).py(SM).gap(2.0))
                            .children(|ui| {
                                render_table_cell_contents(
                                    ui,
                                    cell,
                                    cell_text_w,
                                    bitmaps,
                                    rendered_bitmap_indices,
                                    cell_text_w,
                                    140.0,
                                )
                            });
                        if let Some(target_url) = clicked {
                            open_external_url(&target_url);
                        }
                    }
                });
        }
    });
}

fn fit_inline_image(w: u32, h: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let fw = (w as f32).max(1.0);
    let fh = (h as f32).max(1.0);
    let scale = (max_w / fw).min(max_h / fh).min(1.0);
    ((fw * scale).max(16.0), (fh * scale).max(16.0))
}

fn open_external_url(target: &str) {
    if !(target.starts_with("https://")
        || target.starts_with("http://")
        || target.starts_with("mailto:"))
    {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd").args(["/C", "start", "", target]).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(target).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = Command::new("xdg-open").arg(target).spawn();
    }
}

fn toolbar_action_btn(
    ui: &mut Ui<'_>,
    t: Theme,
    icon: IconName,
    label: &str,
    key_hint: Option<&str>,
    active: bool,
) -> bool {
    let bg = if active { t.primary_tint } else { t.surface };
    let border = if active { t.primary } else { t.outline };
    let text_color = if active { t.primary } else { t.on_surface };

    let ((), resp) = ui
        .container(
            Style::row()
                .bg(bg)
                .border(1.0, border)
                .rounded(RADIUS_SM)
                .px(SM)
                .py(XS)
                .gap(5.0)
                .items_center(),
        )
        .hover(|s| {
            if active {
                s.bg(t.primary_tint)
            } else {
                s.bg(t.surface_hover)
            }
        })
        .children_with_response(|ui| {
            ui.icon(icon).size(13).text_color(text_color);
            ui.text(label)
                .text_size(LABEL_SM)
                .font_medium()
                .text_color(text_color);
            if let Some(k) = key_hint {
                ui.container(
                    Style::row()
                        .bg(t.surface_sidebar)
                        .border(1.0, t.outline)
                        .rounded(3.0)
                        .px(4.0)
                        .py(1.0)
                        .items_center(),
                )
                .children(|ui| {
                    ui.text(k).text_size(10.0).text_color(t.on_surface_muted);
                });
            }
        });

    resp.clicked()
}

fn prefix_subject(prefix: &str, subject: &str) -> String {
    let trimmed = subject.trim();
    if trimmed
        .to_ascii_lowercase()
        .starts_with(&prefix.trim().to_ascii_lowercase())
    {
        trimmed.to_string()
    } else {
        format!("{prefix}{trimmed}")
    }
}

fn simplify_sender_addr(raw: &str) -> String {
    let trimmed = raw.trim();
    if let (Some(lt), Some(gt)) = (trimmed.rfind('<'), trimmed.rfind('>')) {
        if lt < gt {
            let name = trimmed[..lt].trim().trim_matches('"').trim();
            let email = trimmed[lt + 1..gt].trim();
            if !email.is_empty() && (name.is_empty() || name.eq_ignore_ascii_case(email)) {
                return email.to_string();
            }
        }
    }
    trimmed.to_string()
}

fn combine_reply_all(from_addr: &str, to_addr: &str, self_email: &str) -> String {
    let self_lower = self_email.trim().to_ascii_lowercase();
    let mut addrs = Vec::new();
    for raw in std::iter::once(from_addr).chain(to_addr.split([',', ';'])) {
        let simplified = simplify_sender_addr(raw);
        let trimmed = simplified.as_str();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if !self_lower.is_empty() && lower.contains(&self_lower) {
            continue;
        }
        if !addrs.iter().any(|a: &String| a.eq_ignore_ascii_case(trimmed)) {
            addrs.push(trimmed.to_string());
        }
    }
    if addrs.is_empty() && !from_addr.trim().is_empty() {
        addrs.push(simplify_sender_addr(from_addr));
    }
    addrs.join(", ")
}

fn split_addrs(raw: &str) -> Vec<String> {
    raw.split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn format_outgoing_body(
    mode: ComposerMode,
    user_body: &str,
    orig_sender: &str,
    orig_date_ts: i64,
    subject: &str,
    orig_plain: &str,
) -> String {
    let date_str = DateTime::from_timestamp(orig_date_ts, 0)
        .map(|dt| {
            dt.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "unknown date".to_string());

    let trimmed = user_body.trim_end();
    match mode {
        ComposerMode::Forward => {
            format!(
                "{trimmed}\n\n---------- Forwarded message ---------\nFrom: {orig_sender}\nDate: {date_str}\nSubject: {subject}\n\n{orig_plain}"
            )
        }
        ComposerMode::Reply | ComposerMode::ReplyAll => {
            let quoted = orig_plain
                .lines()
                .map(|line| format!("> {line}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!("{trimmed}\n\nOn {date_str}, {orig_sender} wrote:\n{quoted}")
        }
    }
}

fn render_rich_block_list(
    ui: &mut Ui<'_>,
    blocks: &[RichBlock],
    content_w: f32,
    t: Theme,
    bitmaps: &[CachedBitmap],
    rendered_bitmap_indices: &mut HashSet<usize>,
) {
    for block in blocks {
        match block {
            RichBlock::Divider => {
                ui.container(Style::row().w(content_w).py(SM))
                    .children(|ui| {
                        ui.separator();
                    });
            }
            RichBlock::Paragraph(para) => {
                render_paragraph_block(ui, para, content_w);
            }
            RichBlock::Quote { depth, paragraphs } => {
                render_quote_block(ui, *depth, paragraphs, content_w, t);
            }
            RichBlock::Table(table) => {
                render_native_table(ui, table, content_w, t, bitmaps, rendered_bitmap_indices);
            }
        }
    }
}

fn sidebar_nav_row(
    ui: &mut Ui<'_>,
    t: Theme,
    icon: IconName,
    dot_color: Option<Color>,
    label: &str,
    badge: Option<usize>,
    active: bool,
) -> bool {
    let row_bg = if active {
        t.primary_tint
    } else {
        t.surface_sidebar
    };
    let text_color = if active {
        t.on_primary_tint
    } else {
        t.on_surface_muted
    };
    let icon_color = if active {
        t.primary
    } else {
        t.on_surface_muted
    };

    let ((), resp) = ui
        .container(
            Style::row()
                .w_fill()
                .bg(row_bg)
                .rounded(RADIUS_DEFAULT)
                .px(10.0)
                .py(6.0)
                .items_center()
                .justify_between(),
        )
        .hover(|s| {
            if active {
                s.bg(t.primary_tint)
            } else {
                s.bg(t.surface_hover)
            }
        })
        .children_with_response(|ui| {
            ui.row().items_center().gap(SM).children(|ui| {
                if let Some(dot) = dot_color {
                    ui.container(
                        Style::row()
                            .size(8.0, 8.0)
                            .rounded(RADIUS_FULL)
                            .bg(dot),
                    );
                } else {
                    ui.icon(icon).size(15).text_color(icon_color);
                }
                let lbl = ui
                    .text(label)
                    .text_size(LABEL_MD)
                    .text_color(text_color)
                    .truncate();
                if active {
                    lbl.font_semibold();
                } else {
                    lbl.font_medium();
                }
            });
            if let Some(count) = badge {
                ui.text(count.to_string())
                    .text_size(LABEL_SM)
                    .font_semibold()
                    .text_color(t.primary)
                    .tabular_nums(true);
            }
        });

    resp.clicked()
}

fn format_hhmm(ts: i64) -> String {
    DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_else(|| "--:--".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use snapmail_mime::tokenize_links;

    fn dummy_view(id: &str) -> Rc<CachedMessageView> {
        Rc::new(CachedMessageView {
            detail: MessageDetail {
                header: MessageHeader {
                    id: id.to_string(),
                    account_id: "acc".into(),
                    remote_uid: id.to_string(),
                    subject: id.to_string(),
                    from_addr: "a@b.vn".into(),
                    to_addr: "c@d.vn".into(),
                    date_ts: 0,
                    snippet: String::new(),
                    is_read: true,
                    has_attachments: false,
                    message_id_header: None,
                    in_reply_to: None,
                    references_header: None,
                    folder: snapmail_core::FOLDER_INBOX.to_string(),
                    is_starred: false,
                    label_ids: Vec::new(),
                },
                text_body: String::new(),
                html_body: None,
                raw_sha256: String::new(),
                attachments: Vec::new(),
            },
            primary_blocks: Vec::new(),
            quoted_blocks: Vec::new(),
            bitmaps: Vec::new(),
        })
    }

    #[test]
    fn message_view_cache_is_bounded_and_evicts_lru() {
        let mut cache = MessageViewCache::new(3);
        cache.insert("a".into(), dummy_view("a"));
        cache.insert("b".into(), dummy_view("b"));
        cache.insert("c".into(), dummy_view("c"));

        // Access "a" so "b" becomes least recently used
        assert!(cache.get("a").is_some());
        cache.insert("d".into(), dummy_view("d"));

        assert!(cache.contains("a"));
        assert!(!cache.contains("b"));
        assert!(cache.contains("c"));
        assert!(cache.contains("d"));
    }

    #[test]
    fn tokenize_links_strips_trailing_punctuation_for_urls_and_emails() {
        let segs = tokenize_links(
            "(File mẫu đính kèm: https://www.twibbonize.com/hvg-2027/support)",
        );
        assert_eq!(
            segs,
            vec![
                ("(File mẫu đính kèm: ".to_string(), None),
                (
                    "https://www.twibbonize.com/hvg-2027/support".to_string(),
                    Some("https://www.twibbonize.com/hvg-2027/support".to_string()),
                ),
                (")".to_string(), None),
            ]
        );

        let email_segs = tokenize_links("Email: nhansu@huongviet.vn.");
        assert_eq!(
            email_segs,
            vec![
                ("Email: ".to_string(), None),
                (
                    "nhansu@huongviet.vn".to_string(),
                    Some("mailto:nhansu@huongviet.vn".to_string()),
                ),
                (".".to_string(), None),
            ]
        );
    }

    #[test]
    fn build_message_filter_maps_folders_labels_and_pills() {
        let f_inbox = build_message_filter(
            Some("acc1".into()),
            &NavTarget::Folder(FOLDER_INBOX.into()),
            ListFilterPill::Unread,
            "invoice",
        );
        assert_eq!(f_inbox.folder.as_deref(), Some("inbox"));
        assert!(f_inbox.unread_only);
        assert!(!f_inbox.include_trash);
        assert_eq!(f_inbox.query.as_deref(), Some("invoice"));

        let f_trash = build_message_filter(
            None,
            &NavTarget::Folder(FOLDER_TRASH.into()),
            ListFilterPill::All,
            "",
        );
        assert_eq!(f_trash.folder.as_deref(), Some("trash"));
        assert!(f_trash.include_trash);
        assert!(f_trash.query.is_none());

        let f_starred = build_message_filter(
            None,
            &NavTarget::Starred,
            ListFilterPill::Attachments,
            "  ",
        );
        assert!(f_starred.starred_only);
        assert!(f_starred.with_attachments_only);
        assert!(!f_starred.include_trash);
        assert!(f_starred.folder.is_none());

        let f_label = build_message_filter(
            None,
            &NavTarget::Label("lbl_vip".into()),
            ListFilterPill::All,
            "",
        );
        assert_eq!(f_label.label_id.as_deref(), Some("lbl_vip"));
        assert!(!f_label.starred_only);
    }

    #[test]
    fn parse_hex_color_and_label_tint_work_in_light_and_dark() {
        let vip = parse_hex_color("#7C3AED");
        assert_eq!(vip, crate::theme::LABEL_VIP);
        let fallback = parse_hex_color("invalid");
        assert_eq!(fallback, Color::hex(0x4F46E5));

        let light = Theme::light();
        let (bg_l, fg_l) = light.label_tint(vip);
        assert_eq!(bg_l, crate::theme::LABEL_VIP_TINT);
        assert_eq!(fg_l, crate::theme::ON_LABEL_VIP_TINT);

        let dark = Theme::dark();
        let (bg_d, fg_d) = dark.label_tint(vip);
        assert_ne!(bg_d, bg_l);
        assert_ne!(fg_d, fg_l);
    }

    #[test]
    fn switching_to_drafts_or_empty_messages_clears_selection() {
        let mut app = SnapMailApp::new();
        app.selected_id = Some("m1".to_string());
        app.selected_view = Some(dummy_view("m1"));

        app.select_nav(NavTarget::Folder(FOLDER_DRAFTS.to_string()));
        assert!(app.selected_id.is_none());
        assert!(app.selected_view.is_none());

        app.select_nav(NavTarget::Folder(FOLDER_INBOX.to_string()));
        app.selected_id = Some("m1".to_string());
        app.selected_view = Some(dummy_view("m1"));
        app.apply_messages_loaded(Vec::new());
        assert!(app.selected_id.is_none());
        assert!(app.selected_view.is_none());
    }
}
