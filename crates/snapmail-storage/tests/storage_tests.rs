use std::collections::HashMap;

use async_trait::async_trait;
use snapmail_core::{IncomingProvider, MailError, MessageFilter, ProtocolCapabilities};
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
        updated_ts: 1000,
    };

    let saved = store.upsert_draft(&initial).expect("upsert draft");
    assert!(!saved.id.is_empty());

    let listed = store.list_drafts(Some(&acc.id)).expect("list drafts");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].subject, "Nháp tiếng Việt");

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
