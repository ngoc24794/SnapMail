use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use snapmail_core::{
    new_id, Account, Draft, MailError, MessageDetail, MessageFilter, MessageHeader,
};
use snapmail_mime::parse_raw_email;

use crate::blob::{compute_sha256_hex, BlobStore};

fn map_sqlite_err(err: rusqlite::Error) -> MailError {
    MailError::Storage(err.to_string())
}

pub struct MailStore {
    conn: Connection,
    blobs: BlobStore,
}

impl MailStore {
    pub fn open(db_path: impl AsRef<Path>, blobs_root: impl Into<PathBuf>) -> Result<Self, MailError> {
        let db_path = db_path.as_ref();
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let conn = Connection::open(db_path).map_err(map_sqlite_err)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS accounts (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                protocol TEXT NOT NULL,
                host TEXT NOT NULL,
                port INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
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

            CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                subject,
                sender,
                plain_body,
                content='messages',
                content_rowid='rowid'
            );

            CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
                INSERT INTO messages_fts(rowid, subject, sender, plain_body)
                VALUES (new.rowid, new.subject, new.sender, new.plain_body);
            END;

            CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
                INSERT INTO messages_fts(messages_fts, rowid, subject, sender, plain_body)
                VALUES ('delete', old.rowid, old.subject, old.sender, old.plain_body);
            END;

            CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE ON messages BEGIN
                INSERT INTO messages_fts(messages_fts, rowid, subject, sender, plain_body)
                VALUES ('delete', old.rowid, old.subject, old.sender, old.plain_body);
                INSERT INTO messages_fts(rowid, subject, sender, plain_body)
                VALUES (new.rowid, new.subject, new.sender, new.plain_body);
            END;

            CREATE TABLE IF NOT EXISTS drafts (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
                reply_to_message_id TEXT,
                mode TEXT NOT NULL,
                to_addrs TEXT NOT NULL,
                cc_addrs TEXT NOT NULL,
                bcc_addrs TEXT NOT NULL,
                subject TEXT NOT NULL,
                body TEXT NOT NULL,
                updated_ts INTEGER NOT NULL
            );
            ",
        )
        .map_err(map_sqlite_err)?;

