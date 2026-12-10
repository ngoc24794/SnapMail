use serde::{Deserialize, Serialize};

use crate::{Draft, MessageDetail, MessageHeader, OutgoingMessage};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppCommand {
    SyncAccount,
    LoadMessages,
    SearchMessages(String),
    SelectMessage(String),
    OpenHtmlInBrowser(String),
    SaveDraft(Draft),
    DiscardDraft(String),
    SendMessage {
        draft_id: Option<String>,
        message: OutgoingMessage,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppEvent {
    SyncStarted,
    NewMessage(MessageHeader),
    SyncFinished(usize),
    MessagesLoaded(Vec<MessageHeader>),
    MessageBodyLoaded(MessageDetail),
    DraftsLoaded(Vec<Draft>),
    DraftSaved(Draft),
    DraftDiscarded(String),
    SendStarted,
    SendFinished(String),
    Error(String),
}
