use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, OptionalExtension};
use snapmail_core::{
    new_id, MailError, MailRule, MessageHeader, RuleActions, RuleConditions, RuleMatchMode,
    FOLDER_ARCHIVE, FOLDER_INBOX, FOLDER_TRASH, SYSTEM_FOLDERS,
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

fn address_matches(patterns: &[String], raw_addr_field: &str) -> bool {
    let field_trimmed = raw_addr_field.trim();
    if field_trimmed.is_empty() {
        return false;
    }
    let field_lower = field_trimmed.to_lowercase();
    let recipients: Vec<&str> = field_trimmed
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    for pattern in patterns {
        let norm = pattern.trim().to_ascii_lowercase();
        if norm.is_empty() {
            continue;
        }
        if norm.starts_with('@') {
            for recip in &recipients {
                let email = extract_normalized_email(recip);
                if !email.is_empty() && email.ends_with(&norm) {
                    return true;
                }
            }
        } else if norm.contains('@') {
            let norm_email = extract_normalized_email(&norm);
            for recip in &recipients {
                let email = extract_normalized_email(recip);
                if (!email.is_empty() && email == norm_email) || recip.to_lowercase().contains(&norm)
                {
                    return true;
                }
            }
        } else if field_lower.contains(&norm) {
            return true;
        }
    }
    false
}

fn to_recipients_matches(patterns: &[String], to_addr: &str, cc_addr: Option<&str>) -> bool {
    address_matches(patterns, to_addr)
        || cc_addr
            .map(|cc| address_matches(patterns, cc))
            .unwrap_or(false)
}

fn rule_needs_size(rule: &MailRule) -> bool {
    rule.conditions.larger_than_kb.is_some() || rule.conditions.smaller_than_kb.is_some()
}

pub fn evaluate_rule(rule: &MailRule, header: &MessageHeader) -> bool {
    evaluate_rule_with_size(rule, header, None)
}

pub fn evaluate_rule_with_size(
    rule: &MailRule,
    header: &MessageHeader,
    size_bytes: Option<u64>,
) -> bool {
    if !rule.enabled {
        return false;
    }

    let non_empty_excluded: Vec<String> = rule
        .conditions
        .doesnt_have
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if !non_empty_excluded.is_empty() {
        let excl_haystack = format!(
            "{}\n{}\n{}",
            header.subject.to_lowercase(),
            header.snippet.to_lowercase(),
            header.from_addr.to_lowercase()
        );
        if non_empty_excluded
            .iter()
            .any(|term| excl_haystack.contains(term))
        {
            return false;
        }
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
        checks.push(address_matches(&non_empty_senders, &header.from_addr));
    }

    let non_empty_to: Vec<String> = rule
        .conditions
        .to_recipients
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !non_empty_to.is_empty() {
        checks.push(to_recipients_matches(
            &non_empty_to,
            &header.to_addr,
            header.cc_addr.as_deref(),
        ));
    }

    if let Some(ref subj_needle) = rule.conditions.subject_contains {
        let needle = subj_needle.trim();
        if !needle.is_empty() {
            let haystack = header.subject.to_lowercase();
            checks.push(haystack.contains(&needle.to_lowercase()));
        }
    }

    let non_empty_words: Vec<String> = rule
        .conditions
        .has_words
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if !non_empty_words.is_empty() {
        let haystack = format!(
            "{}\n{}\n{}\n{}",
            header.subject.to_lowercase(),
            header.snippet.to_lowercase(),
            header.from_addr.to_lowercase(),
            header.to_addr.to_lowercase()
        );
        let matched = match rule.match_mode {
            RuleMatchMode::Any => non_empty_words.iter().any(|w| haystack.contains(w)),
            RuleMatchMode::All => non_empty_words.iter().all(|w| haystack.contains(w)),
        };
        checks.push(matched);
    }

    if let Some(req_attach) = rule.conditions.has_attachments {
        checks.push(header.has_attachments == req_attach);
    }

    if let Some(min_kb) = rule.conditions.larger_than_kb {
        let min_bytes = min_kb.saturating_mul(1024);
        checks.push(size_bytes.map(|sz| sz >= min_bytes).unwrap_or(false));
    }

    if let Some(max_kb) = rule.conditions.smaller_than_kb {
        let max_bytes = max_kb.saturating_mul(1024);
        checks.push(size_bytes.map(|sz| sz <= max_bytes).unwrap_or(false));
    }

    if checks.is_empty() {
        return !non_empty_excluded.is_empty();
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

    pub fn reorder_rules(&self, ordered_ids: &[String]) -> Result<(), MailError> {
        let tx = self.conn().unchecked_transaction().map_err(map_sqlite_err)?;
        let mut existing_ids = Vec::new();
        {
            let mut stmt = tx
                .prepare("SELECT id FROM mail_rules ORDER BY priority ASC, id ASC")
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(map_sqlite_err)?;
            for row in rows {
                existing_ids.push(row.map_err(map_sqlite_err)?);
            }
        }

        let mut seen = HashSet::new();
        let mut final_order = Vec::with_capacity(existing_ids.len());
        for id in ordered_ids {
            if existing_ids.iter().any(|e| e == id) && seen.insert(id.clone()) {
                final_order.push(id.clone());
            }
        }
        for id in existing_ids {
            if seen.insert(id.clone()) {
                final_order.push(id);
            }
        }

        for (idx, id) in final_order.iter().enumerate() {
            let priority = ((idx + 1) * 10) as i32;
            tx.execute(
                "UPDATE mail_rules SET priority = ?1 WHERE id = ?2",
                params![priority, id],
            )
            .map_err(map_sqlite_err)?;
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(())
    }

    fn load_valid_rule_targets(&self) -> Result<(HashSet<String>, HashSet<String>), MailError> {
        let mut valid_labels = HashSet::new();
        {
            let mut lstmt = self
                .conn()
                .prepare("SELECT id FROM labels")
                .map_err(map_sqlite_err)?;
            let lrows = lstmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(map_sqlite_err)?;
            for l in lrows {
                valid_labels.insert(l.map_err(map_sqlite_err)?);
            }
        }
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
        Ok((valid_labels, valid_folders))
    }

    pub fn get_rule(&self, rule_id: &str) -> Result<Option<MailRule>, MailError> {
        self.conn()
            .query_row(
                "SELECT id, name, enabled, priority, match_mode, conditions_json, actions_json, stop_processing
                 FROM mail_rules
                 WHERE id = ?1",
                params![rule_id],
                |row| {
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
                },
            )
            .optional()
            .map_err(map_sqlite_err)
    }

    fn apply_preloaded_rules_to_header(
        &self,
        header: &mut MessageHeader,
        size_bytes: Option<u64>,
        enabled_rules: &[MailRule],
        valid_labels: &HashSet<String>,
        valid_folders: &HashSet<String>,
    ) -> Result<bool, MailError> {
        let mut modified = false;
        for rule in enabled_rules {
            if !evaluate_rule_with_size(rule, header, size_bytes) {
                continue;
            }

            let explicit_folder = rule
                .actions
                .move_to_folder
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty() && valid_folders.contains(*t));

            let target_folder = if rule.actions.move_to_trash {
                Some(FOLDER_TRASH)
            } else if let Some(target) = explicit_folder {
                Some(target)
            } else if rule.actions.skip_inbox && header.folder == FOLDER_INBOX {
                Some(FOLDER_ARCHIVE)
            } else {
                None
            };

            if let Some(target) = target_folder {
                if header.folder != target {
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

    fn message_blob_size(&self, message_id: &str) -> Option<u64> {
        let blob_path: Option<String> = self
            .conn()
            .query_row(
                "SELECT raw_blob_path FROM messages WHERE id = ?1",
                params![message_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        blob_path.and_then(|p| self.blobs().size_bytes(Path::new(&p)))
    }

    pub fn apply_rules_to_message(&self, message_id: &str) -> Result<bool, MailError> {
        let Some(mut header) = self.get_message_header(message_id)? else {
            return Ok(false);
        };

        let enabled_rules: Vec<MailRule> = self
            .list_rules()?
            .into_iter()
            .filter(|r| r.enabled)
            .collect();
        if enabled_rules.is_empty() {
            return Ok(false);
        }

        let size_bytes = if enabled_rules.iter().any(rule_needs_size) {
            self.message_blob_size(message_id)
        } else {
            None
        };

        let (valid_labels, valid_folders) = self.load_valid_rule_targets()?;
        self.apply_preloaded_rules_to_header(
            &mut header,
            size_bytes,
            &enabled_rules,
            &valid_labels,
            &valid_folders,
        )
    }

    pub fn run_rules_on_folder(&self, account_id: &str, folder: &str) -> Result<usize, MailError> {
        let enabled_rules: Vec<MailRule> = self
            .list_rules()?
            .into_iter()
            .filter(|r| r.enabled)
            .collect();
        if enabled_rules.is_empty() {
            return Ok(0);
        }
        let needs_size = enabled_rules.iter().any(rule_needs_size);
        let (valid_labels, valid_folders) = self.load_valid_rule_targets()?;

        let mut rows_data: Vec<(MessageHeader, Option<u64>)> = Vec::new();
        {
            let mut stmt = self
                .conn()
                .prepare(
                    "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                            message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr, attachment_count,
                            raw_blob_path
                     FROM messages
                     WHERE account_id = ?1 AND folder = ?2
                     ORDER BY date_ts DESC, rowid DESC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![account_id, folder], |row| {
                    let header = crate::store::row_to_header(row)?;
                    let blob_path: String = row.get(17)?;
                    Ok((header, blob_path))
                })
                .map_err(map_sqlite_err)?;
            for row in rows {
                let (header, blob_path) = row.map_err(map_sqlite_err)?;
                let sz = if needs_size {
                    self.blobs().size_bytes(Path::new(&blob_path))
                } else {
                    None
                };
                rows_data.push((header, sz));
            }
        }
        let mut headers: Vec<MessageHeader> = rows_data.iter().map(|(h, _)| h.clone()).collect();
        self.hydrate_message_labels(&mut headers)?;

        let tx = self.conn().unchecked_transaction().map_err(map_sqlite_err)?;
        let mut modified_count = 0usize;
        for (idx, header) in headers.iter_mut().enumerate() {
            let sz = rows_data[idx].1;
            if self.apply_preloaded_rules_to_header(
                header,
                sz,
                &enabled_rules,
                &valid_labels,
                &valid_folders,
            )? {
                modified_count += 1;
            }
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(modified_count)
    }

    pub fn preview_rule_matches(
        &self,
        account_id: &str,
        rule: &MailRule,
        sample_limit: usize,
    ) -> Result<(usize, Vec<MessageHeader>), MailError> {
        let needs_size = rule_needs_size(rule);
        let mut stmt = self
            .conn()
            .prepare(
                "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                        message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr, attachment_count,
                        raw_blob_path
                 FROM messages
                 WHERE account_id = ?1 AND folder != ?2
                 ORDER BY date_ts DESC, rowid DESC",
            )
            .map_err(map_sqlite_err)?;

        let rows = stmt
            .query_map(params![account_id, FOLDER_TRASH], |row| {
                let header = crate::store::row_to_header(row)?;
                let blob_path: String = row.get(17)?;
                Ok((header, blob_path))
            })
            .map_err(map_sqlite_err)?;

        let mut total_count = 0usize;
        let mut samples = Vec::new();
        for row in rows {
            let (header, blob_path) = row.map_err(map_sqlite_err)?;
            let sz = if needs_size {
                self.blobs().size_bytes(Path::new(&blob_path))
            } else {
                None
            };
            if evaluate_rule_with_size(rule, &header, sz) {
                total_count += 1;
                if samples.len() < sample_limit {
                    samples.push(header);
                }
            }
        }
        self.hydrate_message_labels(&mut samples)?;
        Ok((total_count, samples))
    }

    pub fn run_single_rule(&self, account_id: &str, rule_id: &str) -> Result<usize, MailError> {
        let Some(rule) = self.get_rule(rule_id)? else {
            return Err(MailError::Storage(format!("rule not found: {rule_id}")));
        };
        let needs_size = rule_needs_size(&rule);
        let (valid_labels, valid_folders) = self.load_valid_rule_targets()?;

        let mut rows_data: Vec<(MessageHeader, Option<u64>)> = Vec::new();
        {
            let mut stmt = self
                .conn()
                .prepare(
                    "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                            message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr, attachment_count,
                            raw_blob_path
                     FROM messages
                     WHERE account_id = ?1 AND folder != ?2
                     ORDER BY date_ts DESC, rowid DESC",
                )
                .map_err(map_sqlite_err)?;
            let rows = stmt
                .query_map(params![account_id, FOLDER_TRASH], |row| {
                    let header = crate::store::row_to_header(row)?;
                    let blob_path: String = row.get(17)?;
                    Ok((header, blob_path))
                })
                .map_err(map_sqlite_err)?;
            for row in rows {
                let (header, blob_path) = row.map_err(map_sqlite_err)?;
                let sz = if needs_size {
                    self.blobs().size_bytes(Path::new(&blob_path))
                } else {
                    None
                };
                rows_data.push((header, sz));
            }
        }
        let mut headers: Vec<MessageHeader> = rows_data.iter().map(|(h, _)| h.clone()).collect();
        self.hydrate_message_labels(&mut headers)?;

        let tx = self.conn().unchecked_transaction().map_err(map_sqlite_err)?;
        let single_slice = std::slice::from_ref(&rule);
        let mut modified_count = 0usize;
        for (idx, header) in headers.iter_mut().enumerate() {
            let sz = rows_data[idx].1;
            if self.apply_preloaded_rules_to_header(
                header,
                sz,
                single_slice,
                &valid_labels,
                &valid_folders,
            )? {
                modified_count += 1;
            }
        }
        tx.commit().map_err(map_sqlite_err)?;
        Ok(modified_count)
    }

    pub fn get_message_header(&self, message_id: &str) -> Result<Option<MessageHeader>, MailError> {
        let mut header: Option<MessageHeader> = self
            .conn()
            .query_row(
                "SELECT id, account_id, remote_uid, subject, sender, date_ts, snippet, is_read, has_attachments,
                        message_id_header, in_reply_to, references_header, folder, is_starred, to_addr, cc_addr, attachment_count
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
