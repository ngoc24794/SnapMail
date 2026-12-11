use std::collections::HashMap;

use async_trait::async_trait;
use snapmail_core::{
    AccountSettings, IncomingProvider, MailError, MailRule, MessageFilter, OutgoingMessage,
    ProtocolCapabilities, RuleActions, RuleConditions, RuleMatchMode, TlsMode, FOLDER_ARCHIVE,
    FOLDER_INBOX, FOLDER_SENT, FOLDER_TRASH,
};
use snapmail_storage::{compute_sha256_hex, sync_account, MailStore};
use tempfile::TempDir;

struct MockProvider {
    messages: Vec<(u32, String, Vec<u8>)>,
    fetched_nums: Vec<u32>,
}

impl MockProvider {
    fn new(messages: Vec<(u32, String, Vec<u8>)>) -> Self {
        Self {
            messages,
            fetched_nums: Vec::new(),
        }
    }
}

#[async_trait]
impl IncomingProvider for MockProvider {
    fn capabilities(&self) -> ProtocolCapabilities {
        ProtocolCapabilities::default()
    }

    async fn connect(&mut self) -> Result<(), MailError> {
        Ok(())
    }

    async fn list_remote_uids(&mut self) -> Result<Vec<(u32, String)>, MailError> {
        Ok(self
            .messages
            .iter()
            .map(|(n, uid, _)| (*n, uid.clone()))
            .collect())
    }

    async fn fetch_raw_message(&mut self, msg_num: u32) -> Result<Vec<u8>, MailError> {
        self.fetched_nums.push(msg_num);
        self.messages
            .iter()
            .find(|(n, _, _)| *n == msg_num)
            .map(|(_, _, raw)| raw.clone())
            .ok_or_else(|| MailError::Protocol(format!("missing msg {msg_num}")))
    }

    async fn disconnect(&mut self) -> Result<(), MailError> {
        Ok(())
    }
}

fn open_temp_store() -> (TempDir, MailStore) {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("snapmail.db");
    let blobs_root = dir.path().join("blobs");
    let store = MailStore::open(&db_path, &blobs_root).expect("open store");
    (dir, store)
}

#[test]
fn wal_mode_foreign_keys_and_cuid2_ids() {
    let (_dir, store) = open_temp_store();

    let journal_mode: String = store
        .conn()
        .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
        .expect("journal_mode");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");

    let fk: i64 = store
        .conn()
        .query_row("PRAGMA foreign_keys;", [], |r| r.get(0))
        .expect("foreign_keys");
    assert_eq!(fk, 1);

    let acc = store
        .upsert_account("user@example.vn", "pop3s", "pop.example.vn", 995)
        .expect("upsert account");
    assert!(!acc.id.is_empty());
    assert!(!acc.id.contains('-'));

    let acc_again = store
        .upsert_account("user@example.vn", "pop3s", "pop.example.vn", 995)
        .expect("upsert same account");
    assert_eq!(acc.id, acc_again.id);
    assert_eq!(store.list_accounts().expect("list accounts").len(), 1);
}

#[test]
fn blob_persistence_detail_and_fts5_search() {
    let (dir, store) = open_temp_store();
    let acc = store
        .upsert_account("me@example.vn", "pop3s", "pop.example.vn", 995)
        .expect("account");

    let raw_vn = concat!(
        "From: Nguyễn Văn B <bob@example.vn>\r\n",
        "To: me@example.vn\r\n",
        "Subject: Kế hoạch dự án SnapMail\r\n",
        "Date: Thu, 10 Dec 2026 10:00:00 +0700\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/html; charset=utf-8\r\n",
        "\r\n",
        "<html><body><p>Chi tiết triển khai tìm kiếm toàn văn.</p></body></html>\r\n"
    )
    .as_bytes()
    .to_vec();

    let saved = store
        .save_raw_message(&acc.id, "uid-1", &raw_vn)
        .expect("save")
        .expect("inserted");
    assert!(!saved.id.is_empty());
    assert!(!saved.id.contains('-'));
    assert!(!saved.is_read);

    // Duplicate save returns None
    let dup = store
        .save_raw_message(&acc.id, "uid-1", &raw_vn)
        .expect("dup save");
    assert!(dup.is_none());

    // Exact blob file path check
    let sha = compute_sha256_hex(&raw_vn);
    let expected_blob = dir
        .path()
        .join("blobs")
        .join(&sha[..2])
        .join(format!("{sha}.eml"));
    assert!(expected_blob.exists());
    assert_eq!(std::fs::read(&expected_blob).expect("read blob"), raw_vn);

    // Detail retrieval
    let detail = store.get_message_detail(&saved.id).expect("detail");
    assert_eq!(detail.raw_sha256, sha);
    assert_eq!(detail.header.to_addr, "me@example.vn");
    assert!(detail.html_body.is_some());

    // Mark read & filter unread_only
    assert_eq!(
        store
            .list_messages(&MessageFilter {
                unread_only: true,
                ..Default::default()
            })
            .expect("unread")
            .len(),
        1
    );
    store.mark_read(&saved.id, true).expect("mark read");
    assert_eq!(
        store
            .list_messages(&MessageFilter {
                unread_only: true,
                ..Default::default()
            })
            .expect("unread after mark")
            .len(),
        0
    );

    // FTS5 search: subject, sender with '@', Vietnamese body
    assert_eq!(
        store
            .search_messages(Some(&acc.id), "SnapMail")
            .expect("search subject")
            .len(),
        1
    );
    assert_eq!(
        store
            .search_messages(Some(&acc.id), "bob@example.vn")
            .expect("search email with @")
            .len(),
        1
    );
    assert_eq!(
        store
            .search_messages(Some(&acc.id), "toàn văn")
            .expect("search Vietnamese body")
            .len(),
        1
    );
    assert_eq!(
        store
            .search_messages(Some(&acc.id), "non-existent-term")
            .expect("search punctuation")
            .len(),
        0
    );
}

