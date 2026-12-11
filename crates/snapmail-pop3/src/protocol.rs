use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use snapmail_core::MailError;

pub(crate) const POP3_CMD_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const POP3_DATA_TIMEOUT: Duration = Duration::from_secs(60);
const POP3_MAX_LINE_BYTES: usize = 64 * 1024;
const POP3_MAX_MULTILINE_BYTES: usize = 50 * 1024 * 1024;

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
        tokio::time::timeout(POP3_CMD_TIMEOUT, async {
            let inner = self.reader.get_mut();
            inner.write_all(wire.as_bytes()).await?;
            inner.flush().await?;
            Ok::<(), std::io::Error>(())
        })
        .await
        .map_err(|_| MailError::Protocol("POP3 command write timed out".into()))??;
        self.read_status_line().await
    }

    pub async fn send_multiline_command(&mut self, cmd: &str) -> Result<Vec<u8>, MailError> {
        self.send_command(cmd).await?;
        self.read_multiline_raw().await
    }

    async fn read_status_line(&mut self) -> Result<String, MailError> {
        let mut buf = Vec::with_capacity(128);
        let n = tokio::time::timeout(
            POP3_CMD_TIMEOUT,
            read_line_bounded(&mut self.reader, &mut buf, POP3_MAX_LINE_BYTES),
        )
        .await
        .map_err(|_| MailError::Protocol("POP3 status line timed out".into()))??;
        if n == 0 {
            return Err(MailError::Protocol("unexpected EOF reading status line".into()));
        }
        if buf.len() > POP3_MAX_LINE_BYTES && !buf.ends_with(b"\n") {
            return Err(MailError::Protocol("POP3 status line too long".into()));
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
        tokio::time::timeout(POP3_DATA_TIMEOUT, async {
            let mut out = Vec::new();
            let mut line = Vec::with_capacity(256);

            loop {
                line.clear();
                let n = read_line_bounded(&mut self.reader, &mut line, POP3_MAX_LINE_BYTES).await?;
                if n == 0 {
                    return Err(MailError::Protocol(
                        "unexpected EOF reading multiline response".into(),
                    ));
                }
                if line.len() > POP3_MAX_LINE_BYTES && !line.ends_with(b"\n") {
                    return Err(MailError::Protocol("POP3 multiline line too long".into()));
                }

                if line == b".\r\n" || line == b".\n" {
                    break;
                }

                if line.starts_with(b"..") {
                    out.extend_from_slice(&line[1..]);
                } else {
                    out.extend_from_slice(&line);
                }

                if out.len() > POP3_MAX_MULTILINE_BYTES {
                    return Err(MailError::Protocol(
                        "POP3 multiline response exceeds 50 MiB limit".into(),
                    ));
                }
            }

            Ok(out)
        })
        .await
        .map_err(|_| MailError::Protocol("POP3 multiline response timed out".into()))?
    }
}

async fn read_line_bounded<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = (pos + 1).min(max_bytes.saturating_add(1).saturating_sub(total));
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            total += take;
            return Ok(total);
        }
        let remaining = max_bytes.saturating_add(1).saturating_sub(total);
        if remaining == 0 {
            return Ok(total);
        }
        let take = available.len().min(remaining);
        buf.extend_from_slice(&available[..take]);
        reader.consume(take);
        total += take;
        if total > max_bytes {
            return Ok(total);
        }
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
