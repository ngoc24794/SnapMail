use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use cpui::Waker;
use snapmail_core::{
    Account, AccountSettings, AppCommand, AppEvent, ConnectionTestResult, IncomingProvider,
    MailError, MessageDetail, MessageFilter, MessageHeader, OutgoingMessage, TlsMode, FOLDER_INBOX,
};
use snapmail_mime::{
    extract_inline_images, parse_raw_email, prepare_sanitized_html_for_browser,
    render_message_to_rich_blocks, sanitize_html, split_quoted_reply_history, RichBlock,
};
use snapmail_pop3::{Pop3Client, Pop3Config, Pop3Security, Pop3TlsBackend, DEFAULT_POP3S_PORT};
use snapmail_smtp::{SmtpClient, SmtpConfig, SmtpSecurity, SmtpTlsBackend};
use snapmail_storage::{
    compute_sha256_hex, load_keyring_password_for_account, parse_email_addresses,
    store_keyring_password_for_account, sync_account, MailStore,
};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

#[derive(Debug, Clone)]
pub struct DecodedInlineImage {
    pub cid: String,
    pub label: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct LoadedMessagePayload {
    pub detail: MessageDetail,
    pub primary_blocks: Vec<RichBlock>,
    pub quoted_blocks: Vec<RichBlock>,
    pub inline_images: Vec<DecodedInlineImage>,
}

pub enum WorkerEvent {
    App(AppEvent),
    MessageLoaded(LoadedMessagePayload),
    MessagePrefetched(LoadedMessagePayload),
}

pub struct WorkerHandle {
    cmd_tx: UnboundedSender<AppCommand>,
    event_rx: UnboundedReceiver<WorkerEvent>,
}

impl WorkerHandle {
    pub fn spawn(waker: Waker) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();

        std::thread::Builder::new()
            .name("snapmail-worker".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                rt.block_on(run_worker(cmd_rx, event_tx, waker));
            })
            .expect("spawn worker thread");

        Self { cmd_tx, event_rx }
    }

    pub fn send(&self, cmd: AppCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain_events(&mut self) -> Vec<WorkerEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            events.push(ev);
        }
        events
    }
}

pub fn load_startup_account_info() -> Option<Account> {
    let data_dir = resolve_data_dir();
    let db_path = data_dir.join("snapmail.db");
    if let Some(snapshot) = MailStore::read_startup_snapshot(&db_path) {
        if let Some(acc) = snapshot.active_account {
            if acc.email != "demo@snapmail.local" {
                return Some(acc);
            }
            if let Some(env_acc) = env_bootstrap_account() {
                return Some(env_acc);
            }
            return Some(acc);
        }
    }

    env_bootstrap_account()
}

fn env_bootstrap_account() -> Option<Account> {
    let user = env::var("SNAPMAIL_USER").ok()?;
    let user = user.trim();
    if user.is_empty() {
        return None;
    }
    let host = env::var("SNAPMAIL_HOST").unwrap_or_default();
    let port = env::var("SNAPMAIL_PORT")
        .ok()
        .and_then(|p| p.trim().parse::<u16>().ok())
        .unwrap_or(DEFAULT_POP3S_PORT);
    let sec_env = env::var("SNAPMAIL_SECURITY").ok();
    let security =
        Pop3Security::infer(port, sec_env.as_deref()).unwrap_or(Pop3Security::ImplicitTls);
    let protocol = match security {
        Pop3Security::StartTls => "pop3-stls",
        Pop3Security::ImplicitTls => "pop3s",
    };
    Some(Account {
        id: String::new(),
        email: user.to_string(),
        display_name: None,
        host: host.trim().to_string(),
        port,
        username: user.to_string(),
        protocol: protocol.to_string(),
    })
}

fn resolve_data_dir() -> PathBuf {
    if let Ok(custom) = env::var("SNAPMAIL_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = env::var("LOCALAPPDATA") {
            let trimmed = local.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("SnapMail");
            }
        }
        if let Ok(profile) = env::var("USERPROFILE") {
            let trimmed = profile.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join("AppData")
                    .join("Local")
                    .join("SnapMail");
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join("Library")
                    .join("Application Support")
                    .join("SnapMail");
            }
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(xdg) = env::var("XDG_DATA_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("SnapMail");
            }
        }
        if let Ok(home) = env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join(".local")
                    .join("share")
                    .join("SnapMail");
            }
        }
    }

    PathBuf::from("data")
}

fn emit(tx: &UnboundedSender<WorkerEvent>, waker: &Waker, ev: AppEvent) {
    let _ = tx.send(WorkerEvent::App(ev));
    waker.wake();
}

fn emit_worker(tx: &UnboundedSender<WorkerEvent>, waker: &Waker, ev: WorkerEvent) {
    let _ = tx.send(ev);
    waker.wake();
}

pub(crate) fn coalesce_select_command(
    initial_id: String,
    cmd_rx: &mut UnboundedReceiver<AppCommand>,
    deferred: &mut VecDeque<AppCommand>,
) -> String {
    let mut latest = initial_id;
    while let Ok(next_cmd) = cmd_rx.try_recv() {
        match next_cmd {
            AppCommand::SelectMessage(newer_id) => latest = newer_id,
            other => deferred.push_back(other),
        }
    }
    latest
}

enum InternalEvent {
    SyncDone {
        result: Result<Vec<MessageHeader>, MailError>,
    },
    SendDone {
        draft_id: Option<String>,
        message: OutgoingMessage,
        result: Result<(String, Vec<u8>), MailError>,
    },
    TestDone(ConnectionTestResult),
}

fn emit_app_settings(
    store: &MailStore,
    data_dir: &Path,
    tx: &UnboundedSender<WorkerEvent>,
    waker: &Waker,
) {
    let mut settings: HashMap<String, String> = store.list_app_settings().unwrap_or_default();
    let abs_dir = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    settings.insert("data_dir".to_string(), abs_dir.to_string_lossy().to_string());
    emit(tx, waker, AppEvent::AppSettingsLoaded(settings));
}