#[tokio::test]
async fn incremental_sync_never_duplicates_and_only_fetches_missing() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("sync@example.vn", "pop3s", "pop.example.vn", 995)
        .expect("account");

    let msg1 = b"From: a@x.com\r\nSubject: One\r\n\r\nFirst\r\n".to_vec();
    let msg2 = b"From: b@x.com\r\nSubject: Two\r\n\r\nSecond\r\n".to_vec();
    let msg3 = b"From: c@x.com\r\nSubject: Three\r\n\r\nThird\r\n".to_vec();

    let mut provider = MockProvider::new(vec![
        (1, "uid-1".into(), msg1.clone()),
        (2, "uid-2".into(), msg2.clone()),
    ]);

    // First sync fetches 1 and 2
    let first = sync_account(&mut provider, &store, &acc.id)
        .await
        .expect("first sync");
    assert_eq!(first.len(), 2);
    assert_eq!(provider.fetched_nums, vec![1, 2]);

    // Second sync with same UIDs fetches nothing
    provider.fetched_nums.clear();
    let second = sync_account(&mut provider, &store, &acc.id)
        .await
        .expect("second sync");
    assert!(second.is_empty());
    assert!(provider.fetched_nums.is_empty());

    // Third sync with 1 new UID fetches ONLY msg 3
    provider.messages.push((3, "uid-3".into(), msg3));
    let third = sync_account(&mut provider, &store, &acc.id)
        .await
        .expect("third sync");
    assert_eq!(third.len(), 1);
    assert_eq!(third[0].remote_uid, "uid-3");
    assert_eq!(provider.fetched_nums, vec![3]);

    let all = store
        .list_messages(&MessageFilter::default())
        .expect("list all");
    assert_eq!(all.len(), 3);
    let unique_ids: HashMap<_, _> = all.iter().map(|m| (m.remote_uid.clone(), &m.id)).collect();
    assert_eq!(unique_ids.len(), 3);
}

#[test]
fn drafts_crud_and_cascade_delete() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("drafts@example.vn", "pop3s", "pop.example.vn", 995)
        .expect("account");

    let initial = snapmail_core::Draft {
        id: String::new(),
        account_id: acc.id.clone(),
        reply_to_message_id: None,
        mode: "new".to_string(),
        to_addrs: "to@example.vn".to_string(),
        cc_addrs: String::new(),
        bcc_addrs: String::new(),
        subject: "Nháp tiếng Việt".to_string(),
        body: "Nội dung nháp".to_string(),
        attachments: vec!["C:\\tmp\\a.pdf".to_string()],
        updated_ts: 1000,
    };

    let saved = store.upsert_draft(&initial).expect("upsert draft");
    assert!(!saved.id.is_empty());

    let listed = store.list_drafts(Some(&acc.id)).expect("list drafts");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].subject, "Nháp tiếng Việt");
    assert_eq!(listed[0].attachments, vec!["C:\\tmp\\a.pdf"]);

    // Update existing draft
    let mut updated = saved.clone();
    updated.body = "Nội dung đã cập nhật".to_string();
    updated.updated_ts = 2000;
    let saved2 = store.upsert_draft(&updated).expect("update draft");
    assert_eq!(saved2.id, saved.id);
    assert_eq!(
        store.list_drafts(None).expect("list all drafts")[0].body,
        "Nội dung đã cập nhật"
    );

    // Delete single draft
    store.delete_draft(&saved.id).expect("delete draft");
    assert!(store.list_drafts(Some(&acc.id)).expect("empty").is_empty());

    // Cascade delete when account is removed
    let saved3 = store.upsert_draft(&initial).expect("upsert for cascade");
    assert!(!saved3.id.is_empty());
    store
        .conn()
        .execute("DELETE FROM accounts WHERE id = ?1", [&acc.id])
        .expect("delete account");
    assert!(store.list_drafts(None).expect("cascaded").is_empty());
}

#[test]
fn idempotent_migration_on_legacy_schema() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("legacy.db");
    let blobs_root = dir.path().join("blobs");

    // Simulate an older DB schema without MVP columns/tables
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");
        conn.execute_batch(
            "
            CREATE TABLE accounts (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                protocol TEXT NOT NULL,
                host TEXT NOT NULL,
                port INTEGER NOT NULL
            );
            CREATE TABLE messages (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL,
                remote_uid TEXT NOT NULL,
                subject TEXT NOT NULL,
                sender TEXT NOT NULL,
                date_ts INTEGER NOT NULL,
                snippet TEXT NOT NULL,
                plain_body TEXT NOT NULL,
                raw_blob_path TEXT NOT NULL,
                is_read INTEGER NOT NULL DEFAULT 0,
                has_attachments INTEGER NOT NULL DEFAULT 0,
                UNIQUE(account_id, remote_uid)
            );
            INSERT INTO accounts (id, email, protocol, host, port)
            VALUES ('acc1', 'legacy@example.vn', 'pop3s', 'mail.example.vn', 995);
            INSERT INTO messages (
                id, account_id, remote_uid, subject, sender, date_ts,
                snippet, plain_body, raw_blob_path, is_read, has_attachments
            ) VALUES (
                'msg1', 'acc1', 'uid-1', 'Legacy Mail', 'boss@example.vn', 1700000000,
                'Hello', 'Hello world', 'aa/bb.eml', 0, 0
            );
            ",
        )
        .expect("seed legacy schema");
    }

    // Open twice to verify idempotency
    let store1 = MailStore::open(&db_path, &blobs_root).expect("first open");
    drop(store1);
    let store2 = MailStore::open(&db_path, &blobs_root).expect("second open");

    let settings = store2
        .get_account_settings("acc1")
        .expect("legacy account settings");
    assert_eq!(settings.email, "legacy@example.vn");
    assert_eq!(settings.pop3_tls, TlsMode::ImplicitTls);

    let msgs = store2
        .list_messages(&MessageFilter::default())
        .expect("list migrated messages");
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].folder, FOLDER_INBOX);
    assert!(!msgs[0].is_starred);
}

#[test]
fn folders_labels_and_local_mail_actions() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("me@example.vn", "pop3s", "mail.example.vn", 995)
        .expect("account");

    let raw1 = b"From: a@example.vn\r\nSubject: First\r\n\r\nBody 1\r\n";
    let raw2 = b"From: b@example.vn\r\nSubject: Second\r\n\r\nBody 2\r\n";
    let m1 = store
        .save_raw_message(&acc.id, "u1", raw1)
        .unwrap()
        .unwrap();
    let m2 = store
        .save_raw_message(&acc.id, "u2", raw2)
        .unwrap()
        .unwrap();

    // Folders CRUD
    let custom = store.create_folder("Projects").expect("create folder");
    assert!(!custom.is_system);
    store
        .rename_folder(&custom.id, "Client Projects")
        .expect("rename folder");
    store
        .move_to_folder(&m1.id, &custom.id)
        .expect("move to custom folder");

    let folders = store
        .list_folders_with_counts(Some(&acc.id))
        .expect("list folders");
    let custom_info = folders.iter().find(|f| f.id == custom.id).unwrap();
    assert_eq!(custom_info.name, "Client Projects");
    assert_eq!(custom_info.total_count, 1);
    assert_eq!(custom_info.unread_count, 1);

    // Deleting custom folder moves messages back to inbox
    store.delete_folder(&custom.id).expect("delete folder");
    let m1_after = store.get_message_header(&m1.id).unwrap().unwrap();
    assert_eq!(m1_after.folder, FOLDER_INBOX);

    // Labels CRUD + hydration
    let lbl = store.create_label("VIP", "#7C3AED").expect("create label");
    store
        .set_message_labels(&m1.id, &[lbl.id.clone()])
        .expect("set labels");
    let labeled = store
        .list_messages(&MessageFilter {
            label_id: Some(lbl.id.clone()),
            ..Default::default()
        })
        .expect("filter by label");
    assert_eq!(labeled.len(), 1);
    assert_eq!(labeled[0].label_ids, vec![lbl.id.clone()]);

    let labels = store
        .list_labels_with_counts(Some(&acc.id))
        .expect("list labels");
    assert_eq!(labels[0].message_count, 1);

    // Local actions: mark_read, set_starred, move_to_folder(trash), empty_trash
    store.mark_read(&m1.id, true).expect("mark read");
    store.set_starred(&m1.id, true).expect("star");
    let starred = store
        .list_messages(&MessageFilter {
            starred_only: true,
            ..Default::default()
        })
        .expect("starred");
    assert_eq!(starred.len(), 1);
    assert!(starred[0].is_read);

    store
        .move_to_folder(&m2.id, FOLDER_TRASH)
        .expect("move to trash");
    let non_trash = store
        .list_messages(&MessageFilter::default())
        .expect("exclude trash by default");
    assert_eq!(non_trash.len(), 1);
    assert_eq!(non_trash[0].id, m1.id);

    let trashed = store
        .list_messages(&MessageFilter {
            folder: Some(FOLDER_TRASH.to_string()),
            ..Default::default()
        })
        .expect("trash folder");
    assert_eq!(trashed.len(), 1);

    let emptied = store.empty_trash(Some(&acc.id)).expect("empty trash");
    assert_eq!(emptied, 1);
    assert!(store.get_message_header(&m2.id).unwrap().is_none());

    store.delete_label(&lbl.id).expect("delete label");
    assert!(store.list_labels_with_counts(None).unwrap().is_empty());
}

