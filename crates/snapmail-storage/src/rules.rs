use std::collections::HashSet;

use rusqlite::{params, OptionalExtension};
use snapmail_core::{
    new_id, MailError, MailRule, MessageHeader, RuleActions, RuleConditions, RuleMatchMode,
    SYSTEM_FOLDERS,
};

use crate::store::{map_sqlite_err, MailStore};

fn extract_normalized_email(raw: &str) -> String {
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

fn sender_matches(sender_list: &[String], from_addr: &str) -> bool {
    let sender_email = extract_normalized_email(from_addr);
    if sender_email.is_empty() {
        return false;
    }

    for pattern in sender_list {
        let norm = pattern.trim().to_ascii_lowercase();
        if norm.is_empty() {
            continue;
        }
        if norm.starts_with('@') {
            if sender_email.ends_with(&norm) {
                return true;
            }
        } else if sender_email == extract_normalized_email(&norm) {
            return true;
        }
    }
    false
}

pub fn evaluate_rule(rule: &MailRule, header: &MessageHeader) -> bool {
    if !rule.enabled {
        return false;
    }

    let mut checks: Vec<bool> = Vec::new();

    let non_empty_senders: Vec<String> = rule
        .conditions
        .sender_list
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !non_empty_senders.is_empty() {
        checks.push(sender_matches(&non_empty_senders, &header.from_addr));
    }

    if let Some(ref subj_needle) = rule.conditions.subject_contains {
        let needle = subj_needle.trim();
        if !needle.is_empty() {
            let haystack = header.subject.to_lowercase();
            checks.push(haystack.contains(&needle.to_lowercase()));
        }
    }

    if let Some(req_attach) = rule.conditions.has_attachments {
        checks.push(header.has_attachments == req_attach);
    }

    if checks.is_empty() {
        return false;
    }

    match rule.match_mode {
        RuleMatchMode::Any => checks.into_iter().any(|b| b),
        RuleMatchMode::All => checks.into_iter().all(|b| b),
    }
}

impl MailStore {
    pub fn list_rules(&self) -> Result<Vec<MailRule>, MailError> {
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT id, name, enabled, priority, match_mode, conditions_json, actions_json, stop_processing
                 FROM mail_rules
                 ORDER BY priority ASC, id ASC",
            )
            .map_err(map_sqlite_err)?;

        let rows = stmt
            .query_map([], |row| {
                let match_mode_raw: String = row.get(4)?;
                let cond_json: String = row.get(5)?;
                let act_json: String = row.get(6)?;
                let conditions: RuleConditions =
                    serde_json::from_str(&cond_json).unwrap_or_default();
                let actions: RuleActions = serde_json::from_str(&act_json).unwrap_or_default();
                Ok(MailRule {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    enabled: row.get::<_, i64>(2)? != 0,
                    priority: row.get(3)?,
                    match_mode: RuleMatchMode::from_str_lossy(&match_mode_raw),
                    conditions,
                    actions,
                    stop_processing: row.get::<_, i64>(7)? != 0,
                })
            })
            .map_err(map_sqlite_err)?;

        let mut rules = Vec::new();
        for row in rows {
            rules.push(row.map_err(map_sqlite_err)?);
        }
        Ok(rules)
    }

    pub fn save_rule(&self, rule: &MailRule) -> Result<MailRule, MailError> {
        let mut saved = rule.clone();
        if saved.id.trim().is_empty() {
            saved.id = new_id();
        }
        let cond_json =
            serde_json::to_string(&saved.conditions).map_err(|e| MailError::Other(e.to_string()))?;
        let act_json =
            serde_json::to_string(&saved.actions).map_err(|e| MailError::Other(e.to_string()))?;

        self.conn()
            .execute(
                "INSERT INTO mail_rules (
                    id, name, enabled, priority, match_mode, conditions_json, actions_json, stop_processing
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                ON CONFLICT(id) DO UPDATE SET
                    name = excluded.name,
                    enabled = excluded.enabled,
                    priority = excluded.priority,
                    match_mode = excluded.match_mode,
                    conditions_json = excluded.conditions_json,
                    actions_json = excluded.actions_json,
                    stop_processing = excluded.stop_processing",
                params![
                    saved.id,
                    saved.name,
                    i64::from(saved.enabled),
                    saved.priority,
                    saved.match_mode.as_str(),
                    cond_json,
                    act_json,
                    i64::from(saved.stop_processing),
                ],
            )
            .map_err(map_sqlite_err)?;

        Ok(saved)
    }

    pub fn delete_rule(&self, rule_id: &str) -> Result<(), MailError> {
        self.conn()
            .execute("DELETE FROM mail_rules WHERE id = ?1", params![rule_id])
            .map_err(map_sqlite_err)?;
        Ok(())
    }

    pub fn apply_rules_to_message(&self, message_id: &str) -> Result<bool, MailError> {
        let Some(mut header) = self.get_message_header(message_id)? else {
            return Ok(false);
        };

        let rules = self.list_rules()?;
        let valid_labels: HashSet<String> = self
            .list_labels_with_counts(None)?
            .into_iter()
            .map(|l| l.id)
            .collect();
        let mut valid_folders: HashSet<String> =
            SYSTEM_FOLDERS.iter().map(|s| s.to_string()).collect();
        {
            let mut fstmt = self
                .conn()
                .prepare("SELECT id FROM folders")
                .map_err(map_sqlite_err)?;
            let frows = fstmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(map_sqlite_err)?;
            for f in frows {
                valid_folders.insert(f.map_err(map_sqlite_err)?);
            }
        }

        let mut modified = false;
        for rule in rules.into_iter().filter(|r| r.enabled) {
            if !evaluate_rule(&rule, &header) {
                continue;
            }

            if let Some(ref target_folder) = rule.actions.move_to_folder {
                let target = target_folder.trim();
                if !target.is_empty() && valid_folders.contains(target) && header.folder != target {
                    self.move_to_folder(&header.id, target)?;
                    header.folder = target.to_string();
                    modified = true;
                }
            }

            for label_id in &rule.actions.apply_label_ids {
                if valid_labels.contains(label_id) && !header.label_ids.contains(label_id) {
                    self.add_label_to_message(&header.id, label_id)?;
                    header.label_ids.push(label_id.clone());
                    modified = true;
                }
            }

            if rule.actions.mark_read && !header.is_read {
                self.mark_read(&header.id, true)?;
                header.is_read = true;
                modified = true;
            }

            if rule.actions.star && !header.is_starred {
                self.set_starred(&header.id, true)?;
                header.is_starred = true;
                modified = true;
            }

            if rule.stop_processing {
                break;
            }
        }

        Ok(modified)
    }

    pub fn run_rules_on_folder(&self, folder: &str) -> Result<usize, MailError> {
        let mut stmt = self
            .conn()
            .prepare("SELECT id FROM messages WHERE folder = ?1 ORDER BY date_ts DESC, rowid DESC")
            .map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map(params![folder], |row| row.get::<_, String>(0))
            .map_err(map_sqlite_err)?;

        let mut ids = Vec::new();
        for row in rows {
            ids.push(row.map_err(map_sqlite_err)?);
        }
        drop(stmt);

        let mut modified_count = 0usize;
        for id in ids {
            if self.apply_rules_to_message(&id)? {
                modified_count += 1;
            }
        }
        Ok(modified_count)
    }

    pub fn get_message_header(&self, message_id: &str) -> Result<Option<MessageHeader>, MailError> {
        let mut header: Option<MessageHeader> = self
            .conn()
            .query_row(
                "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                        message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr
                 FROM messages WHERE id = ?1",
                params![message_id],
                crate::store::row_to_header,
            )
            .optional()
            .map_err(map_sqlite_err)?;

        if let Some(ref mut h) = header {
            let mut list = std::slice::from_mut(h);
            self.hydrate_message_labels(&mut list)?;
        }
        Ok(header)
    }
}
