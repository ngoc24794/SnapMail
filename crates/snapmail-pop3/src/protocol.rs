use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use snapmail_core::MailError;

pub struct Pop3Transport<S> {
    reader: BufReader<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Pop3Transport<S> {
    pub fn new(stream: S) -> Self {
        Self {
            reader: BufReader::new(stream),
        }
    }

    pub async fn read_greeting(&mut self) -> Result<String, MailError> {
        self.read_status_line().await
    }

    pub async fn send_command(&mut self, cmd: &str) -> Result<String, MailError> {
        let wire = format!("{cmd}\r\n");
        let inner = self.reader.get_mut();
        inner.write_all(wire.as_bytes()).await?;
        inner.flush().await?;
        self.read_status_line().await
    }

    pub async fn send_multiline_command(&mut self, cmd: &str) -> Result<Vec<u8>, MailError> {
        self.send_command(cmd).await?;
        self.read_multiline_raw().await
    }

    async fn read_status_line(&mut self) -> Result<String, MailError> {
        let mut buf = Vec::with_capacity(128);
        let n = self.reader.read_until(b'\n', &mut buf).await?;
        if n == 0 {
            return Err(MailError::Protocol("unexpected EOF reading status line".into()));
        }

        let line = String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string();

        if let Some(rest) = line.strip_prefix("+OK") {
            Ok(rest.trim_start().to_string())
        } else if let Some(rest) = line.strip_prefix("-ERR") {
            Err(MailError::Protocol(format!("-ERR {}", rest.trim_start())))
        } else {
            Err(MailError::Protocol(format!("unexpected response: {line}")))
        }
    }

    async fn read_multiline_raw(&mut self) -> Result<Vec<u8>, MailError> {
        let mut out = Vec::new();
        let mut line = Vec::with_capacity(256);

        loop {
            line.clear();
            let n = self.reader.read_until(b'\n', &mut line).await?;
            if n == 0 {
                return Err(MailError::Protocol(
                    "unexpected EOF reading multiline response".into(),
                ));
            }

            if line == b".\r\n" || line == b".\n" {
                break;
            }

            if line.starts_with(b"..") {
                out.extend_from_slice(&line[1..]);
            } else {
                out.extend_from_slice(&line);
            }
        }

        Ok(out)
    }
}

pub fn parse_uidl_response(raw: &[u8]) -> Result<Vec<(u32, String)>, MailError> {
    let text = String::from_utf8_lossy(raw);
    let mut entries = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let num_str = parts
            .next()
            .ok_or_else(|| MailError::Parse(format!("invalid UIDL line: {trimmed}")))?;
        let uid = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MailError::Parse(format!("missing UID in UIDL line: {trimmed}")))?;

        let msg_num = num_str
            .parse::<u32>()
            .map_err(|e| MailError::Parse(format!("invalid message number '{num_str}': {e}")))?;

        entries.push((msg_num, uid.to_string()));
    }

    Ok(entries)
}