#[tokio::test]
async fn mail_rules_engine_matching_priority_sync_and_run_on_inbox() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("me@huongvietgroup.com", "pop3s", "mail.example.vn", 995)
        .expect("account");

    let finance_folder = store.create_folder("Finance").expect("create Finance");
    let vip_label = store.create_label("KeToan", "#059669").expect("label");

    // Rule 1 (priority 10, stop_processing = true): exact sender ketoan@huongvietgroup.com -> Finance + KeToan + star
    store
        .save_rule(&MailRule {
            id: String::new(),
            name: "Accounting exact".to_string(),
            enabled: true,
            priority: 10,
            match_mode: RuleMatchMode::All,
            conditions: RuleConditions {
                sender_list: vec!["ketoan@huongvietgroup.com".to_string()],
                subject_contains: Some("hóa đơn".to_string()),
                has_attachments: Some(false),
                ..Default::default()
            },
            actions: RuleActions {
                move_to_folder: Some(finance_folder.id.clone()),
                apply_label_ids: vec![vip_label.id.clone()],
                mark_read: false,
                star: true,
                ..Default::default()
            },
            stop_processing: true,
        })
        .expect("save rule 1");

    // Rule 2 (priority 20): domain @huongvietgroup.com -> Archive + mark_read
    // Should be skipped for msg matching Rule 1 because Rule 1 has stop_processing = true!
    store
        .save_rule(&MailRule {
            id: String::new(),
            name: "Internal domain".to_string(),
            enabled: true,
            priority: 20,
            match_mode: RuleMatchMode::Any,
            conditions: RuleConditions {
                sender_list: vec!["@huongvietgroup.com".to_string()],
                subject_contains: None,
                has_attachments: None,
                ..Default::default()
            },
            actions: RuleActions {
                move_to_folder: Some(FOLDER_ARCHIVE.to_string()),
                apply_label_ids: vec![],
                mark_read: true,
                star: false,
                ..Default::default()
            },
            stop_processing: false,
        })
        .expect("save rule 2");

    // Seed an existing inbox message BEFORE creating a new rule for run_rules_on_folder
    let existing_raw = b"From: Partner <sales@partner.vn>\r\nSubject: Bao gia\r\n\r\nHi\r\n";
    let existing_msg = store
        .save_raw_message(&acc.id, "uid-existing", existing_raw)
        .unwrap()
        .unwrap();

    // Sync two new messages: one hits Rule 1 (stops before Rule 2), one hits Rule 2
    let m_ketoan = b"From: Ke Toan <ketoan@huongvietgroup.com>\r\nSubject: Gui hoa don\r\n\r\nNoi dung\r\n";
    let m_ketoan_utf8 = "From: Ke Toan <ketoan@huongvietgroup.com>\r\nSubject: Gửi hóa đơn tháng 12\r\n\r\nNội dung\r\n";
    let _ = m_ketoan;
    let m_staff = b"From: Dev <dev@huongvietgroup.com>\r\nSubject: Daily standup\r\n\r\nUpdate\r\n";

    let mut provider = MockProvider::new(vec![
        (1, "uid-kt".to_string(), m_ketoan_utf8.as_bytes().to_vec()),
        (2, "uid-staff".to_string(), m_staff.to_vec()),
    ]);
    let synced = sync_account(&mut provider, &store, &acc.id)
        .await
        .expect("sync");
    assert_eq!(synced.len(), 2);

    let kt_header = synced.iter().find(|m| m.remote_uid == "uid-kt").unwrap();
    assert_eq!(kt_header.folder, finance_folder.id);
    assert!(kt_header.is_starred);
    assert!(!kt_header.is_read); // Rule 2 did NOT run due to stop_processing
    assert_eq!(kt_header.label_ids, vec![vip_label.id.clone()]);

    let staff_header = synced.iter().find(|m| m.remote_uid == "uid-staff").unwrap();
    assert_eq!(staff_header.folder, FOLDER_ARCHIVE);
    assert!(staff_header.is_read);

    // Now add a rule for @partner.vn and run_rules_on_folder("inbox")
    store
        .save_rule(&MailRule {
            id: String::new(),
            name: "Partner star".to_string(),
            enabled: true,
            priority: 30,
            match_mode: RuleMatchMode::All,
            conditions: RuleConditions {
                sender_list: vec!["@partner.vn".to_string()],
                subject_contains: Some("Bao gia".to_string()),
                has_attachments: None,
                ..Default::default()
            },
            actions: RuleActions {
                move_to_folder: None,
                apply_label_ids: vec![],
                mark_read: true,
                star: true,
                ..Default::default()
            },
            stop_processing: false,
        })
        .expect("save rule 3");

    let modified = store
        .run_rules_on_folder(&acc.id, FOLDER_INBOX)
        .expect("run rules on inbox");
    assert_eq!(modified, 1);

    let updated_existing = store
        .get_message_header(&existing_msg.id)
        .unwrap()
        .unwrap();
    assert!(updated_existing.is_read);
    assert!(updated_existing.is_starred);
}

