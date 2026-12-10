use chrono::Local;
use snapmail_core::{new_id, OutgoingMessage};

pub fn extract_bare_email(input: &str) -> String {
    let trimmed = input.trim();
    if let Some((_, rest)) = trimmed.rsplit_once('<') {
        if let Some((addr, _)) = rest.split_once('>') {
            return addr.trim().to_string();
        }
    }
    trimmed.to_string()
}

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn encode_base64_wrapped(input: &[u8]) -> String {
    let raw = encode_base64(input);
    let mut out = String::with_capacity(raw.len() + raw.len() / 38 + 4);
    for (idx, chunk) in raw.as_bytes().chunks(76).enumerate() {
        if idx > 0 {
            out.push_str("\r\n");
        }
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
    }
    out
}

pub fn encode_rfc2047_utf8(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    format!("=?UTF-8?B?{}?=", encode_base64(text.as_bytes()))
}

pub fn build_rfc5322_message(msg: &OutgoingMessage) -> Vec<u8> {
    build_rfc5322_message_with_id(msg).1
}

pub fn build_rfc5322_message_with_id(msg: &OutgoingMessage) -> (String, Vec<u8>) {
    let from_bare = extract_bare_email(&msg.from);
    let domain = from_bare.split('@').nth(1).unwrap_or("snapmail.local");
    let bare_msg_id = format!("{}@{}", new_id(), domain);
    let msg_id = format!("<{bare_msg_id}>");
    let date_hdr = Local::now().to_rfc2822();

    let mut out = String::with_capacity(512 + msg.plain_body.len());
    out.push_str(&format!("From: {}\r\n", msg.from.trim()));
    if !msg.to.is_empty() {
        out.push_str(&format!("To: {}\r\n", msg.to.join(", ")));
    }
    if !msg.cc.is_empty() {
        out.push_str(&format!("Cc: {}\r\n", msg.cc.join(", ")));
    }
    out.push_str(&format!("Subject: {}\r\n", encode_rfc2047_utf8(&msg.subject)));
    out.push_str(&format!("Date: {date_hdr}\r\n"));
    out.push_str(&format!("Message-ID: {msg_id}\r\n"));

    if let Some(ref reply_to) = msg.in_reply_to {
        let t = reply_to.trim();
        if !t.is_empty() {
            out.push_str(&format!("In-Reply-To: {t}\r\n"));
        }
    }
    if let Some(ref refs) = msg.references {
        let t = refs.trim();
        if !t.is_empty() {
            out.push_str(&format!("References: {t}\r\n"));
        }
    }
    out.push_str("MIME-Version: 1.0\r\n");

    let body_crlf = msg.plain_body.replace("\r\n", "\n").replace('\n', "\r\n");
    let body_b64 = encode_base64_wrapped(body_crlf.as_bytes());

    if msg.attachments.is_empty() {
        out.push_str("Content-Type: text/plain; charset=\"utf-8\"\r\n");
        out.push_str("Content-Transfer-Encoding: base64\r\n");
        out.push_str("\r\n");
        out.push_str(&body_b64);
        out.push_str("\r\n");
    } else {
        let boundary = format!("snapmail-bnd-{}", new_id());
        out.push_str(&format!(
            "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n"
        ));

        out.push_str(&format!("--{boundary}\r\n"));
        out.push_str("Content-Type: text/plain; charset=\"utf-8\"\r\n");
        out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
        out.push_str(&body_b64);
        out.push_str("\r\n");

        for att in &msg.attachments {
            let encoded_name = encode_rfc2047_utf8(&att.filename);
            out.push_str(&format!("--{boundary}\r\n"));
            out.push_str(&format!(
                "Content-Type: {}; name=\"{encoded_name}\"\r\n",
                att.content_type
            ));
            out.push_str(&format!(
                "Content-Disposition: attachment; filename=\"{encoded_name}\"\r\n"
            ));
            out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
            out.push_str(&encode_base64_wrapped(&att.bytes));
            out.push_str("\r\n");
        }

        out.push_str(&format!("--{boundary}--\r\n"));
    }

    (bare_msg_id, out.into_bytes())
}

pub fn dot_stuff_for_smtp(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 32);
    let mut i = 0usize;
    let mut at_line_start = true;

    while i < raw.len() {
        if at_line_start && raw[i] == b'.' {
            out.push(b'.');
        }
        if raw[i] == b'\r' && raw.get(i + 1) == Some(&b'\n') {
            out.extend_from_slice(b"\r\n");
            i += 2;
            at_line_start = true;
        } else if raw[i] == b'\n' {
            out.extend_from_slice(b"\r\n");
            i += 1;
            at_line_start = true;
        } else {
            out.push(raw[i]);
            i += 1;
            at_line_start = false;
        }
    }

    if !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    out
}
