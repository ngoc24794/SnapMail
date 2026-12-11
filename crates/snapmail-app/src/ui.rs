use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};

use chrono::{DateTime, Local};
use cpui::{
    Align, App, AppControl, Bitmap, Color, IconName, Key, Scrollbar, Shortcut, Side, Style, Ui,
    Waker,
};
use snapmail_core::{
    new_id, AppCommand, AppEvent, Contact, Draft, EmailSignature, Folder, Label, MailRule,
    MessageDetail, MessageFilter, MessageHeader, OutgoingAttachment, OutgoingMessage,
    FOLDER_ARCHIVE, FOLDER_DRAFTS, FOLDER_INBOX, FOLDER_SENT, FOLDER_TRASH,
};
use snapmail_mime::{
    clean_snippet_text, RichBlock, RichParagraph, RichSpan, RichTable, RichTableCell,
};

use crate::compose_modal::{
    deduplicate_recipients, format_attachment_size, load_outgoing_attachments,
    load_outgoing_attachments_with_paths, render_compose_modal, spawn_pick_files_dialog,
    spawn_save_file_dialog, ComposeModalAction, ComposeModalState,
};
use crate::contacts_modal::{
    render_contacts_modal, ContactsModalAction, ContactsModalState,
};
use crate::i18n::Lang;
use crate::icons::SoftIcons;
use crate::settings_modal::{
    render_settings_modal, SettingsModalAction, SettingsModalState, SettingsRenderCtx, SettingsTab,
};
use crate::theme::{
    parse_hex_color, Theme, BODY_MD, BODY_SM, HEADLINE_LG, LABEL_PALETTE, LABEL_SM, LG,
    LIST_PANE_WIDTH, MD, RADIUS_DEFAULT, RADIUS_FULL, RADIUS_LG, RADIUS_SM, RADIUS_XL,
    SIDEBAR_WIDTH, SM, TITLEBAR_HEIGHT, WORKSPACE_GAP, XL, XS,
};
use crate::threading::{build_threaded_rows, ThreadRow};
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

    fn update_header(&mut self, header: &MessageHeader) {
        if let Some(existing) = self.entries.get_mut(&header.id) {
            let mut cloned = CachedMessageView {
                detail: existing.detail.clone(),
                primary_blocks: existing.primary_blocks.clone(),
                quoted_blocks: existing.quoted_blocks.clone(),
                bitmaps: existing.bitmaps.clone(),
            };
            cloned.detail.header = header.clone();
            *existing = Rc::new(cloned);
        }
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
    signature_id: Option<String>,
    attachments: Vec<OutgoingAttachment>,
    show_quoted: bool,
    original_sender: String,
    original_date_ts: i64,
    original_plain_body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ConfirmAction {
    EmptyTrash,
    DeletePermanently(String),
}

pub struct SnapMailApp {
    theme: Theme,
    needs_theme_sync: bool,
    lang: Lang,
    data_dir_display: Option<String>,
    worker: Option<WorkerHandle>,
    account_id: String,
    account_email: String,
    account_display_name: Option<String>,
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
    search_focused: bool,
    is_syncing: bool,
    sync_error: Option<String>,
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
    pick_sig_image_rx: Option<Receiver<Option<PathBuf>>>,
    pending_toasts: Vec<String>,
    pub(crate) pending_open_settings: Option<u8>,
    pub(crate) pending_rule_for_sender: Option<String>,
    pending_apply_rule_id: Option<String>,
    rules: Vec<MailRule>,
    signatures: Vec<EmailSignature>,
    contacts: Vec<Contact>,
    cached_threaded_rows: Vec<ThreadRow>,
    threaded_rows_dirty: bool,
    settings_modal: SettingsModalState,
    contacts_modal: ContactsModalState,
    brand_logo: Option<Bitmap>,
    icons: SoftIcons,
    close_hovered: bool,
    did_initial_maximize: bool,
    confirm_dialog: Option<ConfirmAction>,
}

impl SnapMailApp {
    pub fn new() -> Self {
        let startup_acc = load_startup_account_info();
        let account_id = startup_acc
            .as_ref()
            .map(|a| a.id.clone())
            .unwrap_or_default();
        let account_display_name = startup_acc.as_ref().and_then(|a| a.display_name.clone());
        let account_email = startup_acc
            .map(|a| a.email)
            .unwrap_or_else(|| "demo@snapmail.local".to_string());

        let theme = match std::env::var("SNAPMAIL_DEMO_THEME").ok().as_deref() {
            Some("dark") => Theme::dark(),
            Some("light") => Theme::light(),
            _ => Theme::light(),
        };

        let mut compose_modal = None;
        let mut pending_open_settings = None;
        let mut contacts_modal = ContactsModalState::new();
        match std::env::var("SNAPMAIL_OPEN_MODAL").ok().as_deref() {
            Some("compose") => {
                let mut modal = ComposeModalState::new(account_id.clone());
                if modal.to_addrs.is_empty() {
                    modal.to_addrs = "quan.tran@partner.vn".to_string();
                }
                if modal.subject.is_empty() {
                    modal.subject = "Re: Báo cáo tiến độ PoC tuần 2".to_string();
                }
                if modal.body.is_empty() {
                    modal.body = "Chào anh Quân,\n\nBên mình đã nhận được tài liệu nghiệm thu và đang tiến hành kiểm tra.".to_string();
                }
                compose_modal = Some(modal);
            }
            Some("compose-rich") => {
                let mut modal = ComposeModalState::new(account_id.clone());
                modal.to_addrs = "quan".to_string();
                modal.subject = "Báo cáo tiến độ PoC tuần 2".to_string();
                modal.body = "Chào anh Quân,\n\nBên mình đã nhận được tài liệu nghiệm thu và đang tiến hành kiểm tra.".to_string();
                compose_modal = Some(modal);
            }
            Some("compose-shortcuts") => {
                let mut modal = ComposeModalState::new(account_id.clone());
                modal.to_addrs = "quan.tran@partner.vn".to_string();
                modal.subject = "Báo cáo tiến độ PoC tuần 2".to_string();
                modal.body = "Chào anh Quân,\n\nBên mình đã nhận được tài liệu nghiệm thu và đang tiến hành kiểm tra.".to_string();
                modal.show_shortcuts_help = true;
                modal.refresh_initial_focus();
                compose_modal = Some(modal);
            }
            Some("compose-vim") => {
                let mut modal = ComposeModalState::new(account_id.clone());
                modal.to_addrs = "quan.tran@partner.vn".to_string();
                modal.hydrate_recipients_from_strings();
                modal.subject = "Báo cáo tiến độ PoC tuần 2".to_string();
                modal.body = "Chào anh Quân,\n\nBên mình đã nhận được tài liệu nghiệm thu và đang tiến hành kiểm tra.".to_string();
                modal.show_shortcuts_help = true;
                modal.normal_selected_field = crate::compose_modal::ComposeFocusTarget::Subject;
                modal.enter_normal_mode();
                compose_modal = Some(modal);
            }
            Some("compose-chips") => {
                let mut modal = ComposeModalState::new(account_id.clone());
                modal.to_chips = vec![
                    "Trần Minh Quân <quan.tran@partner.vn>".to_string(),
                    "Lê Nhật Quang <quang.le@huongviet.vn>".to_string(),
                ];
                modal.to_addrs = "ng".to_string();
                modal.subject = "Báo cáo tiến độ PoC tuần 2".to_string();
                modal.body = "Chào mọi người,\n\nBên mình đã cập nhật lộ trình triển khai tuần mới.".to_string();
                modal.pending_focus = Some(crate::compose_modal::ComposeFocusTarget::To);
                modal.pending_caret_end = Some(crate::compose_modal::ComposeFocusTarget::To);
                compose_modal = Some(modal);
            }
            Some("contacts") => contacts_modal.open(),
            Some("settings-accounts") => pending_open_settings = Some(0),
            Some("settings-rules") => pending_open_settings = Some(1),
            Some("settings-folders") => pending_open_settings = Some(2),
            Some("settings-general") => pending_open_settings = Some(3),
            Some("settings-signatures") => pending_open_settings = Some(4),
            _ => {}
        }

        Self {
            theme,
            needs_theme_sync: true,
            lang: Lang::En,
            data_dir_display: None,
            worker: None,
            account_id,
            account_email,
            account_display_name,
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
            search_focused: false,
            is_syncing: false,
            sync_error: None,
            last_synced_count: None,
            drafts: HashMap::new(),
            composer: None,
            compose_modal,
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
            pick_sig_image_rx: None,
            pending_toasts: Vec::new(),
            pending_open_settings,
            pending_rule_for_sender: None,
            pending_apply_rule_id: None,
            rules: Vec::new(),
            signatures: Vec::new(),
            contacts: Vec::new(),
            cached_threaded_rows: Vec::new(),
            threaded_rows_dirty: true,
            settings_modal: SettingsModalState::new(),
            contacts_modal,
            brand_logo: load_brand_logo(),
            icons: SoftIcons::load(),
            close_hovered: false,
            did_initial_maximize: false,
            confirm_dialog: None,
        }
    }

    fn is_modal_open(&self) -> bool {
        self.compose_modal.is_some()
            || self.settings_modal.is_open
            || self.contacts_modal.is_open
            || self.confirm_dialog.is_some()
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
        self.threaded_rows_dirty = true;
        for hdr in &self.messages {
            self.view_cache.update_header(hdr);
        }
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

    fn outgoing_from_address(&self) -> String {
        match self
            .account_display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(name) => format!("{name} <{}>", self.account_email),
            None => self.account_email.clone(),
        }
    }

    fn default_reply_signature(&self) -> (Option<String>, String) {
        self.signatures
            .iter()
            .find(|s| s.is_default && s.include_on_reply)
            .map(|s| {
                if s.is_rich() {
                    (Some(s.id.clone()), String::new())
                } else if !s.body.trim().is_empty() {
                    (Some(s.id.clone()), format!("\n\n-- \n{}", s.body.trim()))
                } else {
                    (Some(s.id.clone()), String::new())
                }
            })
            .unwrap_or((None, String::new()))
    }

    fn open_compose_modal(&mut self) {
        let mut modal = ComposeModalState::new(self.account_id.clone());
        if let Some(sig) = self
            .signatures
            .iter()
            .find(|s| s.is_default && s.include_on_new)
        {
            modal.apply_signature(Some(sig));
        }
        self.compose_modal = Some(modal);
    }

    fn open_compose_modal_to(&mut self, to_addr: String) {
        let mut modal = ComposeModalState::new(self.account_id.clone());
        modal.to_addrs = to_addr;
        modal.hydrate_recipients_from_strings();
        modal.refresh_initial_focus();
        if let Some(sig) = self
            .signatures
            .iter()
            .find(|s| s.is_default && s.include_on_new)
        {
            modal.apply_signature(Some(sig));
        }
        self.compose_modal = Some(modal);
    }

    fn open_draft_in_modal(&mut self, draft: &Draft) {
        let paths: Vec<PathBuf> = draft.attachments.iter().map(PathBuf::from).collect();
        let (loaded_with_paths, errs) = load_outgoing_attachments_with_paths(&paths);
        let mut attachments = Vec::with_capacity(loaded_with_paths.len());
        let mut attachment_paths = Vec::with_capacity(loaded_with_paths.len());
        for (att, path) in loaded_with_paths {
            attachments.push(att);
            attachment_paths.push(path);
        }
        let status = if let Some(first_err) = errs.into_iter().next() {
            Some((true, first_err))
        } else {
            Some((
                false,
                match self.lang {
                    Lang::En => format!("Draft saved • {}", format_hhmm(draft.updated_ts)),
                    Lang::Vi => format!("Đã lưu nháp • {}", format_hhmm(draft.updated_ts)),
                },
            ))
        };
        let mut modal = ComposeModalState {
            draft_id: Some(draft.id.clone()),
            account_id: draft.account_id.clone(),
            reply_to_message_id: draft.reply_to_message_id.clone(),
            mode: draft.mode.clone(),
            to_addrs: draft.to_addrs.clone(),
            cc_addrs: draft.cc_addrs.clone(),
            bcc_addrs: draft.bcc_addrs.clone(),
            show_cc: !draft.cc_addrs.trim().is_empty(),
            show_bcc: !draft.bcc_addrs.trim().is_empty(),
            subject: draft.subject.clone(),
            body: draft.body.clone(),
            attachments,
            attachment_paths,
            status,
            ..ComposeModalState::new(draft.account_id.clone())
        };
        modal.hydrate_recipients_from_strings();
        modal.refresh_initial_focus();
        self.compose_modal = Some(modal);
    }

    fn start_pick_files(&mut self, target: PickFilesTarget, waker: Waker) {
        if self.pick_files_rx.is_some() {
            return;
        }
        self.pending_pick_target = Some(target);
        self.pick_files_rx = Some(spawn_pick_files_dialog(waker));
    }

    fn start_save_attachment(&mut self, message_id: String, idx: usize, filename: String, waker: Waker) {
        if self.save_file_rx.is_some() {
            return;
        }
        self.pending_save_target = Some((message_id, idx));
        self.save_file_rx = Some(spawn_save_file_dialog(filename, waker));
    }

    fn start_pick_signature_image(&mut self, waker: Waker) {
        if self.pick_sig_image_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp"])
                .pick_file();
            let _ = tx.send(picked);
            waker.wake();
        });
        self.pick_sig_image_rx = Some(rx);
    }

    fn poll_file_dialogs(&mut self) {
        if let Some(ref rx) = self.pick_files_rx {
            match rx.try_recv() {
                Ok(paths) => {
                    let target = self.pending_pick_target.take();
                    self.pick_files_rx = None;
                    if !paths.is_empty() {
                        match target {
                            Some(PickFilesTarget::ComposeModal) => {
                                let (loaded_with_paths, errs) =
                                    load_outgoing_attachments_with_paths(&paths);
                                if let Some(ref mut modal) = self.compose_modal {
                                    for (att, path) in loaded_with_paths {
                                        modal.attachments.push(att);
                                        modal.attachment_paths.push(path);
                                    }
                                    if let Some(first_err) = errs.into_iter().next() {
                                        modal.status = Some((true, first_err));
                                    }
                                }
                            }
                            Some(PickFilesTarget::InlineComposer) => {
                                let (loaded, errs) = load_outgoing_attachments(&paths);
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
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pending_pick_target = None;
                    self.pick_files_rx = None;
                }
            }
        }

        if let Some(ref rx) = self.save_file_rx {
            match rx.try_recv() {
                Ok(maybe_path) => {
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
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pending_save_target = None;
                    self.save_file_rx = None;
                }
            }
        }

        if let Some(ref rx) = self.pick_sig_image_rx {
            match rx.try_recv() {
                Ok(maybe_path) => {
                    self.pick_sig_image_rx = None;
                    if let Some(path) = maybe_path {
                        self.settings_modal
                            .set_signature_image_path(path.to_string_lossy().to_string());
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pick_sig_image_rx = None;
                }
            }
        }
    }

    fn save_current_draft_if_nonempty(&mut self) {
        let Some(ref mut c) = self.composer else {
            return;
        };
        if c.body.trim().is_empty() {
            return;
        }
        if c.draft_id.is_none() {
            c.draft_id = Some(new_id());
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
            attachments: Vec::new(),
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
                                detail.header.cc_addr.as_deref(),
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
            let draft_mode = ComposerMode::from_str(&draft.mode);
            let (to_addrs, subject) = if mode != draft_mode {
                match mode {
                    ComposerMode::Forward => (
                        String::new(),
                        prefix_subject("Fwd: ", &detail.header.subject),
                    ),
                    ComposerMode::ReplyAll => (
                        combine_reply_all(
                            &detail.header.from_addr,
                            &detail.header.to_addr,
                            detail.header.cc_addr.as_deref(),
                            &self.account_email,
                        ),
                        prefix_subject("Re: ", &detail.header.subject),
                    ),
                    ComposerMode::Reply => (
                        simplify_sender_addr(&detail.header.from_addr),
                        prefix_subject("Re: ", &detail.header.subject),
                    ),
                }
            } else {
                (draft.to_addrs, draft.subject)
            };
            self.composer = Some(ComposerState {
                draft_id: Some(draft.id),
                account_id: draft.account_id,
                reply_to_message_id: msg_id,
                mode,
                to_addrs,
                cc_addrs: draft.cc_addrs,
                bcc_addrs: draft.bcc_addrs,
                show_cc,
                show_bcc,
                subject,
                body: draft.body,
                signature_id: None,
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
                    detail.header.cc_addr.as_deref(),
                    &self.account_email,
                ),
                prefix_subject("Re: ", &detail.header.subject),
            ),
            ComposerMode::Forward => (
                String::new(),
                prefix_subject("Fwd: ", &detail.header.subject),
            ),
        };

        let (reply_sig_id, reply_sig_body) = self.default_reply_signature();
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
            body: reply_sig_body,
            signature_id: reply_sig_id,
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
        let to_raw = split_addrs(&c.to_addrs);
        let cc_raw = split_addrs(&c.cc_addrs);
        let bcc_raw = split_addrs(&c.bcc_addrs);
        let (to, cc, bcc) = deduplicate_recipients(to_raw, cc_raw, bcc_raw);
        if to.is_empty() {
            let msg = match self.lang {
                Lang::En => "Please enter at least one recipient.".to_string(),
                Lang::Vi => "Vui lòng nhập ít nhất một người nhận.".to_string(),
            };
            self.composer_status = Some((true, msg));
            return;
        }
        let full_body = format_outgoing_body(
            c.mode,
            &c.body,
            &c.original_sender,
            c.original_date_ts,
            &c.subject,
            &c.original_plain_body,
        );
        let (in_reply_to, references) = if c.mode == ComposerMode::Forward {
            (None, None)
        } else {
            let parent_hdr = self
                .selected_view
                .as_ref()
                .filter(|v| v.detail.header.id == c.reply_to_message_id)
                .map(|v| &v.detail.header)
                .or_else(|| self.messages.iter().find(|m| m.id == c.reply_to_message_id));
            let parent_msg_id = parent_hdr
                .and_then(|h| h.message_id_header.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let refs = build_reply_references(
                parent_hdr.and_then(|h| h.references_header.as_deref()),
                parent_msg_id.as_deref(),
            );
            (parent_msg_id, refs)
        };
        let message = OutgoingMessage {
            from: self.outgoing_from_address(),
            to,
            cc,
            bcc,
            subject: c.subject.clone(),
            plain_body: full_body,
            in_reply_to,
            references,
            attachments: c.attachments.clone(),
            signature_id: c.signature_id.clone(),
            ..Default::default()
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
        if was_unread {
            self.threaded_rows_dirty = true;
        }
        self.selected_id = Some(msg_id.clone());

        let latest_hdr = self.messages.iter().find(|m| m.id == msg_id).cloned();
        if let Some(ref hdr) = latest_hdr {
            self.view_cache.update_header(hdr);
        }

        if let Some(cached) = self.view_cache.get(&msg_id) {
            self.selected_view = Some(cached);
            if was_unread {
                self.send_cmd(AppCommand::SelectMessage(msg_id.clone()));
            }
            if let Some(draft) = self.drafts.get(&msg_id).cloned() {
                self.open_composer(ComposerMode::from_str(&draft.mode));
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
                        self.sync_error = None;
                    }
                    AppEvent::NewMessage(header) => {
                        let matches_active_nav = match &self.active_nav {
                            NavTarget::Folder(f) => f == &header.folder,
                            NavTarget::Starred => header.is_starred,
                            NavTarget::Label(lid) => header.label_ids.contains(lid),
                        };
                        if matches_active_nav && !self.messages.iter().any(|m| m.id == header.id) {
                            self.messages.insert(0, header);
                            self.threaded_rows_dirty = true;
                        }
                    }
                    AppEvent::SyncFinished(count) => {
                        self.is_syncing = false;
                        self.sync_error = None;
                        self.last_synced_count = Some(count);
                    }
                    AppEvent::MessagesLoaded(list) => {
                        self.apply_messages_loaded(list);
                    }
                    AppEvent::MessageBodyLoaded(_) => {}
                    AppEvent::FoldersLoaded(folders) => {
                        self.folders = folders;
                        if let NavTarget::Folder(ref slug) = self.active_nav {
                            let is_system = matches!(
                                slug.as_str(),
                                FOLDER_INBOX
                                    | FOLDER_SENT
                                    | FOLDER_DRAFTS
                                    | FOLDER_ARCHIVE
                                    | FOLDER_TRASH
                            );
                            if !is_system && !self.folders.iter().any(|f| &f.slug == slug) {
                                self.select_nav(NavTarget::Folder(FOLDER_INBOX.to_string()));
                            }
                        }
                    }
                    AppEvent::LabelsLoaded(labels) => {
                        self.labels = labels;
                        if let NavTarget::Label(ref id) = self.active_nav {
                            if !self.labels.iter().any(|l| &l.id == id) {
                                self.select_nav(NavTarget::Folder(FOLDER_INBOX.to_string()));
                            }
                        }
                    }
                    AppEvent::AccountSettingsLoaded(settings) => {
                        if !settings.id.is_empty() {
                            self.account_id = settings.id.clone();
                        }
                        if !settings.email.is_empty() {
                            self.account_email = settings.email.clone();
                        }
                        let trimmed = settings.display_name.trim();
                        self.account_display_name =
                            (!trimmed.is_empty()).then(|| trimmed.to_string());
                        self.settings_modal.on_account_settings_loaded(settings);
                    }
                    AppEvent::AccountSettingsSaved(settings) => {
                        if !settings.id.is_empty() {
                            self.account_id = settings.id.clone();
                        }
                        if !settings.email.is_empty() {
                            self.account_email = settings.email.clone();
                        }
                        let trimmed = settings.display_name.trim();
                        self.account_display_name =
                            (!trimmed.is_empty()).then(|| trimmed.to_string());
                        self.settings_modal.on_account_settings_saved(settings);
                    }
                    AppEvent::ConnectionTestFinished(res) => {
                        self.settings_modal.on_connection_test_finished(res);
                    }
                    AppEvent::RulesLoaded(rules) => {
                        self.rules = rules;
                        self.settings_modal.on_rules_loaded(&self.rules);
                        if self.settings_modal.is_open
                            && self.settings_modal.active_tab == SettingsTab::MailRules
                            && !self.settings_modal.has_rule_preview()
                        {
                            if let Some(preview_rule) = self.settings_modal.build_preview_rule() {
                                self.send_cmd(AppCommand::PreviewRuleMatches(preview_rule));
                            }
                        }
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
                        if let Some(ref mut modal) = self.compose_modal {
                            if modal.draft_id.as_deref() == Some(draft.id.as_str())
                                || draft.reply_to_message_id.is_none()
                            {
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
                    AppEvent::AppSettingsLoaded(map) => {
                        let demo_theme_set = std::env::var("SNAPMAIL_DEMO_THEME")
                            .ok()
                            .filter(|s| !s.trim().is_empty())
                            .is_some();
                        if !demo_theme_set {
                            if let Some(t) = map.get("theme") {
                                match t.as_str() {
                                    "dark" => {
                                        self.theme = Theme::dark();
                                        self.needs_theme_sync = true;
                                    }
                                    "light" => {
                                        self.theme = Theme::light();
                                        self.needs_theme_sync = true;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        if let Some(l) = map.get("lang") {
                            match l.as_str() {
                                "vi" => self.lang = Lang::Vi,
                                "en" => self.lang = Lang::En,
                                _ => {}
                            }
                        }
                        self.data_dir_display = map
                            .get("data_dir")
                            .filter(|s| !s.trim().is_empty())
                            .cloned();
                    }
                    AppEvent::SyncError(msg) => {
                        self.is_syncing = false;
                        self.sync_error = Some(msg.clone());
                        self.pending_toasts.push(msg);
                    }
                    AppEvent::Error(msg) => {
                        self.is_sending = false;
                        self.composer_status = Some((true, msg.clone()));
                        if self.settings_modal.is_open {
                            self.settings_modal.on_error(&msg);
                        }
                        if self.contacts_modal.is_open {
                            self.contacts_modal.on_error(&msg);
                        }
                        if let Some(ref mut modal) = self.compose_modal {
                            modal.status = Some((true, msg.clone()));
                        }
                        if !self.is_modal_open() {
                            self.pending_toasts.push(msg);
                        }
                    }
                    AppEvent::RuleSaved(rule) => {
                        self.settings_modal.on_rule_saved(&rule);
                        if self.pending_apply_rule_id.as_deref() == Some(rule.id.as_str()) {
                            self.pending_apply_rule_id = None;
                            self.send_cmd(AppCommand::RunSingleRule { rule_id: rule.id });
                        }
                    }
                    AppEvent::RuleMatchesPreview {
                        total_count,
                        samples,
                    } => {
                        self.settings_modal
                            .on_rule_matches_preview(total_count, samples);
                    }
                    AppEvent::SignaturesLoaded(sigs) => {
                        self.signatures = sigs;
                        self.settings_modal.on_signatures_loaded(&self.signatures);
                        if let Some(ref mut modal) = self.compose_modal {
                            if modal.selected_signature_id.is_none() && modal.draft_id.is_none() {
                                if let Some(sig) = self
                                    .signatures
                                    .iter()
                                    .find(|s| s.is_default && s.include_on_new)
                                {
                                    modal.apply_signature(Some(sig));
                                }
                            }
                        }
                    }
                    AppEvent::SignatureSaved(sig) => {
                        self.settings_modal.on_signature_saved(&sig, self.lang);
                    }
                    AppEvent::ContactsLoaded(contacts) => {
                        self.contacts = contacts;
                        self.contacts_modal.on_contacts_loaded(&self.contacts);
                    }
                    AppEvent::ContactSaved(contact) => {
                        self.contacts_modal.on_contact_saved(&contact, self.lang);
                    }
                    AppEvent::ContactsHarvested(count) => {
                        self.contacts_modal.on_contacts_harvested(count, self.lang);
                        let msg = match self.lang {
                            Lang::En => format!("Imported {count} contacts from mail"),
                            Lang::Vi => format!("Đã nhập {count} liên hệ từ hộp thư"),
                        };
                        self.pending_toasts.push(msg);
                    }
                },
                WorkerEvent::MessageLoaded(payload) => {
                    let msg_id = payload.detail.header.id.clone();
                    let is_active =
                        self.selected_id.is_none() || self.selected_id.as_deref() == Some(&msg_id);
                    if let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id) {
                        if m.is_read != payload.detail.header.is_read {
                            m.is_read = payload.detail.header.is_read;
                            self.threaded_rows_dirty = true;
                        }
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
                                attachments: Vec::new(),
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

    #[allow(dead_code)]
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

    #[allow(dead_code)]
    fn sync_status_label(&self) -> String {
        if self.is_syncing {
            return match self.lang {
                Lang::En => "Syncing POP3S...".to_string(),
                Lang::Vi => "Đang đồng bộ POP3S...".to_string(),
            };
        }
        if let Some(ref err) = self.sync_error {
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
        let (win_w, _) = ui.window_size();
        let search_w = (win_w - 640.0).clamp(220.0, 440.0);

        ui.container(
            Style::row()
                .w_fill()
                .h(TITLEBAR_HEIGHT)
                .bg(t.glass_titlebar)
                .pl(LG)
                .pr(0.0)
                .items_center()
                .justify_between()
                .gap(MD),
        )
        .children(|ui| {
            // Left cluster: Brand (draggable)
            let ((), brand_drag) = ui
                .container(Style::row().h(TITLEBAR_HEIGHT).items_center().gap(SM))
                .drag_window()
                .children_with_response(|ui| {
                    if let Some(ref logo) = self.brand_logo {
                        ui.image(logo).size(24.0, 24.0).alt("SnapMail");
                    } else {
                        ui.icon(IconName::Mail).size(18).text_color(t.primary);
                    }
                    ui.text("SnapMail")
                        .text_size(14.0)
                        .font_semibold()
                        .text_color(t.on_surface);
                    ui.container(
                        Style::row()
                            .bg(t.glass_pill)
                            .border(1.0, t.glass_border_subtle)
                            .rounded(RADIUS_DEFAULT)
                            .px(7.0)
                            .py(2.0)
                            .items_center(),
                    )
                    .children(|ui| {
                        ui.text(concat!("v", env!("CARGO_PKG_VERSION")))
                            .text_size(10.5)
                            .mono()
                            .text_color(t.on_surface_muted);
                    });
                });
            if brand_drag.double_clicked() {
                ui.set_window_maximized(!ui.window_maximized());
            }

            // Draggable spacer (left of search)
            let ((), drag_left) = ui
                .container(Style::row().w_fill().h_fill())
                .drag_window()
                .children_with_response(|_| {});
            if drag_left.double_clicked() {
                ui.set_window_maximized(!ui.window_maximized());
            }

            // Center cluster: Floating Pill FTS5 Search Bar
            let placeholder = match self.lang {
                Lang::En => "Search mail, contacts, attachments...",
                Lang::Vi => "Tìm kiếm email, liên hệ, tệp đính kèm...",
            };
            let clear_tip = match self.lang {
                Lang::En => "Clear search",
                Lang::Vi => "Xóa tìm kiếm",
            };
            let search_resp = ui
                .container(
                    Style::row()
                        .w(search_w)
                        .h(32.0)
                        .rounded(RADIUS_FULL)
                        .bg(t.glass_search)
                        .border(1.0, t.glass_border)
                        .px(12.0)
                        .items_center()
                        .gap(SM),
                )
                .children(|ui| {
                    ui.icon(IconName::Search)
                        .size(14)
                        .text_color(t.on_surface_muted);
                    let resp = ui
                        .text_input(&mut self.search_query)
                        .unframed()
                        .small()
                        .w_fill()
                        .placeholder(placeholder)
                        .response();
                    if !self.search_query.is_empty()
                        && ui
                            .button("")
                            .icon(IconName::Close)
                            .icon_only()
                            .tooltip(clear_tip)
                            .ghost()
                            .small()
                            .clicked()
                    {
                        self.search_query.clear();
                    }
                    ui.container(
                        Style::row()
                            .bg(t.glass_pill)
                            .border(1.0, t.glass_border)
                            .rounded(4.0)
                            .px(6.0)
                            .py(2.0)
                            .items_center(),
                    )
                    .children(|ui| {
                        ui.text("/")
                            .text_size(10.0)
                            .mono()
                            .text_color(t.on_surface_muted);
                    });
                    resp
                });

            self.search_focused = search_resp.focused();
            let shortcuts_allowed = !self.is_modal_open()
                && self.composer.is_none()
                && !self.search_focused
                && !self.show_new_folder_input
                && !self.show_new_label_input;
            if shortcuts_allowed && ui.shortcut_pressed(Shortcut::new('/')) {
                ui.focus(&search_resp);
                self.search_focused = true;
            } else if shortcuts_allowed
                && (ui.shortcut_pressed(Shortcut::new('n').ctrl())
                    || ui.shortcut_pressed(Shortcut::command('n')))
            {
                self.open_compose_modal();
            }
            if self.search_query != self.last_sent_query {
                self.last_sent_query = self.search_query.clone();
                self.send_cmd(AppCommand::SearchMessages(self.search_query.clone()));
            }

            // Draggable spacer (right of search)
            let ((), drag_right) = ui
                .container(Style::row().w_fill().h_fill())
                .drag_window()
                .children_with_response(|_| {});
            if drag_right.double_clicked() {
                ui.set_window_maximized(!ui.window_maximized());
            }

            // Right cluster: Sync Pill + Language Pill + Theme Toggle Pill
            ui.row().items_center().gap(SM).children(|ui| {
                // Sync Pill
                let dot_color = if self.sync_error.is_some() {
                    t.error
                } else if self.is_syncing {
                    t.primary
                } else {
                    t.success_dot
                };
                let sync_text = if self.is_syncing {
                    match self.lang {
                        Lang::En => "Syncing...".to_string(),
                        Lang::Vi => "Đang đồng bộ...".to_string(),
                    }
                } else if self.sync_error.is_some() {
                    match self.lang {
                        Lang::En => "Sync error".to_string(),
                        Lang::Vi => "Lỗi đồng bộ".to_string(),
                    }
                } else {
                    let n = self.messages.len();
                    match self.lang {
                        Lang::En => format!("Synced · {n}"),
                        Lang::Vi => format!("Đã đồng bộ · {n}"),
                    }
                };
                let ((), sync_resp) = ui
                    .container(
                        Style::row()
                            .h(28.0)
                            .rounded(RADIUS_FULL)
                            .bg(t.glass_pill)
                            .border(1.0, t.glass_border)
                            .px(10.0)
                            .items_center()
                            .gap(6.0),
                    )
                    .hover(|s| s.bg(t.nav_hover_bg))
                    .children_with_response(|ui| {
                        ui.container(
                            Style::row()
                                .size(8.0, 8.0)
                                .rounded(RADIUS_FULL)
                                .bg(dot_color),
                        );
                        ui.text(sync_text)
                            .text_size(11.0)
                            .font_medium()
                            .text_color(t.on_surface)
                            .tabular_nums(true);
                        ui.icon(IconName::Refresh)
                            .size(12)
                            .text_color(t.on_surface_muted);
                    });
                if sync_resp.clicked() && !self.is_syncing {
                    self.send_cmd(AppCommand::SyncAccount);
                }

                // Language Pill (EN / VI)
                ui.container(
                    Style::row()
                        .h(28.0)
                        .rounded(RADIUS_FULL)
                        .bg(t.glass_pill)
                        .border(1.0, t.glass_border)
                        .px(10.0)
                        .gap(4.0)
                        .items_center(),
                )
                .children(|ui| {
                    ui.icon(IconName::Globe)
                        .size(13)
                        .text_color(t.on_surface_muted);

                    let en_active = self.lang == Lang::En;
                    let ((), en_resp) = ui
                        .container(Style::row().px(2.0).py(1.0).items_center())
                        .children_with_response(|ui| {
                            let el = ui.text("EN").text_size(11.0).text_color(if en_active {
                                t.on_surface
                            } else {
                                t.on_surface_muted
                            });
                            if en_active {
                                el.font_semibold();
                            } else {
                                el.font_medium();
                            }
                        });
                    if en_resp.clicked() {
                        self.lang = Lang::En;
                        self.send_cmd(AppCommand::SaveAppSetting {
                            key: "lang".to_string(),
                            value: "en".to_string(),
                        });
                    }

                    ui.text("/").text_size(11.0).text_color(t.on_surface_muted);

                    let vi_active = self.lang == Lang::Vi;
                    let ((), vi_resp) = ui
                        .container(Style::row().px(2.0).py(1.0).items_center())
                        .children_with_response(|ui| {
                            let el = ui.text("VI").text_size(11.0).text_color(if vi_active {
                                t.on_surface
                            } else {
                                t.on_surface_muted
                            });
                            if vi_active {
                                el.font_semibold();
                            } else {
                                el.font_medium();
                            }
                        });
                    if vi_resp.clicked() {
                        self.lang = Lang::Vi;
                        self.send_cmd(AppCommand::SaveAppSetting {
                            key: "lang".to_string(),
                            value: "vi".to_string(),
                        });
                    }
                });

                // Theme Toggle Pill (28x28 circular)
                let (pill_bg, pill_border, icon_name, icon_color) = if t.is_dark {
                    (
                        t.nav_active_bg,
                        t.nav_active_border,
                        IconName::Moon,
                        t.on_primary_tint,
                    )
                } else {
                    (
                        t.glass_pill,
                        t.glass_border,
                        IconName::Sun,
                        t.on_surface_muted,
                    )
                };
                let ((), theme_resp) = ui
                    .container(
                        Style::row()
                            .size(28.0, 28.0)
                            .rounded(RADIUS_FULL)
                            .bg(pill_bg)
                            .border(1.0, pill_border)
                            .center(),
                    )
                    .hover(|s| s.bg(t.nav_hover_bg))
                    .children_with_response(|ui| {
                        ui.icon(icon_name).size(14).text_color(icon_color);
                    });
                if theme_resp.clicked() {
                    self.theme = if t.is_dark {
                        Theme::light()
                    } else {
                        Theme::dark()
                    };
                    ui.set_theme(self.theme.to_cpui_theme());
                    self.send_cmd(AppCommand::SaveAppSetting {
                        key: "theme".to_string(),
                        value: if self.theme.is_dark { "dark" } else { "light" }.to_string(),
                    });
                }

                // Hairline divider before Windows 11-style caption controls
                ui.container(
                    Style::column()
                        .w(1.0)
                        .h(16.0)
                        .mr(4.0)
                        .bg(t.glass_border_subtle),
                );

                // Windows 11-style flush full-height Window Controls (Minimize, Maximize/Restore, Close)
                ui.row().items_center().gap(0.0).children(|ui| {
                    let ((), min_resp) = ui
                        .container(
                            Style::row()
                                .w(46.0)
                                .h(TITLEBAR_HEIGHT)
                                .rounded(0.0)
                                .items_center()
                                .justify_center(),
                        )
                        .hover(|s| s.bg(t.nav_hover_bg))
                        .children_with_response(|ui| {
                            ui.icon(IconName::Minus)
                                .size(12)
                                .text_color(t.on_surface_muted);
                        });
                    if min_resp.clicked() {
                        ui.minimize_window();
                    }

                    let is_max = ui.window_maximized();
                    let max_icon = if is_max {
                        IconName::WindowRestore
                    } else {
                        IconName::WindowMaximize
                    };
                    let ((), max_resp) = ui
                        .container(
                            Style::row()
                                .w(46.0)
                                .h(TITLEBAR_HEIGHT)
                                .rounded(0.0)
                                .items_center()
                                .justify_center(),
                        )
                        .hover(|s| s.bg(t.nav_hover_bg))
                        .children_with_response(|ui| {
                            ui.icon(max_icon)
                                .size(12)
                                .text_color(t.on_surface_muted);
                        });
                    if max_resp.clicked() {
                        ui.set_window_maximized(!is_max);
                    }

                    let close_icon_color = if self.close_hovered {
                        Color::hex(0xFFFFFF)
                    } else {
                        t.on_surface_muted
                    };
                    let ((), close_resp) = ui
                        .container(
                            Style::row()
                                .w(46.0)
                                .h(TITLEBAR_HEIGHT)
                                .rounded(0.0)
                                .items_center()
                                .justify_center(),
                        )
                        .hover(|s| s.bg(Color::hex(0xE81123)))
                        .children_with_response(|ui| {
                            ui.icon(IconName::Close)
                                .size(12)
                                .text_color(close_icon_color);
                        });
                    self.close_hovered = close_resp.hovered();
                    if close_resp.clicked() {
                        ui.request_close();
                    }
                });
            });
        });

        // Subtle 1px bottom border under titlebar
        ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));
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
        let mut create_folder_name: Option<String> = None;
        let mut create_label_req: Option<(String, String)> = None;
        let mut open_contacts = false;
        let mut open_settings = false;

        ui.container(
            Style::column()
                .w(SIDEBAR_WIDTH)
                .h_fill()
                .bg(t.glass_sidebar)
                .border(1.0, t.glass_border)
                .rounded(RADIUS_XL)
                .p(MD)
                .pb(16.0)
                .gap(SM)
                .overflow_hidden(),
        )
        .children(|ui| {
                // Luminous Indigo + Compose button
                let compose_label = match self.lang {
                    Lang::En => "Compose",
                    Lang::Vi => "Soạn thư",
                };
                let ((), compose_resp) = ui
                    .container(
                        Style::row()
                            .w_fill()
                            .h(40.0)
                            .rounded(RADIUS_LG)
                            .bg(t.compose_btn_bg)
                            .overflow_hidden(),
                    )
                    .hover(|s| s.bg(t.compose_btn_hover))
                    .children_with_response(|ui| {
                        ui.stack().fill().children(|ui| {
                            if let Some(bg_bmp) = self.icons.compose_btn_bg.as_ref() {
                                ui.image(bg_bmp).size(SIDEBAR_WIDTH - 24.0, 40.0);
                            }
                            ui.container(
                                Style::row()
                                    .fill()
                                    .px(12.0)
                                    .items_center()
                                    .justify_between(),
                            )
                            .children(|ui| {
                                ui.row().items_center().gap(SM).children(|ui| {
                                    if let Some(bmp) = self.icons.compose_plus.as_ref() {
                                        ui.image(bmp).size(20.0, 20.0).alt("Compose");
                                    } else {
                                        ui.icon(IconName::Plus)
                                            .size(16)
                                            .text_color(Color::hex(0xFFFFFF));
                                    }
                                    ui.text(compose_label)
                                        .text_size(13.0)
                                        .font_semibold()
                                        .text_color(Color::hex(0xFFFFFF));
                                });
                                ui.container(
                                    Style::row()
                                        .bg(t.compose_kbd_bg)
                                        .border(1.0, Color::hex(0xFFFFFF).alpha(0.22))
                                        .rounded(RADIUS_SM)
                                        .px(6.0)
                                        .py(2.0)
                                        .items_center(),
                                )
                                .children(|ui| {
                                    ui.text("Ctrl+N")
                                        .text_size(10.0)
                                        .mono()
                                        .text_color(Color::hex(0xFFFFFF));
                                });
                            });
                        });
                    });
                if compose_resp.clicked() {
                    open_compose = true;
                }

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
                        ui.container(Style::column().w_fill().py(4.0).gap(2.0)).children(|ui| {
                            let system_items: Vec<(NavTarget, &str, IconName, &str, Option<usize>, bool)> = vec![
                                (
                                    NavTarget::Folder(FOLDER_INBOX.to_string()),
                                    "inbox",
                                    IconName::Inbox,
                                    self.system_folder_label(FOLDER_INBOX),
                                    (inbox_unread > 0).then_some(inbox_unread),
                                    true,
                                ),
                                (
                                    NavTarget::Starred,
                                    "starred",
                                    IconName::Star,
                                    match self.lang {
                                        Lang::En => "Starred",
                                        Lang::Vi => "Có gắn sao",
                                    },
                                    None,
                                    false,
                                ),
                                (
                                    NavTarget::Folder(FOLDER_SENT.to_string()),
                                    "sent",
                                    IconName::Send,
                                    self.system_folder_label(FOLDER_SENT),
                                    None,
                                    false,
                                ),
                                (
                                    NavTarget::Folder(FOLDER_DRAFTS.to_string()),
                                    "drafts",
                                    IconName::FileText,
                                    self.system_folder_label(FOLDER_DRAFTS),
                                    (drafts_count > 0).then_some(drafts_count),
                                    false,
                                ),
                                (
                                    NavTarget::Folder(FOLDER_ARCHIVE.to_string()),
                                    "archive",
                                    IconName::Archive,
                                    self.system_folder_label(FOLDER_ARCHIVE),
                                    None,
                                    false,
                                ),
                                (
                                    NavTarget::Folder(FOLDER_TRASH.to_string()),
                                    "trash",
                                    IconName::Trash,
                                    self.system_folder_label(FOLDER_TRASH),
                                    (trash_total > 0).then_some(trash_total),
                                    false,
                                ),
                            ];

                            for (target, slug, icon, label, badge, primary_badge) in system_items {
                                let active = self.active_nav == target;
                                let soft_icon = self.icons.system_folder(slug);
                                if sidebar_nav_row(
                                    ui,
                                    t,
                                    soft_icon,
                                    icon,
                                    label,
                                    badge,
                                    primary_badge,
                                    active,
                                ) {
                                    next_nav = Some(target);
                                }
                            }

                            // FOLDERS section
                            ui.container(
                                Style::row()
                                    .w_fill()
                                    .pt(MD)
                                    .pb(XS)
                                    .px(8.0)
                                    .items_center()
                                    .justify_between(),
                            )
                            .children(|ui| {
                                let hdr = match self.lang {
                                    Lang::En => "FOLDERS",
                                    Lang::Vi => "THƯ MỤC",
                                };
                                ui.text(hdr)
                                    .text_size(11.0)
                                    .font_semibold()
                                    .text_color(t.on_surface_muted);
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
                                ui.container(Style::row().w_fill().px(2.0).py(2.0).gap(XS).items_center())
                                    .children(|ui| {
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

                            for (idx, folder) in custom_folders.iter().enumerate() {
                                let target = NavTarget::Folder(folder.slug.clone());
                                let active = self.active_nav == target;
                                let badge = (folder.unread_count > 0).then_some(folder.unread_count);
                                if sidebar_nav_row(
                                    ui,
                                    t,
                                    self.icons.custom_folder(idx),
                                    IconName::Folder,
                                    &folder.name,
                                    badge,
                                    false,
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
                                    .px(8.0)
                                    .items_center()
                                    .justify_between(),
                            )
                            .children(|ui| {
                                let hdr = match self.lang {
                                    Lang::En => "LABELS",
                                    Lang::Vi => "NHÃN",
                                };
                                ui.text(hdr)
                                    .text_size(11.0)
                                    .font_semibold()
                                    .text_color(t.on_surface_muted);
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
                                ui.container(Style::row().w_fill().px(2.0).py(2.0).gap(XS).items_center())
                                    .children(|ui| {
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
                                let badge = (lbl.message_count > 0).then_some(lbl.message_count);
                                if sidebar_nav_row(
                                    ui,
                                    t,
                                    self.icons.label_gem(&lbl.color_hex),
                                    IconName::Tag,
                                    &lbl.name,
                                    badge,
                                    false,
                                    active,
                                ) {
                                    next_nav = Some(target);
                                }
                            }
                        });
                    });

                // Subtle bottom divider
                ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));

                // Bottom Frosted User Profile Pill
                let display_name = self
                    .account_display_name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        self.account_email
                            .split('@')
                            .next()
                            .unwrap_or("SnapMail User")
                    });
                let initials = avatar_initials(display_name);

                ui.container(
                    Style::row()
                        .w_fill()
                        .rounded(RADIUS_LG)
                        .bg(t.glass_pill)
                        .border(1.0, t.glass_border_subtle)
                        .p(8.0)
                        .gap(10.0)
                        .items_center(),
                )
                .children(|ui| {
                    ui.container(
                        Style::row()
                            .size(32.0, 32.0)
                            .rounded(RADIUS_FULL)
                            .bg(t.primary)
                            .center(),
                    )
                    .children(|ui| {
                        ui.text(initials)
                            .text_size(12.0)
                            .font_semibold()
                            .text_color(Color::hex(0xFFFFFF));
                    });

                    ui.column().w_fill().gap(1.0).children(|ui| {
                        ui.text(display_name)
                            .text_size(12.0)
                            .font_semibold()
                            .text_color(t.on_surface)
                            .truncate();
                        ui.text(&self.account_email)
                            .text_size(11.0)
                            .text_color(t.on_surface_muted)
                            .truncate();
                    });
                });

                // Contacts row
                let contacts_label = match self.lang {
                    Lang::En => "Contacts",
                    Lang::Vi => "Danh bạ",
                };
                let ((), contacts_resp) = ui
                    .container(
                        Style::row()
                            .w_fill()
                            .h(36.0)
                            .px(10.0)
                            .rounded(RADIUS_LG)
                            .items_center()
                            .gap(10.0),
                    )
                    .hover(|s| s.bg(t.nav_hover_bg))
                    .children_with_response(|ui| {
                        ui.icon(IconName::Users)
                            .size(16)
                            .text_color(t.on_surface_muted);
                        ui.text(contacts_label)
                            .text_size(13.0)
                            .font_medium()
                            .text_color(t.on_surface_muted);
                    });
                if contacts_resp.clicked() {
                    open_contacts = true;
                }

                // Settings row with Soft 3D gear icon
                let settings_label = match self.lang {
                    Lang::En => "Settings",
                    Lang::Vi => "Cài đặt",
                };
                let ((), settings_resp) = ui
                    .container(
                        Style::row()
                            .w_fill()
                            .h(36.0)
                            .px(10.0)
                            .rounded(RADIUS_LG)
                            .items_center()
                            .gap(10.0),
                    )
                    .hover(|s| s.bg(t.nav_hover_bg))
                    .children_with_response(|ui| {
                        if let Some(bmp) = self.icons.settings.as_ref() {
                            ui.image(bmp).size(20.0, 20.0).alt(settings_label);
                        } else {
                            ui.icon(IconName::Gear)
                                .size(16)
                                .text_color(t.on_surface_muted);
                        }
                        ui.text(settings_label)
                            .text_size(13.0)
                            .font_medium()
                            .text_color(t.on_surface_muted);
                    });
                if settings_resp.clicked() {
                    open_settings = true;
                }
        });

        if open_compose {
            self.open_compose_modal();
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
        if open_contacts {
            self.contacts_modal.open();
            self.send_cmd(AppCommand::LoadContacts { query: None });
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

        ui.container(
            Style::column()
                .w(LIST_PANE_WIDTH)
                .h_fill()
                .bg(t.glass_list_pane)
                .border(1.0, t.glass_border)
                .rounded(RADIUS_XL)
                .p(MD)
                .gap(SM)
                .overflow_hidden(),
        )
        .children(|ui| {
                // Header row: active folder title + count + Empty Trash button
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
                        .px(4.0)
                        .py(2.0)
                        .items_center()
                        .justify_between()
                        .gap(SM),
                )
                .children(|ui| {
                    ui.text(self.active_nav_title())
                        .text_size(18.0)
                        .font_semibold()
                        .text_color(t.on_surface)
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
                            .text_size(12.0)
                            .mono()
                            .text_color(t.on_surface_muted)
                            .tabular_nums(true);
                    });
                });

                // Segmented Frosted Pill Filter Bar (All | Unread | Attachments)
                if !is_drafts_view {
                    let (tray_bg, tray_border) = if t.is_dark {
                        (
                            Color::hex(0x020617).alpha(0.45),
                            Color::hex(0xFFFFFF).alpha(0.08),
                        )
                    } else {
                        (
                            Color::hex(0xE2E8F0).alpha(0.50),
                            Color::hex(0xCBD5E1).alpha(0.55),
                        )
                    };
                    let active_pill_border = if t.is_dark {
                        Color::hex(0xFFFFFF).alpha(0.10)
                    } else {
                        Color::hex(0xCBD5E1).alpha(0.55)
                    };
                    ui.container(
                        Style::row()
                            .w_fill()
                            .rounded(RADIUS_LG)
                            .p(3.0)
                            .bg(tray_bg)
                            .border(1.0, tray_border)
                            .gap(4.0)
                            .items_center(),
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
                            let fg = if active {
                                t.on_surface
                            } else {
                                t.on_surface_muted
                            };
                            let mut pill_style = Style::row()
                                .w_fill()
                                .rounded(8.0)
                                .py(5.0)
                                .px(8.0)
                                .items_center()
                                .justify_center();
                            if active {
                                pill_style = pill_style
                                    .bg(t.toolbar_btn_elevated)
                                    .border(1.0, active_pill_border);
                            }
                            let ((), resp) = ui
                                .container(pill_style)
                                .hover(|s| {
                                    if active {
                                        s.bg(t.toolbar_btn_elevated)
                                    } else {
                                        s.bg(t.nav_hover_bg)
                                    }
                                })
                                .children_with_response(|ui| {
                                    let el = ui.text(label).text_size(12.0).text_color(fg);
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
                                ui.text(empty_msg)
                                    .text_size(BODY_SM)
                                    .text_color(t.on_surface_muted);
                            });
                    } else {
                        ui.scroll()
                            .h_fill()
                            .w_fill()
                            .scrollbar(Scrollbar::Hover)
                            .children(|ui| {
                                ui.container(Style::column().w_fill().gap(8.0).pr(12.0))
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
                                                        .bg(t.card_idle_bg)
                                                        .border(1.0, t.card_idle_border)
                                                        .rounded(RADIUS_LG)
                                                        .p(12.0)
                                                        .gap(6.0),
                                                )
                                                .hover(|s| s.bg(t.card_hover_bg))
                                                .children_with_response(|ui| {
                                                    ui.row()
                                                        .w_fill()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap(SM)
                                                        .children(|ui| {
                                                            ui.text(to_disp)
                                                                .text_size(13.0)
                                                                .font_semibold()
                                                                .text_color(t.on_surface)
                                                                .truncate();
                                                            ui.text(format_short_date(
                                                                draft.updated_ts,
                                                                self.lang,
                                                            ))
                                                            .text_size(11.0)
                                                            .mono()
                                                            .text_color(t.on_surface_muted)
                                                            .tabular_nums(true);
                                                        });
                                                    ui.text(subj_disp)
                                                        .text_size(13.0)
                                                        .font_medium()
                                                        .text_color(t.on_surface)
                                                        .truncate();
                                                    ui.text(clean_snippet_text(&draft.body))
                                                        .text_size(12.0)
                                                        .text_color(t.on_surface_muted)
                                                        .truncate();
                                                })
                                            });
                                            if resp.clicked() {
                                                open_draft = Some(draft.clone());
                                            }
                                        }
                                    });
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
                                ui.text(empty_msg)
                                    .text_size(BODY_SM)
                                    .text_color(t.on_surface_muted);
                            });
                    } else {
                        if self.threaded_rows_dirty {
                            self.cached_threaded_rows = build_threaded_rows(
                                &self.messages,
                                &visible_indices,
                                &self.collapsed_threads,
                            );
                            self.threaded_rows_dirty = false;
                        }

                        if !self.is_modal_open()
                            && self.composer.is_none()
                            && !self.search_focused
                            && !self.show_new_folder_input
                            && !self.show_new_label_input
                            && !self.cached_threaded_rows.is_empty()
                        {
                            let step = if ui.key_pressed(Key::Down) {
                                Some(1isize)
                            } else if ui.key_pressed(Key::Up) {
                                Some(-1isize)
                            } else {
                                None
                            };
                            if let Some(delta) = step {
                                let cur_pos = self
                                    .selected_id
                                    .as_deref()
                                    .and_then(|sel| {
                                        self.cached_threaded_rows
                                            .iter()
                                            .position(|r| self.messages[r.msg_index].id == sel)
                                    })
                                    .unwrap_or(0);
                                let next_pos = (cur_pos as isize + delta)
                                    .clamp(0, (self.cached_threaded_rows.len() - 1) as isize)
                                    as usize;
                                let next_id = self.messages
                                    [self.cached_threaded_rows[next_pos].msg_index]
                                    .id
                                    .clone();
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
                                ui.container(Style::column().w_fill().gap(8.0).pr(12.0))
                                    .children(|ui| {
                                        for row in &self.cached_threaded_rows {
                                            let msg = &self.messages[row.msg_index];
                                            let is_selected =
                                                self.selected_id.as_deref() == Some(&msg.id);
                                            let is_reply = row.depth >= 1;
                                            let is_collapsed = row.is_thread_root
                                                && self.collapsed_threads.contains(&msg.id);
                                            let show_unread_dot = !msg.is_read
                                                || (is_collapsed && row.has_unread_descendant);
                                            let card_bg = if is_selected {
                                                t.card_selected_bg
                                            } else {
                                                t.card_idle_bg
                                            };
                                            let card_border = if is_selected {
                                                t.card_selected_border
                                            } else {
                                                t.card_idle_border
                                            };

                                            let indent_px = (row.depth.min(3) as f32) * 12.0;
                                            let mut chevron_clicked = false;

                                            let resp = ui.key(&msg.id, |ui| {
                                                ui.container(Style::row().w_fill()).children(|ui| {
                                                    if indent_px > 0.0 {
                                                        ui.container(Style::row().w(indent_px).items_center()).children(|ui| {
                                                            ui.container(
                                                                Style::column()
                                                                    .w(2.0)
                                                                    .h(24.0)
                                                                    .rounded(RADIUS_FULL)
                                                                    .bg(t.glass_border),
                                                            );
                                                        });
                                                    }
                                                    let ((), inner_resp) = ui
                                                        .container(
                                                            Style::column()
                                                                .w_fill()
                                                                .bg(card_bg)
                                                                .border(1.0, card_border)
                                                                .rounded(RADIUS_LG)
                                                                .p(12.0)
                                                                .gap(6.0),
                                                        )
                                                        .hover(|s| {
                                                            if is_selected {
                                                                s.bg(t.card_selected_bg)
                                                            } else {
                                                                s.bg(t.card_hover_bg)
                                                            }
                                                        })
                                                        .children_with_response(|ui| {
                                                            // Row 1: Unread dot + sender + thread count + star + mono time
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
                                                                                        .size(8.0, 8.0)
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
                                                                                .text_size(13.0)
                                                                                .text_color(t.on_surface)
                                                                                .truncate();
                                                                            if !msg.is_read || is_selected {
                                                                                sender_el.font_semibold();
                                                                            } else {
                                                                                sender_el.font_medium();
                                                                            }
                                                                            if row.is_thread_root
                                                                                && row.child_count > 0
                                                                            {
                                                                                ui.container(
                                                                                    Style::row()
                                                                                        .bg(t.glass_pill)
                                                                                        .border(1.0, t.glass_border_subtle)
                                                                                        .rounded(6.0)
                                                                                        .px(5.0)
                                                                                        .py(1.0)
                                                                                        .items_center(),
                                                                                )
                                                                                .children(|ui| {
                                                                                    ui.text(
                                                                                        (row.child_count + 1)
                                                                                            .to_string(),
                                                                                    )
                                                                                    .text_size(10.5)
                                                                                    .mono()
                                                                                    .font_semibold()
                                                                                    .text_color(t.on_surface_muted)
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
                                                                                        .rounded(6.0)
                                                                                        .px(5.0)
                                                                                        .py(1.0)
                                                                                        .items_center(),
                                                                                )
                                                                                .children(|ui| {
                                                                                    ui.text(draft_label)
                                                                                        .text_size(10.5)
                                                                                        .font_semibold()
                                                                                        .text_color(t.primary);
                                                                                });
                                                                            }
                                                                        });

                                                                    ui.row()
                                                                        .items_center()
                                                                        .gap(XS)
                                                                        .children(|ui| {
                                                                            if msg.is_starred {
                                                                                if let Some(star_bmp) = self.icons.starred.as_ref() {
                                                                                    ui.image(star_bmp).size(13.0, 13.0).alt("Starred");
                                                                                } else {
                                                                                    ui.icon(IconName::Star)
                                                                                        .size(12)
                                                                                        .text_color(Color::hex(0xF59E0B));
                                                                                }
                                                                            }

                                                                            ui.text(format_short_date(
                                                                                msg.date_ts,
                                                                                self.lang,
                                                                            ))
                                                                            .text_size(11.0)
                                                                            .mono()
                                                                            .text_color(t.on_surface_muted)
                                                                            .tabular_nums(true);
                                                                        });
                                                                });

                                                            // Row 2: Subject (single-line truncated)
                                                            let subj_el = ui
                                                                .text(&msg.subject)
                                                                .text_size(13.0)
                                                                .truncate();
                                                            if !msg.is_read || is_selected {
                                                                subj_el
                                                                    .font_semibold()
                                                                    .text_color(t.on_surface);
                                                            } else {
                                                                subj_el
                                                                    .font_medium()
                                                                    .text_color(t.on_surface_muted);
                                                            }

                                                            // Row 3: Preview snippet
                                                            let _ = is_reply;
                                                            ui.text(clean_snippet_text(&msg.snippet))
                                                                .text_size(12.0)
                                                                .text_color(t.on_surface_muted)
                                                                .truncate();

                                                            // Row 4: Labels + Attachment count pill
                                                            if !msg.label_ids.is_empty()
                                                                || msg.has_attachments
                                                            {
                                                                ui.row()
                                                                    .w_fill()
                                                                    .pt(2.0)
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap(XS)
                                                                    .children(|ui| {
                                                                        ui.row()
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
                                                                                        let (bg_tint, fg_col, border_col) =
                                                                                            t.label_pill_colors(base);
                                                                                        ui.container(
                                                                                            Style::row()
                                                                                                .bg(bg_tint)
                                                                                                .border(1.0, border_col)
                                                                                                .rounded(RADIUS_FULL)
                                                                                                .px(8.0)
                                                                                                .py(2.0)
                                                                                                .items_center(),
                                                                                        )
                                                                                        .children(|ui| {
                                                                                            ui.text(&lbl.name)
                                                                                                .text_size(11.0)
                                                                                                .font_semibold()
                                                                                                .text_color(fg_col);
                                                                                        });
                                                                                    }
                                                                                }
                                                                            });

                                                                        if msg.has_attachments {
                                                                            ui.container(
                                                                                Style::row()
                                                                                    .bg(t.glass_pill)
                                                                                    .border(1.0, t.glass_border_subtle)
                                                                                    .rounded(6.0)
                                                                                    .px(6.0)
                                                                                    .py(2.0)
                                                                                    .gap(3.0)
                                                                                    .items_center(),
                                                                            )
                                                                            .children(|ui| {
                                                                                ui.icon(IconName::Paperclip)
                                                                                    .size(11)
                                                                                    .text_color(t.on_surface_muted);
                                                                                if msg.attachment_count > 1 {
                                                                                    ui.text(msg.attachment_count.to_string())
                                                                                        .text_size(11.0)
                                                                                        .mono()
                                                                                        .text_color(t.on_surface_muted);
                                                                                }
                                                                            });
                                                                        }
                                                                    });
                                                            }
                                                        });
                                                    inner_resp
                                                })
                                            });

                                            if chevron_clicked {
                                                toggled_thread = Some(msg.id.clone());
                                            } else if (resp.pressed() || resp.clicked())
                                                && !is_selected
                                            {
                                                newly_selected = Some(msg.id.clone());
                                            }
                                        }
                                    });
                            });

                        if let Some(root_id) = toggled_thread {
                            if !self.collapsed_threads.remove(&root_id) {
                                self.collapsed_threads.insert(root_id);
                            }
                            self.threaded_rows_dirty = true;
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
            self.threaded_rows_dirty = true;
            self.dispatch_current_filter();
        }
        if do_empty_trash {
            self.confirm_dialog = Some(ConfirmAction::EmptyTrash);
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
        let content_w = (pane_w - 66.0).max(160.0);
        let mut set_star_cmd: Option<(String, bool)> = None;
        let mut set_read_cmd: Option<(String, bool)> = None;
        let mut move_folder_cmd: Option<(String, String)> = None;
        let mut set_labels_cmd: Option<(String, Vec<String>)> = None;
        let mut delete_perm_cmd: Option<String> = None;
        let mut create_rule_sender: Option<String> = None;
        let mut open_att_cmd: Option<(String, usize)> = None;
        let mut save_att_req: Option<(String, usize, String)> = None;

        ui.container(
            Style::column()
                .w(pane_w)
                .h(pane_h)
                .bg(t.glass_reading)
                .border(1.0, t.glass_border)
                .rounded(RADIUS_XL)
                .overflow_hidden(),
        )
        .children(|ui| {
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
                    ui.container(Style::column().fill().items_center().justify_center().p(XL).gap(SM))
                        .children(|ui| {
                            ui.icon(IconName::Mail)
                                .size(32)
                                .text_color(t.on_surface_muted);
                            ui.text(empty_msg)
                                .text_size(BODY_MD)
                                .text_color(t.on_surface_muted);
                        });
                    return;
                };
                let detail = &view.detail;
                let msg_id = detail.header.id.clone();

                // Floating Frosted Action Toolbar
                ui.container(Style::row().w_fill().px(LG).pt(MD)).children(|ui| {
                    ui.container(
                        Style::row()
                            .w_fill()
                            .rounded(RADIUS_LG)
                            .p(6.0)
                            .bg(t.toolbar_bg)
                            .border(1.0, t.glass_border_subtle)
                            .items_center()
                            .justify_between()
                            .gap(SM),
                    )
                    .children(|ui| {
                        // Left group: Reply, Reply All, Forward
                        ui.row().items_center().gap(4.0).children(|ui| {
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

                            // Reply is elevated pill by default
                            let reply_active = active_mode == Some(ComposerMode::Reply);
                            let ((), reply_resp) = ui
                                .container(
                                    Style::row()
                                        .bg(t.toolbar_btn_elevated)
                                        .border(
                                            1.0,
                                            if reply_active {
                                                t.primary
                                            } else {
                                                t.glass_border
                                            },
                                        )
                                        .rounded(8.0)
                                        .px(10.0)
                                        .py(5.0)
                                        .gap(5.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.nav_hover_bg))
                                .children_with_response(|ui| {
                                    ui.icon(IconName::Undo)
                                        .size(13)
                                        .text_color(if reply_active {
                                            t.primary
                                        } else {
                                            t.on_surface
                                        });
                                    ui.text(reply_label)
                                        .text_size(12.0)
                                        .font_semibold()
                                        .text_color(if reply_active {
                                            t.primary
                                        } else {
                                            t.on_surface
                                        });
                                });
                            if reply_resp.clicked() {
                                self.open_composer(ComposerMode::Reply);
                            }

                            if toolbar_action_btn(
                                ui,
                                t,
                                None,
                                reply_all_label,
                                None,
                                active_mode == Some(ComposerMode::ReplyAll),
                            ) {
                                self.open_composer(ComposerMode::ReplyAll);
                            }
                            if toolbar_action_btn(
                                ui,
                                t,
                                None,
                                fwd_label,
                                None,
                                active_mode == Some(ComposerMode::Forward),
                            ) {
                                self.open_composer(ComposerMode::Forward);
                            }
                        });

                        // Right group: Mark Read/Unread, Star, Labels, Move, Create Rule | Archive, Trash, Open HTML
                        ui.row().items_center().gap(4.0).children(|ui| {
                            // Mark Unread / Mark Read
                            let read_label = if detail.header.is_read {
                                match self.lang {
                                    Lang::En => "Mark Unread",
                                    Lang::Vi => "Chưa đọc",
                                }
                            } else {
                                match self.lang {
                                    Lang::En => "Mark Read",
                                    Lang::Vi => "Đã đọc",
                                }
                            };
                            let ((), read_resp) = ui
                                .container(
                                    Style::row()
                                        .rounded(8.0)
                                        .px(8.0)
                                        .py(5.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.nav_hover_bg))
                                .children_with_response(|ui| {
                                    ui.text(read_label)
                                        .text_size(12.0)
                                        .font_medium()
                                        .text_color(t.on_surface_muted);
                                });
                            if read_resp.clicked() {
                                set_read_cmd = Some((msg_id.clone(), !detail.header.is_read));
                            }

                            // Star / Unstar
                            let star_label = match self.lang {
                                Lang::En => "Star",
                                Lang::Vi => "Gắn sao",
                            };
                            let mut star_style = Style::row()
                                .rounded(8.0)
                                .px(8.0)
                                .py(5.0)
                                .gap(4.0)
                                .items_center();
                            if detail.header.is_starred {
                                star_style = star_style
                                    .bg(t.toolbar_btn_elevated)
                                    .border(1.0, t.glass_border);
                            }
                            let ((), star_resp) = ui
                                .container(star_style)
                                .hover(|s| s.bg(t.nav_hover_bg))
                                .children_with_response(|ui| {
                                    ui.text(star_label)
                                        .text_size(12.0)
                                        .font_medium()
                                        .text_color(if detail.header.is_starred {
                                            t.primary
                                        } else {
                                            t.on_surface_muted
                                        });
                                });
                            if star_resp.clicked() {
                                set_star_cmd = Some((msg_id.clone(), !detail.header.is_starred));
                            }

                            // Labels popover
                            let labels_label = match self.lang {
                                Lang::En => "Labels",
                                Lang::Vi => "Nhãn",
                            };
                            let ((), labels_resp) = ui
                                .container(
                                    Style::row()
                                        .rounded(8.0)
                                        .px(8.0)
                                        .py(5.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.nav_hover_bg))
                                .children_with_response(|ui| {
                                    ui.text(labels_label)
                                        .text_size(12.0)
                                        .font_medium()
                                        .text_color(t.on_surface_muted);
                                });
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
                            let move_label = match self.lang {
                                Lang::En => "Move",
                                Lang::Vi => "Chuyển",
                            };
                            let ((), move_resp) = ui
                                .container(
                                    Style::row()
                                        .rounded(8.0)
                                        .px(8.0)
                                        .py(5.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.nav_hover_bg))
                                .children_with_response(|ui| {
                                    ui.text(move_label)
                                        .text_size(12.0)
                                        .font_medium()
                                        .text_color(t.on_surface_muted);
                                });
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

                            // Create Rule
                            let rule_label = match self.lang {
                                Lang::En => "Create Rule",
                                Lang::Vi => "Tạo quy tắc",
                            };
                            let ((), rule_resp) = ui
                                .container(
                                    Style::row()
                                        .rounded(8.0)
                                        .px(8.0)
                                        .py(5.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.nav_hover_bg))
                                .children_with_response(|ui| {
                                    ui.text(rule_label)
                                        .text_size(12.0)
                                        .font_semibold()
                                        .text_color(t.primary);
                                });
                            if rule_resp.clicked() {
                                create_rule_sender =
                                    Some(simplify_sender_addr(&detail.header.from_addr));
                            }

                            ui.container(Style::column().w(1.0).h(16.0).bg(t.glass_border_subtle));

                            // Archive
                            let archive_label = match self.lang {
                                Lang::En => "Archive",
                                Lang::Vi => "Lưu trữ",
                            };
                            let ((), arch_resp) = ui
                                .container(
                                    Style::row()
                                        .rounded(8.0)
                                        .px(8.0)
                                        .py(5.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.nav_hover_bg))
                                .children_with_response(|ui| {
                                    ui.text(archive_label)
                                        .text_size(12.0)
                                        .font_medium()
                                        .text_color(t.on_surface_muted);
                                });
                            if arch_resp.clicked() {
                                move_folder_cmd =
                                    Some((msg_id.clone(), FOLDER_ARCHIVE.to_string()));
                            }

                            // Trash / Delete Permanently
                            let in_trash = detail.header.folder == FOLDER_TRASH;
                            let trash_label = if in_trash {
                                match self.lang {
                                    Lang::En => "Delete",
                                    Lang::Vi => "Xóa vĩnh viễn",
                                }
                            } else {
                                match self.lang {
                                    Lang::En => "Trash",
                                    Lang::Vi => "Thùng rác",
                                }
                            };
                            let ((), trash_resp) = ui
                                .container(
                                    Style::row()
                                        .rounded(8.0)
                                        .px(8.0)
                                        .py(5.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.danger_hover_bg))
                                .children_with_response(|ui| {
                                    ui.text(trash_label)
                                        .text_size(12.0)
                                        .font_medium()
                                        .text_color(t.danger_text);
                                });
                            if trash_resp.clicked() {
                                if in_trash {
                                    delete_perm_cmd = Some(msg_id.clone());
                                } else {
                                    move_folder_cmd =
                                        Some((msg_id.clone(), FOLDER_TRASH.to_string()));
                                }
                            }

                            if detail.html_body.is_some() {
                                let open_label = match self.lang {
                                    Lang::En => "Open HTML",
                                    Lang::Vi => "Mở HTML",
                                };
                                let ((), html_resp) = ui
                                    .container(
                                        Style::row()
                                            .rounded(8.0)
                                            .px(10.0)
                                            .py(5.0)
                                            .bg(t.toolbar_btn_elevated)
                                            .border(1.0, t.glass_border)
                                            .items_center(),
                                    )
                                    .hover(|s| s.bg(t.nav_hover_bg))
                                    .children_with_response(|ui| {
                                        ui.text(open_label)
                                            .text_size(12.0)
                                            .font_medium()
                                            .text_color(t.on_surface);
                                    });
                                if html_resp.clicked() {
                                    self.send_cmd(AppCommand::OpenHtmlInBrowser(msg_id.clone()));
                                }
                            }
                        });
                    });
                });

                if !self.is_modal_open()
                    && self.composer.is_none()
                    && !self.search_focused
                    && !self.show_new_folder_input
                    && !self.show_new_label_input
                {
                    if ui.shortcut_pressed(Shortcut::new('r')) {
                        self.open_composer(ComposerMode::Reply);
                    } else if ui.shortcut_pressed(Shortcut::new('a')) {
                        self.open_composer(ComposerMode::ReplyAll);
                    } else if ui.shortcut_pressed(Shortcut::new('f')) {
                        self.open_composer(ComposerMode::Forward);
                    }
                }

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
                let scroll_h = (pane_h - 56.0 - composer_h).max(100.0);
                ui.scroll()
                    .h(scroll_h)
                    .w_fill()
                    .scrollbar(Scrollbar::Hover)
                    .children(|ui| {
                        ui.container(
                            Style::column()
                                .w_fill()
                                .px(32.0)
                                .py(18.0)
                                .gap(12.0),
                        )
                        .children(|ui| {
                            // Email header block
                            ui.container(Style::column().w_fill().gap(10.0)).children(|ui| {
                                // Subject + right-aligned label pills
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .justify_between()
                                    .gap(MD)
                                    .children(|ui| {
                                        ui.text(&detail.header.subject)
                                            .text_size(HEADLINE_LG)
                                            .font_semibold()
                                            .text_color(t.on_surface)
                                            .selectable();

                                        if !detail.header.label_ids.is_empty() {
                                            ui.row().items_center().gap(6.0).children(|ui| {
                                                for lid in &detail.header.label_ids {
                                                    if let Some(lbl) = self
                                                        .labels
                                                        .iter()
                                                        .find(|l| &l.id == lid)
                                                    {
                                                        let base =
                                                            parse_hex_color(&lbl.color_hex);
                                                        let (bg_tint, fg_col, border_col) =
                                                            t.label_pill_colors(base);
                                                        ui.container(
                                                            Style::row()
                                                                .bg(bg_tint)
                                                                .border(1.0, border_col)
                                                                .rounded(RADIUS_FULL)
                                                                .px(10.0)
                                                                .py(3.0)
                                                                .items_center(),
                                                        )
                                                        .children(|ui| {
                                                            ui.text(&lbl.name)
                                                                .text_size(11.0)
                                                                .font_semibold()
                                                                .text_color(fg_col);
                                                        });
                                                    }
                                                }
                                            });
                                        }
                                    });

                                // 40x40 sender initials avatar + sender info + timestamp
                                let (sender_name, sender_email) =
                                    split_sender(&detail.header.from_addr);
                                let sender_initials = avatar_initials(sender_name);
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .justify_between()
                                    .gap(MD)
                                    .children(|ui| {
                                        ui.row().items_center().gap(12.0).children(|ui| {
                                            ui.container(
                                                Style::row()
                                                    .size(40.0, 40.0)
                                                    .rounded(RADIUS_FULL)
                                                    .bg(t.primary)
                                                    .center(),
                                            )
                                            .children(|ui| {
                                                ui.text(sender_initials)
                                                    .text_size(14.0)
                                                    .font_semibold()
                                                    .text_color(Color::hex(0xFFFFFF));
                                            });

                                            ui.column().gap(2.0).children(|ui| {
                                                ui.row().items_center().gap(SM).children(|ui| {
                                                    ui.text(sender_name)
                                                        .text_size(14.0)
                                                        .font_semibold()
                                                        .text_color(t.on_surface)
                                                        .selectable();
                                                    if let Some(email) = sender_email {
                                                        ui.text(format!("<{email}>"))
                                                            .text_size(12.0)
                                                            .mono()
                                                            .text_color(t.on_surface_muted)
                                                            .selectable();
                                                    }
                                                });

                                                if !detail.header.to_addr.trim().is_empty() {
                                                    let to_prefix = match self.lang {
                                                        Lang::En => "To:",
                                                        Lang::Vi => "Đến:",
                                                    };
                                                    let addr_color = if t.is_dark {
                                                        Color::hex(0xE2E8F0)
                                                    } else {
                                                        t.on_surface
                                                    };
                                                    ui.row().items_start().gap(4.0).children(|ui| {
                                                        ui.text(to_prefix)
                                                            .text_size(12.0)
                                                            .text_color(t.on_surface_muted);
                                                        ui.text(detail.header.to_addr.trim())
                                                            .text_size(12.0)
                                                            .font_medium()
                                                            .text_color(addr_color)
                                                            .selectable();
                                                    });
                                                }
                                                if let Some(ref cc) = detail.header.cc_addr {
                                                    if !cc.trim().is_empty() {
                                                        let addr_color = if t.is_dark {
                                                            Color::hex(0xE2E8F0)
                                                        } else {
                                                            t.on_surface
                                                        };
                                                        ui.row().items_start().gap(4.0).children(|ui| {
                                                            ui.text("Cc:")
                                                                .text_size(12.0)
                                                                .text_color(t.on_surface_muted);
                                                            ui.text(cc.trim())
                                                                .text_size(12.0)
                                                                .font_medium()
                                                                .text_color(addr_color)
                                                                .selectable();
                                                        });
                                                    }
                                                }
                                            });
                                        });

                                        ui.container(Style::row().min_w(150.0).justify_end()).children(|ui| {
                                            ui.text(format_full_date(detail.header.date_ts, self.lang))
                                                .text_size(12.0)
                                                .mono()
                                                .text_color(t.on_surface_muted)
                                                .tabular_nums(true);
                                        });
                                    });
                            });

                            // Subtle bottom border under email header
                            ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));

                            // Tactile Glass Attachment Chips
                            if !detail.attachments.is_empty() {
                                let open_att_label = match self.lang {
                                    Lang::En => "Open",
                                    Lang::Vi => "Mở",
                                };
                                let save_att_label = match self.lang {
                                    Lang::En => "Save",
                                    Lang::Vi => "Lưu",
                                };
                                ui.row().w_fill().gap(SM).flex_wrap().children(|ui| {
                                    for (idx, att) in detail.attachments.iter().enumerate() {
                                        let name =
                                            att.filename.as_deref().unwrap_or("attachment.bin");
                                        let size_label = format_attachment_size(att.size_bytes);
                                        let (ext_tag, badge_bg, badge_fg) =
                                            attachment_badge_info(name, t);

                                        ui.container(
                                            Style::row()
                                                .h(44.0)
                                                .px(12.0)
                                                .rounded(RADIUS_LG)
                                                .bg(t.card_idle_bg)
                                                .border(1.0, t.card_idle_border)
                                                .gap(10.0)
                                                .items_center(),
                                        )
                                        .children(|ui| {
                                            ui.container(
                                                Style::row()
                                                    .size(28.0, 28.0)
                                                    .rounded(8.0)
                                                    .bg(badge_bg)
                                                    .center(),
                                            )
                                            .children(|ui| {
                                                ui.text(ext_tag)
                                                    .text_size(10.0)
                                                    .mono()
                                                    .font_bold()
                                                    .text_color(badge_fg);
                                            });

                                            ui.column().gap(1.0).children(|ui| {
                                                ui.text(name)
                                                    .text_size(12.0)
                                                    .font_semibold()
                                                    .text_color(t.on_surface);
                                                ui.text(size_label)
                                                    .text_size(11.0)
                                                    .mono()
                                                    .text_color(t.on_surface_muted)
                                                    .tabular_nums(true);
                                            });

                                            ui.container(
                                                Style::column()
                                                    .w(1.0)
                                                    .h(20.0)
                                                    .bg(t.glass_border_subtle),
                                            );

                                            let ((), open_resp) = ui
                                                .container(
                                                    Style::row()
                                                        .rounded(6.0)
                                                        .px(6.0)
                                                        .py(3.0)
                                                        .items_center(),
                                                )
                                                .hover(|s| s.bg(t.nav_hover_bg))
                                                .children_with_response(|ui| {
                                                    ui.text(open_att_label)
                                                        .text_size(12.0)
                                                        .font_medium()
                                                        .text_color(t.primary);
                                                });
                                            if open_resp.clicked() {
                                                open_att_cmd = Some((msg_id.clone(), idx));
                                            }

                                            let ((), save_resp) = ui
                                                .container(
                                                    Style::row()
                                                        .rounded(6.0)
                                                        .px(6.0)
                                                        .py(3.0)
                                                        .items_center(),
                                                )
                                                .hover(|s| s.bg(t.nav_hover_bg))
                                                .children_with_response(|ui| {
                                                    ui.text(save_att_label)
                                                        .text_size(12.0)
                                                        .font_medium()
                                                        .text_color(t.on_surface_muted);
                                                });
                                            if save_resp.clicked() {
                                                save_att_req = Some((
                                                    msg_id.clone(),
                                                    idx,
                                                    name.to_string(),
                                                ));
                                            }
                                        });
                                    }
                                });
                            }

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
                                            let toggle_label =
                                                match (self.show_quoted_history, self.lang) {
                                                    (false, Lang::En) => "[•••] Show quoted history",
                                                    (true, Lang::En) => "[•••] Hide quoted history",
                                                    (false, Lang::Vi) => {
                                                        "[•••] Hiện lịch sử trích dẫn"
                                                    }
                                                    (true, Lang::Vi) => {
                                                        "[•••] Ẩn lịch sử trích dẫn"
                                                    }
                                                };
                                            let ((), pill_resp) = ui
                                                .container(
                                                    Style::row()
                                                        .bg(t.toolbar_bg)
                                                        .border(1.0, t.glass_border)
                                                        .rounded(RADIUS_FULL)
                                                        .px(10.0)
                                                        .py(4.0)
                                                        .items_center(),
                                                )
                                                .hover(|s| s.bg(t.nav_hover_bg))
                                                .children_with_response(|ui| {
                                                    ui.text(toggle_label)
                                                        .text_size(LABEL_SM)
                                                        .text_color(t.on_surface_muted);
                                                });
                                            if pill_resp.clicked() {
                                                self.show_quoted_history =
                                                    !self.show_quoted_history;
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
                self.view_cache.update_header(m);
            }
            self.threaded_rows_dirty = true;
            if self.selected_id.as_deref() == Some(message_id.as_str()) {
                if let Some(cached) = self.view_cache.get(&message_id) {
                    self.selected_view = Some(cached);
                }
            }
            self.send_cmd(AppCommand::SetRead {
                message_id,
                is_read,
            });
        }
        if let Some((message_id, is_starred)) = set_star_cmd {
            if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                m.is_starred = is_starred;
                self.view_cache.update_header(m);
            }
            if self.selected_id.as_deref() == Some(message_id.as_str()) {
                if let Some(cached) = self.view_cache.get(&message_id) {
                    self.selected_view = Some(cached);
                }
            }
            self.send_cmd(AppCommand::SetStarred {
                message_id,
                is_starred,
            });
        }
        if let Some((message_id, label_ids)) = set_labels_cmd {
            if let Some(m) = self.messages.iter_mut().find(|m| m.id == message_id) {
                m.label_ids = label_ids.clone();
                self.view_cache.update_header(m);
            }
            if self.selected_id.as_deref() == Some(message_id.as_str()) {
                if let Some(cached) = self.view_cache.get(&message_id) {
                    self.selected_view = Some(cached);
                }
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
            self.confirm_dialog = Some(ConfirmAction::DeletePermanently(message_id));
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

        if !self.is_modal_open() {
            if ui.shortcut_pressed(Shortcut::new(Key::Enter).ctrl())
                || ui.shortcut_pressed(Shortcut::command(Key::Enter))
            {
                do_send = true;
            } else if ui.key_pressed(Key::Escape) {
                do_close = true;
            }
        }

        let active_rich_sig_name: Option<String> = self
            .composer
            .as_ref()
            .and_then(|c| c.signature_id.as_deref())
            .and_then(|id| self.signatures.iter().find(|s| s.id == id && s.is_rich()))
            .map(|s| s.name.clone());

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
                        .border(1.0, t.card_selected_border)
                        .rounded(RADIUS_LG)
                        .bg(t.card_idle_bg)
                        .p(1.0),
                )
                .children(|ui| {
                    // Header row (36px)
                    ui.container(
                        Style::row()
                            .w_fill()
                            .h(36.0)
                            .bg(t.toolbar_bg)
                            .rounded_t(RADIUS_LG - 1.0)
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
                                        .bg(t.glass_search)
                                        .border(1.0, t.glass_border_subtle)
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

                    ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));

                    if c.show_cc {
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(32.0)
                                .bg(t.toolbar_bg)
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
                        ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));
                    }

                    if c.show_bcc {
                        ui.container(
                            Style::row()
                                .w_fill()
                                .h(32.0)
                                .bg(t.toolbar_bg)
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
                        ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));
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
                                        .bg(t.toolbar_bg)
                                        .border(1.0, t.glass_border)
                                        .rounded(RADIUS_FULL)
                                        .px(10.0)
                                        .py(3.0)
                                        .items_center(),
                                )
                                .hover(|s| s.bg(t.nav_hover_bg))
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

                    if let Some(ref sig_name) = active_rich_sig_name {
                        ui.container(Style::row().w_fill().px(MD).pb(4.0).items_center().gap(XS))
                            .children(|ui| {
                                ui.container(
                                    Style::row()
                                        .bg(t.primary_tint)
                                        .rounded(RADIUS_FULL)
                                        .px(8.0)
                                        .py(2.0),
                                )
                                .children(|ui| {
                                    ui.text(format!(
                                        "{} {}",
                                        crate::i18n::compose_signature_prefix(lang),
                                        sig_name
                                    ))
                                    .text_size(11.0)
                                    .font_semibold()
                                    .text_color(t.on_primary_tint);
                                });
                            });
                    }

                    if !c.attachments.is_empty() {
                        ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));
                        ui.container(
                            Style::row()
                                .w_fill()
                                .bg(t.toolbar_bg)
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
                                        .bg(t.card_idle_bg)
                                        .border(1.0, t.glass_border_subtle)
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

                    ui.container(Style::row().w_fill().h(1.0).bg(t.glass_border_subtle));

                    // Footer bar (40px)
                    ui.container(
                        Style::row()
                            .w_fill()
                            .h(40.0)
                            .bg(t.toolbar_bg)
                            .rounded_b(RADIUS_LG - 1.0)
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
            self.account_display_name.as_deref().unwrap_or(""),
            &self.account_email,
            &self.contacts,
            &self.signatures,
            &mut modal,
            self.is_sending,
        );

        match action {
            ComposeModalAction::None => {
                self.compose_modal = Some(modal);
            }
            ComposeModalAction::Close => {
                if modal.has_any_recipient()
                    || !modal.subject.trim().is_empty()
                    || !modal.body.trim().is_empty()
                    || !modal.attachment_paths.is_empty()
                {
                    if modal.draft_id.is_none() {
                        modal.draft_id = Some(new_id());
                    }
                    let draft = Draft {
                        id: modal.draft_id.clone().unwrap_or_default(),
                        account_id: modal.account_id.clone(),
                        reply_to_message_id: modal.reply_to_message_id.clone(),
                        mode: modal.mode.clone(),
                        to_addrs: modal.combined_to(),
                        cc_addrs: modal.combined_cc(),
                        bcc_addrs: modal.combined_bcc(),
                        subject: modal.subject.clone(),
                        body: modal.body.clone(),
                        attachments: modal.attachment_paths.clone(),
                        updated_ts: Local::now().timestamp(),
                    };
                    self.send_cmd(AppCommand::SaveDraft(draft));
                }
            }
            ComposeModalAction::SaveDraft => {
                if modal.draft_id.is_none() {
                    modal.draft_id = Some(new_id());
                }
                let draft = Draft {
                    id: modal.draft_id.clone().unwrap_or_default(),
                    account_id: modal.account_id.clone(),
                    reply_to_message_id: modal.reply_to_message_id.clone(),
                    mode: modal.mode.clone(),
                    to_addrs: modal.combined_to(),
                    cc_addrs: modal.combined_cc(),
                    bcc_addrs: modal.combined_bcc(),
                    subject: modal.subject.clone(),
                    body: modal.body.clone(),
                    attachments: modal.attachment_paths.clone(),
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
                let (to, cc, bcc) = deduplicate_recipients(
                    split_addrs(&modal.combined_to()),
                    split_addrs(&modal.combined_cc()),
                    split_addrs(&modal.combined_bcc()),
                );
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
                    from: self.outgoing_from_address(),
                    to,
                    cc,
                    bcc,
                    subject: modal.subject.clone(),
                    plain_body: modal.body.clone(),
                    in_reply_to: None,
                    references: None,
                    attachments: modal.attachments.clone(),
                    signature_id: modal.selected_signature_id.clone(),
                    ..Default::default()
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
    fn render_confirm_dialog(&mut self, ui: &mut Ui<'_>) {
        let Some(action) = self.confirm_dialog.clone() else {
            return;
        };

        if ui.key_pressed(Key::Escape) {
            self.confirm_dialog = None;
            return;
        }

        let t = self.theme;
        let is_vi = self.lang == Lang::Vi;
        let (win_w, win_h) = ui.window_size();
        let (title, body, confirm_label) = match &action {
            ConfirmAction::EmptyTrash => (
                if is_vi {
                    "Dọn sạch Thùng rác?"
                } else {
                    "Empty Trash?"
                },
                if is_vi {
                    "Tất cả thư trong Thùng rác của tài khoản này sẽ bị xóa vĩnh viễn và không thể khôi phục."
                } else {
                    "All messages in Trash for this account will be permanently deleted and cannot be recovered."
                },
                if is_vi {
                    "Dọn sạch"
                } else {
                    "Empty Trash"
                },
            ),
            ConfirmAction::DeletePermanently(_) => (
                if is_vi {
                    "Xóa vĩnh viễn thư?"
                } else {
                    "Delete Message Permanently?"
                },
                if is_vi {
                    "Thư này sẽ bị xóa vĩnh viễn khỏi bộ nhớ cục bộ và không thể khôi phục."
                } else {
                    "This message will be permanently deleted from local storage and cannot be recovered."
                },
                if is_vi {
                    "Xóa vĩnh viễn"
                } else {
                    "Delete Forever"
                },
            ),
        };
        let cancel_label = if is_vi { "Hủy" } else { "Cancel" };

        let mut confirmed = false;
        let mut cancelled = false;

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
                    .w(420.0_f32.min(win_w - 48.0).max(300.0))
                    .bg(t.modal_surface)
                    .border(1.0, t.modal_border)
                    .rounded(RADIUS_XL)
                    .p(XL)
                    .gap(MD),
            )
            .children(|ui| {
                ui.text(title)
                    .text_size(HEADLINE_LG)
                    .font_semibold()
                    .text_color(t.on_surface);

                ui.text(body)
                    .text_size(BODY_SM)
                    .text_color(t.on_surface_muted);

                ui.row()
                    .w_fill()
                    .justify_end()
                    .items_center()
                    .gap(SM)
                    .mt(SM)
                    .children(|ui| {
                        let ((), cancel_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .rounded(RADIUS_LG)
                                    .bg(t.glass_pill)
                                    .border(1.0, t.glass_border)
                                    .px(MD)
                                    .items_center(),
                            )
                            .hover(|s| s.bg(t.nav_hover_bg))
                            .children_with_response(|ui| {
                                ui.text(cancel_label)
                                    .text_size(LABEL_SM)
                                    .font_medium()
                                    .text_color(t.on_surface);
                            });
                        if cancel_resp.clicked() {
                            cancelled = true;
                        }

                        let ((), confirm_resp) = ui
                            .container(
                                Style::row()
                                    .h(34.0)
                                    .rounded(RADIUS_LG)
                                    .bg(t.danger_hover_bg)
                                    .border(1.0, t.danger_text)
                                    .px(MD)
                                    .items_center(),
                            )
                            .hover(|s| s.bg(t.error))
                            .children_with_response(|ui| {
                                ui.text(confirm_label)
                                    .text_size(LABEL_SM)
                                    .font_semibold()
                                    .text_color(t.danger_text);
                            });
                        if confirm_resp.clicked() {
                            confirmed = true;
                        }
                    });
            });
        });

        if confirmed {
            self.confirm_dialog = None;
            match action {
                ConfirmAction::EmptyTrash => self.send_cmd(AppCommand::EmptyTrash),
                ConfirmAction::DeletePermanently(id) => {
                    self.send_cmd(AppCommand::DeletePermanently(id));
                }
            }
        } else if cancelled {
            self.confirm_dialog = None;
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
        if !self.did_initial_maximize {
            self.did_initial_maximize = true;
            ui.set_window_maximized(true);
        }
        if self.worker.is_none() {
            self.worker = Some(WorkerHandle::spawn(ui.waker()));
        }
        self.handle_events();
        self.poll_file_dialogs();
        if self.needs_theme_sync {
            self.needs_theme_sync = false;
            ui.set_theme(self.theme.to_cpui_theme());
        }

        for msg in self.pending_toasts.drain(..) {
            ui.toast(msg);
        }

        let (win_w, win_h) = ui.window_size();
        let body_h = (win_h - TITLEBAR_HEIGHT - 1.0 - WORKSPACE_GAP * 2.0).max(100.0);
        let reading_pane_w = (win_w - SIDEBAR_WIDTH - LIST_PANE_WIDTH - WORKSPACE_GAP * 4.0).max(240.0);

        ui.stack().fill().bg(self.theme.backdrop).children(|ui| {
            let mesh_bmp = if self.theme.is_dark {
                self.icons.mesh_dark.as_ref()
            } else {
                self.icons.mesh_light.as_ref()
            };
            if let Some(bmp) = mesh_bmp {
                ui.image(bmp).size(win_w, win_h);
            }
            ui.column().fill().children(|ui| {
                self.render_top_bar(ui);
                ui.container(
                    Style::row()
                        .w_fill()
                        .h_fill()
                        .p(WORKSPACE_GAP)
                        .gap(WORKSPACE_GAP),
                )
                .children(|ui| {
                    self.render_sidebar(ui);
                    self.render_message_list(ui);
                    self.render_reading_pane(ui, reading_pane_w, body_h);
                });
            });
        });

        self.handle_compose_modal(ui);

        if let Some(sender) = self.pending_rule_for_sender.take() {
            self.pending_open_settings = None;
            self.settings_modal.open_new_rule_for_sender(&sender);
            self.send_cmd(AppCommand::LoadRules);
            self.send_cmd(AppCommand::LoadFolders);
            self.send_cmd(AppCommand::LoadLabels);
            if let Some(preview_rule) = self.settings_modal.build_preview_rule() {
                self.send_cmd(AppCommand::PreviewRuleMatches(preview_rule));
            }
        } else if let Some(tab_idx) = self.pending_open_settings.take() {
            let tab = match tab_idx {
                0 => SettingsTab::Accounts,
                1 => SettingsTab::MailRules,
                2 => SettingsTab::FoldersLabels,
                3 => SettingsTab::General,
                _ => SettingsTab::Signatures,
            };
            self.settings_modal.open(tab);
            self.send_cmd(AppCommand::LoadAccountSettings);
            self.send_cmd(AppCommand::LoadRules);
            self.send_cmd(AppCommand::LoadSignatures);
        }

        if let Some(ref worker) = self.worker {
            let settings_action = render_settings_modal(
                ui,
                &mut self.settings_modal,
                &SettingsRenderCtx {
                    theme: &self.theme,
                    is_vi: self.lang == Lang::Vi,
                    folders: &self.folders,
                    labels: &self.labels,
                    rules: &self.rules,
                    signatures: &self.signatures,
                    worker,
                    data_dir_display: self.data_dir_display.as_deref(),
                },
            );
            match settings_action {
                SettingsModalAction::None => {}
                SettingsModalAction::SaveSignature(sig) => {
                    self.send_cmd(AppCommand::SaveSignature(sig));
                }
                SettingsModalAction::DeleteSignature(id) => {
                    self.send_cmd(AppCommand::DeleteSignature(id));
                }
                SettingsModalAction::PickSignatureImage => {
                    self.start_pick_signature_image(ui.waker());
                }
                SettingsModalAction::ReorderRules(ids) => {
                    self.send_cmd(AppCommand::ReorderRules(ids));
                }
                SettingsModalAction::PreviewRuleMatches(rule) => {
                    self.send_cmd(AppCommand::PreviewRuleMatches(rule));
                }
                SettingsModalAction::SaveRule {
                    rule,
                    apply_to_existing,
                } => {
                    if apply_to_existing {
                        self.pending_apply_rule_id = Some(rule.id.clone());
                    } else {
                        self.pending_apply_rule_id = None;
                    }
                    self.send_cmd(AppCommand::SaveRule(rule));
                }
            }
        }
        if let Some(is_dark) = self.settings_modal.pending_theme_is_dark.take() {
            self.theme = if is_dark {
                Theme::dark()
            } else {
                Theme::light()
            };
            ui.set_theme(self.theme.to_cpui_theme());
        }
        if let Some(is_vi) = self.settings_modal.pending_lang_is_vi.take() {
            self.lang = if is_vi { Lang::Vi } else { Lang::En };
        }

        let contacts_action = render_contacts_modal(
            ui,
            self.theme,
            self.lang,
            &self.contacts,
            &mut self.contacts_modal,
        );
        match contacts_action {
            ContactsModalAction::None => {}
            ContactsModalAction::SaveContact(c) => {
                self.send_cmd(AppCommand::SaveContact(c));
            }
            ContactsModalAction::DeleteContact(id) => {
                self.send_cmd(AppCommand::DeleteContact(id));
            }
            ContactsModalAction::HarvestContacts => {
                self.send_cmd(AppCommand::HarvestContactsFromMessages);
            }
            ContactsModalAction::ComposeTo(addr) => {
                self.contacts_modal.close();
                self.open_compose_modal_to(addr);
            }
            ContactsModalAction::Close => {
                self.contacts_modal.close();
            }
        }

        self.render_confirm_dialog(ui);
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

fn push_rich_spans(
    rt: &mut cpui::RichTextUi<'_, '_, String>,
    spans: &[RichSpan],
    is_bullet: bool,
) {
    if is_bullet {
        rt.text("  • ");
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
}

fn render_paragraphs_as_rich_text(
    ui: &mut Ui<'_>,
    paragraphs: &[&RichParagraph],
    width: f32,
    text_size: f32,
    line_height: f32,
) {
    let has_content = paragraphs.iter().any(|p| {
        p.lines
            .iter()
            .any(|l| !l.spans.is_empty() || l.is_bullet)
    });
    if !has_content {
        return;
    }
    let clicked = ui
        .rich_text(|rt| {
            let mut first_para = true;
            for para in paragraphs {
                let non_empty: Vec<_> = para
                    .lines
                    .iter()
                    .filter(|l| !l.spans.is_empty() || l.is_bullet)
                    .collect();
                if non_empty.is_empty() {
                    continue;
                }
                if !first_para {
                    rt.text("\n\n");
                }
                first_para = false;
                for (idx, line) in non_empty.iter().enumerate() {
                    if idx > 0 {
                        rt.text("\n");
                    }
                    push_rich_spans(rt, &line.spans, line.is_bullet);
                }
            }
        })
        .w(width)
        .text_size(text_size)
        .line_height(line_height)
        .selectable()
        .clicked_key();
    if let Some(target_url) = clicked {
        open_external_url(&target_url);
    }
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
                    let para_refs: Vec<&RichParagraph> = paragraphs.iter().collect();
                    render_paragraphs_as_rich_text(ui, &para_refs, inner_w, BODY_MD, 20.0);
                });
        });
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

    let non_empty: Vec<&Vec<RichSpan>> = cell.lines.iter().filter(|l| !l.is_empty()).collect();
    if !non_empty.is_empty() {
        let clicked = ui
            .rich_text(|rt| {
                for (idx, line) in non_empty.iter().enumerate() {
                    if idx > 0 {
                        rt.text("\n");
                    }
                    push_rich_spans(rt, line, false);
                }
            })
            .w(cell_text_w)
            .text_size(BODY_SM)
            .line_height(18.0)
            .selectable()
            .clicked_key();
        if clicked.is_some() {
            clicked_url = clicked;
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
    if target.chars().any(|c| c.is_control()) {
        return;
    }
    if !(target.starts_with("https://")
        || target.starts_with("http://")
        || target.starts_with("mailto:"))
    {
        return;
    }

    let _ = open::that_detached(target);
}

fn toolbar_action_btn(
    ui: &mut Ui<'_>,
    t: Theme,
    icon: Option<IconName>,
    label: &str,
    key_hint: Option<&str>,
    active: bool,
) -> bool {
    let text_color = if active { t.primary } else { t.on_surface_muted };
    let mut style = Style::row()
        .rounded(8.0)
        .px(8.0)
        .py(5.0)
        .gap(5.0)
        .items_center();
    if active {
        style = style
            .bg(t.toolbar_btn_elevated)
            .border(1.0, t.primary);
    }

    let ((), resp) = ui
        .container(style)
        .hover(|s| {
            if active {
                s.bg(t.toolbar_btn_elevated)
            } else {
                s.bg(t.nav_hover_bg)
            }
        })
        .children_with_response(|ui| {
            if let Some(ic) = icon {
                ui.icon(ic).size(13).text_color(text_color);
            }
            ui.text(label)
                .text_size(12.0)
                .font_medium()
                .text_color(text_color);
            if let Some(k) = key_hint {
                ui.container(
                    Style::row()
                        .bg(t.glass_pill)
                        .border(1.0, t.glass_border_subtle)
                        .rounded(4.0)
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

fn extract_bare_email(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let (Some(lt), Some(gt)) = (trimmed.rfind('<'), trimmed.rfind('>')) {
        if lt < gt {
            return trimmed[lt + 1..gt].trim();
        }
    }
    trimmed
}

fn build_reply_references(parent_refs: Option<&str>, parent_msg_id: Option<&str>) -> Option<String> {
    let mut tokens: Vec<String> = parent_refs
        .unwrap_or("")
        .split_whitespace()
        .map(|s| s.trim_matches(|c| c == '<' || c == '>').trim())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    if let Some(mid) = parent_msg_id
        .map(|s| s.trim_matches(|c| c == '<' || c == '>').trim())
        .filter(|s| !s.is_empty())
    {
        if !tokens.iter().any(|t| t.eq_ignore_ascii_case(mid)) {
            tokens.push(mid.to_string());
        }
    }
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

fn combine_reply_all(
    from_addr: &str,
    to_addr: &str,
    cc_addr: Option<&str>,
    self_email: &str,
) -> String {
    let self_bare = extract_bare_email(self_email);
    let mut addrs = Vec::new();
    for raw in std::iter::once(from_addr)
        .chain(to_addr.split([',', ';']))
        .chain(cc_addr.unwrap_or("").split([',', ';']))
    {
        let simplified = simplify_sender_addr(raw);
        let trimmed = simplified.as_str();
        if trimmed.is_empty() {
            continue;
        }
        let bare = extract_bare_email(trimmed);
        if !self_bare.is_empty() && bare.eq_ignore_ascii_case(self_bare) {
            continue;
        }
        if !addrs
            .iter()
            .any(|a: &String| extract_bare_email(a).eq_ignore_ascii_case(bare))
        {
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
    let mut pending_paras: Vec<&RichParagraph> = Vec::new();
    for block in blocks {
        match block {
            RichBlock::Paragraph(para) => {
                pending_paras.push(para);
            }
            other => {
                if !pending_paras.is_empty() {
                    render_paragraphs_as_rich_text(ui, &pending_paras, content_w, BODY_MD, 20.0);
                    pending_paras.clear();
                }
                match other {
                    RichBlock::Divider => {
                        ui.container(Style::row().w(content_w).py(SM))
                            .children(|ui| {
                                ui.separator();
                            });
                    }
                    RichBlock::Quote { depth, paragraphs } => {
                        render_quote_block(ui, *depth, paragraphs, content_w, t);
                    }
                    RichBlock::Table(table) => {
                        render_native_table(
                            ui,
                            table,
                            content_w,
                            t,
                            bitmaps,
                            rendered_bitmap_indices,
                        );
                    }
                    RichBlock::Paragraph(_) => unreachable!(),
                }
            }
        }
    }
    if !pending_paras.is_empty() {
        render_paragraphs_as_rich_text(ui, &pending_paras, content_w, BODY_MD, 20.0);
    }
}

fn sidebar_nav_row(
    ui: &mut Ui<'_>,
    t: Theme,
    soft_icon: Option<&Bitmap>,
    fallback_icon: IconName,
    label: &str,
    badge: Option<usize>,
    primary_badge: bool,
    active: bool,
) -> bool {
    let text_color = if active {
        t.on_surface
    } else {
        t.on_surface_muted
    };
    let icon_color = if active {
        t.primary
    } else {
        t.on_surface_muted
    };

    let mut style = Style::row()
        .w_fill()
        .h(36.0)
        .rounded(RADIUS_LG)
        .px(10.0)
        .items_center()
        .justify_between();
    if active {
        style = style
            .bg(t.nav_active_bg)
            .border(1.0, t.nav_active_border);
    }

    let ((), resp) = ui
        .container(style)
        .hover(|s| {
            if active {
                s.bg(t.nav_active_bg)
            } else {
                s.bg(t.nav_hover_bg)
            }
        })
        .children_with_response(|ui| {
            ui.row().items_center().gap(10.0).children(|ui| {
                if let Some(bmp) = soft_icon {
                    ui.image(bmp).size(20.0, 20.0).alt(label);
                } else {
                    ui.icon(fallback_icon).size(16).text_color(icon_color);
                }
                let lbl = ui
                    .text(label)
                    .text_size(13.0)
                    .text_color(text_color)
                    .truncate();
                if active {
                    lbl.font_semibold();
                } else {
                    lbl.font_medium();
                }
            });
            if let Some(count) = badge {
                if primary_badge {
                    ui.container(
                        Style::row()
                            .bg(t.primary)
                            .rounded(RADIUS_FULL)
                            .px(7.0)
                            .py(2.0)
                            .items_center(),
                    )
                    .children(|ui| {
                        ui.text(count.to_string())
                            .text_size(11.0)
                            .mono()
                            .font_semibold()
                            .text_color(Color::hex(0xFFFFFF))
                            .tabular_nums(true);
                    });
                } else {
                    ui.container(
                        Style::row()
                            .bg(t.glass_pill)
                            .border(1.0, t.glass_border_subtle)
                            .rounded(RADIUS_FULL)
                            .px(7.0)
                            .py(2.0)
                            .items_center(),
                    )
                    .children(|ui| {
                        ui.text(count.to_string())
                            .text_size(11.0)
                            .mono()
                            .font_medium()
                            .text_color(t.on_surface_muted)
                            .tabular_nums(true);
                    });
                }
            }
        });

    resp.clicked()
}

fn avatar_initials(name_or_email: &str) -> String {
    let clean = name_or_email.trim();
    if clean.is_empty() {
        return "SM".to_string();
    }
    let name_part = clean.split('@').next().unwrap_or(clean).trim();
    let words: Vec<&str> = name_part
        .split(|c: char| c.is_whitespace() || c == '.' || c == '_' || c == '-')
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() >= 2 {
        let first = words[0].chars().next().unwrap_or('S');
        let last = words[words.len() - 1].chars().next().unwrap_or('M');
        format!("{}{}", first.to_uppercase(), last.to_uppercase())
    } else {
        let mut chars = name_part.chars();
        let a = chars.next().unwrap_or('S');
        let b = chars.next().unwrap_or('M');
        format!("{}{}", a.to_uppercase(), b.to_uppercase())
    }
}

fn attachment_badge_info(filename: &str, t: Theme) -> (&'static str, Color, Color) {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => ("PDF", t.badge_pdf_bg, t.badge_pdf_fg),
        "xls" | "xlsx" | "xlsm" => ("XLS", t.badge_xls_bg, t.badge_xls_fg),
        "csv" => ("CSV", t.badge_xls_bg, t.badge_xls_fg),
        "doc" | "docx" => ("DOC", t.badge_doc_bg, t.badge_doc_fg),
        "txt" | "md" => ("TXT", t.badge_doc_bg, t.badge_doc_fg),
        _ => ("FILE", t.badge_generic_bg, t.badge_generic_fg),
    }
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
                    cc_addr: None,
                    date_ts: 0,
                    snippet: String::new(),
                    is_read: true,
                    has_attachments: false,
                    attachment_count: 0,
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

    #[test]
    fn combine_reply_all_includes_cc_and_uses_exact_bare_email_exclusion() {
        let res = combine_reply_all(
            "Alice <alice@company.com>",
            "an@company.com, loan@company.com",
            Some("Bob <bob@company.com>, Nguyen Van An <nguyenvanan@company.com>"),
            "an@company.com",
        );
        assert_eq!(
            res,
            "Alice <alice@company.com>, loan@company.com, Bob <bob@company.com>, Nguyen Van An <nguyenvanan@company.com>"
        );
    }

    #[test]
    fn build_reply_references_appends_parent_message_id_without_duplicating() {
        assert_eq!(
            build_reply_references(None, Some("<m1@example.com>")).as_deref(),
            Some("m1@example.com")
        );
        assert_eq!(
            build_reply_references(Some("<m0@example.com> <m1@example.com>"), Some("m1@example.com")).as_deref(),
            Some("m0@example.com m1@example.com")
        );
        assert_eq!(
            build_reply_references(Some("m0@example.com"), Some("m1@example.com")).as_deref(),
            Some("m0@example.com m1@example.com")
        );
    }
}
