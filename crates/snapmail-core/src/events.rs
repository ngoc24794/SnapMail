use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{
    AccountSettings, ConnectionTestResult, Contact, Draft, EmailSignature, Folder, Label, MailRule,
    MessageDetail, MessageFilter, MessageHeader, OutgoingMessage,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AppCommand {
    SyncAccount,
    LoadMessages,
    SetFilter(MessageFilter),
    SearchMessages(String),
    SelectMessage(String),
    OpenHtmlInBrowser(String),
    SaveDraft(Draft),
    DiscardDraft(String),
    SendMessage {
        draft_id: Option<String>,
        message: OutgoingMessage,
    },
    LoadAccountSettings,
    SaveAccountSettings {
        settings: AccountSettings,
        pop3_password: Option<String>,
        smtp_password: Option<String>,
    },
    TestAccountConnection {
        settings: AccountSettings,
        pop3_password: Option<String>,
        smtp_password: Option<String>,
    },
    LoadFolders,
    CreateFolder(String),
    RenameFolder {
        id: String,
        name: String,
    },
    DeleteFolder(String),
    LoadLabels,
    CreateLabel {
        name: String,
        color_hex: String,
    },
    UpdateLabel {
        id: String,
        name: String,
        color_hex: String,
    },
    DeleteLabel(String),
    SetRead {
        message_id: String,
        is_read: bool,
    },
    SetStarred {
        message_id: String,
        is_starred: bool,
    },
    MoveToFolder {
        message_id: String,
        folder: String,
    },
    SetMessageLabels {
        message_id: String,
        label_ids: Vec<String>,
    },
    EmptyTrash,
    DeletePermanently(String),
    LoadRules,
    SaveRule(MailRule),
    DeleteRule(String),
    ReorderRules(Vec<String>),
    RunRulesOnFolder(String),
    PreviewRuleMatches(MailRule),
    RunSingleRule {
        rule_id: String,
    },
    LoadSignatures,
    SaveSignature(EmailSignature),
    DeleteSignature(String),
    LoadContacts {
        query: Option<String>,
    },
    SaveContact(Contact),
    DeleteContact(String),
    HarvestContactsFromMessages,
    SaveAttachment {
        message_id: String,
        attachment_index: usize,
        dest_path: PathBuf,
    },
    OpenAttachment {
        message_id: String,
        attachment_index: usize,
    },
    SaveAppSetting {
        key: String,
        value: String,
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
    AccountSettingsLoaded(AccountSettings),
    AccountSettingsSaved(AccountSettings),
    ConnectionTestFinished(ConnectionTestResult),
    FoldersLoaded(Vec<Folder>),
    LabelsLoaded(Vec<Label>),
    TrashEmptied(usize),
    MessageDeleted(String),
    RulesLoaded(Vec<MailRule>),
    RuleSaved(MailRule),
    RulesRunFinished {
        folder: String,
        modified_count: usize,
    },
    RuleMatchesPreview {
        total_count: usize,
        samples: Vec<MessageHeader>,
    },
    SignaturesLoaded(Vec<EmailSignature>),
    SignatureSaved(EmailSignature),
    ContactsLoaded(Vec<Contact>),
    ContactSaved(Contact),
    ContactsHarvested(usize),
    AttachmentSaved {
        filename: String,
        path: String,
    },
    AttachmentOpened {
        filename: String,
        path: String,
    },
    AppSettingsLoaded(HashMap<String, String>),
    SyncError(String),
    Error(String),
}