        let blobs = BlobStore::new(blobs_root)?;
        let store = Self { conn, blobs };
        store.migrate_thread_columns()?;
        store.backfill_thread_headers()?;
        Ok(store)
    }

    fn migrate_thread_columns(&self) -> Result<(), MailError> {
        for sql in [
            "ALTER TABLE messages ADD COLUMN message_id_header TEXT",
            "ALTER TABLE messages ADD COLUMN in_reply_to TEXT",
            "ALTER TABLE messages ADD COLUMN references_header TEXT",
        ] {
            if let Err(err) = self.conn.execute(sql, []) {
                let msg = err.to_string();
                if !msg.contains("duplicate column name") {
                    return Err(map_sqlite_err(err));
                }
            }
        }
        Ok(())
    }

    fn backfill_thread_headers(&self) -> Result<(), MailError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, raw_blob_path FROM messages WHERE message_id_header IS NULL")
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(map_sqlite_err)?;
        let mut pending = Vec::new();
        for row in rows {
            pending.push(row.map_err(map_sqlite_err)?);
        }
        drop(stmt);

        for (id, blob_path) in pending {
            if let Ok(raw) = self.blobs.read_raw(Path::new(&blob_path)) {
                if let Ok(parsed) = parse_raw_email(&raw) {
                    let msg_id = parsed.message_id_header.unwrap_or_default();
                    let _ = self.conn.execute(
                        "UPDATE messages SET message_id_header = ?1, in_reply_to = ?2, references_header = ?3 WHERE id = ?4",
                        params![msg_id, parsed.in_reply_to, parsed.references_header, id],
                    );
                }
            }
        }
        Ok(())
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    pub fn upsert_account(
        &self,
        email: &str,
        protocol: &str,
        host: &str,
        port: u16,
    ) -> Result<Account, MailError> {
        let existing: Option<Account> = self
            .conn
            .query_row(
                "SELECT id, email, protocol, host, port FROM accounts WHERE email = ?1",
                params![email],
                row_to_account,
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if let Some(acc) = existing {
            return Ok(acc);
        }

        let id = new_id();
        self.conn
            .execute(
                "INSERT INTO accounts (id, email, protocol, host, port) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, email, protocol, host, i64::from(port)],
            )
            .map_err(map_sqlite_err)?;

        Ok(Account {
            id,
            email: email.to_string(),
            display_name: None,
            host: host.to_string(),
            port,
            username: email.to_string(),
            protocol: protocol.to_string(),
        })
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>, MailError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, email, protocol, host, port FROM accounts ORDER BY email ASC")
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], row_to_account)
            .map_err(map_sqlite_err)?;
        let mut accounts = Vec::new();
        for row in rows {
            accounts.push(row.map_err(map_sqlite_err)?);
        }
        Ok(accounts)
    }

    pub fn existing_remote_uids(&self, account_id: &str) -> Result<HashSet<String>, MailError> {
        let mut stmt = self
            .conn
            .prepare("SELECT remote_uid FROM messages WHERE account_id = ?1")
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![account_id], |r| r.get::<_, String>(0))
            .map_err(map_sqlite_err)?;

        let mut set = HashSet::new();
        for uid in rows {
            set.insert(uid.map_err(map_sqlite_err)?);
        }
        Ok(set)
    }

    pub fn save_raw_message(
        &self,
        account_id: &str,
        remote_uid: &str,
        raw: &[u8],
    ) -> Result<Option<MessageHeader>, MailError> {
        let already_exists: bool = self
            .conn
            .query_row(
                "SELECT 1 FROM messages WHERE account_id = ?1 AND remote_uid = ?2",
                params![account_id, remote_uid],
                |_| Ok(true),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .unwrap_or(false);

        if already_exists {
            return Ok(None);
        }

        let (_sha256, rel_path) = self.blobs.write_raw(raw)?;
        let parsed = parse_raw_email(raw)?;
        let id = new_id();
        let has_attachments = !parsed.attachments.is_empty();
        let blob_path_str = rel_path.to_string_lossy().replace('\\', "/");

        let inserted = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO messages (
                    id, account_id, remote_uid, subject, sender, date_ts,
                    snippet, plain_body, raw_blob_path, is_read, has_attachments,
                    message_id_header, in_reply_to, references_header
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11, ?12, ?13)",
                params![
                    id,
                    account_id,
                    remote_uid,
                    parsed.subject,
                    parsed.sender,
                    parsed.date_ts,
                    parsed.snippet,
                    parsed.plain_body,
                    blob_path_str,
                    i64::from(has_attachments),
                    parsed.message_id_header,
                    parsed.in_reply_to,
                    parsed.references_header,
                ],
            )
            .map_err(map_sqlite_err)?;

        if inserted == 0 {
            return Ok(None);
        }

        Ok(Some(MessageHeader {
            id,
            account_id: account_id.to_string(),
            remote_uid: remote_uid.to_string(),
            subject: parsed.subject,
            from_addr: parsed.sender,
            to_addr: parsed.to,
            date_ts: parsed.date_ts,
            snippet: parsed.snippet,
            is_read: false,
            has_attachments,
            message_id_header: parsed.message_id_header,
            in_reply_to: parsed.in_reply_to,
            references_header: parsed.references_header,
        }))
    }

    pub fn list_messages(&self, filter: &MessageFilter) -> Result<Vec<MessageHeader>, MailError> {
        if let Some(ref q) = filter.query {
            if !q.trim().is_empty() {
                return self.search_messages(filter.account_id.as_deref(), q);
            }
        }

        let mut sql = String::from(
            "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                    message_id_header, in_reply_to, references_header
             FROM messages WHERE 1=1",
        );
        let mut bind_values: Vec<Value> = Vec::new();

        if let Some(ref acc_id) = filter.account_id {
            bind_values.push(Value::Text(acc_id.clone()));
            sql.push_str(&format!(" AND account_id = ?{}", bind_values.len()));
        }
        if filter.unread_only {
            sql.push_str(" AND is_read = 0");
        }
        if filter.with_attachments_only {
            sql.push_str(" AND has_attachments = 1");
        }

        sql.push_str(" ORDER BY date_ts DESC, rowid DESC");

        if let Some(limit) = filter.limit {
            bind_values.push(Value::Integer(limit as i64));
            sql.push_str(&format!(" LIMIT ?{}", bind_values.len()));
        }
        if let Some(offset) = filter.offset {
            if filter.limit.is_none() {
                sql.push_str(" LIMIT -1");
            }
            bind_values.push(Value::Integer(offset as i64));
            sql.push_str(&format!(" OFFSET ?{}", bind_values.len()));
        }

        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params_from_iter(bind_values.iter()), row_to_header)
            .map_err(map_sqlite_err)?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite_err)?);
        }
        Ok(out)
    }

    pub fn search_messages(
        &self,
        account_id: Option<&str>,
        query: &str,
    ) -> Result<Vec<MessageHeader>, MailError> {
        let Some(fts_query) = sanitize_fts5_query(query) else {
            return self.list_messages(&MessageFilter {
                account_id: account_id.map(str::to_string),
                ..Default::default()
            });
        };

        let mut sql = String::from(
            "SELECT m.id, m.account_id, m.remote_uid, m.subject, m.sender, m.date_ts, m.snippet, m.is_read, m.has_attachments,
                    m.message_id_header, m.in_reply_to, m.references_header
             FROM messages_fts f
             JOIN messages m ON m.rowid = f.rowid
             WHERE messages_fts MATCH ?1",
        );
        let mut bind_values: Vec<Value> = vec![Value::Text(fts_query)];

        if let Some(acc_id) = account_id {
            bind_values.push(Value::Text(acc_id.to_string()));
            sql.push_str(" AND m.account_id = ?2");
        }

        sql.push_str(" ORDER BY m.date_ts DESC, m.rowid DESC");

        let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params_from_iter(bind_values.iter()), row_to_header)
            .map_err(map_sqlite_err)?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(map_sqlite_err)?);
        }
        Ok(out)
    }

    pub fn get_message_detail(&self, message_id: &str) -> Result<MessageDetail, MailError> {
        let (mut header, plain_body, raw_blob_path) = self
            .conn
            .query_row(
                "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                        message_id_header, in_reply_to, references_header, plain_body, raw_blob_path
                 FROM messages WHERE id = ?1",
                params![message_id],
                |row| {
                    let header = row_to_header(row)?;
                    let plain_body: String = row.get(12)?;
                    let raw_blob_path: String = row.get(13)?;
                    Ok((header, plain_body, raw_blob_path))
                },
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or_else(|| MailError::Storage(format!("message not found: {message_id}")))?;

        if let Ok(raw) = self.blobs.read_raw(Path::new(&raw_blob_path)) {
            let raw_sha256 = compute_sha256_hex(&raw);
            if let Ok(parsed) = parse_raw_email(&raw) {
                header.to_addr = parsed.to;
                return Ok(MessageDetail {
                    header,
                    text_body: if parsed.plain_body.is_empty() {
                        plain_body
                    } else {
                        parsed.plain_body
                    },
                    html_body: parsed.html_body,
                    raw_sha256,
                    attachments: parsed.attachments,
                });
            }
            return Ok(MessageDetail {
                header,
                text_body: plain_body,
                html_body: None,
                raw_sha256,
                attachments: Vec::new(),
            });
        }

        Ok(MessageDetail {
            header,
            text_body: plain_body,
            html_body: None,
            raw_sha256: String::new(),
            attachments: Vec::new(),
        })
    }

    pub fn mark_read(&self, message_id: &str, is_read: bool) -> Result<(), MailError> {
        self.conn
            .execute(
                "UPDATE messages SET is_read = ?1 WHERE id = ?2",
                params![i64::from(is_read), message_id],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn upsert_draft(&self, draft: &Draft) -> Result<Draft, MailError> {
        let mut saved = draft.clone();
        if saved.id.trim().is_empty() {
            saved.id = new_id();
        }
        self.conn
            .execute(
                "INSERT INTO drafts (
                    id, account_id, reply_to_message_id, mode,
                    to_addrs, cc_addrs, bcc_addrs, subject, body, updated_ts
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(id) DO UPDATE SET
                    account_id = excluded.account_id,
                    reply_to_message_id = excluded.reply_to_message_id,
                    mode = excluded.mode,
                    to_addrs = excluded.to_addrs,
                    cc_addrs = excluded.cc_addrs,
                    bcc_addrs = excluded.bcc_addrs,
                    subject = excluded.subject,
                    body = excluded.body,
                    updated_ts = excluded.updated_ts",
                params![
                    saved.id,
                    saved.account_id,
                    saved.reply_to_message_id,
                    saved.mode,
                    saved.to_addrs,
                    saved.cc_addrs,
                    saved.bcc_addrs,
                    saved.subject,
                    saved.body,
                    saved.updated_ts
                ],
            )
            .map_err(map_sqlite_err)?;
        Ok(saved)
    }

    pub fn list_drafts(&self, account_id: Option<&str>) -> Result<Vec<Draft>, MailError> {
        let mut items = Vec::new();
        if let Some(acc_id) = account_id {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, account_id, reply_to_message_id, mode,
                            to_addrs, cc_addrs, bcc_addrs, subject, body, updated_ts
                     FROM drafts
                     WHERE account_id = ?1
                     ORDER BY updated_ts DESC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![acc_id], row_to_draft)
                .map_err(map_sqlite_err)?;
            for row in rows {
                items.push(row.map_err(map_sqlite_err)?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, account_id, reply_to_message_id, mode,
                            to_addrs, cc_addrs, bcc_addrs, subject, body, updated_ts
                     FROM drafts
                     ORDER BY updated_ts DESC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt.query_map([], row_to_draft).map_err(map_sqlite_err)?;
            for row in rows {
                items.push(row.map_err(map_sqlite_err)?);
            }
        }
        Ok(items)
    }

    pub fn delete_draft(&self, draft_id: &str) -> Result<(), MailError> {
        self.conn
            .execute("DELETE FROM drafts WHERE id = ?1", params![draft_id])
            .map_err(map_sqlite_err)?;
        Ok(())
    }
}

pub fn sanitize_fts5_query(raw: &str) -> Option<String> {
    let tokens = raw
        .split_whitespace()
        .map(|tok| {
            let escaped = tok.replace('"', "\"\"");
            format!("\"{escaped}\"")
        })
        .collect::<Vec<_>>();

    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

fn row_to_account(row: &rusqlite::Row<'_>) -> rusqlite::Result<Account> {
    let email: String = row.get(1)?;
    let port_i64: i64 = row.get(4)?;
    Ok(Account {
        id: row.get(0)?,
        email: email.clone(),
        display_name: None,
        protocol: row.get(2)?,
        host: row.get(3)?,
        port: port_i64 as u16,
        username: email,
    })
}

fn row_to_header(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageHeader> {
    Ok(MessageHeader {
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
    })
}

fn row_to_draft(row: &rusqlite::Row<'_>) -> rusqlite::Result<Draft> {
    Ok(Draft {
        id: row.get(0)?,
        account_id: row.get(1)?,
        reply_to_message_id: row.get(2)?,
        mode: row.get(3)?,
        to_addrs: row.get(4)?,
        cc_addrs: row.get(5)?,
        bcc_addrs: row.get(6)?,
        subject: row.get(7)?,
        body: row.get(8)?,
        updated_ts: row.get(9)?,
    })
}
