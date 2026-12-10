use snapmail_core::{IncomingProvider, MailError, MessageHeader};

use crate::store::MailStore;

pub async fn sync_account(
    provider: &mut (dyn IncomingProvider + Send),
    store: &MailStore,
    account_id: &str,
) -> Result<Vec<MessageHeader>, MailError> {
    let existing = store.existing_remote_uids(account_id)?;
    let remote = provider.list_remote_uids().await?;

    let mut newly_saved = Vec::new();
    for (msg_num, uid) in remote {
        if existing.contains(&uid) {
            continue;
        }
        let raw = provider.fetch_raw_message(msg_num).await?;
        if let Some(header) = store.save_raw_message(account_id, &uid, &raw)? {
            let modified = store.apply_rules_to_message(&header.id)?;
            if modified {
                if let Some(updated) = store.get_message_header(&header.id)? {
                    newly_saved.push(updated);
                } else {
                    newly_saved.push(header);
                }
            } else {
                newly_saved.push(header);
            }
        }
    }

    Ok(newly_saved)
}
