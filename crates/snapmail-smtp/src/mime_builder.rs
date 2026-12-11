use chrono::Local;
use snapmail_core::{new_id, OutgoingInlineImage, OutgoingMessage};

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

pub fn sanitize_header_value(input: &str) -> String {
    input.chars().filter(|&c| c != '\r' && c != '\n').collect()
}

fn sanitize_quoted_param(input: &str) -> String {
    input
        .chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '"' && c != '\\')
        .collect()
}

fn format_message_id_token(token: &str) -> Option<String> {
    let cleaned = sanitize_header_value(token);
    let inner = cleaned
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim();
    (!inner.is_empty()).then(|| format!("<{inner}>"))
}

pub fn encode_rfc2047_utf8(text: &str) -> String {
    let clean = sanitize_header_value(text);
    if clean.is_ascii() {
        return clean;
    }
    // RFC 2047 §2: each encoded-word must be <= 75 chars.
    // "=?UTF-8?B?" (10) + base64(<=45 bytes => <=60 chars) + "?=" (2) = <= 72 chars.
    const MAX_RAW_BYTES: usize = 45;
    let mut words = Vec::new();
    let mut start = 0;
    while start < clean.len() {
        let mut end = (start + MAX_RAW_BYTES).min(clean.len());
        while end > start && !clean.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            // Single char > MAX_RAW_BYTES shouldn't happen for UTF-8 (max 4 bytes), but guard anyway.
            end = clean[start..]
                .chars()
                .next()
                .map(|c| start + c.len_utf8())
                .unwrap_or(clean.len());
        }
        words.push(format!(
            "=?UTF-8?B?{}?=",
            encode_base64(clean[start..end].as_bytes())
        ));
        start = end;
    }
    words.join("\r\n ")
}

fn encode_address_header(raw: &str) -> String {
    let clean = sanitize_header_value(raw.trim());
    if clean.is_empty() || clean.is_ascii() {
        return clean;
    }
    if let Some((before_lt, rest)) = clean.rsplit_once('<') {
        if let Some((addr, _)) = rest.split_once('>') {
            let display = before_lt.trim().trim_matches('"').trim();
            let addr_clean = addr.trim();
            if display.is_empty() {
                return format!("<{addr_clean}>");
            }
            return format!("{} <{addr_clean}>", encode_rfc2047_utf8(display));
        }
    }
    encode_rfc2047_utf8(&clean)
}