#[test]
fn save_sent_message_and_extract_attachment() {
    let (_dir, store) = open_temp_store();
    let mut settings = AccountSettings {
        id: String::new(),
        email: "me@huongvietgroup.com".to_string(),
        display_name: "Me".to_string(),
        username: "me@huongvietgroup.com".to_string(),
        pop3_host: "mail.huongvietgroup.com".to_string(),
        pop3_port: 995,
        pop3_tls: TlsMode::ImplicitTls,
        smtp_host: "mail.huongvietgroup.com".to_string(),
        smtp_port: 587,
        smtp_tls: TlsMode::StartTls,
        allow_insecure_tls: false,
    };
    settings = store.save_account_settings(&settings).expect("save settings");

    let raw_sent = concat!(
        "From: Me <me@huongvietgroup.com>\r\n",
        "To: client@partner.vn\r\n",
        "Subject: Re: Hop dong\r\n",
        "Message-ID: <sent-123@huongvietgroup.com>\r\n",
        "In-Reply-To: <orig-1@partner.vn>\r\n",
        "References: <root@partner.vn> <orig-1@partner.vn>\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=\"BND\"\r\n\r\n",
        "--BND\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n\r\n",
        "Gui anh file dinh kem.\r\n",
        "--BND\r\n",
        "Content-Type: application/octet-stream\r\n",
        "Content-Disposition: attachment; filename=\"=?UTF-8?B?aG9wLWRvbmctdGhpZXQtYmkucGRm?=\"\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\n",
        "JVBERi0xLjQK\r\n",
        "--BND--\r\n"
    );

    let outgoing = OutgoingMessage {
        from: "me@huongvietgroup.com".to_string(),
        to: vec!["client@partner.vn".to_string()],
        cc: vec![],
        bcc: vec![],
        subject: "Re: Hop dong".to_string(),
        plain_body: "Gui anh file dinh kem.".to_string(),
        in_reply_to: Some("<orig-1@partner.vn>".to_string()),
        references: Some("<root@partner.vn> <orig-1@partner.vn>".to_string()),
        attachments: vec![],
        ..Default::default()
    };

    let saved = store
        .save_sent_message(
            &settings.id,
            raw_sent.as_bytes(),
            &outgoing,
            "sent-123@huongvietgroup.com",
        )
        .expect("save sent");

    assert_eq!(saved.folder, FOLDER_SENT);
    assert!(saved.is_read);
    assert_eq!(saved.to_addr, "client@partner.vn");

    let sent_list = store
        .list_messages(&MessageFilter {
            folder: Some(FOLDER_SENT.to_string()),
            ..Default::default()
        })
        .expect("list sent");
    assert_eq!(sent_list.len(), 1);
    assert_eq!(sent_list[0].to_addr, "client@partner.vn");
    assert_eq!(
        saved.message_id_header.as_deref(),
        Some("sent-123@huongvietgroup.com")
    );
    assert_eq!(saved.in_reply_to.as_deref(), Some("orig-1@partner.vn"));
    assert_eq!(
        saved.references_header.as_deref(),
        Some("<root@partner.vn> <orig-1@partner.vn>")
    );

    let att = store
        .extract_message_attachment(&saved.id, 0)
        .expect("extract attachment from store");
    assert_eq!(att.filename, "hop-dong-thiet-bi.pdf");
    assert_eq!(att.bytes, b"%PDF-1.4\n");
}

#[test]
fn migration_backfills_to_addr_from_eml_blob() {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("backfill.db");
    let blobs_root = dir.path().join("blobs");

    let raw_eml = b"From: Me <me@example.vn>\r\nTo: backfilled@partner.vn\r\nSubject: Sent earlier\r\n\r\nBody\r\n";
    let blob_store = snapmail_storage::BlobStore::new(&blobs_root).expect("blob store");
    let (_sha, rel_path) = blob_store.write_raw(raw_eml).expect("write blob");
    let rel_str = rel_path.to_string_lossy().replace('\\', "/");

    {
        let conn = rusqlite::Connection::open(&db_path).expect("open raw sqlite");
        conn.execute_batch(
            "
            CREATE TABLE accounts (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                protocol TEXT NOT NULL,
                host TEXT NOT NULL,
                port INTEGER NOT NULL
            );
            CREATE TABLE messages (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL,
                remote_uid TEXT NOT NULL,
                subject TEXT NOT NULL,
                sender TEXT NOT NULL,
                date_ts INTEGER NOT NULL,
                snippet TEXT NOT NULL,
                plain_body TEXT NOT NULL,
                raw_blob_path TEXT NOT NULL,
                is_read INTEGER NOT NULL DEFAULT 0,
                has_attachments INTEGER NOT NULL DEFAULT 0,
                folder TEXT NOT NULL DEFAULT 'sent',
                UNIQUE(account_id, remote_uid)
            );
            ",
        )
        .expect("create legacy schema");
        conn.execute(
            "INSERT INTO accounts (id, email, protocol, host, port) VALUES ('acc1', 'me@example.vn', 'pop3s', 'mail.example.vn', 995)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, account_id, remote_uid, subject, sender, date_ts, snippet, plain_body, raw_blob_path, is_read, has_attachments, folder)
             VALUES ('m1', 'acc1', 'sent-1', 'Sent earlier', 'Me <me@example.vn>', 1700000000, 'Body', 'Body', ?1, 1, 0, 'sent')",
            rusqlite::params![rel_str],
        )
        .unwrap();
    }

    let store = MailStore::open(&db_path, &blobs_root).expect("open migrated store");
    let sent = store
        .list_messages(&MessageFilter {
            folder: Some(FOLDER_SENT.to_string()),
            ..Default::default()
        })
        .expect("list sent");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to_addr, "backfilled@partner.vn");
}

#[test]
fn app_settings_round_trip() {
    let (_dir, store) = open_temp_store();
    assert_eq!(store.get_app_setting("theme").unwrap(), None);
    store.set_app_setting("theme", "dark").unwrap();
    store.set_app_setting("lang", "vi").unwrap();
    store.set_app_setting("theme", "light").unwrap();

    assert_eq!(store.get_app_setting("theme").unwrap().as_deref(), Some("light"));
    let all = store.list_app_settings().unwrap();
    assert_eq!(all.get("theme").map(String::as_str), Some("light"));
    assert_eq!(all.get("lang").map(String::as_str), Some("vi"));
}

