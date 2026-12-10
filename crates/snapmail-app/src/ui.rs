use std::collections::{HashMap, HashSet, VecDeque};
use std::process::Command;
use std::rc::Rc;

use chrono::{DateTime, Local};
use cpui::{App, AppControl, Bitmap, Color, IconName, Key, Scrollbar, Shortcut, Style, Ui};
use snapmail_core::{AppCommand, AppEvent, Draft, MessageDetail, MessageHeader, OutgoingMessage};
use snapmail_mime::{clean_snippet_text, RichBlock, RichParagraph, RichSpan, RichTable};

use crate::theme::{
    Theme, BODY_MD, BODY_SM, HEADLINE_LG, LABEL_MD, LABEL_SM, LG, LIST_PANE_WIDTH, MD,
    MONO_SM, RADIUS_DEFAULT, RADIUS_FULL, RADIUS_SM, SIDEBAR_WIDTH, SM, TITLE_SM, XL, XS,
};
use crate::threading::build_threaded_rows;
use crate::worker::{
    load_startup_account_info, LoadedMessagePayload, WorkerEvent, WorkerHandle,
};

const VIEW_CACHE_CAPACITY: usize = 64;

struct CachedMessageView {
    detail: MessageDetail,
    primary_blocks: Vec<RichBlock>,
    quoted_blocks: Vec<RichBlock>,
    bitmaps: Vec<(String, Bitmap)>,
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

fn build_cached_view(payload: LoadedMessagePayload) -> Rc<CachedMessageView> {
    let bitmaps = payload
        .inline_images
        .into_iter()
        .filter(|img| img.width > 0 && img.height > 0)
        .filter_map(|img| {
            Bitmap::from_rgba(img.width, img.height, img.rgba).map(|bmp| (img.label, bmp))
        })
        .collect();
    Rc::new(CachedMessageView {
        detail: payload.detail,
        primary_blocks: payload.primary_blocks,
        quoted_blocks: payload.quoted_blocks,
        bitmaps,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavFilter {
    Inbox,
    AllMail,
    WithAttachments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    En,
    Vi,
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
    show_quoted: bool,
    original_sender: String,
    original_date_ts: i64,
    original_plain_body: String,
}

pub struct SnapMailApp {
    theme: Theme,
    lang: Lang,
    worker: Option<WorkerHandle>,
    account_email: String,
    active_filter: NavFilter,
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
    is_sending: bool,
    composer_status: Option<(bool, String)>,
    demo_reply_seeded: bool,
    collapsed_threads: HashSet<String>,
    show_quoted_history: bool,
}

impl SnapMailApp {
    pub fn new() -> Self {
        let account_email = load_startup_account_info()
            .map(|a| a.email)
            .unwrap_or_else(|| "demo@snapmail.local".to_string());

        Self {
            theme: Theme::light(),
            lang: Lang::En,
            worker: None,
            account_email,
            active_filter: NavFilter::Inbox,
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
            is_sending: false,
            composer_status: None,
            demo_reply_seeded: false,
            collapsed_threads: HashSet::new(),
            show_quoted_history: false,
        }
    }

    fn send_cmd(&self, cmd: AppCommand) {
        if let Some(ref w) = self.worker {
            w.send(cmd);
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
        let message = OutgoingMessage {
            from: self.account_email.clone(),
            to,
            cc,
            bcc,
            subject: c.subject.clone(),
            plain_body: full_body,
            in_reply_to: None,
            references: None,
            attachments: Vec::new(),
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
            .filter_map(|(idx, m)| match self.active_filter {
                NavFilter::Inbox | NavFilter::AllMail => Some(idx),
                NavFilter::WithAttachments => m.has_attachments.then_some(idx),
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
                        self.messages = list;
                        if self.selected_id.is_none() {
                            if let Some(first) = self.messages.first() {
                                self.selected_id = Some(first.id.clone());
                            }
                        }
                    }
                    AppEvent::MessageBodyLoaded(_) => {}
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
                        if let Some(ref mut c) = self.composer {
                            if c.reply_to_message_id == key {
                                c.draft_id = Some(draft.id.clone());
                            }
                        }
                        let hhmm = format_hhmm(draft.updated_ts);
                        let status = match self.lang {
                            Lang::En => format!("Draft saved • {hhmm}"),
                            Lang::Vi => format!("Đã lưu nháp • {hhmm}"),
                        };
                        self.composer_status = Some((false, status));
                        self.drafts.insert(key, draft);
                    }
                    AppEvent::DraftDiscarded(id) => {
                        self.drafts.retain(|_, d| d.id != id);
                    }
                    AppEvent::SendStarted => {
                        self.is_sending = true;
                        self.composer_status = Some((
                            false,
                            match self.lang {
                                Lang::En => "Sending...".to_string(),
                                Lang::Vi => "Đang gửi...".to_string(),
                            },
                        ));
                    }
                    AppEvent::SendFinished(_summary) => {
                        self.is_sending = false;
                        self.composer = None;
                        self.composer_status = Some((
                            false,
                            match self.lang {
                                Lang::En => "Sent".to_string(),
                                Lang::Vi => "Đã gửi".to_string(),
                            },
                        ));
                    }
                    AppEvent::Error(msg) => {
                        self.is_syncing = false;
                        self.is_sending = false;
                        self.status_error = Some(msg.clone());
                        self.composer_status = Some((true, msg));
                    }
                    _ => {}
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

    fn nav_label(&self, filter: NavFilter) -> &'static str {
        match (self.lang, filter) {
            (Lang::En, NavFilter::Inbox) => "Inbox",
            (Lang::En, NavFilter::AllMail) => "All Mail",
            (Lang::En, NavFilter::WithAttachments) => "With Attachments",
            (Lang::Vi, NavFilter::Inbox) => "Hộp thư đến",
            (Lang::Vi, NavFilter::AllMail) => "Tất cả thư",
            (Lang::Vi, NavFilter::WithAttachments) => "Có tệp đính kèm",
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
        let center_title = format!("SnapMail — {}", self.nav_label(self.active_filter));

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
                        ui.icon(IconName::Mail).size(16).text_color(t.primary);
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

    fn render_sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = self.theme;
        ui.container(
            Style::column()
                .w(SIDEBAR_WIDTH)
                .h_fill()
                .bg(t.surface_sidebar)
                .p(MD)
                .gap(MD),
        )
        .children(|ui| {
            // Compact single-line account pill
            ui.container(
                Style::row()
                    .w_fill()
                    .bg(t.surface)
                    .border(1.0, t.outline)
                    .rounded(RADIUS_DEFAULT)
                    .px(10.0)
                    .py(7.0)
                    .gap(SM)
                    .items_center(),
            )
            .children(|ui| {
                ui.container(
                    Style::row()
                        .size(8.0, 8.0)
                        .rounded(RADIUS_FULL)
                        .bg(t.primary),
                );
                ui.text(&self.account_email)
                    .text_size(MONO_SM)
                    .mono()
                    .truncate();
            });

            // Primary Sync Now button + centered status line directly beneath
            ui.container(Style::column().w_fill().gap(6.0).items_center())
                .children(|ui| {
                    let sync_label = match (self.is_syncing, self.lang) {
                        (true, Lang::En) => "Syncing...",
                        (true, Lang::Vi) => "Đang đồng bộ...",
                        (false, Lang::En) => "Sync Now",
                        (false, Lang::Vi) => "Đồng bộ ngay",
                    };
                    let sync_btn = ui
                        .button(sync_label)
                        .icon(IconName::Refresh)
                        .primary()
                        .w_fill()
                        .loading(self.is_syncing);
                    if sync_btn.clicked() && !self.is_syncing {
                        self.send_cmd(AppCommand::SyncAccount);
                    }

                    let status_color = if self.status_error.is_some() {
                        t.error
                    } else {
                        t.on_surface_muted
                    };
                    ui.text(self.sync_status_label())
                        .text_size(LABEL_SM)
                        .text_color(status_color)
                        .tabular_nums(true);
                });

            // Clean nav items directly below
            let unread_count = self.messages.iter().filter(|m| !m.is_read).count();
            ui.container(Style::column().w_fill().gap(XS)).children(|ui| {
                for (filter, icon, badge) in [
                    (NavFilter::Inbox, IconName::Inbox, Some(unread_count)),
                    (NavFilter::AllMail, IconName::Mail, None),
                    (NavFilter::WithAttachments, IconName::Paperclip, None),
                ] {
                    let active = self.active_filter == filter;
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
                                .py(7.0)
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
                                ui.icon(icon).size(15).text_color(icon_color);
                                let lbl = ui
                                    .text(self.nav_label(filter))
                                    .text_size(LABEL_MD)
                                    .text_color(text_color);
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

                    if resp.clicked() {
                        self.active_filter = filter;
                    }
                }
            });
        });
    }

    fn render_message_list(&mut self, ui: &mut Ui<'_>) {
        let t = self.theme;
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

            let visible_indices = self.visible_message_indices();

            if visible_indices.is_empty() {
                let empty_msg = match self.lang {
                    Lang::En => "No messages found",
                    Lang::Vi => "Không có thư nào",
                };
                ui.container(Style::column().fill().items_center().justify_center().p(XL))
                    .children(|ui| {
                        ui.text(empty_msg).text_size(BODY_SM).muted();
                    });
                return;
            }

            let threaded_rows =
                build_threaded_rows(&self.messages, &visible_indices, &self.collapsed_threads);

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
                    let next_id = self.messages[threaded_rows[next_pos].msg_index].id.clone();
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
                        let is_collapsed =
                            row.is_thread_root && self.collapsed_threads.contains(&msg.id);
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

                        let min_row_h = if is_reply { 58.0 } else { 76.0 };
                        let row_py = if is_reply { 8.0 } else { MD };
                        let indent_px = (row.depth.min(4) as f32) * 14.0;
                        let mut chevron_clicked = false;

                        let ((), resp) = ui.key(&msg.id, |ui| {
                            ui.container(Style::row().w_fill().bg(row_bg).min_h(min_row_h))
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
                                        // Top row: chevron + unread dot + sender + draft/count badges + timestamp
                                        ui.row()
                                            .w_fill()
                                            .items_center()
                                            .justify_between()
                                            .gap(SM)
                                            .children(|ui| {
                                                ui.row().items_center().gap(SM).children(|ui| {
                                                    if row.is_thread_root && row.child_count > 0 {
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
                                                    let sender_name = short_sender(&msg.from_addr);
                                                    let sender_el = ui
                                                        .text(sender_name)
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
                                                            ui.text((row.child_count + 1).to_string())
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
                                                ui.text(format_short_date(msg.date_ts, self.lang))
                                                    .text_size(LABEL_SM)
                                                    .text_color(secondary_color)
                                                    .tabular_nums(true);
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
                                    });
                                })
                        });

                        if chevron_clicked {
                            toggled_thread = Some(msg.id.clone());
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
        });
    }

    fn render_reading_pane(&mut self, ui: &mut Ui<'_>, pane_w: f32, pane_h: f32) {
        let t = self.theme;
        let content_w = (pane_w - 64.0).max(160.0);
        ui.container(Style::column().w(pane_w).h(pane_h).bg(t.surface).overflow_hidden()).children(|ui| {
        let Some(view) = self.selected_view.clone() else {
                let empty_msg = match self.lang {
                    Lang::En => "Select a message to read",
                    Lang::Vi => "Chọn một email để đọc",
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

            // Top toolbar (48px height, aligned with Search bar)
            ui.container(
                Style::row()
                    .w_fill()
                    .h(48.0)
                    .px(XL)
                    .items_center()
                    .justify_between(),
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
                        ui.text(self.nav_label(self.active_filter))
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

                ui.row().items_center().gap(SM).children(|ui| {
                    let active_mode = self
                        .composer
                        .as_ref()
                        .filter(|c| c.reply_to_message_id == detail.header.id)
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
                            self.send_cmd(AppCommand::OpenHtmlInBrowser(detail.header.id.clone()));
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

            // Scrollable message header + body
            let att_bar_h = if detail.attachments.is_empty() {
                0.0
            } else {
                56.0
            };
            let composer_h = if let Some(ref c) = self.composer {
                222.0
                    + if c.show_cc { 34.0 } else { 0.0 }
                    + if c.show_bcc { 34.0 } else { 0.0 }
                    + if c.show_quoted { 74.0 } else { 0.0 }
            } else {
                0.0
            };
            let scroll_h = (pane_h - 49.0 - att_bar_h - composer_h).max(100.0);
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
                        });

                        ui.separator();

                        // Pre-computed rich blocks (zero per-frame HTML parsing or block cloning)
                        ui.key(&detail.header.id, |ui| {
                            ui.container(Style::column().w(content_w).gap(10.0))
                                .children(|ui| {
                                    render_rich_block_list(ui, &view.primary_blocks, content_w, t);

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
                                            );
                                        }
                                    }
                                });
                        });

                        // Native inline CID image preview strip
                        if !view.bitmaps.is_empty() {
                            ui.row().w_fill().gap(SM).flex_wrap().children(|ui| {
                                for (label, bmp) in &view.bitmaps {
                                    let (w, h) = bmp.size();
                                    let (disp_w, disp_h) = fit_inline_image(w, h, 320.0, 96.0);
                                    ui.container(
                                        Style::column()
                                            .bg(t.surface_sidebar)
                                            .border(1.0, t.outline)
                                            .rounded(RADIUS_DEFAULT)
                                            .p(XS)
                                            .gap(2.0),
                                    )
                                    .children(|ui| {
                                        ui.image(bmp).size(disp_w, disp_h).alt(label);
                                    });
                                }
                            });
                        }
                    });
                });

            // Docked Inline Reply Composer
            if self.composer.is_some() {
                self.render_reply_composer(ui, composer_h);
            }

            // Bottom attachment bar
            if !detail.attachments.is_empty() {
                ui.separator();
                ui.container(
                    Style::row()
                        .w_fill()
                        .bg(t.surface_sidebar)
                        .px(32.0)
                        .py(MD)
                        .gap(SM)
                        .flex_wrap(),
                )
                .children(|ui| {
                    for att in &detail.attachments {
                        let name = att.filename.as_deref().unwrap_or("attachment.bin");
                        let size_label = format_size(att.size_bytes);
                        ui.container(
                            Style::row()
                                .bg(t.surface)
                                .border(1.0, t.outline)
                                .rounded(RADIUS_DEFAULT)
                                .px(10.0)
                                .py(6.0)
                                .gap(6.0)
                                .items_center(),
                        )
                        .children(|ui| {
                            ui.icon(IconName::Paperclip)
                                .size(13)
                                .text_color(t.on_surface_muted);
                            ui.text(name).text_size(LABEL_SM).font_medium();
                            ui.text(size_label)
                                .text_size(MONO_SM)
                                .mono()
                                .muted()
                                .tabular_nums(true);
                        });
                    }
                });
            }
        });
    }

    fn render_reply_composer(&mut self, ui: &mut Ui<'_>, composer_h: f32) {
        let t = self.theme;
        let lang = self.lang;
        let is_sending = self.is_sending;
        let status = self.composer_status.clone();
        let mut do_send = false;
        let mut do_discard = false;
        let mut do_close = false;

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
        }

        if do_discard {
            self.discard_composer();
        } else if do_send {
            self.send_composer();
        } else if do_close {
            self.save_current_draft_if_nonempty();
            self.composer = None;
            self.composer_status = None;
        }
    }
}

impl App for SnapMailApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.worker.is_none() {
            self.worker = Some(WorkerHandle::spawn(app.waker()));
        }
        self.handle_events();
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.worker.is_none() {
            self.worker = Some(WorkerHandle::spawn(ui.waker()));
            ui.set_theme(self.theme.to_cpui_theme());
        }
        self.handle_events();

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

fn format_size(bytes: usize) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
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

fn render_native_table(ui: &mut Ui<'_>, table: &RichTable, content_w: f32, t: Theme) {
    let num_cols = table.rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
    if num_cols == 0 {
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
                            .container(Style::column().w(col_w).px(MD).py(SM))
                            .children(|ui| {
                                render_rich_spans(ui, cell, false, cell_text_w, BODY_SM, 18.0)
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

fn render_rich_block_list(ui: &mut Ui<'_>, blocks: &[RichBlock], content_w: f32, t: Theme) {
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
                render_native_table(ui, table, content_w, t);
            }
        }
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
}