fn ascii_fallback_filename(name: &str) -> String {
    let sanitized = sanitize_quoted_param(name);
    let ascii: String = sanitized
        .chars()
        .map(|c| if c.is_ascii() && !c.is_control() { c } else { '_' })
        .collect();
    let trimmed = ascii.trim();
    if trimmed.is_empty() {
        "attachment.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

fn encode_rfc2231_utf8(name: &str) -> String {
    let clean = sanitize_header_value(name);
    let mut out = String::with_capacity(clean.len() * 3);
    for &b in clean.as_bytes() {
        let is_attr_char = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'+' | b'$');
        if is_attr_char {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn build_rfc5322_message(msg: &OutgoingMessage) -> Vec<u8> {
    build_rfc5322_message_with_id(msg).1
}

pub fn build_rfc5322_message_with_id(msg: &OutgoingMessage) -> (String, Vec<u8>) {
    let from_bare = sanitize_header_value(&extract_bare_email(&msg.from));
    let domain = from_bare
        .split('@')
        .nth(1)
        .and_then(|d| d.split_whitespace().next())
        .filter(|d| !d.is_empty())
        .unwrap_or("snapmail.local");
    let bare_msg_id = format!("{}@{}", new_id(), domain);
    let msg_id = format!("<{bare_msg_id}>");
    let date_hdr = Local::now().to_rfc2822();

    let mut out = String::with_capacity(512 + msg.plain_body.len());
    let from_hdr = encode_address_header(&msg.from);
    out.push_str(&format!("From: {from_hdr}\r\n"));
    if !msg.to.is_empty() {
        let to_list: Vec<String> = msg
            .to
            .iter()
            .map(|s| encode_address_header(s))
            .filter(|s| !s.is_empty())
            .collect();
        if !to_list.is_empty() {
            out.push_str(&format!("To: {}\r\n", to_list.join(", ")));
        }
    }
    if !msg.cc.is_empty() {
        let cc_list: Vec<String> = msg
            .cc
            .iter()
            .map(|s| encode_address_header(s))
            .filter(|s| !s.is_empty())
            .collect();
        if !cc_list.is_empty() {
            out.push_str(&format!("Cc: {}\r\n", cc_list.join(", ")));
        }
    }
    out.push_str(&format!("Subject: {}\r\n", encode_rfc2047_utf8(&msg.subject)));
    out.push_str(&format!("Date: {date_hdr}\r\n"));
    out.push_str(&format!("Message-ID: {msg_id}\r\n"));

    if let Some(ref reply_to) = msg.in_reply_to {
        if let Some(formatted) = format_message_id_token(reply_to) {
            out.push_str(&format!("In-Reply-To: {formatted}\r\n"));
        }
    }
    if let Some(ref refs) = msg.references {
        let formatted_refs: Vec<String> = refs
            .split_whitespace()
            .filter_map(format_message_id_token)
            .collect();
        if !formatted_refs.is_empty() {
            out.push_str(&format!("References: {}\r\n", formatted_refs.join(" ")));
        }
    }
    out.push_str("MIME-Version: 1.0\r\n");

    let body_crlf = msg.plain_body.replace("\r\n", "\n").replace('\n', "\r\n");
    let body_b64 = encode_base64_wrapped(body_crlf.as_bytes());
    let html_b64 = msg.html_body.as_deref().map(|html| {
        let html_crlf = html.replace("\r\n", "\n").replace('\n', "\r\n");
        encode_base64_wrapped(html_crlf.as_bytes())
    });

    if msg.attachments.is_empty() {
        match html_b64 {
            None => write_plain_part(&mut out, &body_b64),
            Some(ref h_b64) if msg.inline_images.is_empty() => {
                write_alternative_part(&mut out, &body_b64, h_b64);
            }
            Some(ref h_b64) => {
                write_related_part(&mut out, &body_b64, h_b64, &msg.inline_images);
            }
        }
    } else {
        let boundary = format!("snapmail-bnd-{}", new_id());
        out.push_str(&format!(
            "Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n"
        ));

        out.push_str(&format!("--{boundary}\r\n"));
        match html_b64 {
            None => write_plain_part(&mut out, &body_b64),
            Some(ref h_b64) if msg.inline_images.is_empty() => {
                write_alternative_part(&mut out, &body_b64, h_b64);
            }
            Some(ref h_b64) => {
                write_related_part(&mut out, &body_b64, h_b64, &msg.inline_images);
            }
        }

        for att in &msg.attachments {
            let safe_name = sanitize_quoted_param(&att.filename);
            let safe_ct = sanitize_header_value(&att.content_type);
            out.push_str(&format!("--{boundary}\r\n"));
            if safe_name.is_ascii() {
                out.push_str(&format!(
                    "Content-Type: {safe_ct}; name=\"{safe_name}\"\r\n"
                ));
                out.push_str(&format!(
                    "Content-Disposition: attachment; filename=\"{safe_name}\"\r\n"
                ));
            } else {
                let ascii_name = ascii_fallback_filename(&safe_name);
                let rfc2231_name = encode_rfc2231_utf8(&att.filename);
                out.push_str(&format!(
                    "Content-Type: {safe_ct}; name=\"{ascii_name}\"\r\n"
                ));
                out.push_str(&format!(
                    "Content-Disposition: attachment; filename=\"{ascii_name}\"; filename*=UTF-8''{rfc2231_name}\r\n"
                ));
            }
            out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
            out.push_str(&encode_base64_wrapped(&att.bytes));
            out.push_str("\r\n");
        }

        out.push_str(&format!("--{boundary}--\r\n"));
    }

    (bare_msg_id, out.into_bytes())
}

fn write_plain_part(out: &mut String, body_b64: &str) {
    out.push_str("Content-Type: text/plain; charset=\"utf-8\"\r\n");
    out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
    out.push_str(body_b64);
    out.push_str("\r\n");
}

fn write_html_part(out: &mut String, html_b64: &str) {
    out.push_str("Content-Type: text/html; charset=\"utf-8\"\r\n");
    out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
    out.push_str(html_b64);
    out.push_str("\r\n");
}

fn write_alternative_part(out: &mut String, plain_b64: &str, html_b64: &str) {
    let alt_bnd = format!("snapmail-alt-{}", new_id());
    out.push_str(&format!(
        "Content-Type: multipart/alternative; boundary=\"{alt_bnd}\"\r\n\r\n"
    ));
    out.push_str(&format!("--{alt_bnd}\r\n"));
    write_plain_part(out, plain_b64);
    out.push_str(&format!("--{alt_bnd}\r\n"));
    write_html_part(out, html_b64);
    out.push_str(&format!("--{alt_bnd}--\r\n"));
}

fn write_related_part(
    out: &mut String,
    plain_b64: &str,
    html_b64: &str,
    inline_images: &[OutgoingInlineImage],
) {
    let rel_bnd = format!("snapmail-rel-{}", new_id());
    out.push_str(&format!(
        "Content-Type: multipart/related; boundary=\"{rel_bnd}\"\r\n\r\n"
    ));
    out.push_str(&format!("--{rel_bnd}\r\n"));
    write_alternative_part(out, plain_b64, html_b64);

    for img in inline_images {
        let safe_ct = sanitize_header_value(&img.content_type);
        let safe_name = sanitize_quoted_param(&img.filename);
        let name_param = if safe_name.is_ascii() && !safe_name.is_empty() {
            safe_name
        } else {
            ascii_fallback_filename(&img.filename)
        };
        let safe_cid = sanitize_header_value(&img.cid)
            .trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .trim()
            .to_string();
        out.push_str(&format!("--{rel_bnd}\r\n"));
        out.push_str(&format!(
            "Content-Type: {safe_ct}; name=\"{name_param}\"\r\n"
        ));
        out.push_str("Content-Transfer-Encoding: base64\r\n");
        if !safe_cid.is_empty() {
            out.push_str(&format!("Content-ID: <{safe_cid}>\r\n"));
        }
        out.push_str(&format!(
            "Content-Disposition: inline; filename=\"{name_param}\"\r\n\r\n"
        ));
        out.push_str(&encode_base64_wrapped(&img.bytes));
        out.push_str("\r\n");
    }

    out.push_str(&format!("--{rel_bnd}--\r\n"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use snapmail_core::OutgoingAttachment;

    #[test]
    fn strips_crlf_and_escapes_quotes_in_mime_headers() {
        let msg = OutgoingMessage {
            from: "sender@example.com\r\nBcc: evil@attacker.com".into(),
            to: vec!["to@example.com\r\nX-Injected: 1".into()],
            cc: vec!["cc@example.com\nX-Injected: 2".into()],
            bcc: Vec::new(),
            subject: "Hello\r\nBcc: evil@attacker.com".into(),
            plain_body: "Body".into(),
            in_reply_to: Some("id1@example.com\r\nX-Bad: 1".into()),
            references: Some("id0@example.com\nid1@example.com".into()),
            attachments: vec![OutgoingAttachment {
                filename: "evil\";\r\nX-Bad: 1\\test.txt".into(),
                content_type: "text/plain\r\nX-CT-Bad: 1".into(),
                bytes: b"hi".to_vec(),
            }],
            ..Default::default()
        };

        let raw = String::from_utf8(build_rfc5322_message(&msg)).expect("utf8");
        let headers_end = raw.find("\r\n\r\n").expect("header separator");
        let headers = &raw[..headers_end];
        for line in headers.split("\r\n") {
            assert!(!line.starts_with("Bcc:"), "unexpected injected Bcc: {line}");
            assert!(!line.starts_with("X-Injected:"), "unexpected injected header: {line}");
            assert!(!line.starts_with("X-Bad:"), "unexpected injected header: {line}");
            assert!(!line.starts_with("X-CT-Bad:"), "unexpected injected header: {line}");
        }
        assert!(!raw.contains("filename=\"evil\""));
        assert!(!raw.contains("\\test.txt"));
    }

    #[test]
    fn formats_in_reply_to_and_references_with_rfc5322_brackets() {
        let msg = OutgoingMessage {
            from: "a@example.com".into(),
            to: vec!["b@example.com".into()],
            subject: "Re: Test".into(),
            plain_body: "Hi".into(),
            in_reply_to: Some("parent123@example.com".into()),
            references: Some("<root@example.com> parent123@example.com".into()),
            ..Default::default()
        };

        let raw = String::from_utf8(build_rfc5322_message(&msg)).expect("utf8");
        assert!(raw.contains("In-Reply-To: <parent123@example.com>\r\n"));
        assert!(raw.contains("References: <root@example.com> <parent123@example.com>\r\n"));
        assert!(!raw.contains("<<"));
        assert!(!raw.contains(">>"));
    }

    #[test]
    fn rfc2047_chunks_under_75_chars_encodes_display_names_and_emits_rfc2231_filenames() {
        let long_vi = "Báo cáo tổng hợp doanh thu quý IV năm 2026 của phòng kinh doanh khu vực miền Bắc";
        let encoded = encode_rfc2047_utf8(long_vi);
        let words: Vec<&str> = encoded.split("\r\n ").collect();
        assert!(words.len() >= 2, "expected multiple folded encoded-words");
        for word in &words {
            assert!(word.len() <= 75, "encoded-word exceeded 75 chars: {}", word.len());
            assert!(word.starts_with("=?UTF-8?B?") && word.ends_with("?="));
        }

        let msg = OutgoingMessage {
            from: "Nguyễn Văn A <vana@example.com>".into(),
            to: vec!["Trần Thị B <thib@example.com>".into()],
            cc: vec!["Lê Văn C <vanc@example.com>".into()],
            subject: long_vi.into(),
            plain_body: "Xin chào".into(),
            attachments: vec![OutgoingAttachment {
                filename: "Báo cáo tài chính.pdf".into(),
                content_type: "application/pdf".into(),
                bytes: b"%PDF".to_vec(),
            }],
            ..Default::default()
        };
        let raw = String::from_utf8(build_rfc5322_message(&msg)).expect("utf8");
        assert!(raw.contains("From: =?UTF-8?B?"));
        assert!(raw.contains("<vana@example.com>\r\n"));
        assert!(raw.contains("To: =?UTF-8?B?"));
        assert!(raw.contains("<thib@example.com>\r\n"));
        assert!(raw.contains("Cc: =?UTF-8?B?"));
        assert!(raw.contains("<vanc@example.com>\r\n"));
        assert!(raw.contains("filename*=UTF-8''B%C3%A1o%20c%C3%A1o%20t%C3%A0i%20ch%C3%ADnh.pdf"));
    }

    #[test]
    fn html_body_with_inline_image_builds_multipart_related_and_alternative() {
        let msg = OutgoingMessage {
            from: "a@example.com".into(),
            to: vec!["b@example.com".into()],
            subject: "Rich Sig".into(),
            plain_body: "Hello\n\n-- \nAlice".into(),
            html_body: Some("<div>Hello</div><br/><table><tr><td><img src=\"cid:sig-logo@snapmail.local\" /></td><td>Alice</td></tr></table>".into()),
            inline_images: vec![OutgoingInlineImage {
                cid: "sig-logo@snapmail.local\r\nX-Evil: 1".into(),
                filename: "logo.png".into(),
                content_type: "image/png".into(),
                bytes: vec![0x89, b'P', b'N', b'G'],
            }],
            ..Default::default()
        };
        let raw = String::from_utf8(build_rfc5322_message(&msg)).expect("utf8");
        assert!(raw.contains("Content-Type: multipart/related; boundary=\"snapmail-rel-"));
        assert!(raw.contains("Content-Type: multipart/alternative; boundary=\"snapmail-alt-"));
        assert!(raw.contains("Content-Type: text/plain; charset=\"utf-8\""));
        assert!(raw.contains("Content-Type: text/html; charset=\"utf-8\""));
        assert!(raw.contains("Content-ID: <sig-logo@snapmail.localX-Evil: 1>"));
        assert!(raw.contains("Content-Disposition: inline; filename=\"logo.png\""));
        assert!(!raw.contains("\r\nX-Evil:"));
    }

    #[test]
    fn html_body_with_inline_image_and_attachments_nests_mixed_related_alternative() {
        let msg = OutgoingMessage {
            from: "a@example.com".into(),
            to: vec!["b@example.com".into()],
            subject: "Rich Sig + Attachment".into(),
            plain_body: "See attached".into(),
            html_body: Some("<p>See attached</p><img src=\"cid:sig-logo@snapmail.local\"/>".into()),
            inline_images: vec![OutgoingInlineImage {
                cid: "sig-logo@snapmail.local".into(),
                filename: "logo.png".into(),
                content_type: "image/png".into(),
                bytes: vec![1, 2, 3, 4],
            }],
            attachments: vec![OutgoingAttachment {
                filename: "report.pdf".into(),
                content_type: "application/pdf".into(),
                bytes: b"%PDF-1.4".to_vec(),
            }],
            ..Default::default()
        };
        let raw = String::from_utf8(build_rfc5322_message(&msg)).expect("utf8");
        let mixed_pos = raw.find("multipart/mixed").expect("mixed");
        let rel_pos = raw.find("multipart/related").expect("related");
        let alt_pos = raw.find("multipart/alternative").expect("alternative");
        let att_pos = raw.find("Content-Disposition: attachment; filename=\"report.pdf\"").expect("att");
        assert!(mixed_pos < rel_pos);
        assert!(rel_pos < alt_pos);
        assert!(alt_pos < att_pos);
    }
}
