use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rusqlite::{params, params_from_iter, types::Value, Connection, OpenFlags, OptionalExtension};
use snapmail_core::{
    new_id, Account, AccountSettings, Contact, Draft, EmailSignature, ExtractedAttachment, Folder,
    Label, MailError, MessageDetail, MessageFilter, MessageHeader, OutgoingMessage, RuleActions,
    SignatureImagePosition, SignatureLayout, TlsMode, FOLDER_ARCHIVE, FOLDER_DRAFTS, FOLDER_INBOX,
    FOLDER_SENT, FOLDER_TRASH, SYSTEM_FOLDERS,
};
use snapmail_mime::{extract_attachment, parse_raw_email};

use crate::blob::{compute_sha256_hex, BlobStore};

pub(crate) fn map_sqlite_err(err: rusqlite::Error) -> MailError {
    MailError::Storage(err.to_string())
}

#[derive(Debug, Clone, Default)]
pub struct StartupSnapshot {
    pub app_settings: HashMap<String, String>,
    pub active_account: Option<Account>,
}

pub struct MailStore {
    conn: Connection,
    blobs: BlobStore,
}

impl MailStore {
    pub fn read_startup_snapshot(db_path: &Path) -> Option<StartupSnapshot> {
        if !db_path.exists() {
            return None;
        }
        let conn = Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let _ = conn.execute_batch("PRAGMA busy_timeout = 5000;");

        let mut app_settings = HashMap::new();
        if let Ok(mut stmt) = conn.prepare("SELECT key, value FROM app_settings") {
            if let Ok(rows) = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))) {
                for row in rows.flatten() {
                    app_settings.insert(row.0, row.1);
                }
            }
        }

        let active_id = app_settings
            .get("active_account_id")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let active_account = if let Some(ref id) = active_id {
            conn.query_row(
                "SELECT id, email, display_name, host, port, username, protocol FROM accounts WHERE id = ?1",
                params![id],
                |row| {
                    let email: String = row.get(1)?;
                    let username: String = row
                        .get::<_, Option<String>>(5)?
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| email.clone());
                    Ok(Account {
                        id: row.get(0)?,
                        email,
                        display_name: row.get::<_, Option<String>>(2)?.filter(|s| !s.trim().is_empty()),
                        host: row.get(3)?,
                        port: row.get::<_, i64>(4)? as u16,
                        username,
                        protocol: row.get(6)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
        } else {
            None
        }
        .or_else(|| {
            conn.query_row(
                "SELECT id, email, display_name, host, port, username, protocol FROM accounts ORDER BY email ASC LIMIT 1",
                [],
                |row| {
                    let email: String = row.get(1)?;
                    let username: String = row
                        .get::<_, Option<String>>(5)?
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| email.clone());
                    Ok(Account {
                        id: row.get(0)?,
                        email,
                        display_name: row.get::<_, Option<String>>(2)?.filter(|s| !s.trim().is_empty()),
                        host: row.get(3)?,
                        port: row.get::<_, i64>(4)? as u16,
                        username,
                        protocol: row.get(6)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
        });

        Some(StartupSnapshot {
            app_settings,
            active_account,
        })
    }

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
            PRAGMA busy_timeout = 5000;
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

            DROP TRIGGER IF EXISTS messages_au;
            CREATE TRIGGER messages_au AFTER UPDATE OF subject, sender, plain_body ON messages BEGIN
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

            CREATE TABLE IF NOT EXISTS folders (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                created_ts INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS labels (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE,
                color_hex TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS message_labels (
                message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
                label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
                PRIMARY KEY (message_id, label_id)
            );

            CREATE TABLE IF NOT EXISTS mail_rules (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                priority INTEGER NOT NULL DEFAULT 0,
                match_mode TEXT NOT NULL DEFAULT 'any',
                conditions_json TEXT NOT NULL,
                actions_json TEXT NOT NULL,
                stop_processing INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS signatures (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL,
                name TEXT NOT NULL,
                body TEXT NOT NULL,
                is_default INTEGER NOT NULL DEFAULT 0,
                include_on_new INTEGER NOT NULL DEFAULT 1,
                include_on_reply INTEGER NOT NULL DEFAULT 1,
                updated_at INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS contacts (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL DEFAULT '',
                email TEXT NOT NULL UNIQUE COLLATE NOCASE,
                company TEXT NOT NULL DEFAULT '',
                notes TEXT NOT NULL DEFAULT '',
                is_favorite INTEGER NOT NULL DEFAULT 0,
                use_count INTEGER NOT NULL DEFAULT 0,
                last_used_ts INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            ",
        )
        .map_err(map_sqlite_err)?;

        let blobs = BlobStore::new(blobs_root)?;
        let store = Self { conn, blobs };
        store.migrate_schema()?;
        Ok(store)
    }

    fn migrate_schema(&self) -> Result<(), MailError> {
        for sql in [
            "ALTER TABLE accounts ADD COLUMN display_name TEXT",
            "ALTER TABLE accounts ADD COLUMN username TEXT",
            "ALTER TABLE accounts ADD COLUMN pop3_tls TEXT",
            "ALTER TABLE accounts ADD COLUMN smtp_host TEXT",
            "ALTER TABLE accounts ADD COLUMN smtp_port INTEGER",
            "ALTER TABLE accounts ADD COLUMN smtp_tls TEXT",
            "ALTER TABLE accounts ADD COLUMN allow_insecure_tls INTEGER DEFAULT 0",
            "ALTER TABLE messages ADD COLUMN message_id_header TEXT",
            "ALTER TABLE messages ADD COLUMN in_reply_to TEXT",
            "ALTER TABLE messages ADD COLUMN references_header TEXT",
            "ALTER TABLE messages ADD COLUMN folder TEXT NOT NULL DEFAULT 'inbox'",
            "ALTER TABLE messages ADD COLUMN is_starred INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE messages ADD COLUMN to_addr TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE messages ADD COLUMN cc_addr TEXT",
            "ALTER TABLE messages ADD COLUMN attachment_count INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE drafts ADD COLUMN attachments_json TEXT",
            "ALTER TABLE signatures ADD COLUMN layout TEXT NOT NULL DEFAULT 'single'",
            "ALTER TABLE signatures ADD COLUMN left_column TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE signatures ADD COLUMN right_column TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE signatures ADD COLUMN image_path TEXT",
            "ALTER TABLE signatures ADD COLUMN image_width INTEGER NOT NULL DEFAULT 110",
            "ALTER TABLE signatures ADD COLUMN image_position TEXT NOT NULL DEFAULT 'left'",
            "ALTER TABLE signatures ADD COLUMN show_divider INTEGER NOT NULL DEFAULT 1",
        ] {
            if let Err(err) = self.conn.execute(sql, []) {
                let msg = err.to_string();
                if !msg.contains("duplicate column name") {
                    return Err(map_sqlite_err(err));
                }
            }
        }

        self.conn
            .execute_batch(
                "
                CREATE INDEX IF NOT EXISTS idx_messages_acct_folder_date
                    ON messages(account_id, folder, date_ts DESC);
                CREATE INDEX IF NOT EXISTS idx_messages_acct_starred
                    ON messages(account_id, is_starred);
                CREATE INDEX IF NOT EXISTS idx_drafts_account
                    ON drafts(account_id);
                CREATE INDEX IF NOT EXISTS idx_message_labels_label
                    ON message_labels(label_id);
                CREATE INDEX IF NOT EXISTS idx_signatures_account
                    ON signatures(account_id);
                CREATE INDEX IF NOT EXISTS idx_contacts_email
                    ON contacts(email);
                CREATE INDEX IF NOT EXISTS idx_contacts_name
                    ON contacts(name);
                CREATE INDEX IF NOT EXISTS idx_contacts_rank
                    ON contacts(is_favorite DESC, use_count DESC, last_used_ts DESC);
                ",
            )
            .map_err(map_sqlite_err)?;

        const CURRENT_SCHEMA_VERSION: i64 = 1;
        let user_version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(map_sqlite_err)?;

        if user_version < CURRENT_SCHEMA_VERSION {
            self.conn
                .execute(
                    "UPDATE messages SET attachment_count = 1 WHERE has_attachments = 1 AND attachment_count = 0",
                    [],
                )
                .map_err(map_sqlite_err)?;
            self.backfill_thread_headers()?;
            self.backfill_to_addr()?;
            self.conn
                .execute_batch(&format!("PRAGMA user_version = {CURRENT_SCHEMA_VERSION};"))
                .map_err(map_sqlite_err)?;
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

    fn backfill_to_addr(&self) -> Result<(), MailError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, raw_blob_path FROM messages WHERE to_addr = ''")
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
                    if !parsed.to.trim().is_empty() {
                        self.conn
                            .execute(
                                "UPDATE messages SET to_addr = ?1 WHERE id = ?2",
                                params![parsed.to.trim(), id],
                            )
                            .map_err(map_sqlite_err)?;
                    }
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
                "SELECT id, email, protocol, host, port, display_name, username FROM accounts WHERE email = ?1",
                params![email],
                row_to_account,
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if let Some(acc) = existing {
            return Ok(acc);
        }

        let id = new_id();
        let pop3_tls = if protocol == "pop3-stls" {
            TlsMode::StartTls
        } else {
            TlsMode::ImplicitTls
        };
        self.conn
            .execute(
                "INSERT INTO accounts (id, email, protocol, host, port, username, pop3_tls) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, email, protocol, host, i64::from(port), email, pop3_tls.as_str()],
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
            .prepare("SELECT id, email, protocol, host, port, display_name, username FROM accounts ORDER BY email ASC")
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

    pub fn get_account_settings(&self, account_id: &str) -> Result<AccountSettings, MailError> {
        self.conn
            .query_row(
                "SELECT id, email, display_name, username, host, port, protocol, pop3_tls,
                        smtp_host, smtp_port, smtp_tls, allow_insecure_tls
                 FROM accounts WHERE id = ?1",
                params![account_id],
                |row| {
                    let email: String = row.get(1)?;
                    let display_name: String = row.get::<_, Option<String>>(2)?.unwrap_or_default();
                    let username: String = row
                        .get::<_, Option<String>>(3)?
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| email.clone());
                    let pop3_host: String = row.get(4)?;
                    let pop3_port = row.get::<_, i64>(5)? as u16;
                    let protocol: String = row.get(6)?;
                    let pop3_tls_raw: Option<String> = row.get(7)?;
                    let pop3_tls = pop3_tls_raw
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(TlsMode::from_str_lossy)
                        .unwrap_or_else(|| {
                            if protocol == "pop3-stls" || pop3_port == 110 {
                                TlsMode::StartTls
                            } else {
                                TlsMode::ImplicitTls
                            }
                        });
                    let smtp_host = row
                        .get::<_, Option<String>>(8)?
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| pop3_host.clone());
                    let smtp_port = row
                        .get::<_, Option<i64>>(9)?
                        .map(|p| p as u16)
                        .unwrap_or_else(|| if pop3_port == 110 { 25 } else { 587 });
                    let smtp_tls = row
                        .get::<_, Option<String>>(10)?
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| TlsMode::from_str_lossy(&s))
                        .unwrap_or_else(|| {
                            if smtp_port == 465 {
                                TlsMode::ImplicitTls
                            } else {
                                TlsMode::StartTls
                            }
                        });
                    let allow_insecure_tls = row.get::<_, Option<i64>>(11)?.unwrap_or(0) != 0;

                    Ok(AccountSettings {
                        id: row.get(0)?,
                        email,
                        display_name,
                        username,
                        pop3_host,
                        pop3_port,
                        pop3_tls,
                        smtp_host,
                        smtp_port,
                        smtp_tls,
                        allow_insecure_tls,
                    })
                },
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or_else(|| MailError::Storage(format!("account not found: {account_id}")))
    }

    pub fn save_account_settings(
        &self,
        settings: &AccountSettings,
    ) -> Result<AccountSettings, MailError> {
        let mut saved = settings.clone();
        if saved.id.trim().is_empty() {
            saved.id = new_id();
        }
        if saved.username.trim().is_empty() {
            saved.username = saved.email.clone();
        }
        let protocol = match saved.pop3_tls {
            TlsMode::StartTls => "pop3-stls",
            TlsMode::ImplicitTls | TlsMode::LegacyTls => "pop3s",
        };

        self.conn
            .execute(
                "INSERT INTO accounts (
                    id, email, protocol, host, port, display_name, username,
                    pop3_tls, smtp_host, smtp_port, smtp_tls, allow_insecure_tls
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                ON CONFLICT(id) DO UPDATE SET
                    email = excluded.email,
                    protocol = excluded.protocol,
                    host = excluded.host,
                    port = excluded.port,
                    display_name = excluded.display_name,
                    username = excluded.username,
                    pop3_tls = excluded.pop3_tls,
                    smtp_host = excluded.smtp_host,
                    smtp_port = excluded.smtp_port,
                    smtp_tls = excluded.smtp_tls,
                    allow_insecure_tls = excluded.allow_insecure_tls",
                params![
                    saved.id,
                    saved.email.trim(),
                    protocol,
                    saved.pop3_host.trim(),
                    i64::from(saved.pop3_port),
                    saved.display_name.trim(),
                    saved.username.trim(),
                    saved.pop3_tls.as_str(),
                    saved.smtp_host.trim(),
                    i64::from(saved.smtp_port),
                    saved.smtp_tls.as_str(),
                    i64::from(saved.allow_insecure_tls),
                ],
            )
            .map_err(map_sqlite_err)?;

        Ok(saved)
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
        let attachment_count = parsed.attachments.len() as u32;
        let has_attachments = attachment_count > 0;
        let blob_path_str = rel_path.to_string_lossy().replace('\\', "/");

        let inserted = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO messages (
                    id, account_id, remote_uid, subject, sender, date_ts,
                    snippet, plain_body, raw_blob_path, is_read, has_attachments, attachment_count,
                    message_id_header, in_reply_to, references_header, to_addr, cc_addr
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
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
                    i64::from(attachment_count),
                    parsed.message_id_header,
                    parsed.in_reply_to,
                    parsed.references_header,
                    parsed.to,
                    parsed.cc,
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
            cc_addr: parsed.cc,
            date_ts: parsed.date_ts,
            snippet: parsed.snippet,
            is_read: false,
            has_attachments,
            attachment_count,
            message_id_header: parsed.message_id_header,
            in_reply_to: parsed.in_reply_to,
            references_header: parsed.references_header,
            folder: FOLDER_INBOX.to_string(),
            is_starred: false,
            label_ids: Vec::new(),
        }))
    }

    pub fn save_sent_message(
        &self,
        account_id: &str,
        raw_eml_bytes: &[u8],
        outgoing: &OutgoingMessage,
        message_id_header: &str,
    ) -> Result<MessageHeader, MailError> {
        let (_sha256, rel_path) = self.blobs.write_raw(raw_eml_bytes)?;
        let parsed = parse_raw_email(raw_eml_bytes).ok();
        let id = new_id();
        let remote_uid = format!("sent-{}", new_id());
        let blob_path_str = rel_path.to_string_lossy().replace('\\', "/");

        let subject = if outgoing.subject.trim().is_empty() {
            parsed
                .as_ref()
                .map(|p| p.subject.clone())
                .unwrap_or_else(|| "(No Subject)".to_string())
        } else {
            outgoing.subject.trim().to_string()
        };
        let sender = if outgoing.from.trim().is_empty() {
            parsed
                .as_ref()
                .map(|p| p.sender.clone())
                .unwrap_or_default()
        } else {
            outgoing.from.trim().to_string()
        };
        let to_addr = if !outgoing.to.is_empty() {
            outgoing.to.join(", ")
        } else if !outgoing.cc.is_empty() {
            outgoing.cc.join(", ")
        } else if !outgoing.bcc.is_empty() {
            outgoing.bcc.join(", ")
        } else {
            parsed.as_ref().map(|p| p.to.clone()).unwrap_or_default()
        };
        let date_ts = parsed
            .as_ref()
            .map(|p| p.date_ts)
            .filter(|&ts| ts > 0)
            .unwrap_or_else(|| Utc::now().timestamp());
        let plain_body = parsed
            .as_ref()
            .map(|p| p.plain_body.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| outgoing.plain_body.clone());
        let snippet = parsed
            .as_ref()
            .map(|p| p.snippet.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| outgoing.plain_body.chars().take(150).collect());
        let attachment_count = if !outgoing.attachments.is_empty() {
            outgoing.attachments.len() as u32
        } else {
            parsed
                .as_ref()
                .map(|p| p.attachments.len() as u32)
                .unwrap_or(0)
        };
        let has_attachments = attachment_count > 0;

        let norm_msg_id = message_id_header
            .trim()
            .trim_matches(|c| c == '<' || c == '>')
            .trim()
            .to_string();
        let in_reply_to = outgoing
            .in_reply_to
            .as_deref()
            .map(|s| s.trim().trim_matches(|c| c == '<' || c == '>').trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| parsed.as_ref().and_then(|p| p.in_reply_to.clone()));
        let references_header = outgoing
            .references
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| parsed.as_ref().and_then(|p| p.references_header.clone()));

        let cc_addr = (!outgoing.cc.is_empty())
            .then(|| outgoing.cc.join(", "))
            .or_else(|| parsed.as_ref().and_then(|p| p.cc.clone()));

        self.conn
            .execute(
                "INSERT INTO messages (
                    id, account_id, remote_uid, subject, sender, date_ts,
                    snippet, plain_body, raw_blob_path, is_read, has_attachments, attachment_count,
                    message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?11, ?12, ?13, ?14, ?15, 0, ?16, ?17)",
                params![
                    id,
                    account_id,
                    remote_uid,
                    subject,
                    sender,
                    date_ts,
                    snippet,
                    plain_body,
                    blob_path_str,
                    i64::from(has_attachments),
                    i64::from(attachment_count),
                    norm_msg_id,
                    in_reply_to,
                    references_header,
                    FOLDER_SENT,
                    to_addr,
                    cc_addr,
                ],
            )
            .map_err(map_sqlite_err)?;

        Ok(MessageHeader {
            id,
            account_id: account_id.to_string(),
            remote_uid,
            subject,
            from_addr: sender,
            to_addr,
            cc_addr,
            date_ts,
            snippet,
            is_read: true,
            has_attachments,
            attachment_count,
            message_id_header: (!norm_msg_id.is_empty()).then_some(norm_msg_id),
            in_reply_to,
            references_header,
            folder: FOLDER_SENT.to_string(),
            is_starred: false,
            label_ids: Vec::new(),
        })
    }

    pub fn list_messages(&self, filter: &MessageFilter) -> Result<Vec<MessageHeader>, MailError> {
        if let Some(ref q) = filter.query {
            if !q.trim().is_empty() {
                return self.search_messages_with_filter(filter, q);
            }
        }

        let mut sql = String::from(
            "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                    message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr, attachment_count
             FROM messages WHERE 1=1",
        );
        let mut bind_values: Vec<Value> = Vec::new();
        append_message_filters(&mut sql, &mut bind_values, filter, "");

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
        drop(stmt);
        self.hydrate_message_labels(&mut out)?;
        Ok(out)
    }

    pub fn search_messages(
        &self,
        account_id: Option<&str>,
        query: &str,
    ) -> Result<Vec<MessageHeader>, MailError> {
        self.search_messages_with_filter(
            &MessageFilter {
                account_id: account_id.map(str::to_string),
                ..Default::default()
            },
            query,
        )
    }

    pub fn search_messages_with_filter(
        &self,
        filter: &MessageFilter,
        query: &str,
    ) -> Result<Vec<MessageHeader>, MailError> {
        let Some(fts_query) = sanitize_fts5_query(query) else {
            let mut no_query = filter.clone();
            no_query.query = None;
            return self.list_messages(&no_query);
        };

        let mut sql = String::from(
            "SELECT m.id, m.account_id, m.remote_uid, m.subject, m.sender, m.date_ts, m.snippet, m.is_read, m.has_attachments,
                    m.message_id_header, m.in_reply_to, m.references_header, m.folder, m.is_starred, m.to_addr, m.cc_addr, m.attachment_count
             FROM messages_fts f
             JOIN messages m ON m.rowid = f.rowid
             WHERE messages_fts MATCH ?1",
        );
        let mut bind_values: Vec<Value> = vec![Value::Text(fts_query)];
        append_message_filters(&mut sql, &mut bind_values, filter, "m.");

        sql.push_str(" ORDER BY m.date_ts DESC, m.rowid DESC");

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
        drop(stmt);
        self.hydrate_message_labels(&mut out)?;
        Ok(out)
    }

    pub fn get_message_detail(&self, message_id: &str) -> Result<MessageDetail, MailError> {
        let (mut header, plain_body, raw_blob_path) = self
            .conn
            .query_row(
                "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                        message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr, attachment_count,
                        plain_body, raw_blob_path
                 FROM messages WHERE id = ?1",
                params![message_id],
                |row| {
                    let header = row_to_header(row)?;
                    let plain_body: String = row.get(17)?;
                    let raw_blob_path: String = row.get(18)?;
                    Ok((header, plain_body, raw_blob_path))
                },
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or_else(|| MailError::Storage(format!("message not found: {message_id}")))?;

        self.hydrate_message_labels(std::slice::from_mut(&mut header))?;

        if let Ok(raw) = self.blobs.read_raw(Path::new(&raw_blob_path)) {
            let raw_sha256 = compute_sha256_hex(&raw);
            if let Ok(parsed) = parse_raw_email(&raw) {
                header.to_addr = parsed.to;
                if parsed.cc.is_some() {
                    header.cc_addr = parsed.cc;
                }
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

    pub fn set_starred(&self, message_id: &str, is_starred: bool) -> Result<(), MailError> {
        self.conn
            .execute(
                "UPDATE messages SET is_starred = ?1 WHERE id = ?2",
                params![i64::from(is_starred), message_id],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn move_to_folder(&self, message_id: &str, folder: &str) -> Result<(), MailError> {
        let target = folder.trim();
        if target.is_empty() {
            return Err(MailError::Storage("target folder cannot be empty".into()));
        }
        self.conn
            .execute(
                "UPDATE messages SET folder = ?1 WHERE id = ?2",
                params![target, message_id],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn empty_trash(&self, account_id: Option<&str>) -> Result<usize, MailError> {
        let mut candidate_paths = Vec::new();
        let deleted = if let Some(acc_id) = account_id {
            let mut stmt = self
                .conn
                .prepare("SELECT raw_blob_path FROM messages WHERE folder = ?1 AND account_id = ?2")
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![FOLDER_TRASH, acc_id], |row| row.get::<_, String>(0))
                .map_err(map_sqlite_err)?;
            for row in rows {
                candidate_paths.push(row.map_err(map_sqlite_err)?);
            }
            drop(stmt);

            self.conn
                .execute(
                    "DELETE FROM messages WHERE folder = ?1 AND account_id = ?2",
                    params![FOLDER_TRASH, acc_id],
                )
                .map_err(map_sqlite_err)?
        } else {
            let mut stmt = self
                .conn
                .prepare("SELECT raw_blob_path FROM messages WHERE folder = ?1")
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![FOLDER_TRASH], |row| row.get::<_, String>(0))
                .map_err(map_sqlite_err)?;
            for row in rows {
                candidate_paths.push(row.map_err(map_sqlite_err)?);
            }
            drop(stmt);

            self.conn
                .execute("DELETE FROM messages WHERE folder = ?1", params![FOLDER_TRASH])
                .map_err(map_sqlite_err)?
        };
        self.gc_unreferenced_blobs(&candidate_paths)?;
        Ok(deleted)
    }

    pub fn delete_message_permanently(&self, message_id: &str) -> Result<(), MailError> {
        let raw_blob_path: Option<String> = self
            .conn
            .query_row(
                "SELECT raw_blob_path FROM messages WHERE id = ?1",
                params![message_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        self.conn
            .execute("DELETE FROM messages WHERE id = ?1", params![message_id])
            .map_err(map_sqlite_err)?;

        if let Some(path) = raw_blob_path {
            self.gc_unreferenced_blobs(&[path])?;
        }
        Ok(())
    }

    fn gc_unreferenced_blobs(&self, paths: &[String]) -> Result<(), MailError> {
        let unique: HashSet<&str> = paths.iter().map(String::as_str).collect();
        for rel_path in unique {
            if rel_path.trim().is_empty() {
                continue;
            }
            let still_referenced: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE raw_blob_path = ?1)",
                    params![rel_path],
                    |row| row.get(0),
                )
                .map_err(map_sqlite_err)?;
            if !still_referenced {
                self.blobs.delete_if_exists(Path::new(rel_path))?;
            }
        }
        Ok(())
    }

    pub fn extract_message_attachment(
        &self,
        message_id: &str,
        attachment_index: usize,
    ) -> Result<ExtractedAttachment, MailError> {
        let raw_blob_path: String = self
            .conn
            .query_row(
                "SELECT raw_blob_path FROM messages WHERE id = ?1",
                params![message_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?
            .ok_or_else(|| MailError::Storage(format!("message not found: {message_id}")))?;

        let raw = self.blobs.read_raw(Path::new(&raw_blob_path))?;
        extract_attachment(&raw, attachment_index)
    }

    pub fn list_folders_with_counts(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<Folder>, MailError> {
        let mut counts: HashMap<String, (usize, usize)> = HashMap::new();
        let (sql, param_vec): (&str, Vec<Value>) = if let Some(acc_id) = account_id {
            (
                "SELECT folder,
                        SUM(CASE WHEN is_read = 0 THEN 1 ELSE 0 END),
                        COUNT(*)
                 FROM messages
                 WHERE account_id = ?1
                 GROUP BY folder",
                vec![Value::Text(acc_id.to_string())],
            )
        } else {
            (
                "SELECT folder,
                        SUM(CASE WHEN is_read = 0 THEN 1 ELSE 0 END),
                        COUNT(*)
                 FROM messages
                 GROUP BY folder",
                Vec::new(),
            )
        };

        let mut stmt = self.conn.prepare(sql).map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params_from_iter(param_vec.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as usize,
                    row.get::<_, i64>(2)? as usize,
                ))
            })
            .map_err(map_sqlite_err)?;
        for row in rows {
            let (folder, unread, total) = row.map_err(map_sqlite_err)?;
            counts.insert(folder, (unread, total));
        }
        drop(stmt);

        let drafts_table_count: usize = if let Some(acc_id) = account_id {
            self.conn
                .query_row(
                    "SELECT COUNT(*) FROM drafts WHERE account_id = ?1",
                    params![acc_id],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(map_sqlite_err)? as usize
        } else {
            self.conn
                .query_row("SELECT COUNT(*) FROM drafts", [], |row| row.get::<_, i64>(0))
                .map_err(map_sqlite_err)? as usize
        };

        let mut folders = Vec::new();
        for sys in SYSTEM_FOLDERS {
            let name = match sys {
                FOLDER_INBOX => "Inbox",
                FOLDER_SENT => "Sent",
                FOLDER_DRAFTS => "Drafts",
                FOLDER_ARCHIVE => "Archive",
                FOLDER_TRASH => "Trash",
                other => other,
            };
            let (unread_count, mut total_count) = counts.get(sys).copied().unwrap_or((0, 0));
            if sys == FOLDER_DRAFTS {
                total_count += drafts_table_count;
            }
            folders.push(Folder {
                id: sys.to_string(),
                name: name.to_string(),
                slug: sys.to_string(),
                is_system: true,
                unread_count,
                total_count,
            });
        }

        let mut stmt = self
            .conn
            .prepare("SELECT id, name FROM folders ORDER BY created_ts ASC, name ASC")
            .map_err(map_sqlite_err)?;
        let custom_rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(map_sqlite_err)?;
        for row in custom_rows {
            let (id, name) = row.map_err(map_sqlite_err)?;
            let (unread_count, total_count) = counts.get(&id).copied().unwrap_or((0, 0));
            folders.push(Folder {
                slug: id.clone(),
                id,
                name,
                is_system: false,
                unread_count,
                total_count,
            });
        }

        Ok(folders)
    }

    pub fn create_folder(&self, name: &str) -> Result<Folder, MailError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(MailError::Storage("folder name cannot be empty".into()));
        }
        if SYSTEM_FOLDERS
            .iter()
            .any(|s| s.eq_ignore_ascii_case(trimmed))
        {
            return Err(MailError::Storage(format!(
                "'{trimmed}' is a reserved system folder"
            )));
        }

        let id = new_id();
        let created_ts = Utc::now().timestamp();
        self.conn
            .execute(
                "INSERT INTO folders (id, name, created_ts) VALUES (?1, ?2, ?3)",
                params![id, trimmed, created_ts],
            )
            .map_err(map_sqlite_err)?;

        Ok(Folder {
            slug: id.clone(),
            id,
            name: trimmed.to_string(),
            is_system: false,
            unread_count: 0,
            total_count: 0,
        })
    }

    pub fn rename_folder(&self, id: &str, name: &str) -> Result<(), MailError> {
        if SYSTEM_FOLDERS.contains(&id) {
            return Err(MailError::Storage("cannot rename system folder".into()));
        }
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(MailError::Storage("folder name cannot be empty".into()));
        }
        let lower = trimmed.to_ascii_lowercase();
        if SYSTEM_FOLDERS.iter().any(|sys| *sys == lower) {
            return Err(MailError::Storage(format!(
                "'{trimmed}' is a reserved system folder name"
            )));
        }
        self.conn
            .execute(
                "UPDATE folders SET name = ?1 WHERE id = ?2",
                params![trimmed, id],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn delete_folder(&self, id: &str) -> Result<(), MailError> {
        if SYSTEM_FOLDERS.contains(&id) {
            return Err(MailError::Storage("cannot delete system folder".into()));
        }
        let tx = self.conn.unchecked_transaction().map_err(map_sqlite_err)?;
        tx.execute(
            "UPDATE messages SET folder = ?1 WHERE folder = ?2",
            params![FOLDER_INBOX, id],
        )
        .map_err(map_sqlite_err)?;
        tx.execute("DELETE FROM folders WHERE id = ?1", params![id])
            .map_err(map_sqlite_err)?;

        let mut updates: Vec<(String, String)> = Vec::new();
        {
            let mut stmt = tx
                .prepare("SELECT id, actions_json FROM mail_rules")
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .map_err(map_sqlite_err)?;
            for row in rows {
                let (rule_id, act_json) = row.map_err(map_sqlite_err)?;
                if let Ok(mut actions) = serde_json::from_str::<RuleActions>(&act_json) {
                    if actions.move_to_folder.as_deref().map(str::trim) == Some(id) {
                        actions.move_to_folder = None;
                        let new_json = serde_json::to_string(&actions)
                            .map_err(|e| MailError::Other(e.to_string()))?;
                        updates.push((rule_id, new_json));
                    }
                }
            }
        }
        for (rule_id, new_json) in updates {
            tx.execute(
                "UPDATE mail_rules SET actions_json = ?1 WHERE id = ?2",
                params![new_json, rule_id],
            )
            .map_err(map_sqlite_err)?;
        }

        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn list_labels_with_counts(
        &self,
        account_id: Option<&str>,
    ) -> Result<Vec<Label>, MailError> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        let (sql, param_vec): (&str, Vec<Value>) = if let Some(acc_id) = account_id {
            (
                "SELECT ml.label_id, COUNT(*)
                 FROM message_labels ml
                 JOIN messages m ON m.id = ml.message_id
                 WHERE m.account_id = ?1 AND m.folder != 'trash'
                 GROUP BY ml.label_id",
                vec![Value::Text(acc_id.to_string())],
            )
        } else {
            (
                "SELECT ml.label_id, COUNT(*)
                 FROM message_labels ml
                 JOIN messages m ON m.id = ml.message_id
                 WHERE m.folder != 'trash'
                 GROUP BY ml.label_id",
                Vec::new(),
            )
        };

        let mut stmt = self.conn.prepare(sql).map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params_from_iter(param_vec.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
            })
            .map_err(map_sqlite_err)?;
        for row in rows {
            let (label_id, count) = row.map_err(map_sqlite_err)?;
            counts.insert(label_id, count);
        }
        drop(stmt);

        let mut stmt = self
            .conn
            .prepare("SELECT id, name, color_hex FROM labels ORDER BY name ASC")
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(map_sqlite_err)?;

        let mut labels = Vec::new();
        for row in rows {
            let (id, name, color_hex) = row.map_err(map_sqlite_err)?;
            let message_count = counts.get(&id).copied().unwrap_or(0);
            labels.push(Label {
                id,
                name,
                color_hex,
                message_count,
            });
        }
        Ok(labels)
    }

    pub fn create_label(&self, name: &str, color_hex: &str) -> Result<Label, MailError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(MailError::Storage("label name cannot be empty".into()));
        }
        let color = if color_hex.trim().is_empty() {
            "#7C3AED"
        } else {
            color_hex.trim()
        };
        let id = new_id();
        self.conn
            .execute(
                "INSERT INTO labels (id, name, color_hex) VALUES (?1, ?2, ?3)",
                params![id, trimmed, color],
            )
            .map_err(map_sqlite_err)?;
        Ok(Label {
            id,
            name: trimmed.to_string(),
            color_hex: color.to_string(),
            message_count: 0,
        })
    }

    pub fn update_label(&self, id: &str, name: &str, color_hex: &str) -> Result<(), MailError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(MailError::Storage("label name cannot be empty".into()));
        }
        let color = if color_hex.trim().is_empty() {
            "#7C3AED"
        } else {
            color_hex.trim()
        };
        self.conn
            .execute(
                "UPDATE labels SET name = ?1, color_hex = ?2 WHERE id = ?3",
                params![trimmed, color, id],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn delete_label(&self, id: &str) -> Result<(), MailError> {
        self.conn
            .execute("DELETE FROM labels WHERE id = ?1", params![id])
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn add_label_to_message(&self, message_id: &str, label_id: &str) -> Result<(), MailError> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO message_labels (message_id, label_id) VALUES (?1, ?2)",
                params![message_id, label_id],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn remove_label_from_message(
        &self,
        message_id: &str,
        label_id: &str,
    ) -> Result<(), MailError> {
        self.conn
            .execute(
                "DELETE FROM message_labels WHERE message_id = ?1 AND label_id = ?2",
                params![message_id, label_id],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn set_message_labels(
        &self,
        message_id: &str,
        label_ids: &[String],
    ) -> Result<(), MailError> {
        let tx = self.conn.unchecked_transaction().map_err(map_sqlite_err)?;
        tx.execute(
            "DELETE FROM message_labels WHERE message_id = ?1",
            params![message_id],
        )
        .map_err(map_sqlite_err)?;
        for label_id in label_ids {
            tx.execute(
                "INSERT OR IGNORE INTO message_labels (message_id, label_id) VALUES (?1, ?2)",
                params![message_id, label_id],
            )
            .map_err(map_sqlite_err)?;
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    pub(crate) fn hydrate_message_labels(
        &self,
        headers: &mut [MessageHeader],
    ) -> Result<(), MailError> {
        if headers.is_empty() {
            return Ok(());
        }

        let mut by_msg: HashMap<String, Vec<String>> = HashMap::new();
        for chunk in headers.chunks(500) {
            let placeholders: String = (1..=chunk.len())
                .map(|idx| format!("?{idx}"))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT message_id, label_id FROM message_labels WHERE message_id IN ({placeholders})"
            );
            let params: Vec<Value> = chunk
                .iter()
                .map(|h| Value::Text(h.id.clone()))
                .collect();

            let mut stmt = self.conn.prepare(&sql).map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params_from_iter(params.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(map_sqlite_err)?;

            for row in rows {
                let (msg_id, label_id) = row.map_err(map_sqlite_err)?;
                by_msg.entry(msg_id).or_default().push(label_id);
            }
        }

        for h in headers.iter_mut() {
            if let Some(labels) = by_msg.remove(&h.id) {
                h.label_ids = labels;
            }
        }
        Ok(())
    }

    pub fn upsert_draft(&self, draft: &Draft) -> Result<Draft, MailError> {
        let mut saved = draft.clone();
        if saved.id.trim().is_empty() {
            saved.id = new_id();
        }
        let attachments_json = serde_json::to_string(&saved.attachments)
            .map_err(|e| MailError::Other(e.to_string()))?;
        self.conn
            .execute(
                "INSERT INTO drafts (
                    id, account_id, reply_to_message_id, mode,
                    to_addrs, cc_addrs, bcc_addrs, subject, body, updated_ts, attachments_json
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                ON CONFLICT(id) DO UPDATE SET
                    account_id = excluded.account_id,
                    reply_to_message_id = excluded.reply_to_message_id,
                    mode = excluded.mode,
                    to_addrs = excluded.to_addrs,
                    cc_addrs = excluded.cc_addrs,
                    bcc_addrs = excluded.bcc_addrs,
                    subject = excluded.subject,
                    body = excluded.body,
                    updated_ts = excluded.updated_ts,
                    attachments_json = excluded.attachments_json",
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
                    saved.updated_ts,
                    attachments_json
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
                            to_addrs, cc_addrs, bcc_addrs, subject, body, updated_ts, attachments_json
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
                            to_addrs, cc_addrs, bcc_addrs, subject, body, updated_ts, attachments_json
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

    pub fn get_app_setting(&self, key: &str) -> Result<Option<String>, MailError> {
        self.conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)
    }

    pub fn set_app_setting(&self, key: &str, value: &str) -> Result<(), MailError> {
        self.conn
            .execute(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn list_app_settings(&self) -> Result<HashMap<String, String>, MailError> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM app_settings")
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .map_err(map_sqlite_err)?;
        let mut map = HashMap::new();
        for row in rows {
            let (k, v) = row.map_err(map_sqlite_err)?;
            map.insert(k, v);
        }
        Ok(map)
    }
}

fn append_message_filters(
    sql: &mut String,
    bind_values: &mut Vec<Value>,
    filter: &MessageFilter,
    alias: &str,
) {
    if let Some(ref acc_id) = filter.account_id {
        bind_values.push(Value::Text(acc_id.clone()));
        sql.push_str(&format!(" AND {alias}account_id = ?{}", bind_values.len()));
    }
    if let Some(ref folder) = filter.folder {
        bind_values.push(Value::Text(folder.clone()));
        sql.push_str(&format!(" AND {alias}folder = ?{}", bind_values.len()));
    } else if !filter.include_trash {
        bind_values.push(Value::Text(FOLDER_TRASH.to_string()));
        sql.push_str(&format!(" AND {alias}folder != ?{}", bind_values.len()));
    }
    if filter.starred_only {
        sql.push_str(&format!(" AND {alias}is_starred = 1"));
    }
    if let Some(ref label_id) = filter.label_id {
        bind_values.push(Value::Text(label_id.clone()));
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM message_labels ml WHERE ml.message_id = {alias}id AND ml.label_id = ?{})",
            bind_values.len()
        ));
    }
    if filter.unread_only {
        sql.push_str(&format!(" AND {alias}is_read = 0"));
    }
    if filter.with_attachments_only {
        sql.push_str(&format!(" AND {alias}has_attachments = 1"));
    }
}

pub fn store_keyring_password(account_key: &str, password: &str) -> Result<(), MailError> {
    if account_key.trim().is_empty() || password.is_empty() {
        return Ok(());
    }
    let entry = keyring::Entry::new("snapmail", account_key.trim())
        .map_err(|e| MailError::Auth(format!("keyring init failed: {e}")))?;
    entry
        .set_password(password)
        .map_err(|e| MailError::Auth(format!("keyring save failed: {e}")))?;
    Ok(())
}

pub fn load_keyring_password(account_key: &str) -> Option<String> {
    if account_key.trim().is_empty() {
        return None;
    }
    let entry = keyring::Entry::new("snapmail", account_key.trim()).ok()?;
    entry.get_password().ok().filter(|p| !p.is_empty())
}

pub fn store_keyring_password_for_account(
    account_id: &str,
    kind: &str,
    secret: &str,
) -> Result<(), MailError> {
    let acc = account_id.trim();
    let k = kind.trim();
    if acc.is_empty() || k.is_empty() || secret.is_empty() {
        return Ok(());
    }
    store_keyring_password(&format!("acct:{acc}:{k}"), secret)
}

pub fn load_keyring_password_for_account(
    account_id: &str,
    email_fallback: Option<&str>,
    kind: &str,
) -> Option<String> {
    let acc = account_id.trim();
    let k = kind.trim();
    if !acc.is_empty() && !k.is_empty() {
        if let Some(pw) = load_keyring_password(&format!("acct:{acc}:{k}")) {
            return Some(pw);
        }
    }
    let email = email_fallback.map(str::trim).filter(|s| !s.is_empty())?;
    if k.eq_ignore_ascii_case("smtp") {
        load_keyring_password(&format!("{email}:smtp")).or_else(|| load_keyring_password(email))
    } else {
        load_keyring_password(email)
    }
}

pub fn store_account_passwords(
    email: &str,
    pop3_password: Option<&str>,
    smtp_password: Option<&str>,
) -> Result<(), MailError> {
    if let Some(pass) = pop3_password.filter(|p| !p.is_empty()) {
        store_keyring_password(email, pass)?;
    }
    if let Some(pass) = smtp_password.filter(|p| !p.is_empty()) {
        store_keyring_password(&format!("{}:smtp", email.trim()), pass)?;
    }
    Ok(())
}

pub fn load_pop3_password(email: &str) -> Option<String> {
    for key in ["SNAPMAIL_POP3_PASS", "SNAPMAIL_PASS"] {
        if let Ok(val) = std::env::var(key) {
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    load_keyring_password(email)
}

pub fn load_smtp_password(email: &str) -> Option<String> {
    for key in ["SNAPMAIL_SMTP_PASS", "SNAPMAIL_PASS"] {
        if let Ok(val) = std::env::var(key) {
            if !val.is_empty() {
                return Some(val);
            }
        }
    }
    load_keyring_password(&format!("{}:smtp", email.trim()))
        .or_else(|| load_keyring_password(email))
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
    let display_name: Option<String> = row.get::<_, Option<String>>(5)?.filter(|s| !s.is_empty());
    let username: String = row
        .get::<_, Option<String>>(6)?
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| email.clone());
    Ok(Account {
        id: row.get(0)?,
        email,
        display_name,
        protocol: row.get(2)?,
        host: row.get(3)?,
        port: port_i64 as u16,
        username,
    })
}

pub(crate) fn row_to_header(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageHeader> {
    Ok(MessageHeader {
        id: row.get(0)?,
        account_id: row.get(1)?,
        remote_uid: row.get(2)?,
        subject: row.get(3)?,
        from_addr: row.get(4)?,
        to_addr: row.get::<_, Option<String>>(14)?.unwrap_or_default(),
        cc_addr: row.get::<_, Option<String>>(15)?.filter(|s| !s.is_empty()),
        date_ts: row.get(5)?,
        snippet: row.get(6)?,
        is_read: row.get::<_, i64>(7)? != 0,
        has_attachments: row.get::<_, i64>(8)? != 0,
        attachment_count: row.get::<_, Option<i64>>(16)?.unwrap_or(0).max(0) as u32,
        message_id_header: row.get::<_, Option<String>>(9)?.filter(|s| !s.is_empty()),
        in_reply_to: row.get::<_, Option<String>>(10)?.filter(|s| !s.is_empty()),
        references_header: row.get::<_, Option<String>>(11)?.filter(|s| !s.is_empty()),
        folder: row
            .get::<_, Option<String>>(12)?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| FOLDER_INBOX.to_string()),
        is_starred: row.get::<_, Option<i64>>(13)?.unwrap_or(0) != 0,
        label_ids: Vec::new(),
    })
}

fn row_to_draft(row: &rusqlite::Row<'_>) -> rusqlite::Result<Draft> {
    let attachments_json: Option<String> = row.get(10)?;
    let attachments = attachments_json
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default();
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
        attachments,
        updated_ts: row.get(9)?,
    })
}

impl MailStore {
    pub fn list_signatures(&self, account_id: Option<&str>) -> Result<Vec<EmailSignature>, MailError> {
        let mut out = Vec::new();
        if let Some(acc_id) = account_id {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, account_id, name, body, is_default, include_on_new, include_on_reply, updated_at,
                            layout, left_column, right_column, image_path, image_width, image_position, show_divider
                     FROM signatures
                     WHERE account_id = ?1
                     ORDER BY is_default DESC, name ASC, id ASC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![acc_id], row_to_signature)
                .map_err(map_sqlite_err)?;
            for row in rows {
                out.push(row.map_err(map_sqlite_err)?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, account_id, name, body, is_default, include_on_new, include_on_reply, updated_at,
                            layout, left_column, right_column, image_path, image_width, image_position, show_divider
                     FROM signatures
                     ORDER BY is_default DESC, name ASC, id ASC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], row_to_signature)
                .map_err(map_sqlite_err)?;
            for row in rows {
                out.push(row.map_err(map_sqlite_err)?);
            }
        }
        Ok(out)
    }

    pub fn get_signature(&self, id: &str) -> Result<Option<EmailSignature>, MailError> {
        self.conn
            .query_row(
                "SELECT id, account_id, name, body, is_default, include_on_new, include_on_reply, updated_at,
                        layout, left_column, right_column, image_path, image_width, image_position, show_divider
                 FROM signatures
                 WHERE id = ?1",
                params![id],
                row_to_signature,
            )
            .optional()
            .map_err(map_sqlite_err)
    }

    pub fn upsert_signature(&self, sig: &EmailSignature) -> Result<EmailSignature, MailError> {
        let mut saved = sig.clone();
        if saved.id.trim().is_empty() {
            saved.id = new_id();
        }
        saved.name = saved.name.trim().to_string();
        if saved.name.is_empty() {
            return Err(MailError::Storage("signature name cannot be empty".into()));
        }
        saved.image_width = saved.clamped_image_width();
        saved.image_path = saved
            .image_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        saved.updated_at = Utc::now().timestamp();

        let tx = self.conn.unchecked_transaction().map_err(map_sqlite_err)?;
        if saved.is_default {
            tx.execute(
                "UPDATE signatures SET is_default = 0 WHERE account_id = ?1 AND id != ?2",
                params![saved.account_id, saved.id],
            )
            .map_err(map_sqlite_err)?;
        }
        tx.execute(
            "INSERT INTO signatures (
                id, account_id, name, body, is_default, include_on_new, include_on_reply, updated_at,
                layout, left_column, right_column, image_path, image_width, image_position, show_divider
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(id) DO UPDATE SET
                account_id = excluded.account_id,
                name = excluded.name,
                body = excluded.body,
                is_default = excluded.is_default,
                include_on_new = excluded.include_on_new,
                include_on_reply = excluded.include_on_reply,
                updated_at = excluded.updated_at,
                layout = excluded.layout,
                left_column = excluded.left_column,
                right_column = excluded.right_column,
                image_path = excluded.image_path,
                image_width = excluded.image_width,
                image_position = excluded.image_position,
                show_divider = excluded.show_divider",
            params![
                saved.id,
                saved.account_id,
                saved.name,
                saved.body,
                i64::from(saved.is_default),
                i64::from(saved.include_on_new),
                i64::from(saved.include_on_reply),
                saved.updated_at,
                saved.layout.as_str(),
                saved.left_column,
                saved.right_column,
                saved.image_path,
                i64::from(saved.image_width),
                saved.image_position.as_str(),
                i64::from(saved.show_divider),
            ],
        )
        .map_err(map_sqlite_err)?;
        tx.commit().map_err(map_sqlite_err)?;
        Ok(saved)
    }

    pub fn delete_signature(&self, id: &str) -> Result<(), MailError> {
        self.conn
            .execute("DELETE FROM signatures WHERE id = ?1", params![id])
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn list_contacts(&self, query: Option<&str>) -> Result<Vec<Contact>, MailError> {
        let q = query.map(str::trim).filter(|s| !s.is_empty());
        let mut out = Vec::new();
        if let Some(q) = q {
            let pattern = format!("%{}%", q.to_lowercase());
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, name, email, company, notes, is_favorite, use_count, last_used_ts, updated_at
                     FROM contacts
                     WHERE LOWER(name) LIKE ?1 OR LOWER(email) LIKE ?1 OR LOWER(company) LIKE ?1
                     ORDER BY is_favorite DESC, use_count DESC, last_used_ts DESC, name ASC, email ASC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![pattern], row_to_contact)
                .map_err(map_sqlite_err)?;
            for row in rows {
                out.push(row.map_err(map_sqlite_err)?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT id, name, email, company, notes, is_favorite, use_count, last_used_ts, updated_at
                     FROM contacts
                     ORDER BY is_favorite DESC, use_count DESC, last_used_ts DESC, name ASC, email ASC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], row_to_contact)
                .map_err(map_sqlite_err)?;
            for row in rows {
                out.push(row.map_err(map_sqlite_err)?);
            }
        }
        Ok(out)
    }

    pub fn upsert_contact(&self, contact: &Contact) -> Result<Contact, MailError> {
        let mut saved = contact.clone();
        saved.email = saved.email.trim().to_string();
        if !is_valid_email(&saved.email) {
            return Err(MailError::Storage("contact email is invalid or empty".into()));
        }
        saved.name = saved.name.trim().to_string();
        saved.company = saved.company.trim().to_string();
        saved.notes = saved.notes.trim().to_string();
        saved.updated_at = Utc::now().timestamp();

        let existing_by_email: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM contacts WHERE email = ?1",
                params![saved.email],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if saved.id.trim().is_empty() {
            saved.id = existing_by_email.unwrap_or_else(new_id);
        } else if let Some(other_id) = existing_by_email {
            if other_id != saved.id {
                return Err(MailError::Storage(format!(
                    "a contact with email '{}' already exists",
                    saved.email
                )));
            }
        }

        self.conn
            .execute(
                "INSERT INTO contacts (
                    id, name, email, company, notes, is_favorite, use_count, last_used_ts, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    email = excluded.email,
                    company = excluded.company,
                    notes = excluded.notes,
                    is_favorite = excluded.is_favorite,
                    use_count = excluded.use_count,
                    last_used_ts = excluded.last_used_ts,
                    updated_at = excluded.updated_at",
                params![
                    saved.id,
                    saved.name,
                    saved.email,
                    saved.company,
                    saved.notes,
                    i64::from(saved.is_favorite),
                    i64::from(saved.use_count),
                    saved.last_used_ts,
                    saved.updated_at,
                ],
            )
            .map_err(map_sqlite_err)?;

        Ok(saved)
    }

    pub fn delete_contact(&self, id: &str) -> Result<(), MailError> {
        self.conn
            .execute("DELETE FROM contacts WHERE id = ?1", params![id])
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn touch_or_insert_contact(
        &self,
        name: &str,
        email: &str,
        bump_usage: bool,
    ) -> Result<(), MailError> {
        let _ = self.touch_or_insert_contact_inner(name, email, bump_usage)?;
        Ok(())
    }

    fn touch_or_insert_contact_inner(
        &self,
        name: &str,
        email: &str,
        bump_usage: bool,
    ) -> Result<bool, MailError> {
        let clean_email = email.trim();
        if !is_valid_email(clean_email) {
            return Ok(false);
        }
        let clean_name = name.trim();
        let now = Utc::now().timestamp();

        let existing: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT id, name FROM contacts WHERE email = ?1",
                params![clean_email],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if let Some((id, existing_name)) = existing {
            let new_name = if existing_name.trim().is_empty() && !clean_name.is_empty() {
                Some(clean_name)
            } else {
                None
            };
            if bump_usage {
                if let Some(n) = new_name {
                    self.conn
                        .execute(
                            "UPDATE contacts SET name = ?1, use_count = use_count + 1, last_used_ts = ?2, updated_at = ?2 WHERE id = ?3",
                            params![n, now, id],
                        )
                        .map_err(map_sqlite_err)?;
                } else {
                    self.conn
                        .execute(
                            "UPDATE contacts SET use_count = use_count + 1, last_used_ts = ?1, updated_at = ?1 WHERE id = ?2",
                            params![now, id],
                        )
                        .map_err(map_sqlite_err)?;
                }
            } else if let Some(n) = new_name {
                self.conn
                    .execute(
                        "UPDATE contacts SET name = ?1, updated_at = ?2 WHERE id = ?3",
                        params![n, now, id],
                    )
                    .map_err(map_sqlite_err)?;
            }
            return Ok(false);
        }

        let id = new_id();
        let use_count: i64 = if bump_usage { 1 } else { 0 };
        let last_used: i64 = if bump_usage { now } else { 0 };
        self.conn
            .execute(
                "INSERT INTO contacts (id, name, email, company, notes, is_favorite, use_count, last_used_ts, updated_at)
                 VALUES (?1, ?2, ?3, '', '', 0, ?4, ?5, ?6)",
                params![id, clean_name, clean_email, use_count, last_used, now],
            )
            .map_err(map_sqlite_err)?;
        Ok(true)
    }

    pub fn harvest_contacts_from_messages(
        &self,
        account_id: Option<&str>,
    ) -> Result<usize, MailError> {
        let mut raw_headers: Vec<(String, String, Option<String>)> = Vec::new();
        if let Some(acc_id) = account_id {
            let mut stmt = self
                .conn
                .prepare("SELECT sender, to_addr, cc_addr FROM messages WHERE account_id = ?1")
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![acc_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(map_sqlite_err)?;
            for row in rows {
                raw_headers.push(row.map_err(map_sqlite_err)?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare("SELECT sender, to_addr, cc_addr FROM messages")
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(map_sqlite_err)?;
            for row in rows {
                raw_headers.push(row.map_err(map_sqlite_err)?);
            }
        }

        let tx = self.conn.unchecked_transaction().map_err(map_sqlite_err)?;
        let mut added = 0usize;
        for (sender, to_addr, cc_addr) in raw_headers {
            for header in [
                sender.as_str(),
                to_addr.as_str(),
                cc_addr.as_deref().unwrap_or(""),
            ] {
                for (name, email) in parse_email_addresses(header) {
                    if self.touch_or_insert_contact_inner(&name, &email, false)? {
                        added += 1;
                    }
                }
            }
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(added)
    }
}

fn row_to_signature(row: &rusqlite::Row<'_>) -> rusqlite::Result<EmailSignature> {
    let layout_raw: Option<String> = row.get(8)?;
    let image_width_raw: Option<i64> = row.get(12)?;
    let image_pos_raw: Option<String> = row.get(13)?;
    let show_divider_raw: Option<i64> = row.get(14)?;
    Ok(EmailSignature {
        id: row.get(0)?,
        account_id: row.get(1)?,
        name: row.get(2)?,
        body: row.get(3)?,
        layout: SignatureLayout::from_str_lossy(layout_raw.as_deref().unwrap_or("single")),
        left_column: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
        right_column: row.get::<_, Option<String>>(10)?.unwrap_or_default(),
        image_path: row.get::<_, Option<String>>(11)?.filter(|s| !s.trim().is_empty()),
        image_width: image_width_raw.unwrap_or(110).clamp(48, 320) as u32,
        image_position: SignatureImagePosition::from_str_lossy(
            image_pos_raw.as_deref().unwrap_or("left"),
        ),
        show_divider: show_divider_raw.unwrap_or(1) != 0,
        is_default: row.get::<_, i64>(4)? != 0,
        include_on_new: row.get::<_, i64>(5)? != 0,
        include_on_reply: row.get::<_, i64>(6)? != 0,
        updated_at: row.get(7)?,
    })
}

fn row_to_contact(row: &rusqlite::Row<'_>) -> rusqlite::Result<Contact> {
    Ok(Contact {
        id: row.get(0)?,
        name: row.get(1)?,
        email: row.get(2)?,
        company: row.get(3)?,
        notes: row.get(4)?,
        is_favorite: row.get::<_, i64>(5)? != 0,
        use_count: row.get::<_, i64>(6)?.max(0) as u32,
        last_used_ts: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn is_valid_email(email: &str) -> bool {
    let trimmed = email.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    !local.is_empty() && !domain.is_empty() && !domain.contains('@')
}

pub fn parse_email_addresses(header: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut escaped = false;
    let bytes = header.as_bytes();

    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' && in_quotes {
            escaped = true;
            continue;
        }
        if b == b'"' {
            in_quotes = !in_quotes;
            continue;
        }
        if b == b',' && !in_quotes {
            if let Some(pair) = parse_single_email_address(&header[start..idx]) {
                results.push(pair);
            }
            start = idx + 1;
        }
    }
    if start <= header.len() {
        if let Some(pair) = parse_single_email_address(&header[start..]) {
            results.push(pair);
        }
    }
    results
}

fn parse_single_email_address(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((before_lt, rest)) = trimmed.rsplit_once('<') {
        if let Some((addr, _)) = rest.split_once('>') {
            let clean_addr = addr.trim();
            if !is_valid_email(clean_addr) {
                return None;
            }
            let display = before_lt.trim().trim_matches('"').trim().to_string();
            return Some((display, clean_addr.to_string()));
        }
    }
    if is_valid_email(trimmed) {
        return Some((String::new(), trimmed.to_string()));
    }
    None
}