#[test]
fn delete_folder_cleans_up_mail_rules_and_skips_dangling_targets() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("rules@example.vn", "pop3s", "mail.example.vn", 995)
        .expect("account");
    let custom = store.create_folder("Clients").expect("create folder");

    let rule = snapmail_core::MailRule {
        id: String::new(),
        name: "Move clients".into(),
        enabled: true,
        priority: 10,
        match_mode: snapmail_core::RuleMatchMode::Any,
        conditions: snapmail_core::RuleConditions {
            sender_list: vec!["@client.com".into()],
            ..Default::default()
        },
        actions: snapmail_core::RuleActions {
            move_to_folder: Some(custom.id.clone()),
            star: true,
            ..Default::default()
        },
        stop_processing: false,
    };
    let saved_rule = store.save_rule(&rule).expect("save rule");
    assert_eq!(
        saved_rule.actions.move_to_folder.as_deref(),
        Some(custom.id.as_str())
    );

    store.delete_folder(&custom.id).expect("delete folder");
    let rules = store.list_rules().expect("list rules");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].actions.move_to_folder, None);

    // Even if a rule somehow still has a nonexistent folder ID, apply_rules_to_message skips the move.
    let mut dangling_rule = rules[0].clone();
    dangling_rule.actions.move_to_folder = Some("nonexistent-folder-id".into());
    store.save_rule(&dangling_rule).expect("save dangling");

    let raw = b"From: vip@client.com\r\nTo: rules@example.vn\r\nSubject: Hello\r\n\r\nHi\r\n";
    let msg = store
        .save_raw_message(&acc.id, "u-rule-1", raw)
        .expect("save_raw_message")
        .expect("inserted");
    let modified = store.apply_rules_to_message(&msg.id).expect("apply rules");
    assert!(modified, "star action should still apply");
    let after = store.get_message_header(&msg.id).unwrap().unwrap();
    assert_eq!(after.folder, snapmail_core::FOLDER_INBOX);
    assert!(after.is_starred);
}

#[test]
fn cc_addr_persisted_and_loaded() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("cc@example.vn", "pop3s", "mail.example.vn", 995)
        .expect("account");
    let raw = b"From: a@example.com\r\nTo: cc@example.vn\r\nCc: bob@example.com, carol@example.com\r\nSubject: CC\r\n\r\nHi\r\n";
    let inserted = store
        .save_raw_message(&acc.id, "u-cc-1", raw)
        .expect("save_raw_message")
        .expect("header");
    let cc = inserted.cc_addr.expect("cc_addr on insert");
    assert!(cc.contains("bob@example.com"));
    assert!(cc.contains("carol@example.com"));

    let listed = store.list_messages(&MessageFilter::default()).unwrap();
    assert_eq!(listed[0].cc_addr.as_deref(), Some(cc.as_str()));

    let detail = store.get_message_detail(&inserted.id).unwrap();
    assert_eq!(detail.header.cc_addr.as_deref(), Some(cc.as_str()));
}

#[test]
fn empty_trash_is_account_scoped_and_gcs_unreferenced_blobs() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("snapmail.db");
    let blobs_root = dir.path().join("blobs");
    let store = MailStore::open(&db_path, &blobs_root).expect("open");

    let acc1 = store
        .upsert_account("one@example.vn", "pop3s", "mail.example.vn", 995)
        .expect("acc1");
    let acc2 = store
        .upsert_account("two@example.vn", "pop3s", "mail.example.vn", 995)
        .expect("acc2");

    let shared_raw = b"From: x@example.com\r\nTo: all@example.vn\r\nSubject: Shared\r\n\r\nShared body\r\n";
    let unique_raw = b"From: y@example.com\r\nTo: one@example.vn\r\nSubject: Unique\r\n\r\nUnique body\r\n";

    let m1_shared = store.save_raw_message(&acc1.id, "u1", shared_raw).unwrap().unwrap();
    let m1_unique = store.save_raw_message(&acc1.id, "u2", unique_raw).unwrap().unwrap();
    let m2_shared = store.save_raw_message(&acc2.id, "u1", shared_raw).unwrap().unwrap();

    let shared_sha = snapmail_storage::compute_sha256_hex(shared_raw);
    let unique_sha = snapmail_storage::compute_sha256_hex(unique_raw);
    let shared_blob = blobs_root.join(&shared_sha[..2]).join(format!("{shared_sha}.eml"));
    let unique_blob = blobs_root.join(&unique_sha[..2]).join(format!("{unique_sha}.eml"));
    assert!(shared_blob.exists());
    assert!(unique_blob.exists());

    store.move_to_folder(&m1_shared.id, snapmail_core::FOLDER_TRASH).unwrap();
    store.move_to_folder(&m1_unique.id, snapmail_core::FOLDER_TRASH).unwrap();
    store.move_to_folder(&m2_shared.id, snapmail_core::FOLDER_TRASH).unwrap();

    // Empty trash only for acc1
    let emptied = store.empty_trash(Some(&acc1.id)).unwrap();
    assert_eq!(emptied, 2);
    assert!(store.get_message_header(&m2_shared.id).unwrap().is_some(), "acc2 trash must remain");
    assert!(!unique_blob.exists(), "unreferenced unique blob must be GC'd");
    assert!(shared_blob.exists(), "shared blob still referenced by acc2 must be preserved");

    // Delete acc2's message permanently -> shared blob should now be GC'd
    store.delete_message_permanently(&m2_shared.id).unwrap();
    assert!(!shared_blob.exists(), "shared blob must be GC'd once last ref is removed");
}

#[test]
fn keyring_uses_real_os_persistence_and_account_id_fallback() {
    #[cfg(target_os = "windows")]
    {
        assert!(
            !matches!(
                keyring::default::default_credential_builder().persistence(),
                keyring::credential::CredentialPersistence::EntryOnly
            ),
            "keyring must not use ephemeral mock backend on Windows"
        );
    }

    let test_id = snapmail_core::new_id();
    let test_email = format!("test-{test_id}@example.com");
    snapmail_storage::store_keyring_password_for_account(&test_id, "pop3", "secret-123")
        .expect("store by account_id");
    let loaded = snapmail_storage::load_keyring_password_for_account(
        &test_id,
        Some(&test_email),
        "pop3",
    );
    assert_eq!(loaded.as_deref(), Some("secret-123"));

    // Cleanup test credential
    if let Ok(entry) = keyring::Entry::new("snapmail", &format!("acct:{test_id}:pop3")) {
        let _ = entry.delete_credential();
    }
}

#[test]
fn reorder_rules_normalizes_priorities_atomically_with_gaps() {
    let (_dir, store) = open_temp_store();
    let r1 = store
        .save_rule(&MailRule {
            id: String::new(),
            name: "R1".into(),
            enabled: true,
            priority: 50,
            ..Default::default()
        })
        .unwrap();
    let r2 = store
        .save_rule(&MailRule {
            id: String::new(),
            name: "R2".into(),
            enabled: true,
            priority: 60,
            ..Default::default()
        })
        .unwrap();
    let r3 = store
        .save_rule(&MailRule {
            id: String::new(),
            name: "R3".into(),
            enabled: true,
            priority: 70,
            ..Default::default()
        })
        .unwrap();

    // Swap r2 and r3 -> order [r1, r3, r2]
    store
        .reorder_rules(&[r1.id.clone(), r3.id.clone(), r2.id.clone()])
        .expect("reorder rules");
    let rules = store.list_rules().unwrap();
    assert_eq!(
        rules.iter().map(|r| (r.id.as_str(), r.priority)).collect::<Vec<_>>(),
        vec![
            (r1.id.as_str(), 10),
            (r3.id.as_str(), 20),
            (r2.id.as_str(), 30),
        ]
    );
}

