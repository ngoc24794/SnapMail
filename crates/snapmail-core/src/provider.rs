use async_trait::async_trait;

use crate::{MailError, OutgoingMessage, ProtocolCapabilities};

#[async_trait]
pub trait IncomingProvider: Send {
    fn capabilities(&self) -> ProtocolCapabilities;
    async fn connect(&mut self) -> Result<(), MailError>;
    async fn list_remote_uids(&mut self) -> Result<Vec<(u32, String)>, MailError>;
    async fn fetch_raw_message(&mut self, msg_num: u32) -> Result<Vec<u8>, MailError>;
    async fn disconnect(&mut self) -> Result<(), MailError>;
}

#[async_trait]
pub trait OutgoingProvider: Send {
    async fn send_message(&mut self, msg: &OutgoingMessage) -> Result<(), MailError>;
}
