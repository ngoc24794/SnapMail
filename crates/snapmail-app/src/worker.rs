use std::collections::VecDeque;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use cpui::Waker;
use snapmail_core::{
    Account, AppCommand, AppEvent, IncomingProvider, MailError, MessageDetail, MessageFilter,
    MessageHeader, OutgoingMessage, OutgoingProvider,
};
use snapmail_mime::{
    extract_inline_images, parse_raw_email, prepare_sanitized_html_for_browser,
    render_message_to_rich_blocks, sanitize_html, split_quoted_reply_history, RichBlock,
};
use snapmail_pop3::{Pop3Client, Pop3Config, Pop3Security, Pop3TlsBackend, DEFAULT_POP3S_PORT};
use snapmail_smtp::{SmtpClient, SmtpConfig, SmtpSecurity, SmtpTlsBackend};
use snapmail_storage::{compute_sha256_hex, sync_account, MailStore};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

#[derive(Debug, Clone)]
pub struct DecodedInlineImage {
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
    if let Ok(user) = env::var("SNAPMAIL_USER") {
        let user = user.trim();
        if !user.is_empty() {
            let host = env::var("SNAPMAIL_HOST").unwrap_or_default();
            let port = env::var("SNAPMAIL_PORT")
                .ok()
                .and_then(|p| p.trim().parse::<u16>().ok())
                .unwrap_or(DEFAULT_POP3S_PORT);
            let sec_env = env::var("SNAPMAIL_SECURITY").ok();
            let security = Pop3Security::infer(port, sec_env.as_deref())
                .unwrap_or(Pop3Security::ImplicitTls);
            let protocol = match security {
                Pop3Security::StartTls => "pop3-stls",
                Pop3Security::ImplicitTls => "pop3s",
            };
            return Some(Account {
                id: String::new(),
                email: user.to_string(),
                display_name: None,
                host: host.trim().to_string(),
                port,
                username: user.to_string(),
                protocol: protocol.to_string(),
            });
        }
    }

    let data_dir = resolve_data_dir();
    let db_path = data_dir.join("snapmail.db");
    let blobs_dir = data_dir.join("blobs");
    let store = MailStore::open(&db_path, &blobs_dir).ok()?;
    store.list_accounts().ok()?.into_iter().next()
}

fn resolve_data_dir() -> PathBuf {
    env::var("SNAPMAIL_DATA_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data"))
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