#[test]
fn run_rules_on_folder_is_account_scoped() {
    let (_dir, store) = open_temp_store();
    let acc1 = store
        .upsert_account("a1@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();
    let acc2 = store
        .upsert_account("a2@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();

    let raw = b"From: vip@partner.vn\r\nTo: all@example.vn\r\nSubject: VIP\r\n\r\nHello\r\n";
    let m1 = store.save_raw_message(&acc1.id, "u1", raw).unwrap().unwrap();
    let m2 = store.save_raw_message(&acc2.id, "u1", raw).unwrap().unwrap();

    store
        .save_rule(&MailRule {
            id: String::new(),
            name: "Star VIP".into(),
            enabled: true,
            priority: 10,
            match_mode: RuleMatchMode::Any,
            conditions: RuleConditions {
                sender_list: vec!["@partner.vn".into()],
                ..Default::default()
            },
            actions: RuleActions {
                star: true,
                ..Default::default()
            },
            stop_processing: false,
        })
        .unwrap();

    let modified = store.run_rules_on_folder(&acc1.id, FOLDER_INBOX).unwrap();
    assert_eq!(modified, 1);
    assert!(store.get_message_header(&m1.id).unwrap().unwrap().is_starred);
    assert!(!store.get_message_header(&m2.id).unwrap().unwrap().is_starred);
}

#[test]
fn attachment_count_persisted_and_labels_exclude_trash_and_reserved_folder_rename_rejected() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("att@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();

    let raw_two_att = concat!(
        "From: s@example.com\r\n",
        "To: att@example.vn\r\n",
        "Subject: Two files\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: multipart/mixed; boundary=\"BND\"\r\n\r\n",
        "--BND\r\nContent-Type: text/plain\r\n\r\nBody\r\n",
        "--BND\r\nContent-Type: text/plain; name=\"a.txt\"\r\nContent-Disposition: attachment; filename=\"a.txt\"\r\n\r\nA\r\n",
        "--BND\r\nContent-Type: text/plain; name=\"b.txt\"\r\nContent-Disposition: attachment; filename=\"b.txt\"\r\n\r\nB\r\n",
        "--BND--\r\n"
    );
    let msg = store
        .save_raw_message(&acc.id, "u-att", raw_two_att.as_bytes())
        .unwrap()
        .unwrap();
    assert_eq!(msg.attachment_count, 2);
    let listed = store.list_messages(&MessageFilter::default()).unwrap();
    assert_eq!(listed[0].attachment_count, 2);

    let lbl = store.create_label("Important", "#ff0000").unwrap();
    store.add_label_to_message(&msg.id, &lbl.id).unwrap();
    assert_eq!(store.list_labels_with_counts(Some(&acc.id)).unwrap()[0].message_count, 1);

    store.move_to_folder(&msg.id, snapmail_core::FOLDER_TRASH).unwrap();
    assert_eq!(store.list_labels_with_counts(Some(&acc.id)).unwrap()[0].message_count, 0);
    assert_eq!(store.list_labels_with_counts(None).unwrap()[0].message_count, 0);

    let custom = store.create_folder("Projects").unwrap();
    assert!(store.rename_folder(&custom.id, "Inbox").is_err());
    assert!(store.rename_folder(&custom.id, "Trash").is_err());
    assert!(store.rename_folder(&custom.id, "Clients").is_ok());
}

#[test]
fn fts5_search_honors_limit_offset_and_hydrate_labels_chunks_over_500() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("fts@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();
    let lbl = store.create_label("Batch", "#00aa00").unwrap();

    for i in 0..520 {
        let raw = format!(
            "From: sender{i}@example.com\r\nTo: fts@example.vn\r\nSubject: Report {i}\r\nDate: Thu, 10 Dec 2026 10:{:02}:00 +0000\r\n\r\nQuarterly needle_{i}\r\n",
            i % 60
        );
        let msg = store
            .save_raw_message(&acc.id, &format!("u-{i}"), raw.as_bytes())
            .unwrap()
            .unwrap();
        if i % 100 == 0 {
            store.add_label_to_message(&msg.id, &lbl.id).unwrap();
        }
    }

    let page = store
        .search_messages_with_filter(
            &MessageFilter {
                account_id: Some(acc.id.clone()),
                limit: Some(5),
                offset: Some(10),
                ..Default::default()
            },
            "Quarterly",
        )
        .unwrap();
    assert_eq!(page.len(), 5);

    let all = store
        .list_messages(&MessageFilter {
            account_id: Some(acc.id),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.len(), 520);
    let labeled_count = all.iter().filter(|h| h.label_ids.contains(&lbl.id)).count();
    assert_eq!(labeled_count, 6);
}

#[test]
fn blob_store_rejects_traversal_and_absolute_paths() {
    let dir = tempfile::tempdir().expect("tempdir");
    let blobs = snapmail_storage::BlobStore::new(dir.path().join("blobs")).unwrap();
    let (_sha, rel) = blobs.write_raw(b"hello").unwrap();
    assert_eq!(blobs.read_raw(&rel).unwrap(), b"hello");
    assert!(blobs.read_raw(std::path::Path::new("../outside.txt")).is_err());
    let abs = dir.path().join("abs.txt");
    assert!(blobs.read_raw(&abs).is_err());
}

#[test]
fn startup_snapshot_reads_settings_and_active_account() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("snapmail.db");
    let blobs_root = dir.path().join("blobs");
    assert!(MailStore::read_startup_snapshot(&db_path).is_none());

    let store = MailStore::open(&db_path, &blobs_root).unwrap();
    let acc = store
        .upsert_account("snap@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();
    store.set_app_setting("theme", "dark").unwrap();
    store.set_app_setting("active_account_id", &acc.id).unwrap();
    drop(store);

    let snap = MailStore::read_startup_snapshot(&db_path).expect("snapshot");
    assert_eq!(snap.app_settings.get("theme").map(String::as_str), Some("dark"));
    assert_eq!(
        snap.active_account.as_ref().map(|a| a.email.as_str()),
        Some("snap@example.vn")
    );
}

#[test]
fn signatures_crud_and_single_default_per_account() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("sig@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();

    let s1 = store
        .upsert_signature(&snapmail_core::EmailSignature {
            id: String::new(),
            account_id: acc.id.clone(),
            name: "Work".into(),
            body: "-- \nWork Sig".into(),
            is_default: true,
            include_on_new: true,
            include_on_reply: true,
            updated_at: 0,
            ..Default::default()
        })
        .unwrap();
    assert!(!s1.id.is_empty());
    assert!(s1.is_default);

    let s2 = store
        .upsert_signature(&snapmail_core::EmailSignature {
            id: String::new(),
            account_id: acc.id.clone(),
            name: "Personal".into(),
            body: "-- \nPersonal Sig".into(),
            is_default: true,
            include_on_new: true,
            include_on_reply: false,
            updated_at: 0,
            ..Default::default()
        })
        .unwrap();
    let list = store.list_signatures(Some(&acc.id)).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list.iter().filter(|s| s.is_default).count(), 1);
    assert!(list.iter().find(|s| s.id == s2.id).unwrap().is_default);
    assert!(!list.iter().find(|s| s.id == s1.id).unwrap().is_default);

    store.delete_signature(&s1.id).unwrap();
    assert_eq!(store.list_signatures(Some(&acc.id)).unwrap().len(), 1);
}

#[test]
fn contacts_crud_search_touch_and_harvest() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("contacts@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();

    let c1 = store
        .upsert_contact(&snapmail_core::Contact {
            id: String::new(),
            name: "Alice Edited".into(),
            email: "Alice@Example.com".into(),
            company: "Acme Corp".into(),
            notes: "VIP".into(),
            is_favorite: true,
            use_count: 0,
            last_used_ts: 0,
            updated_at: 0,
        })
        .unwrap();

    // Case-insensitive search
    assert_eq!(store.list_contacts(Some("acme")).unwrap().len(), 1);
    assert_eq!(store.list_contacts(Some("alice@example")).unwrap().len(), 1);

    // touch_or_insert_contact preserves user-edited name and bumps usage when requested
    store
        .touch_or_insert_contact("Different Name", "alice@example.com", true)
        .unwrap();
    let after_touch = store.list_contacts(None).unwrap();
    assert_eq!(after_touch.len(), 1);
    assert_eq!(after_touch[0].name, "Alice Edited");
    assert_eq!(after_touch[0].use_count, 1);

    // Harvest from messages
    let raw = concat!(
        "From: \"Bob, Jr.\" <bob@example.com>\r\n",
        "To: alice@example.com, carol@example.com\r\n",
        "Cc: dave@example.com\r\n",
        "Subject: Harvest\r\n\r\nHi\r\n"
    );
    store
        .save_raw_message(&acc.id, "u-harv", raw.as_bytes())
        .unwrap();
    let harvested = store.harvest_contacts_from_messages(Some(&acc.id)).unwrap();
    assert_eq!(harvested, 3); // bob, carol, dave (alice already exists)

    let all = store.list_contacts(None).unwrap();
    assert_eq!(all.len(), 4);
    assert_eq!(all[0].id, c1.id); // favorite first

    store.delete_contact(&c1.id).unwrap();
    assert_eq!(store.list_contacts(None).unwrap().len(), 3);
}

#[test]
fn rich_two_column_signature_round_trip() {
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("rich@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();

    let sig = store
        .upsert_signature(&snapmail_core::EmailSignature {
            id: String::new(),
            account_id: acc.id.clone(),
            name: "Corporate 2-Col".into(),
            body: String::new(),
            layout: snapmail_core::SignatureLayout::TwoColumn,
            left_column: "Nguyễn Ngọc\nSenior Engineer".into(),
            right_column: "Phone: +84 909 000 111\nWeb: https://snapmail.local".into(),
            image_path: Some("C:/tmp/logo.png".into()),
            image_width: 140,
            image_position: snapmail_core::SignatureImagePosition::Right,
            show_divider: false,
            is_default: true,
            include_on_new: true,
            include_on_reply: true,
            updated_at: 0,
            ..Default::default()
        })
        .unwrap();

    let fetched = store.get_signature(&sig.id).unwrap().expect("get_signature");
    assert_eq!(fetched.layout, snapmail_core::SignatureLayout::TwoColumn);
    assert_eq!(fetched.left_column, "Nguyễn Ngọc\nSenior Engineer");
    assert_eq!(
        fetched.right_column,
        "Phone: +84 909 000 111\nWeb: https://snapmail.local"
    );
    assert_eq!(fetched.image_path.as_deref(), Some("C:/tmp/logo.png"));
    assert_eq!(fetched.image_width, 140);
    assert_eq!(
        fetched.image_position,
        snapmail_core::SignatureImagePosition::Right
    );
    assert!(!fetched.show_divider);

    let list = store.list_signatures(Some(&acc.id)).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0], fetched);
}

#[test]
fn gmail_rules_criteria_actions_preview_single_run_and_backward_compat() {
    use snapmail_storage::rules::{evaluate_rule, evaluate_rule_with_size};

    // 1. Backward compatibility: legacy JSON without new fields deserializes cleanly
    let legacy_cond_json = r#"{"sender_list":["alice@example.com"],"subject_contains":"Invoice","has_attachments":true}"#;
    let legacy_cond: RuleConditions = serde_json::from_str(legacy_cond_json).unwrap();
    assert_eq!(legacy_cond.sender_list, vec!["alice@example.com"]);
    assert!(legacy_cond.to_recipients.is_empty());
    assert!(legacy_cond.has_words.is_empty());
    assert!(legacy_cond.doesnt_have.is_empty());
    assert_eq!(legacy_cond.larger_than_kb, None);
    assert_eq!(legacy_cond.smaller_than_kb, None);

    let legacy_act_json = r#"{"move_to_folder":"archive","apply_label_ids":["l1"],"mark_read":true,"star":false}"#;
    let legacy_act: RuleActions = serde_json::from_str(legacy_act_json).unwrap();
    assert_eq!(legacy_act.move_to_folder.as_deref(), Some("archive"));
    assert!(!legacy_act.skip_inbox);
    assert!(!legacy_act.move_to_trash);

    // 2. Empty rule never matches
    let empty_rule = MailRule {
        id: "r-empty".into(),
        name: "Empty".into(),
        enabled: true,
        priority: 10,
        match_mode: RuleMatchMode::Any,
        conditions: RuleConditions::default(),
        actions: RuleActions::default(),
        stop_processing: false,
    };
    let sample_header = snapmail_core::MessageHeader {
        id: "m1".into(),
        account_id: "a1".into(),
        remote_uid: "u1".into(),
        subject: "Monthly Invoice".into(),
        from_addr: "Billing <billing@vendor.com>".into(),
        to_addr: "Me <me@company.vn>".into(),
        cc_addr: Some("Finance <finance@corp.org>, boss@corp.org".into()),
        date_ts: 1000,
        snippet: "Please find attached the quarterly report.".into(),
        is_read: false,
        has_attachments: false,
        attachment_count: 0,
        message_id_header: None,
        in_reply_to: None,
        references_header: None,
        folder: FOLDER_INBOX.into(),
        is_starred: false,
        label_ids: vec![],
    };
    assert!(!evaluate_rule(&empty_rule, &sample_header));

    // 3. to_recipients (To & Cc + @domain)
    let to_rule = MailRule {
        conditions: RuleConditions {
            to_recipients: vec!["@corp.org".into()],
            ..Default::default()
        },
        ..empty_rule.clone()
    };
    assert!(evaluate_rule(&to_rule, &sample_header));

    // 4. has_words + doesnt_have strict exclusion even in MatchMode::Any
    let words_and_excl = MailRule {
        match_mode: RuleMatchMode::Any,
        conditions: RuleConditions {
            has_words: vec!["quarterly".into()],
            doesnt_have: vec!["invoice".into()],
            ..Default::default()
        },
        ..empty_rule.clone()
    };
    assert!(!evaluate_rule(&words_and_excl, &sample_header));

    let words_all_match = MailRule {
        match_mode: RuleMatchMode::All,
        conditions: RuleConditions {
            has_words: vec!["quarterly".into(), "billing".into()],
            doesnt_have: vec!["spam".into()],
            ..Default::default()
        },
        ..empty_rule.clone()
    };
    assert!(evaluate_rule(&words_all_match, &sample_header));

    // 5. larger_than_kb / smaller_than_kb
    let size_rule = MailRule {
        match_mode: RuleMatchMode::All,
        conditions: RuleConditions {
            larger_than_kb: Some(2),
            smaller_than_kb: Some(5),
            ..Default::default()
        },
        ..empty_rule.clone()
    };
    assert!(!evaluate_rule_with_size(&size_rule, &sample_header, None));
    assert!(!evaluate_rule_with_size(&size_rule, &sample_header, Some(1500)));
    assert!(evaluate_rule_with_size(&size_rule, &sample_header, Some(3072)));
    assert!(!evaluate_rule_with_size(&size_rule, &sample_header, Some(6000)));

    // 6. Store integration: preview_rule_matches, skip_inbox, move_to_trash, precedence, run_single_rule
    let (_dir, store) = open_temp_store();
    let acc = store
        .upsert_account("gmailrules@example.vn", "pop3s", "mail.example.vn", 995)
        .unwrap();
    let custom_folder = store.create_folder("Newsletters").unwrap();

    let raw_promo = b"From: Promo <offers@shop.com>\r\nTo: Me <gmailrules@example.vn>\r\nSubject: Big Sale 50% Off\r\n\r\nUnsubscribe anytime.\r\n";
    let raw_newsletter = b"From: Digest <news@tech.io>\r\nTo: Me <gmailrules@example.vn>\r\nCc: Team <team@company.vn>\r\nSubject: Weekly Rust Digest\r\n\r\nHere are the top crates.\r\n";
    let raw_big = format!(
        "From: Heavy <big@files.net>\r\nTo: Me <gmailrules@example.vn>\r\nSubject: Large Payload\r\n\r\n{}\r\n",
        "X".repeat(4096)
    );
    let raw_trash = b"From: Digest <news@tech.io>\r\nTo: Me <gmailrules@example.vn>\r\nSubject: Old Digest in Trash\r\n\r\nAlready trashed.\r\n";

    let m_promo = store.save_raw_message(&acc.id, "uid-promo", raw_promo).unwrap().unwrap();
    let m_news = store.save_raw_message(&acc.id, "uid-news", raw_newsletter).unwrap().unwrap();
    let m_big = store.save_raw_message(&acc.id, "uid-big", raw_big.as_bytes()).unwrap().unwrap();
    let m_trash = store.save_raw_message(&acc.id, "uid-trash", raw_trash).unwrap().unwrap();
    store.move_to_folder(&m_trash.id, FOLDER_TRASH).unwrap();

    // Preview unsaved rule (excludes Trash, does not mutate DB)
    let preview_rule = MailRule {
        id: String::new(),
        name: "Company CC Digest".into(),
        enabled: true,
        priority: 10,
        match_mode: RuleMatchMode::All,
        conditions: RuleConditions {
            to_recipients: vec!["@company.vn".into()],
            has_words: vec!["rust".into()],
            ..Default::default()
        },
        actions: RuleActions {
            skip_inbox: true,
            mark_read: true,
            ..Default::default()
        },
        stop_processing: false,
    };
    let (total_count, samples) = store.preview_rule_matches(&acc.id, &preview_rule, 5).unwrap();
    assert_eq!(total_count, 1);
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].id, m_news.id);
    // DB remains unchanged after preview
    let news_before = store.get_message_header(&m_news.id).unwrap().unwrap();
    assert_eq!(news_before.folder, FOLDER_INBOX);
    assert!(!news_before.is_read);

    // Save 3 rules and run only one via run_single_rule
    let r_skip = store.save_rule(&preview_rule).unwrap();
    let r_trash_precedence = store
        .save_rule(&MailRule {
            id: String::new(),
            name: "Trash promos".into(),
            enabled: true,
            priority: 20,
            match_mode: RuleMatchMode::Any,
            conditions: RuleConditions {
                sender_list: vec!["offers@shop.com".into()],
                ..Default::default()
            },
            actions: RuleActions {
                move_to_folder: Some(custom_folder.id.clone()),
                skip_inbox: true,
                move_to_trash: true, // precedence: Trash wins over move_to_folder & skip_inbox
                ..Default::default()
            },
            stop_processing: false,
        })
        .unwrap();
    let r_big = store
        .save_rule(&MailRule {
            id: String::new(),
            name: "Large mail".into(),
            enabled: true,
            priority: 30,
            match_mode: RuleMatchMode::All,
            conditions: RuleConditions {
                larger_than_kb: Some(3),
                ..Default::default()
            },
            actions: RuleActions {
                star: true,
                ..Default::default()
            },
            stop_processing: false,
        })
        .unwrap();

    // Run only r_skip -> only m_news moves to Archive and is marked read
    let modified_skip = store.run_single_rule(&acc.id, &r_skip.id).unwrap();
    assert_eq!(modified_skip, 1);
    let news_after = store.get_message_header(&m_news.id).unwrap().unwrap();
    assert_eq!(news_after.folder, snapmail_core::FOLDER_ARCHIVE);
    assert!(news_after.is_read);
    assert_eq!(store.get_message_header(&m_promo.id).unwrap().unwrap().folder, FOLDER_INBOX);
    assert!(!store.get_message_header(&m_big.id).unwrap().unwrap().is_starred);

    // Run r_trash_precedence -> m_promo moves to Trash (not custom_folder/archive)
    let modified_trash = store.run_single_rule(&acc.id, &r_trash_precedence.id).unwrap();
    assert_eq!(modified_trash, 1);
    assert_eq!(store.get_message_header(&m_promo.id).unwrap().unwrap().folder, FOLDER_TRASH);

    // Run r_big -> m_big (> 3KB) is starred
    let modified_big = store.run_single_rule(&acc.id, &r_big.id).unwrap();
    assert_eq!(modified_big, 1);
    assert!(store.get_message_header(&m_big.id).unwrap().unwrap().is_starred);
}