async fn run_worker(
    mut cmd_rx: UnboundedReceiver<AppCommand>,
    event_tx: UnboundedSender<WorkerEvent>,
    waker: Waker,
) {
    prune_stale_temp_files();
    let data_dir = resolve_data_dir();
    if let Err(e) = fs::create_dir_all(&data_dir) {
        emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
        return;
    }
    let db_path = data_dir.join("snapmail.db");
    let blobs_dir = data_dir.join("blobs");

    let store = match MailStore::open(&db_path, &blobs_dir) {
        Ok(s) => s,
        Err(e) => {
            emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
            return;
        }
    };

    let mut active_account = match ensure_initial_account(&store) {
        Ok(acc) => acc,
        Err(e) => {
            emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
            return;
        }
    };

    emit_app_settings(&store, &data_dir, &event_tx, &waker);
    if let Ok(settings) = store.get_account_settings(&active_account.id) {
        emit(&event_tx, &waker, AppEvent::AccountSettingsLoaded(settings));
    }
    if let Ok(folders) = store.list_folders_with_counts(Some(&active_account.id)) {
        emit(&event_tx, &waker, AppEvent::FoldersLoaded(folders));
    }
    if let Ok(labels) = store.list_labels_with_counts(Some(&active_account.id)) {
        emit(&event_tx, &waker, AppEvent::LabelsLoaded(labels));
    }
    if let Ok(rules) = store.list_rules() {
        emit(&event_tx, &waker, AppEvent::RulesLoaded(rules));
    }
    if let Ok(drafts) = store.list_drafts(Some(&active_account.id)) {
        emit(&event_tx, &waker, AppEvent::DraftsLoaded(drafts));
    }
    if let Ok(signatures) = store.list_signatures(Some(&active_account.id)) {
        emit(&event_tx, &waker, AppEvent::SignaturesLoaded(signatures));
    }
    if let Ok(contacts) = store.list_contacts(None) {
        emit(&event_tx, &waker, AppEvent::ContactsLoaded(contacts));
    }

    let mut current_filter = MessageFilter {
        account_id: Some(active_account.id.clone()),
        folder: Some(FOLDER_INBOX.to_string()),
        ..Default::default()
    };
    let mut prefetch_queue: VecDeque<String> = VecDeque::new();
    if let Ok(messages) = store.list_messages(&current_filter) {
        for m in messages.iter().skip(1).take(32) {
            prefetch_queue.push_back(m.id.clone());
        }
        let first_id = messages.first().map(|m| m.id.clone());
        emit(&event_tx, &waker, AppEvent::MessagesLoaded(messages));
        if let Some(id) = first_id {
            if let Ok(payload) = load_message_payload(&store, &id, false) {
                emit_worker(&event_tx, &waker, WorkerEvent::MessageLoaded(payload));
            }
        }
    }

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel::<InternalEvent>();
    let mut is_syncing = false;
    let mut deferred: VecDeque<AppCommand> = VecDeque::new();
    loop {
        if let Ok(ev) = internal_rx.try_recv() {
            handle_internal_event(
                ev,
                &store,
                &event_tx,
                &waker,
                &current_filter,
                &active_account.id,
                &mut prefetch_queue,
                &mut is_syncing,
            );
            continue;
        }

        let cmd = if let Some(c) = deferred.pop_front() {
            c
        } else if let Ok(c) = cmd_rx.try_recv() {
            c
        } else if let Some(pid) = prefetch_queue.pop_front() {
            if let Ok(payload) = load_message_payload(&store, &pid, false) {
                emit_worker(&event_tx, &waker, WorkerEvent::MessagePrefetched(payload));
            }
            tokio::task::yield_now().await;
            continue;
        } else {
            tokio::select! {
                maybe_ev = internal_rx.recv() => {
                    if let Some(ev) = maybe_ev {
                        handle_internal_event(
                            ev,
                            &store,
                            &event_tx,
                            &waker,
                            &current_filter,
                            &active_account.id,
                            &mut prefetch_queue,
                            &mut is_syncing,
                        );
                    }
                    continue;
                }
                maybe_cmd = cmd_rx.recv() => {
                    match maybe_cmd {
                        Some(c) => c,
                        None => break,
                    }
                }
            }
        };

        match cmd {
            AppCommand::LoadMessages => {
                emit_messages_and_counts(&store, &event_tx, &waker, &current_filter, &active_account.id);
            }
            AppCommand::SetFilter(mut filter) => {
                if filter.account_id.is_none() {
                    filter.account_id = Some(active_account.id.clone());
                }
                current_filter = filter;
                emit_messages_and_counts(&store, &event_tx, &waker, &current_filter, &active_account.id);
            }
            AppCommand::SearchMessages(query) => {
                current_filter.query = if query.trim().is_empty() {
                    None
                } else {
                    Some(query)
                };
                match store.list_messages(&current_filter) {
                    Ok(msgs) => emit(&event_tx, &waker, AppEvent::MessagesLoaded(msgs)),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::SelectMessage(id) => {
                let latest_id = coalesce_select_command(id, &mut cmd_rx, &mut deferred);
                match load_message_payload(&store, &latest_id, true) {
                    Ok(payload) => {
                        emit_worker(&event_tx, &waker, WorkerEvent::MessageLoaded(payload));
                        if let Ok(folders) = store.list_folders_with_counts(Some(&active_account.id)) {
                            emit(&event_tx, &waker, AppEvent::FoldersLoaded(folders));
                        }
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::OpenHtmlInBrowser(id) => {
                if let Err(e) = open_message_html(&store, &id) {
                    emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
                }
            }
            AppCommand::SyncAccount => {
                if is_syncing {
                    continue;
                }
                is_syncing = true;
                emit(&event_tx, &waker, AppEvent::SyncStarted);
                let db_path_c = db_path.clone();
                let blobs_dir_c = blobs_dir.clone();
                let acc_c = active_account.clone();
                let tx_c = internal_tx.clone();
                let handle = tokio::runtime::Handle::current();
                tokio::task::spawn_blocking(move || {
                    let result = match MailStore::open(&db_path_c, &blobs_dir_c) {
                        Ok(task_store) => handle.block_on(run_pop3_sync(&task_store, &acc_c)),
                        Err(e) => Err(e),
                    };
                    let _ = tx_c.send(InternalEvent::SyncDone { result });
                });
            }
            AppCommand::SaveDraft(mut draft) => {
                if draft.account_id.trim().is_empty() {
                    draft.account_id = active_account.id.clone();
                }
                match store.upsert_draft(&draft) {
                    Ok(saved) => {
                        emit(&event_tx, &waker, AppEvent::DraftSaved(saved));
                        if let Ok(folders) = store.list_folders_with_counts(Some(&active_account.id))
                        {
                            emit(&event_tx, &waker, AppEvent::FoldersLoaded(folders));
                        }
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::DiscardDraft(id) => match store.delete_draft(&id) {
                Ok(()) => {
                    emit(&event_tx, &waker, AppEvent::DraftDiscarded(id));
                    if let Ok(folders) = store.list_folders_with_counts(Some(&active_account.id)) {
                        emit(&event_tx, &waker, AppEvent::FoldersLoaded(folders));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SendMessage { draft_id, mut message } => {
                emit(&event_tx, &waker, AppEvent::SendStarted);
                if active_account.host == "offline.local" {
                    emit(
                        &event_tx,
                        &waker,
                        AppEvent::Error(
                            "Offline demo account active. Configure Account Settings or set SNAPMAIL_HOST, SNAPMAIL_USER, SNAPMAIL_PASS to send via SMTP."
                                .to_string(),
                        ),
                    );
                } else {
                    assemble_rich_signature_for_send(&store, &mut message);
                    match store
                        .get_account_settings(&active_account.id)
                        .and_then(|settings| {
                            let pass = resolve_smtp_password(&settings).ok_or_else(|| {
                                MailError::Auth(format!(
                                    "no SMTP password in keyring for {}",
                                    settings.email
                                ))
                            })?;
                            build_smtp_config_from_settings(&settings, pass)
                        }) {
                        Ok(cfg) => {
                            let msg_c = message.clone();
                            let tx_c = internal_tx.clone();
                            tokio::spawn(async move {
                                let mut client = SmtpClient::new(cfg);
                                let result = client.send_message_returning_raw(&msg_c).await;
                                let _ = tx_c.send(InternalEvent::SendDone {
                                    draft_id,
                                    message: msg_c,
                                    result,
                                });
                            });
                        }
                        Err(e) => {
                            emit(&event_tx, &waker, AppEvent::Error(format!("Send failed: {e}")));
                        }
                    }
                }
            }
            AppCommand::LoadAccountSettings => match store.get_account_settings(&active_account.id) {
                Ok(settings) => emit(&event_tx, &waker, AppEvent::AccountSettingsLoaded(settings)),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SaveAccountSettings {
                mut settings,
                pop3_password,
                smtp_password,
            } => {
                if settings.id.trim().is_empty() {
                    settings.id = active_account.id.clone();
                }
                match store.save_account_settings(&settings) {
                    Ok(saved) => {
                        let mut keyring_err: Option<MailError> = None;
                        if let Some(pass) = pop3_password.as_deref().filter(|p| !p.is_empty()) {
                            if let Err(e) =
                                store_keyring_password_for_account(&saved.id, "pop3", pass)
                            {
                                keyring_err = Some(e);
                            }
                        }
                        if keyring_err.is_none() {
                            if let Some(pass) = smtp_password.as_deref().filter(|p| !p.is_empty()) {
                                if let Err(e) =
                                    store_keyring_password_for_account(&saved.id, "smtp", pass)
                                {
                                    keyring_err = Some(e);
                                }
                            }
                        }
                        let _ = store.set_app_setting("active_account_id", &saved.id);
                        if let Ok(accounts) = store.list_accounts() {
                            if let Some(acc) = accounts.into_iter().find(|a| a.id == saved.id) {
                                active_account = acc;
                            }
                        }
                        if let Some(err) = keyring_err {
                            emit(&event_tx, &waker, AppEvent::AccountSettingsLoaded(saved));
                            emit(&event_tx, &waker, AppEvent::Error(err.to_string()));
                        } else {
                            emit(&event_tx, &waker, AppEvent::AccountSettingsSaved(saved));
                        }
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::TestAccountConnection {
                settings,
                pop3_password,
                smtp_password,
            } => {
                let tx_c = internal_tx.clone();
                tokio::spawn(async move {
                    let res = test_account_connection(
                        &settings,
                        pop3_password.as_deref(),
                        smtp_password.as_deref(),
                    )
                    .await;
                    let _ = tx_c.send(InternalEvent::TestDone(res));
                });
            }
            AppCommand::LoadFolders => {
                match store.list_folders_with_counts(Some(&active_account.id)) {
                    Ok(folders) => emit(&event_tx, &waker, AppEvent::FoldersLoaded(folders)),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::CreateFolder(name) => match store.create_folder(&name) {
                Ok(_) => {
                    if let Ok(folders) = store.list_folders_with_counts(Some(&active_account.id)) {
                        emit(&event_tx, &waker, AppEvent::FoldersLoaded(folders));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::RenameFolder { id, name } => match store.rename_folder(&id, &name) {
                Ok(()) => {
                    if let Ok(folders) = store.list_folders_with_counts(Some(&active_account.id)) {
                        emit(&event_tx, &waker, AppEvent::FoldersLoaded(folders));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::DeleteFolder(id) => match store.delete_folder(&id) {
                Ok(()) => {
                    if current_filter.folder.as_deref() == Some(id.as_str()) {
                        current_filter.folder = Some(FOLDER_INBOX.to_string());
                    }
                    emit_messages_and_counts(
                        &store,
                        &event_tx,
                        &waker,
                        &current_filter,
                        &active_account.id,
                    );
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::LoadLabels => {
                match store.list_labels_with_counts(Some(&active_account.id)) {
                    Ok(labels) => emit(&event_tx, &waker, AppEvent::LabelsLoaded(labels)),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::CreateLabel { name, color_hex } => {
                match store.create_label(&name, &color_hex) {
                    Ok(_) => {
                        if let Ok(labels) = store.list_labels_with_counts(Some(&active_account.id))
                        {
                            emit(&event_tx, &waker, AppEvent::LabelsLoaded(labels));
                        }
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::UpdateLabel {
                id,
                name,
                color_hex,
            } => match store.update_label(&id, &name, &color_hex) {
                Ok(()) => {
                    if let Ok(labels) = store.list_labels_with_counts(Some(&active_account.id)) {
                        emit(&event_tx, &waker, AppEvent::LabelsLoaded(labels));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::DeleteLabel(id) => match store.delete_label(&id) {
                Ok(()) => {
                    if current_filter.label_id.as_deref() == Some(id.as_str()) {
                        current_filter.label_id = None;
                    }
                    emit_messages_and_counts(
                        &store,
                        &event_tx,
                        &waker,
                        &current_filter,
                        &active_account.id,
                    );
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SetRead {
                message_id,
                is_read,
            } => match store.mark_read(&message_id, is_read) {
                Ok(()) => emit_messages_and_counts(
                    &store,
                    &event_tx,
                    &waker,
                    &current_filter,
                    &active_account.id,
                ),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SetStarred {
                message_id,
                is_starred,
            } => match store.set_starred(&message_id, is_starred) {
                Ok(()) => emit_messages_and_counts(
                    &store,
                    &event_tx,
                    &waker,
                    &current_filter,
                    &active_account.id,
                ),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::MoveToFolder { message_id, folder } => {
                match store.move_to_folder(&message_id, &folder) {
                    Ok(()) => emit_messages_and_counts(
                        &store,
                        &event_tx,
                        &waker,
                        &current_filter,
                        &active_account.id,
                    ),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::SetMessageLabels {
                message_id,
                label_ids,
            } => match store.set_message_labels(&message_id, &label_ids) {
                Ok(()) => emit_messages_and_counts(
                    &store,
                    &event_tx,
                    &waker,
                    &current_filter,
                    &active_account.id,
                ),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::EmptyTrash => match store.empty_trash(Some(&active_account.id)) {
                Ok(deleted) => {
                    emit(&event_tx, &waker, AppEvent::TrashEmptied(deleted));
                    emit_messages_and_counts(
                        &store,
                        &event_tx,
                        &waker,
                        &current_filter,
                        &active_account.id,
                    );
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::DeletePermanently(id) => match store.delete_message_permanently(&id) {
                Ok(()) => {
                    emit(&event_tx, &waker, AppEvent::MessageDeleted(id));
                    emit_messages_and_counts(
                        &store,
                        &event_tx,
                        &waker,
                        &current_filter,
                        &active_account.id,
                    );
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::LoadRules => match store.list_rules() {
                Ok(rules) => emit(&event_tx, &waker, AppEvent::RulesLoaded(rules)),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SaveRule(rule) => match store.save_rule(&rule) {
                Ok(saved_rule) => {
                    emit(&event_tx, &waker, AppEvent::RuleSaved(saved_rule));
                    if let Ok(rules) = store.list_rules() {
                        emit(&event_tx, &waker, AppEvent::RulesLoaded(rules));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::DeleteRule(id) => match store.delete_rule(&id) {
                Ok(()) => {
                    if let Ok(rules) = store.list_rules() {
                        emit(&event_tx, &waker, AppEvent::RulesLoaded(rules));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::RunRulesOnFolder(folder) => match store.run_rules_on_folder(&active_account.id, &folder) {
                Ok(modified_count) => {
                    emit(
                        &event_tx,
                        &waker,
                        AppEvent::RulesRunFinished {
                            folder,
                            modified_count,
                        },
                    );
                    emit_messages_and_counts(
                        &store,
                        &event_tx,
                        &waker,
                        &current_filter,
                        &active_account.id,
                    );
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::PreviewRuleMatches(rule) => {
                match store.preview_rule_matches(&active_account.id, &rule, 5) {
                    Ok((total_count, samples)) => emit(
                        &event_tx,
                        &waker,
                        AppEvent::RuleMatchesPreview {
                            total_count,
                            samples,
                        },
                    ),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::RunSingleRule { rule_id } => {
                match store.run_single_rule(&active_account.id, &rule_id) {
                    Ok(modified_count) => {
                        emit(
                            &event_tx,
                            &waker,
                            AppEvent::RulesRunFinished {
                                folder: "all".to_string(),
                                modified_count,
                            },
                        );
                        emit_messages_and_counts(
                            &store,
                            &event_tx,
                            &waker,
                            &current_filter,
                            &active_account.id,
                        );
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::SaveAttachment {
                message_id,
                attachment_index,
                dest_path,
            } => match store.extract_message_attachment(&message_id, attachment_index) {
                Ok(att) => match fs::write(&dest_path, &att.bytes) {
                    Ok(()) => emit(
                        &event_tx,
                        &waker,
                        AppEvent::AttachmentSaved {
                            filename: att.filename,
                            path: dest_path.to_string_lossy().to_string(),
                        },
                    ),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                },
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::OpenAttachment {
                message_id,
                attachment_index,
            } => match store.extract_message_attachment(&message_id, attachment_index) {
                Ok(att) => {
                    let dir = env::temp_dir().join("snapmail-attachments").join(&message_id);
                    if let Err(e) = fs::create_dir_all(&dir) {
                        emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
                        continue;
                    }
                    let safe_name = sanitize_attachment_filename(&att.filename);
                    let dest_path = dir.join(safe_name);
                    if let Err(e) = fs::write(&dest_path, &att.bytes) {
                        emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
                        continue;
                    }
                    if let Err(e) = open_path_in_os(&dest_path) {
                        emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
                        continue;
                    }
                    emit(
                        &event_tx,
                        &waker,
                        AppEvent::AttachmentOpened {
                            filename: att.filename,
                            path: dest_path.to_string_lossy().to_string(),
                        },
                    );
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SaveAppSetting { key, value } => {
                let k = key.trim();
                if !k.is_empty() && k != "data_dir" {
                    if let Err(e) = store.set_app_setting(k, &value) {
                        emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
                    } else {
                        emit_app_settings(&store, &data_dir, &event_tx, &waker);
                    }
                }
            }
            AppCommand::ReorderRules(ordered_ids) => match store.reorder_rules(&ordered_ids) {
                Ok(()) => {
                    if let Ok(rules) = store.list_rules() {
                        emit(&event_tx, &waker, AppEvent::RulesLoaded(rules));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::LoadSignatures => match store.list_signatures(Some(&active_account.id)) {
                Ok(sigs) => emit(&event_tx, &waker, AppEvent::SignaturesLoaded(sigs)),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SaveSignature(mut sig) => {
                if sig.account_id.trim().is_empty() {
                    sig.account_id = active_account.id.clone();
                }
                if let Err(err_msg) = persist_signature_image(&data_dir, &mut sig) {
                    emit(&event_tx, &waker, AppEvent::Error(err_msg));
                    continue;
                }
                match store.upsert_signature(&sig) {
                    Ok(saved) => {
                        emit(&event_tx, &waker, AppEvent::SignatureSaved(saved));
                        if let Ok(sigs) = store.list_signatures(Some(&active_account.id)) {
                            emit(&event_tx, &waker, AppEvent::SignaturesLoaded(sigs));
                        }
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::DeleteSignature(id) => match store.delete_signature(&id) {
                Ok(()) => {
                    remove_signature_images(&data_dir.join("signatures"), &id);
                    if let Ok(sigs) = store.list_signatures(Some(&active_account.id)) {
                        emit(&event_tx, &waker, AppEvent::SignaturesLoaded(sigs));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::LoadContacts { query } => match store.list_contacts(query.as_deref()) {
                Ok(contacts) => emit(&event_tx, &waker, AppEvent::ContactsLoaded(contacts)),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SaveContact(contact) => match store.upsert_contact(&contact) {
                Ok(saved) => {
                    emit(&event_tx, &waker, AppEvent::ContactSaved(saved));
                    if let Ok(contacts) = store.list_contacts(None) {
                        emit(&event_tx, &waker, AppEvent::ContactsLoaded(contacts));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::DeleteContact(id) => match store.delete_contact(&id) {
                Ok(()) => {
                    if let Ok(contacts) = store.list_contacts(None) {
                        emit(&event_tx, &waker, AppEvent::ContactsLoaded(contacts));
                    }
                }
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::HarvestContactsFromMessages => {
                match store.harvest_contacts_from_messages(Some(&active_account.id)) {
                    Ok(added) => {
                        emit(&event_tx, &waker, AppEvent::ContactsHarvested(added));
                        if let Ok(contacts) = store.list_contacts(None) {
                            emit(&event_tx, &waker, AppEvent::ContactsLoaded(contacts));
                        }
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_internal_event(
    ev: InternalEvent,
    store: &MailStore,
    event_tx: &UnboundedSender<WorkerEvent>,
    waker: &Waker,
    current_filter: &MessageFilter,
    active_account_id: &str,
    prefetch_queue: &mut VecDeque<String>,
    is_syncing: &mut bool,
) {
    match ev {
        InternalEvent::SyncDone { result } => {
            *is_syncing = false;
            match result {
                Ok(new_msgs) => {
                    let count = new_msgs.len();
                    for msg in new_msgs.iter().take(32) {
                        prefetch_queue.push_back(msg.id.clone());
                    }
                    for msg in new_msgs {
                        emit(event_tx, waker, AppEvent::NewMessage(msg));
                    }
                    if count > 0 {
                        if let Ok(added) =
                            store.harvest_contacts_from_messages(Some(active_account_id))
                        {
                            if added > 0 {
                                if let Ok(contacts) = store.list_contacts(None) {
                                    emit(event_tx, waker, AppEvent::ContactsLoaded(contacts));
                                }
                            }
                        }
                    }
                    emit(event_tx, waker, AppEvent::SyncFinished(count));
                    emit_messages_and_counts(store, event_tx, waker, current_filter, active_account_id);
                }
                Err(e) => {
                    emit_messages_and_counts(store, event_tx, waker, current_filter, active_account_id);
                    emit(event_tx, waker, AppEvent::SyncError(e.to_string()));
                }
            }
        }
        InternalEvent::SendDone {
            draft_id,
            message,
            result,
        } => match result {
            Ok((msg_id_header, raw_eml)) => {
                if let Err(e) = store.save_sent_message(
                    active_account_id,
                    &raw_eml,
                    &message,
                    &msg_id_header,
                ) {
                    emit(
                        event_tx,
                        waker,
                        AppEvent::Error(format!(
                            "Sent over SMTP, but failed to save local copy: {e}"
                        )),
                    );
                }
                if let Some(id) = draft_id {
                    let _ = store.delete_draft(&id);
                    emit(event_tx, waker, AppEvent::DraftDiscarded(id));
                }
                for addr_str in message
                    .to
                    .iter()
                    .chain(message.cc.iter())
                    .chain(message.bcc.iter())
                {
                    for (name, email) in parse_email_addresses(addr_str) {
                        let _ = store.touch_or_insert_contact(&name, &email, true);
                    }
                }
                if let Ok(contacts) = store.list_contacts(None) {
                    emit(event_tx, waker, AppEvent::ContactsLoaded(contacts));
                }
                emit(
                    event_tx,
                    waker,
                    AppEvent::SendFinished(format!("Sent to {}", message.to.join(", "))),
                );
                emit_messages_and_counts(store, event_tx, waker, current_filter, active_account_id);
            }
            Err(e) => {
                emit(event_tx, waker, AppEvent::Error(format!("Send failed: {e}")));
            }
        },
        InternalEvent::TestDone(res) => {
            emit(event_tx, waker, AppEvent::ConnectionTestFinished(res));
        }
    }
}

fn emit_messages_and_counts(
    store: &MailStore,
    event_tx: &UnboundedSender<WorkerEvent>,
    waker: &Waker,
    filter: &MessageFilter,
    account_id: &str,
) {
    match store.list_messages(filter) {
        Ok(msgs) => emit(event_tx, waker, AppEvent::MessagesLoaded(msgs)),
        Err(e) => emit(event_tx, waker, AppEvent::Error(e.to_string())),
    }
    if let Ok(folders) = store.list_folders_with_counts(Some(account_id)) {
        emit(event_tx, waker, AppEvent::FoldersLoaded(folders));
    }
    if let Ok(labels) = store.list_labels_with_counts(Some(account_id)) {
        emit(event_tx, waker, AppEvent::LabelsLoaded(labels));
    }
}

fn env_insecure_tls() -> bool {
    env::var("SNAPMAIL_TLS_INSECURE")
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn env_non_empty(keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Ok(val) = env::var(key) {
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    None
}

fn resolve_pop3_password(settings: &AccountSettings) -> Option<String> {
    load_keyring_password_for_account(&settings.id, Some(&settings.email), "pop3")
        .or_else(|| env_non_empty(&["SNAPMAIL_POP3_PASS", "SNAPMAIL_PASS"]))
}

fn resolve_smtp_password(settings: &AccountSettings) -> Option<String> {
    load_keyring_password_for_account(&settings.id, Some(&settings.email), "smtp")
        .or_else(|| env_non_empty(&["SNAPMAIL_SMTP_PASS", "SNAPMAIL_PASS"]))
}

fn build_pop3_config_from_settings(
    settings: &AccountSettings,
    password: String,
) -> Result<Pop3Config, MailError> {
    let (security, tls_backend) = match settings.pop3_tls {
        TlsMode::ImplicitTls => (Pop3Security::ImplicitTls, Pop3TlsBackend::Auto),
        TlsMode::StartTls => (Pop3Security::StartTls, Pop3TlsBackend::Auto),
        TlsMode::LegacyTls => (
            Pop3Security::infer(settings.pop3_port, None).unwrap_or(Pop3Security::ImplicitTls),
            Pop3TlsBackend::NativeTls,
        ),
    };
    let accept_invalid = settings.allow_insecure_tls || env_insecure_tls();

    let user = if settings.username.trim().is_empty() {
        &settings.email
    } else {
        &settings.username
    };

    Ok(Pop3Config::new(&settings.pop3_host, user, password)
        .with_port(settings.pop3_port)
        .with_security(security)
        .with_tls_backend(tls_backend)
        .with_accept_invalid_certs(accept_invalid))
}

fn build_smtp_config_from_settings(
    settings: &AccountSettings,
    password: String,
) -> Result<SmtpConfig, MailError> {
    let host = if settings.smtp_host.trim().is_empty() {
        settings.pop3_host.clone()
    } else {
        settings.smtp_host.clone()
    };

    let port = settings.smtp_port;
    let (security, tls_backend) = match settings.smtp_tls {
        TlsMode::ImplicitTls => (SmtpSecurity::ImplicitTls, SmtpTlsBackend::Auto),
        TlsMode::StartTls => (SmtpSecurity::StartTls, SmtpTlsBackend::Auto),
        TlsMode::LegacyTls => (
            SmtpSecurity::infer(port, None).unwrap_or(SmtpSecurity::StartTls),
            SmtpTlsBackend::NativeTls,
        ),
    };
    let accept_invalid = settings.allow_insecure_tls || env_insecure_tls();

    let user = if settings.username.trim().is_empty() {
        settings.email.clone()
    } else {
        settings.username.clone()
    };

    Ok(SmtpConfig::new(host, user, password)
        .with_port(port)
        .with_security(security)
        .with_tls_backend(tls_backend)
        .with_accept_invalid_certs(accept_invalid))
}

async fn test_account_connection(
    settings: &AccountSettings,
    pop3_password: Option<&str>,
    smtp_password: Option<&str>,
) -> ConnectionTestResult {
    let pop3_pass = pop3_password
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .or_else(|| resolve_pop3_password(settings));

    let (pop3_ok, pop3_message) = match pop3_pass {
        None => (
            false,
            format!("No POP3 password provided or stored for {}", settings.email),
        ),
        Some(pass) => match build_pop3_config_from_settings(settings, pass) {
            Ok(cfg) => match snapmail_pop3::test_connection(&cfg).await {
                Ok(msg) => (true, msg),
                Err(e) => (false, e.to_string()),
            },
            Err(e) => (false, e.to_string()),
        },
    };

    let smtp_pass = smtp_password
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .or_else(|| resolve_smtp_password(settings))
        .or_else(|| {
            pop3_password
                .filter(|p| !p.is_empty())
                .map(str::to_string)
        });

    let (smtp_ok, smtp_message) = match smtp_pass {
        None => (
            false,
            format!("No SMTP password provided or stored for {}", settings.email),
        ),
        Some(pass) => match build_smtp_config_from_settings(settings, pass) {
            Ok(cfg) => match snapmail_smtp::test_connection(&cfg).await {
                Ok(msg) => (true, msg),
                Err(e) => (false, e.to_string()),
            },
            Err(e) => (false, e.to_string()),
        },
    };

    ConnectionTestResult {
        pop3_ok,
        pop3_message,
        smtp_ok,
        smtp_message,
    }
}

fn select_active_account(store: &MailStore) -> Result<Option<Account>, MailError> {
    let accounts = store.list_accounts()?;
    if accounts.is_empty() {
        return Ok(None);
    }
    if let Ok(Some(active_id)) = store.get_app_setting("active_account_id") {
        if let Some(found) = accounts.iter().find(|a| a.id == active_id) {
            return Ok(Some(found.clone()));
        }
    }
    if let Some(non_demo) = accounts.iter().find(|a| a.email != "demo@snapmail.local") {
        return Ok(Some(non_demo.clone()));
    }
    Ok(accounts.into_iter().next())
}

fn ensure_initial_account(store: &MailStore) -> Result<Account, MailError> {
    if let Some(existing) = select_active_account(store)? {
        if existing.email != "demo@snapmail.local" {
            return Ok(existing);
        }
        if let (Ok(host), Ok(user)) = (env::var("SNAPMAIL_HOST"), env::var("SNAPMAIL_USER")) {
            if !host.trim().is_empty() && !user.trim().is_empty() {
                let port = env::var("SNAPMAIL_PORT")
                    .ok()
                    .and_then(|p| p.trim().parse::<u16>().ok())
                    .unwrap_or(DEFAULT_POP3S_PORT);
                let sec_env = env::var("SNAPMAIL_SECURITY").ok();
                let security = Pop3Security::infer(port, sec_env.as_deref())?;
                let protocol = match security {
                    Pop3Security::StartTls => "pop3-stls",
                    Pop3Security::ImplicitTls => "pop3s",
                };
                let acc = store.upsert_account(user.trim(), protocol, host.trim(), port)?;
                let _ = store.set_app_setting("active_account_id", &acc.id);
                return Ok(acc);
            }
        }
        return Ok(existing);
    }

    if let (Ok(host), Ok(user)) = (env::var("SNAPMAIL_HOST"), env::var("SNAPMAIL_USER")) {
        if !host.trim().is_empty() && !user.trim().is_empty() {
            let port = env::var("SNAPMAIL_PORT")
                .ok()
                .and_then(|p| p.trim().parse::<u16>().ok())
                .unwrap_or(DEFAULT_POP3S_PORT);
            let sec_env = env::var("SNAPMAIL_SECURITY").ok();
            let security = Pop3Security::infer(port, sec_env.as_deref())?;
            let protocol = match security {
                Pop3Security::StartTls => "pop3-stls",
                Pop3Security::ImplicitTls => "pop3s",
            };
            let acc = store.upsert_account(user.trim(), protocol, host.trim(), port)?;
            let _ = store.set_app_setting("active_account_id", &acc.id);
            return Ok(acc);
        }
    }

    let demo = store.upsert_account("demo@snapmail.local", "pop3s", "offline.local", 995)?;
    seed_demo_messages(store, &demo.id)?;
    let _ = store.set_app_setting("active_account_id", &demo.id);
    Ok(demo)
}

async fn run_pop3_sync(
    store: &MailStore,
    account: &Account,
) -> Result<Vec<MessageHeader>, MailError> {
    if account.host == "offline.local" {
        return Err(MailError::Connection(
            "Offline demo account active. Configure Account Settings or set SNAPMAIL_HOST, SNAPMAIL_USER, SNAPMAIL_PASS to sync live POP3S.".into(),
        ));
    }

    let settings = store.get_account_settings(&account.id)?;
    let password = resolve_pop3_password(&settings).ok_or_else(|| {
        MailError::Auth(format!("no POP3 password in keyring for {}", settings.email))
    })?;
    let cfg = build_pop3_config_from_settings(&settings, password)?;
    let mut client = Pop3Client::new(cfg);

    client.connect().await?;
    let sync_result = sync_account(&mut client, store, &account.id).await;
    let _ = client.disconnect().await;
    sync_result
}

fn load_message_payload(
    store: &MailStore,
    message_id: &str,
    mark_as_read: bool,
) -> Result<LoadedMessagePayload, MailError> {
    let mut header = store
        .get_message_header(message_id)?
        .ok_or_else(|| MailError::Storage(format!("message not found: {message_id}")))?;
    let (plain_body, raw_blob_path): (String, String) = store
        .conn()
        .query_row(
            "SELECT plain_body, raw_blob_path FROM messages WHERE id = ?1",
            [message_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| MailError::Storage(e.to_string()))?;

    if mark_as_read && !header.is_read {
        let _ = store.mark_read(message_id, true);
        header.is_read = true;
    }

    let detail = if let Ok(raw) = store.blobs().read_raw(Path::new(&raw_blob_path)) {
        let raw_sha256 = compute_sha256_hex(&raw);
        let inline_images = decode_inline_images_from_raw(&raw);
        if let Ok(parsed) = parse_raw_email(&raw) {
            header.to_addr = parsed.to;
            let text_body = if parsed.plain_body.is_empty() {
                plain_body
            } else {
                parsed.plain_body
            };
            let blocks = render_message_to_rich_blocks(&text_body, parsed.html_body.as_deref());
            let split = split_quoted_reply_history(blocks);
            let detail = MessageDetail {
                header,
                text_body,
                html_body: parsed.html_body,
                raw_sha256,
                attachments: parsed.attachments,
            };
            return Ok(LoadedMessagePayload {
                detail,
                primary_blocks: split.primary,
                quoted_blocks: split.quoted,
                inline_images,
            });
        }
        MessageDetail {
            header,
            text_body: plain_body,
            html_body: None,
            raw_sha256,
            attachments: Vec::new(),
        }
    } else {
        MessageDetail {
            header,
            text_body: plain_body,
            html_body: None,
            raw_sha256: String::new(),
            attachments: Vec::new(),
        }
    };

    let blocks = render_message_to_rich_blocks(&detail.text_body, detail.html_body.as_deref());
    let split = split_quoted_reply_history(blocks);
    Ok(LoadedMessagePayload {
        detail,
        primary_blocks: split.primary,
        quoted_blocks: split.quoted,
        inline_images: Vec::new(),
    })
}

fn load_raw_eml_for_message(store: &MailStore, message_id: &str) -> Option<Vec<u8>> {
    let rel_path: String = store
        .conn()
        .query_row(
            "SELECT raw_blob_path FROM messages WHERE id = ?1",
            [message_id],
            |row| row.get(0),
        )
        .ok()?;
    store.blobs().read_raw(Path::new(&rel_path)).ok()
}

fn decode_inline_images_from_raw(raw: &[u8]) -> Vec<DecodedInlineImage> {
    let mut out = Vec::new();
    for img in extract_inline_images(raw) {
        if let Ok(dyn_img) = image::load_from_memory(&img.bytes) {
            let scaled = if dyn_img.width() > 560 || dyn_img.height() > 240 {
                dyn_img.thumbnail(560, 240)
            } else {
                dyn_img
            };
            let rgba_img = scaled.to_rgba8();
            let (width, height) = rgba_img.dimensions();
            if width == 0 || height == 0 || width.saturating_mul(height) > 16_777_216 {
                continue;
            }
            let label = img
                .filename
                .clone()
                .unwrap_or_else(|| img.cid.clone());
            out.push(DecodedInlineImage {
                cid: img.cid.to_ascii_lowercase(),
                label,
                width,
                height,
                rgba: rgba_img.into_raw(),
            });
        }
    }
    out
}

fn open_message_html(store: &MailStore, message_id: &str) -> Result<(), MailError> {
    let detail = store.get_message_detail(message_id)?;
    let clean = if let Some(raw_eml) = load_raw_eml_for_message(store, message_id) {
        prepare_sanitized_html_for_browser(&raw_eml)?
            .ok_or_else(|| MailError::Other("Selected message has no HTML body".into()))?
    } else {
        let Some(html) = detail.html_body else {
            return Err(MailError::Other("Selected message has no HTML body".into()));
        };
        sanitize_html(&html)
    };
    let full_doc = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title></head><body>{}</body></html>",
        detail.header.subject.replace('<', "&lt;").replace('>', "&gt;"),
        clean
    );

    let file_path = env::temp_dir().join(format!("snapmail-preview-{message_id}.html"));
    fs::write(&file_path, full_doc.as_bytes())?;
    open_path_in_os(&file_path)
}

fn sanitize_attachment_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '&' | '^' | '%' | '!' | ';'
                )
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "attachment.bin".to_string();
    }
    let stem = trimmed.split('.').next().unwrap_or("");
    let upper = stem.to_ascii_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if is_reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn is_older_than(meta: &fs::Metadata, max_age: Duration) -> bool {
    meta.modified()
        .ok()
        .and_then(|mtime| SystemTime::now().duration_since(mtime).ok())
        .map(|age| age >= max_age)
        .unwrap_or(false)
}

fn prune_stale_temp_files() {
    let temp_dir = env::temp_dir();
    let max_age = Duration::from_secs(3600);

    if let Ok(entries) = fs::read_dir(&temp_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("snapmail-preview-") && name_str.ends_with(".html") {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() && is_older_than(&meta, max_age) {
                        let _ = fs::remove_file(entry.path());
                    }
                }
            }
        }
    }

    let att_dir = temp_dir.join("snapmail-attachments");
    if let Ok(entries) = fs::read_dir(&att_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(meta) = entry.metadata() {
                if is_older_than(&meta, max_age) {
                    if meta.is_dir() {
                        let _ = fs::remove_dir_all(&path);
                    } else {
                        let _ = fs::remove_file(&path);
                    }
                }
            }
        }
    }
}

fn open_path_in_os(path: &Path) -> Result<(), MailError> {
    open::that_detached(path).map_err(|e| MailError::Other(e.to_string()))
}

fn build_demo_logo_base64() -> String {
    use std::io::Cursor;
    let img = image::RgbaImage::from_fn(64, 28, |x, y| {
        if x < 2 || x >= 62 || y < 2 || y >= 26 {
            image::Rgba([79, 70, 229, 255])
        } else if (8..20).contains(&x) && (8..20).contains(&y) {
            image::Rgba([255, 255, 255, 255])
        } else {
            image::Rgba([79, 70, 229, 255])
        }
    });
    let mut png_bytes = Vec::new();
    let _ = image::DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png);

    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(png_bytes.len().div_ceil(3) * 4);
    for chunk in png_bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((triple >> 6) & 0x3f) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(triple & 0x3f) as usize] as char } else { '=' });
    }
    out
}

fn seed_demo_messages(store: &MailStore, account_id: &str) -> Result<(), MailError> {
    let logo_b64 = build_demo_logo_base64();
    let demo_msg_1 = format!(
        concat!(
            "From: Minh Anh Nguyễn <minhanh@huongviet.vn>\r\n",
            "To: demo@snapmail.local\r\n",
            "Message-ID: <demo-thread-root@huongviet.vn>\r\n",
            "Subject: [SnapMail] Báo cáo tiến độ triển khai tuần 49\r\n",
            "Date: Thu, 10 Dec 2026 10:42:00 +0700\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"demo-bnd-1\"\r\n",
            "\r\n",
            "--demo-bnd-1\r\n",
            "Content-Type: multipart/related; boundary=\"demo-rel-1\"\r\n",
            "\r\n",
            "--demo-rel-1\r\n",
            "Content-Type: multipart/alternative; boundary=\"demo-alt-1\"\r\n",
            "\r\n",
            "--demo-alt-1\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "Kính gửi Phòng DVKH, Phòng DEV, Phòng Kỹ thuật - Hạ tầng,\r\n\r\n",
            "1. Đối với phần mềm InTest (Khối TH + THCS) (File mẫu: https://www.twibbonize.com/hvg-2027/support):\r\n",
            "- Mã tổ chức: Xã Phước Hải\r\n",
            "- Personal: 24 key\r\n",
            "- Hạn sử dụng: 31/12/2026\r\n\r\n",
            "NHÂN SỰ TẬP ĐOÀN\r\n",
            "Email: nhansu@huongviet.vn\r\n",
            "Website: https://huongviet.vn\r\n",
            "--demo-alt-1\r\n",
            "Content-Type: text/html; charset=utf-8\r\n",
            "\r\n",
            "<html><body>",
            "<p><b>Kính gửi Phòng DVKH, Phòng DEV, <b>Phòng Kỹ thuật - Hạ tầng,</b></b></p>",
            "<p><b>1. Đối với phần mềm InTest (Khối TH + THCS)</b> (File mẫu: <a href=\"https://www.twibbonize.com/hvg-2027/support\">https://www.twibbonize.com/hvg-2027/support</a>):</p>",
            "<ul>",
            "<li><p><b>Mã tổ chức:</b> Xã Phước Hải</p></li>",
            "<li><p><b>Personal:</b> 24 key</p></li>",
            "</ul>",
            "<hr>",
            "<table>",
            "<tr><th>Loại ngày công</th><th>Số ngày</th></tr>",
            "<tr><td>Ngày công thử việc</td><td><b>-</b></td></tr>",
            "<tr><td>Ngày công chính thức</td><td><b>23</b></td></tr>",
            "<tr><td>Ngày nghỉ phép năm</td><td><b>0</b></td></tr>",
            "<tr><td>Ngày nghỉ lễ</td><td><b>1</b></td></tr>",
            "</table>",
            "<p><i>Anh/Chị kiểm tra kỹ các thông tin liên quan đến ngày công thử việc, ngày công chính thức, ngày nghỉ phép năm và ngày nghỉ lễ trước khi phòng nhân sự chốt bảng lương tháng 12 năm 2026 cho toàn bộ tập đoàn.</i></p>",
            "<p><img src=\"cid:logo.png\" alt=\"Huong Viet Logo\" width=\"64\" height=\"28\"></p>",
            "<p><b>NHÂN SỰ TẬP ĐOÀN</b><br>Email: nhansu@huongviet.vn<br>Website: https://huongviet.vn</p>",
            "</body></html>\r\n",
            "--demo-alt-1--\r\n",
            "--demo-rel-1\r\n",
            "Content-Type: image/png; name=\"logo.png\"\r\n",
            "Content-ID: <logo.png>\r\n",
            "Content-Disposition: inline; filename=\"logo.png\"\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "\r\n",
            "{logo_b64}\r\n",
            "--demo-rel-1--\r\n",
            "--demo-bnd-1\r\n",
            "Content-Type: application/pdf; name=\"BaoCao_HieuNang_T49.pdf\"\r\n",
            "Content-Disposition: attachment; filename=\"BaoCao_HieuNang_T49.pdf\"\r\n",
            "\r\n",
            "%PDF-1.4 SnapMail Benchmark Report\r\n",
            "--demo-bnd-1--\r\n"
        ),
        logo_b64 = logo_b64
    );

    let samples: Vec<(&str, &str)> = vec![
        ("demo-uid-1", demo_msg_1.as_str()),
        (
            "demo-uid-1-r1",
            concat!(
                "From: Trần Quốc Bảo <baotq@partner.com.vn>\r\n",
                "To: Minh Anh Nguyễn <minhanh@huongviet.vn>, demo@snapmail.local\r\n",
                "Message-ID: <demo-thread-r1@huongviet.vn>\r\n",
                "In-Reply-To: <demo-thread-root@huongviet.vn>\r\n",
                "References: <demo-thread-root@huongviet.vn>\r\n",
                "Subject: Re: [SnapMail] Báo cáo tiến độ triển khai tuần 49\r\n",
                "Date: Thu, 10 Dec 2026 11:15:00 +0700\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: text/plain; charset=utf-8\r\n",
                "\r\n",
                "Cảm ơn Minh Anh, team mình đã xác nhận số liệu ngày công và key InTest.\r\n"
            ),
        ),
        (
            "demo-uid-1-r2",
            concat!(
                "From: Phạm Thu Hà <hapt@huongviet.vn>\r\n",
                "To: demo@snapmail.local\r\n",
                "Message-ID: <demo-thread-r2@huongviet.vn>\r\n",
                "In-Reply-To: <demo-thread-r1@huongviet.vn>\r\n",
                "References: <demo-thread-root@huongviet.vn> <demo-thread-r1@huongviet.vn>\r\n",
                "Subject: Re: Fwd: [SnapMail] Báo cáo tiến độ triển khai tuần 49\r\n",
                "Date: Thu, 10 Dec 2026 11:48:00 +0700\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: text/html; charset=utf-8\r\n",
                "\r\n",
                "<html><body>",
                "<p>Mình đã chuyển tiếp bảng tổng hợp cho bộ phận kế toán duyệt. Anh/Chị kiểm tra lại giúp mình nhé.</p>",
                "<p>On Dec 10, 2026 at 11:15 AM, Trần Quốc Bảo &lt;baotq@partner.com.vn&gt; wrote:</p>",
                "<blockquote>",
                "<p>Cảm ơn Minh Anh, team mình đã xác nhận số liệu ngày công và key InTest.</p>",
                "<blockquote><p>Kính gửi Phòng DVKH, Phòng DEV, Phòng Kỹ thuật - Hạ tầng,</p><p>Báo cáo tiến độ triển khai tuần 49.</p></blockquote>",
                "</blockquote>",
                "</body></html>\r\n"
            ),
        ),
        (
            "demo-uid-2",
            concat!(
                "From: GitHub Notifications <notifications@github.com>\r\n",
                "To: demo@snapmail.local\r\n",
                "Subject: [snapmail/core] PR #42: Implement FTS5 phrase sanitization\r\n",
                "Date: Thu, 10 Dec 2026 09:15:00 +0700\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: text/html; charset=utf-8\r\n",
                "\r\n",
                "<html><body>",
                "<h2>Pull Request #42 Merged</h2>",
                "<p><strong>@rust-builder</strong> merged commit <code>8f3a1c2</code> into <code>main</code>.</p>",
                "<ul><li>Sanitizes <code>@</code> and <code>-</code> in FTS5 MATCH queries</li>",
                "<li>Zero duplicate inserts on repeated POP3S syncs</li></ul>",
                "<p>Click <em>Open HTML in Browser</em> to view this sanitized HTML message in your default browser.</p>",
                "</body></html>\r\n"
            ),
        ),
        (
            "demo-uid-3",
            concat!(
                "From: Trần Quốc Bảo <baotq@partner.com.vn>\r\n",
                "To: demo@snapmail.local\r\n",
                "Subject: Xác nhận lịch họp kiến trúc Local-First\r\n",
                "Date: Wed, 09 Dec 2026 16:30:00 +0700\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: text/plain; charset=utf-8\r\n",
                "\r\n",
                "Xin chào,\r\n\r\n",
                "Cuộc họp review kiến trúc lưu trữ .eml theo SHA-256 và chỉ mục SQLite FTS5 sẽ diễn ra lúc 14:00 ngày mai.\r\n",
                "Trân trọng,\r\nBảo\r\n"
            ),
        ),
        (
            "demo-uid-4",
            concat!(
                "From: Finance Ops <billing@cloudinfra.io>\r\n",
                "To: demo@snapmail.local\r\n",
                "Subject: Invoice #INV-2026-1208 for December 2026\r\n",
                "Date: Tue, 08 Dec 2026 08:20:00 +0700\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: multipart/mixed; boundary=\"demo-bnd-4\"\r\n",
                "\r\n",
                "--demo-bnd-4\r\n",
                "Content-Type: text/plain; charset=utf-8\r\n",
                "\r\n",
                "Your December 2026 infrastructure invoice is attached.\r\n",
                "Amount due: $0.00 (Free Tier).\r\n",
                "--demo-bnd-4\r\n",
                "Content-Type: text/csv; name=\"invoice-2026-12.csv\"\r\n",
                "Content-Disposition: attachment; filename=\"invoice-2026-12.csv\"\r\n",
                "\r\n",
                "item,qty,total\ncompute,1,0.00\n",
                "--demo-bnd-4--\r\n"
            ),
        ),
    ];

    for (uid, raw) in samples {
        store.save_raw_message(account_id, uid, raw.as_bytes())?;
    }
    Ok(())
}

const MAX_SIGNATURE_IMAGE_BYTES: usize = 2 * 1024 * 1024;

fn signature_image_mime_for_ext(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn remove_signature_images(sig_dir: &Path, sig_id: &str) {
    if sig_id.trim().is_empty() || !sig_dir.exists() {
        return;
    }
    if let Ok(entries) = fs::read_dir(sig_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.file_stem().and_then(|s| s.to_str()) == Some(sig_id) {
                let _ = fs::remove_file(p);
            }
        }
    }
}

fn persist_signature_image(
    data_dir: &Path,
    sig: &mut snapmail_core::EmailSignature,
) -> Result<(), String> {
    if sig.id.trim().is_empty() {
        sig.id = snapmail_core::new_id();
    }
    let sig_dir = data_dir.join("signatures");
    let Some(src_str) = sig
        .image_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    else {
        remove_signature_images(&sig_dir, &sig.id);
        sig.image_path = None;
        return Ok(());
    };

    let src_path = Path::new(&src_str);
    if let (Ok(canon_dir), Ok(canon_src)) = (fs::canonicalize(&sig_dir), fs::canonicalize(src_path)) {
        if canon_src.starts_with(&canon_dir) {
            return Ok(());
        }
    }

    let ext = src_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| signature_image_mime_for_ext(e).is_some())
        .ok_or_else(|| {
            "Unsupported signature image format. Please choose a PNG, JPG, GIF, or WebP file."
                .to_string()
        })?;

    let bytes = fs::read(src_path)
        .map_err(|e| format!("Failed to read signature image '{}': {e}", src_path.display()))?;
    if bytes.len() > MAX_SIGNATURE_IMAGE_BYTES {
        return Err(format!(
            "Signature image exceeds 2 MB limit ({:.1} MB).",
            bytes.len() as f64 / (1024.0 * 1024.0)
        ));
    }

    fs::create_dir_all(&sig_dir)
        .map_err(|e| format!("Failed to create signatures folder: {e}"))?;
    remove_signature_images(&sig_dir, &sig.id);
    let dest = sig_dir.join(format!("{}.{}", sig.id, ext));
    fs::write(&dest, &bytes)
        .map_err(|e| format!("Failed to save signature image: {e}"))?;
    sig.image_path = Some(dest.to_string_lossy().to_string());
    Ok(())
}

fn assemble_rich_signature_for_send(store: &MailStore, msg: &mut OutgoingMessage) {
    if msg.html_body.is_some() {
        return;
    }
    let Some(ref sig_id) = msg.signature_id else {
        return;
    };
    let Ok(Some(sig)) = store.get_signature(sig_id) else {
        return;
    };

    let plain_sig = sig.render_plain_text();
    let (body_above_sig, has_plain_sig) = if let Some(pos) = msg.plain_body.rfind("\n-- \n") {
        (msg.plain_body[..pos].trim_end().to_string(), true)
    } else if msg.plain_body.starts_with("-- \n") {
        (String::new(), true)
    } else {
        (msg.plain_body.trim_end().to_string(), false)
    };

    if !has_plain_sig && !plain_sig.is_empty() {
        if body_above_sig.is_empty() {
            msg.plain_body = format!("-- \n{plain_sig}");
        } else {
            msg.plain_body = format!("{body_above_sig}\n\n-- \n{plain_sig}");
        }
    }

    if !sig.is_rich() {
        return;
    }

    const SIG_CID: &str = "sig-logo@snapmail.local";
    let mut image_cid: Option<&str> = None;
    if let Some(ref img_path_str) = sig.image_path {
        let img_path = Path::new(img_path_str);
        if let Some(ext) = img_path.extension().and_then(|e| e.to_str()) {
            if let Some(ct) = signature_image_mime_for_ext(ext) {
                if let Ok(bytes) = fs::read(img_path) {
                    if !bytes.is_empty() && bytes.len() <= MAX_SIGNATURE_IMAGE_BYTES {
                        let filename = img_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("signature-logo.png")
                            .to_string();
                        msg.inline_images.push(snapmail_core::OutgoingInlineImage {
                            cid: SIG_CID.to_string(),
                            filename,
                            content_type: ct.to_string(),
                            bytes,
                        });
                        image_cid = Some(SIG_CID);
                    }
                }
            }
        }
    }

    let body_html = snapmail_core::text_to_html_lines(&body_above_sig);
    let sig_html = sig.render_html(image_cid);
    let full_html = if body_html.is_empty() {
        format!(
            "<div style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;font-size:14px;line-height:1.5;color:#1e293b;\">{sig_html}</div>"
        )
    } else {
        format!(
            "<div style=\"font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;font-size:14px;line-height:1.5;color:#1e293b;\">{body_html}<br/><br/><div>{sig_html}</div></div>"
        )
    };
    msg.html_body = Some(full_html);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_select_command_keeps_latest_and_preserves_other_commands() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(AppCommand::SelectMessage("msg-2".into())).unwrap();
        tx.send(AppCommand::LoadMessages).unwrap();
        tx.send(AppCommand::SelectMessage("msg-3".into())).unwrap();
        tx.send(AppCommand::SelectMessage("msg-4".into())).unwrap();
        drop(tx);

        let mut deferred = VecDeque::new();
        let latest = coalesce_select_command("msg-1".into(), &mut rx, &mut deferred);
        assert_eq!(latest, "msg-4");
        assert_eq!(deferred.len(), 1);
        assert_eq!(deferred.pop_front(), Some(AppCommand::LoadMessages));
    }

    #[test]
    fn sanitize_attachment_filename_blocks_traversal_reserved_and_shell_chars() {
        assert_eq!(
            sanitize_attachment_filename("../../evil&calc.pdf"),
            "evil_calc.pdf"
        );
        assert_eq!(sanitize_attachment_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_attachment_filename(".."), "attachment.bin");
        assert_eq!(sanitize_attachment_filename("a^b%c!d;e.txt"), "a_b_c_d_e.txt");
    }

    #[test]
    fn legacy_tls_infers_port_security() {
        let mut settings = AccountSettings::default();
        settings.pop3_host = "mail.example.com".into();
        settings.pop3_port = 110;
        settings.pop3_tls = TlsMode::LegacyTls;
        settings.smtp_host = "mail.example.com".into();
        settings.smtp_port = 465;
        settings.smtp_tls = TlsMode::LegacyTls;

        let pop3 = build_pop3_config_from_settings(&settings, "pw".into()).unwrap();
        assert_eq!(pop3.security, Pop3Security::StartTls);
        assert_eq!(pop3.tls_backend, Pop3TlsBackend::NativeTls);

        let smtp = build_smtp_config_from_settings(&settings, "pw".into()).unwrap();
        assert_eq!(smtp.security, SmtpSecurity::ImplicitTls);
        assert_eq!(smtp.tls_backend, SmtpTlsBackend::NativeTls);
    }

    #[test]
    fn resolve_data_dir_is_absolute_on_windows_when_env_unset() {
        if env::var("SNAPMAIL_DATA_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .is_none()
        {
            let dir = resolve_data_dir();
            assert!(dir.is_absolute(), "expected absolute data dir, got {dir:?}");
        }
    }

    #[test]
    fn persist_signature_image_and_assemble_rich_mime_round_trip() {
        let root = env::temp_dir().join(format!("snapmail-sig-test-{}", snapmail_core::new_id()));
        let data_dir = root.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let db_path = data_dir.join("snapmail.db");
        let blobs_dir = data_dir.join("blobs");
        let store = MailStore::open(&db_path, &blobs_dir).unwrap();
        let acc = store
            .upsert_account("me@example.com", "pop3s", "mail.example.com", 995)
            .unwrap();

        let src_img = root.join("logo.png");
        let png_bytes = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 0];
        fs::write(&src_img, &png_bytes).unwrap();

        let mut sig = snapmail_core::EmailSignature {
            id: String::new(),
            account_id: acc.id.clone(),
            name: "Work 2-Col".into(),
            layout: snapmail_core::SignatureLayout::TwoColumn,
            left_column: "Alice\nLead".into(),
            right_column: "SnapMail\nhttps://snapmail.local".into(),
            image_path: Some(src_img.to_string_lossy().to_string()),
            image_width: 120,
            image_position: snapmail_core::SignatureImagePosition::Left,
            show_divider: true,
            ..Default::default()
        };
        persist_signature_image(&data_dir, &mut sig).expect("persist image");
        let persisted_path = PathBuf::from(sig.image_path.as_deref().unwrap());
        assert!(persisted_path.starts_with(data_dir.join("signatures")));
        assert!(persisted_path.exists());

        let saved_sig = store.upsert_signature(&sig).unwrap();
        let mut msg = OutgoingMessage {
            from: "me@example.com".into(),
            to: vec!["you@example.com".into()],
            subject: "Rich Sig Test".into(),
            plain_body: "Hi there!".into(),
            signature_id: Some(saved_sig.id.clone()),
            ..Default::default()
        };
        assemble_rich_signature_for_send(&store, &mut msg);
        assert!(msg.plain_body.contains("-- \nAlice\nLead\nSnapMail"));
        assert!(msg
            .html_body
            .as_deref()
            .unwrap()
            .contains("cid:sig-logo@snapmail.local"));
        assert_eq!(msg.inline_images.len(), 1);
        assert_eq!(msg.inline_images[0].bytes, png_bytes);

        let raw_eml = snapmail_smtp::build_rfc5322_message(&msg);
        let parsed = snapmail_mime::parse_raw_email(&raw_eml).expect("parse round-trip");
        assert!(parsed.html_body.as_deref().unwrap().contains("cid:sig-logo@snapmail.local"));
        assert!(parsed.plain_body.contains("Hi there!"));
        let inline = snapmail_mime::extract_inline_images(&raw_eml);
        assert_eq!(inline.len(), 1);
        assert_eq!(inline[0].cid, "sig-logo@snapmail.local");
        assert_eq!(inline[0].bytes, png_bytes);
        let _ = fs::remove_dir_all(&root);
    }
}