async fn run_worker(
    mut cmd_rx: UnboundedReceiver<AppCommand>,
    event_tx: UnboundedSender<WorkerEvent>,
    waker: Waker,
) {
    let data_dir = resolve_data_dir();
    let db_path = data_dir.join("snapmail.db");
    let blobs_dir = data_dir.join("blobs");

    let store = match MailStore::open(&db_path, &blobs_dir) {
        Ok(s) => s,
        Err(e) => {
            emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
            return;
        }
    };

    let active_account = match ensure_initial_account(&store) {
        Ok(acc) => acc,
        Err(e) => {
            emit(&event_tx, &waker, AppEvent::Error(e.to_string()));
            return;
        }
    };

    if let Ok(drafts) = store.list_drafts(Some(&active_account.id)) {
        emit(&event_tx, &waker, AppEvent::DraftsLoaded(drafts));
    }
    let mut prefetch_queue: VecDeque<String> = VecDeque::new();
    if let Ok(messages) = store.list_messages(&MessageFilter {
        account_id: Some(active_account.id.clone()),
        ..Default::default()
    }) {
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

    let mut deferred: VecDeque<AppCommand> = VecDeque::new();
    loop {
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
        } else if let Some(c) = cmd_rx.recv().await {
            c
        } else {
            break;
        };

        match cmd {
            AppCommand::LoadMessages => {
                match store.list_messages(&MessageFilter {
                    account_id: Some(active_account.id.clone()),
                    ..Default::default()
                }) {
                    Ok(msgs) => emit(&event_tx, &waker, AppEvent::MessagesLoaded(msgs)),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::SearchMessages(query) => {
                let res = if query.trim().is_empty() {
                    store.list_messages(&MessageFilter {
                        account_id: Some(active_account.id.clone()),
                        ..Default::default()
                    })
                } else {
                    store.search_messages(Some(&active_account.id), &query)
                };
                match res {
                    Ok(msgs) => emit(&event_tx, &waker, AppEvent::MessagesLoaded(msgs)),
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::SelectMessage(id) => {
                let latest_id = coalesce_select_command(id, &mut cmd_rx, &mut deferred);
                match load_message_payload(&store, &latest_id, true) {
                    Ok(payload) => {
                        emit_worker(&event_tx, &waker, WorkerEvent::MessageLoaded(payload));
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::OpenHtmlInBrowser(id) => {
                match open_message_html(&store, &id) {
                    Ok(()) => {}
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::SyncAccount => {
                emit(&event_tx, &waker, AppEvent::SyncStarted);
                match run_pop3_sync(&store, &active_account).await {
                    Ok(new_msgs) => {
                        let count = new_msgs.len();
                        for msg in new_msgs.iter().take(32) {
                            prefetch_queue.push_back(msg.id.clone());
                        }
                        for msg in new_msgs {
                            emit(&event_tx, &waker, AppEvent::NewMessage(msg));
                        }
                        emit(&event_tx, &waker, AppEvent::SyncFinished(count));
                        if let Ok(all) = store.list_messages(&MessageFilter {
                            account_id: Some(active_account.id.clone()),
                            ..Default::default()
                        }) {
                            emit(&event_tx, &waker, AppEvent::MessagesLoaded(all));
                        }
                    }
                    Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
                }
            }
            AppCommand::SaveDraft(draft) => match store.upsert_draft(&draft) {
                Ok(saved) => emit(&event_tx, &waker, AppEvent::DraftSaved(saved)),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::DiscardDraft(id) => match store.delete_draft(&id) {
                Ok(()) => emit(&event_tx, &waker, AppEvent::DraftDiscarded(id)),
                Err(e) => emit(&event_tx, &waker, AppEvent::Error(e.to_string())),
            },
            AppCommand::SendMessage { draft_id, message } => {
                emit(&event_tx, &waker, AppEvent::SendStarted);
                if active_account.host == "offline.local" {
                    emit(
                        &event_tx,
                        &waker,
                        AppEvent::Error(
                            "Offline demo account active. Set SNAPMAIL_HOST, SNAPMAIL_USER, SNAPMAIL_PASS to send via SMTP."
                                .to_string(),
                        ),
                    );
                } else {
                    match send_smtp_message(&active_account, &message).await {
                        Ok(()) => {
                            if let Some(id) = draft_id {
                                let _ = store.delete_draft(&id);
                                emit(&event_tx, &waker, AppEvent::DraftDiscarded(id));
                            }
                            emit(
                                &event_tx,
                                &waker,
                                AppEvent::SendFinished(format!(
                                    "Sent to {}",
                                    message.to.join(", ")
                                )),
                            );
                        }
                        Err(e) => {
                            emit(&event_tx, &waker, AppEvent::Error(format!("Send failed: {e}")));
                        }
                    }
                }
            }
        }
    }
}

async fn send_smtp_message(
    account: &Account,
    message: &OutgoingMessage,
) -> Result<(), MailError> {
    let host = env::var("SNAPMAIL_SMTP_HOST")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| account.host.clone());

    let default_port = if account.port == 110 { 25 } else { 587 };
    let port = env::var("SNAPMAIL_SMTP_PORT")
        .ok()
        .and_then(|p| p.trim().parse::<u16>().ok())
        .unwrap_or(default_port);

    let pass = resolve_password(account)?;
    let sec_env = env::var("SNAPMAIL_SMTP_SECURITY").ok();
    let security = SmtpSecurity::infer(port, sec_env.as_deref())?;
    let tls_env = env::var("SNAPMAIL_TLS_BACKEND").ok();
    let tls_backend = SmtpTlsBackend::from_env_str(tls_env.as_deref())?;
    let accept_invalid = env::var("SNAPMAIL_TLS_INSECURE")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);

    let cfg = SmtpConfig::new(host, account.username.clone(), pass)
        .with_port(port)
        .with_security(security)
        .with_tls_backend(tls_backend)
        .with_accept_invalid_certs(accept_invalid);

    let mut client = SmtpClient::new(cfg);
    client.send_message(message).await
}

fn ensure_initial_account(store: &MailStore) -> Result<Account, MailError> {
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
            return store.upsert_account(user.trim(), protocol, host.trim(), port);
        }
    }

    let accounts = store.list_accounts()?;
    if let Some(acc) = accounts.into_iter().next() {
        return Ok(acc);
    }

    let demo = store.upsert_account("demo@snapmail.local", "pop3s", "offline.local", 995)?;
    seed_demo_messages(store, &demo.id)?;
    Ok(demo)
}

fn resolve_password(account: &Account) -> Result<String, MailError> {
    if let Ok(pass) = env::var("SNAPMAIL_PASS") {
        if !pass.is_empty() {
            return Ok(pass);
        }
    }

    let entry = keyring::Entry::new("snapmail", &account.email)
        .map_err(|e| MailError::Auth(format!("keyring init failed: {e}")))?;
    entry
        .get_password()
        .map_err(|e| MailError::Auth(format!("no password in keyring for {}: {e}", account.email)))
}

async fn run_pop3_sync(
    store: &MailStore,
    account: &Account,
) -> Result<Vec<MessageHeader>, MailError> {
    if account.host == "offline.local" {
        return Err(MailError::Connection(
            "Offline demo account active. Set SNAPMAIL_HOST, SNAPMAIL_USER, SNAPMAIL_PASS (or store credentials in keyring) to sync live POP3S.".into(),
        ));
    }

    let password = resolve_password(account)?;
    let sec_env = env::var("SNAPMAIL_SECURITY").ok();
    let security = if sec_env.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        Pop3Security::infer(account.port, sec_env.as_deref())?
    } else if account.protocol == "pop3-stls" {
        Pop3Security::StartTls
    } else {
        Pop3Security::infer(account.port, None)?
    };
    let tls_backend_env = env::var("SNAPMAIL_TLS_BACKEND").ok();
    let tls_backend = Pop3TlsBackend::from_env_str(tls_backend_env.as_deref())?;
    let accept_invalid_certs = env::var("SNAPMAIL_TLS_INSECURE")
        .ok()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);

    let cfg = Pop3Config::new(&account.host, &account.username, password)
        .with_port(account.port)
        .with_security(security)
        .with_tls_backend(tls_backend)
        .with_accept_invalid_certs(accept_invalid_certs);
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
    let (mut header, plain_body, raw_blob_path) = store
        .conn()
        .query_row(
            "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                    message_id_header, in_reply_to, references_header, plain_body, raw_blob_path
             FROM messages WHERE id = ?1",
            [message_id],
            |row| {
                let header = MessageHeader {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    remote_uid: row.get(2)?,
                    subject: row.get(3)?,
                    from_addr: row.get(4)?,
                    to_addr: String::new(),
                    date_ts: row.get(5)?,
                    snippet: row.get(6)?,
                    is_read: row.get::<_, i64>(7)? != 0,
                    has_attachments: row.get::<_, i64>(8)? != 0,
                    message_id_header: row.get::<_, Option<String>>(9)?.filter(|s| !s.is_empty()),
                    in_reply_to: row.get::<_, Option<String>>(10)?.filter(|s| !s.is_empty()),
                    references_header: row.get::<_, Option<String>>(11)?.filter(|s| !s.is_empty()),
                };
                let plain_body: String = row.get(12)?;
                let raw_blob_path: String = row.get(13)?;
                Ok((header, plain_body, raw_blob_path))
            },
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

    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", &file_path.to_string_lossy()])
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(&file_path).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(&file_path).spawn()?;
    }

    Ok(())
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
}
