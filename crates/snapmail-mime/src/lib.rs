pub mod rich;

use std::collections::HashSet;

use mail_parser::{Address, HeaderValue, Message, MessageParser, MessagePart, MimeHeaders};
use snapmail_core::{new_id, AttachmentMeta, ExtractedAttachment, MailError};

pub use rich::{
    render_message_to_rich_blocks, render_message_to_rich_paragraphs, split_quoted_reply_history,
    tokenize_links, RichBlock, RichLine, RichParagraph, RichSpan, RichTable, RichTableCell,
    RichTableRow, SplitRichMessage,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedEmail {
    pub subject: String,
    pub sender: String,
    pub to: String,
    pub cc: Option<String>,
    pub date_ts: i64,
    pub plain_body: String,
    pub html_body: Option<String>,
    pub snippet: String,
    pub attachments: Vec<AttachmentMeta>,
    pub message_id_header: Option<String>,
    pub in_reply_to: Option<String>,
    pub references_header: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineImage {
    pub cid: String,
    pub filename: Option<String>,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

pub fn parse_raw_email(raw: &[u8]) -> Result<ParsedEmail, MailError> {
    let message = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| MailError::Parse("failed to parse MIME message".into()))?;

    let subject = message
        .subject()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("(No Subject)")
        .to_string();

    let sender = format_address_list(message.from())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "(Unknown Sender)".to_string());

    let to = format_address_list(message.to()).unwrap_or_default();
    let cc = format_address_list(message.cc()).filter(|s| !s.is_empty());

    let date_ts = message.date().map(|dt| dt.to_timestamp()).unwrap_or(0);

    let html_body = collect_html_body(&message);

    let mut plain_body = collect_plain_body(&message);

    if plain_body.trim().is_empty() {
        if let Some(ref html) = html_body {
            plain_body = html2text::from_read_with_decorator(
                html.as_bytes(),
                90,
                html2text::render::text_renderer::PlainDecorator::new(),
            );
        }
    }

    let snippet = make_snippet(&plain_body, 150);

    let mut attachments = Vec::new();
    for part in collect_real_attachments(&message, html_body.as_deref()) {
        let filename = part.attachment_name().map(str::to_string);
        let content_type = part
            .content_type()
            .map(|ct| match &ct.c_subtype {
                Some(sub) => format!("{}/{}", ct.c_type, sub),
                None => ct.c_type.to_string(),
            })
            .unwrap_or_else(|| "application/octet-stream".to_string());

        attachments.push(AttachmentMeta {
            id: new_id(),
            filename,
            content_type,
            size_bytes: part.contents().len(),
        });
    }

    let message_id_header = message.message_id().and_then(normalize_msg_id);
    let in_reply_to = extract_msg_ids(message.in_reply_to()).into_iter().next();
    let ref_ids = extract_msg_ids(message.references());
    let references_header = (!ref_ids.is_empty()).then(|| ref_ids.join(" "));

    Ok(ParsedEmail {
        subject,
        sender,
        to,
        cc,
        date_ts,
        plain_body,
        html_body,
        snippet,
        attachments,
        message_id_header,
        in_reply_to,
        references_header,
    })
}

fn collect_html_body(message: &Message<'_>) -> Option<String> {
    let parts: Vec<String> = message
        .html_bodies()
        .filter_map(|p| p.text_contents())
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn collect_plain_body(message: &Message<'_>) -> String {
    let parts: Vec<String> = message
        .text_bodies()
        .filter_map(|p| p.text_contents())
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
        .collect();
    parts.join("\n")
}

fn normalize_cid(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim()
        .to_ascii_lowercase()
}

fn collect_html_cid_refs(html: &str) -> HashSet<String> {
    let mut cids = HashSet::new();
    let mut rest = html;
    while let Some(pos) = find_ascii_ci(rest, "cid:") {
        let after_cid = &rest[pos + 4..];
        let end = after_cid
            .find(['"', '\'', ' ', '>', '\t', '\r', '\n', ';', ')'])
            .unwrap_or(after_cid.len());
        let cid = normalize_cid(&after_cid[..end]);
        if !cid.is_empty() {
            cids.insert(cid);
        }
        rest = &after_cid[end..];
    }
    cids
}

fn is_referenced_inline_cid(part: &MessagePart<'_>, html_cids: &HashSet<String>) -> bool {
    if html_cids.is_empty() {
        return false;
    }
    let Some(raw_cid) = part.content_id() else {
        return false;
    };
    let cid = normalize_cid(raw_cid);
    if cid.is_empty() {
        return false;
    }
    if html_cids.contains(&cid) {
        return true;
    }
    let cid_prefix = cid.split('@').next().unwrap_or("");
    !cid_prefix.is_empty()
        && html_cids
            .iter()
            .any(|h| h.split('@').next().unwrap_or("") == cid_prefix)
}

fn collect_real_attachments<'a>(
    message: &'a Message<'a>,
    html_body: Option<&str>,
) -> Vec<&'a MessagePart<'a>> {
    let html_cids = html_body.map(collect_html_cid_refs).unwrap_or_default();
    message
        .attachments()
        .filter(|part| !is_referenced_inline_cid(part, &html_cids))
        .collect()
}

pub fn extract_attachment(
    raw_eml: &[u8],
    attachment_index: usize,
) -> Result<ExtractedAttachment, MailError> {
    let message = MessageParser::default()
        .parse(raw_eml)
        .ok_or_else(|| MailError::Parse("failed to parse MIME message".into()))?;

    let html_body = collect_html_body(&message);

    let part = collect_real_attachments(&message, html_body.as_deref())
        .into_iter()
        .nth(attachment_index)
        .ok_or_else(|| {
            MailError::Parse(format!("attachment index {attachment_index} not found"))
        })?;

    let filename = part
        .attachment_name()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("attachment-{}.bin", attachment_index + 1));

    let content_type = part
        .content_type()
        .map(|ct| match &ct.c_subtype {
            Some(sub) => format!("{}/{}", ct.c_type, sub),
            None => ct.c_type.to_string(),
        })
        .unwrap_or_else(|| "application/octet-stream".to_string());

    Ok(ExtractedAttachment {
        filename,
        content_type,
        bytes: part.contents().to_vec(),
    })
}

fn normalize_msg_id(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn extract_msg_ids(val: &HeaderValue<'_>) -> Vec<String> {
    let mut ids = Vec::new();
    match val {
        HeaderValue::Text(s) => {
            for part in s.split_whitespace() {
                if let Some(id) = normalize_msg_id(part) {
                    ids.push(id);
                }
            }
        }
        HeaderValue::TextList(list) => {
            for item in list {
                for part in item.split_whitespace() {
                    if let Some(id) = normalize_msg_id(part) {
                        ids.push(id);
                    }
                }
            }
        }
        _ => {}
    }
    ids
}

pub fn sanitize_html(html: &str) -> String {
    ammonia::clean(html)
}

pub fn extract_inline_images(raw: &[u8]) -> Vec<InlineImage> {
    let Some(message) = MessageParser::default().parse(raw) else {
        return Vec::new();
    };
    extract_inline_images_from_message(&message)
}

fn extract_inline_images_from_message(message: &Message<'_>) -> Vec<InlineImage> {
    let html_body = collect_html_body(message);
    let html_cids = html_body
        .as_deref()
        .map(collect_html_cid_refs)
        .unwrap_or_default();

    let mut images = Vec::new();
    for part in &message.parts {
        let Some(ct) = part.content_type() else {
            continue;
        };
        if !ct.c_type.eq_ignore_ascii_case("image") {
            continue;
        }
        let subtype = ct
            .c_subtype
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        let safe_mime = match subtype.as_str() {
            "png" => "image/png",
            "jpeg" | "jpg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => continue,
        };

        let is_inline_disp = part
            .content_disposition()
            .is_some_and(|cd| cd.ctype().eq_ignore_ascii_case("inline"));
        let is_ref_cid = is_referenced_inline_cid(part, &html_cids);
        if !is_ref_cid && !is_inline_disp {
            continue;
        }

        let raw_cid = part
            .content_id()
            .map(|s| s.trim().trim_start_matches('<').trim_end_matches('>').trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let filename = part.attachment_name().map(str::to_string);
        let Some(cid) = raw_cid.or_else(|| filename.clone()) else {
            continue;
        };

        let bytes = part.contents().to_vec();
        if bytes.is_empty() {
            continue;
        }

        images.push(InlineImage {
            cid,
            filename,
            content_type: safe_mime.to_string(),
            bytes,
        });
    }
    images
}

pub fn prepare_sanitized_html_for_browser(raw: &[u8]) -> Result<Option<String>, MailError> {
    let message = MessageParser::default()
        .parse(raw)
        .ok_or_else(|| MailError::Parse("failed to parse MIME message".into()))?;

    let Some(html) = collect_html_body(&message) else {
        return Ok(None);
    };

    let inline_images = extract_inline_images_from_message(&message);

    let sanitized = ammonia::Builder::default()
        .add_url_schemes(["cid"])
        .add_tags([
            "table", "thead", "tbody", "tfoot", "tr", "td", "th", "img",
        ])
        .add_tag_attributes("table", ["width", "cellpadding", "cellspacing", "border", "align"])
        .add_tag_attributes("td", ["width", "align", "valign", "colspan", "rowspan"])
        .add_tag_attributes("th", ["width", "align", "valign", "colspan", "rowspan"])
        .add_tag_attributes("tr", ["align", "valign"])
        .add_tag_attributes("img", ["src", "alt", "width", "height"])
        .clean(&html)
        .to_string();

    Ok(Some(resolve_cid_sources(&sanitized, &inline_images)))
}

fn resolve_cid_sources(html: &str, images: &[InlineImage]) -> String {
    if images.is_empty() {
        return html.to_string();
    }

    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i..].len() >= 4 && bytes[i..i + 4].eq_ignore_ascii_case(b"src=") {
            let boundary_ok = i == 0
                || matches!(bytes[i - 1], b' ' | b'\t' | b'\r' | b'\n' | b'<');
            if boundary_ok {
                let after_eq = &html[i + 4..];
                let ws_len = after_eq.len() - after_eq.trim_start_matches([' ', '\t', '\r', '\n']).len();
                let trimmed = &after_eq[ws_len..];
                if let Some(quote) = trimmed.chars().next().filter(|&c| c == '"' || c == '\'') {
                    let inside = &trimmed[1..];
                    if inside.len() >= 4 && inside.as_bytes()[..4].eq_ignore_ascii_case(b"cid:") {
                        let after_cid = &inside[4..];
                        if let Some(end_q) = after_cid.find(quote) {
                            let target_cid = &after_cid[..end_q];
                            if let Some(img) = find_matching_image(target_cid, images) {
                                out.push_str(&html[i..i + 4 + ws_len + 1]);
                                out.push_str("data:");
                                out.push_str(&img.content_type);
                                out.push_str(";base64,");
                                out.push_str(&encode_base64(&img.bytes));
                                out.push(quote);
                                i = i + 4 + ws_len + 1 + 4 + end_q + 1;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn find_matching_image<'a>(target_cid: &str, images: &'a [InlineImage]) -> Option<&'a InlineImage> {
    let target = target_cid.trim();
    let target_prefix = target.split('@').next().unwrap_or(target);

    images.iter().find(|img| {
        if img.cid.eq_ignore_ascii_case(target) {
            return true;
        }
        let cid_prefix = img.cid.split('@').next().unwrap_or(&img.cid);
        if cid_prefix.eq_ignore_ascii_case(target_prefix) && !target_prefix.is_empty() {
            return true;
        }
        if let Some(ref fname) = img.filename {
            if fname.eq_ignore_ascii_case(target) || fname.eq_ignore_ascii_case(target_prefix) {
                return true;
            }
        }
        false
    })
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len())
        .position(|w| w.eq_ignore_ascii_case(n))
}

fn encode_base64(input: &[u8]) -> String {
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

fn format_address_list(addr: Option<&Address<'_>>) -> Option<String> {
    let addr = addr?;
    let formatted = addr
        .iter()
        .filter_map(|item| match (item.name(), item.address()) {
            (Some(name), Some(email)) if !name.trim().is_empty() => {
                Some(format!("{} <{}>", name.trim(), email.trim()))
            }
            (_, Some(email)) => Some(email.trim().to_string()),
            (Some(name), None) if !name.trim().is_empty() => Some(name.trim().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>();

    if formatted.is_empty() {
        None
    } else {
        Some(formatted.join(", "))
    }
}

fn strip_paired_emphasis(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i..].starts_with('*') {
            let star_count = raw[i..].bytes().take_while(|&b| b == b'*').count();
            if star_count >= 3 {
                out.push_str(&raw[i..i + star_count]);
                i += star_count;
                continue;
            }
            if star_count == 2 {
                let after_open = &raw[i + 2..];
                if after_open.chars().next().is_some_and(|c| !c.is_whitespace() && c != '*') {
                    if let Some(rel_close) = after_open.find("**") {
                        let inner = &after_open[..rel_close];
                        if !inner.is_empty()
                            && !inner.contains('\n')
                            && inner.chars().last().is_some_and(|c| !c.is_whitespace())
                        {
                            out.push_str(&strip_paired_emphasis(inner));
                            i += 2 + rel_close + 2;
                            continue;
                        }
                    }
                    // Thunderbird sometimes emits an unclosed `**Word` inside `*...*`
                    if after_open.chars().next().is_some_and(|c| c.is_alphabetic()) {
                        i += 2;
                        continue;
                    }
                }
                out.push_str("**");
                i += 2;
                continue;
            }
            // star_count == 1
            let after_open = &raw[i + 1..];
            if after_open.chars().next().is_some_and(|c| !c.is_whitespace() && c != '*') {
                // Find closing single `*` (preceded by non-whitespace and not part of `**`)
                let mut search_from = 0;
                let mut found_close = None;
                while let Some(rel) = after_open[search_from..].find('*') {
                    let pos = search_from + rel;
                    let before_ok = after_open[..pos]
                        .chars()
                        .last()
                        .is_some_and(|c| !c.is_whitespace() && c != '*');
                    let next_is_star = after_open[pos + 1..].starts_with('*');
                    let after_ok = after_open[pos + 1..]
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_alphanumeric());
                    if before_ok && !next_is_star && after_ok {
                        found_close = Some(pos);
                        break;
                    }
                    let star_run = after_open[pos..].bytes().take_while(|&b| b == b'*').count();
                    search_from = pos + star_run.max(1);
                }
                if let Some(rel_close) = found_close {
                    let inner = &after_open[..rel_close];
                    if !inner.is_empty() && !inner.contains('\n') {
                        out.push_str(&strip_paired_emphasis(inner));
                        i += 1 + rel_close + 1;
                        continue;
                    }
                }
            }
            out.push('*');
            i += 1;
            continue;
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn clean_snippet_text(raw: &str) -> String {
    strip_paired_emphasis(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn make_snippet(text: &str, max_chars: usize) -> String {
    let normalized = clean_snippet_text(text);
    let mut out = String::new();
    for (idx, ch) in normalized.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8,
        0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92, 0xef, 0x00, 0x00, 0x00,
        0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    #[test]
    fn decodes_vietnamese_utf8_rfc2047_qp_and_base64() {
        let raw_qp = concat!(
            "From: =?UTF-8?B?Tmd1eeG7hW4gVsSDbiBB?= <nguyenvana@example.vn>\r\n",
            "To: receiver@example.vn\r\n",
            "Subject: =?UTF-8?Q?B=C3=A1o_c=C3=A1o_ti=E1=BA=BFng_Vi=E1=BB=87t?=\r\n",
            "Date: Thu, 10 Dec 2026 11:00:00 +0700\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "Content-Transfer-Encoding: quoted-printable\r\n",
            "\r\n",
            "Xin ch=C3=A0o c=C3=A1c b=E1=BA=A1n, =C4=91=C3=A2y l=C3=A0 n=E1=BB=99i dung QP.\r\n"
        );

        let parsed = parse_raw_email(raw_qp.as_bytes()).expect("parse QP");
        assert_eq!(parsed.sender, "Nguyễn Văn A <nguyenvana@example.vn>");
        assert_eq!(parsed.subject, "Báo cáo tiếng Việt");
        assert!(parsed.plain_body.contains("Xin chào các bạn, đây là nội dung QP."));
        assert!(parsed.date_ts > 0);

        let raw_b64 = concat!(
            "From: test@example.vn\r\n",
            "Subject: Base64 VN\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "Content-Transfer-Encoding: base64\r\n",
            "\r\n",
            "VGnhur9uZyBWaeG7h3QgdOG7qyBCYXNlNjQ=\r\n"
        );

        let parsed_b64 = parse_raw_email(raw_b64.as_bytes()).expect("parse base64");
        assert_eq!(parsed_b64.plain_body.trim(), "Tiếng Việt từ Base64");
        assert_eq!(parsed_b64.snippet, "Tiếng Việt từ Base64");
    }

    #[test]
    fn html_only_email_populates_plain_body_and_snippet() {
        let raw = concat!(
            "From: sender@example.com\r\n",
            "Subject: HTML Only\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/html; charset=utf-8\r\n",
            "\r\n",
            "<html><body><h1>Xin chào</h1><p>Nội dung <b>quan trọng</b> từ HTML.</p></body></html>\r\n"
        );

        let parsed = parse_raw_email(raw.as_bytes()).expect("parse HTML only");
        assert!(parsed.html_body.is_some());
        assert!(parsed.plain_body.contains("Xin chào"));
        assert!(parsed.plain_body.contains("quan trọng"));
        assert!(parsed.snippet.contains("Xin chào"));
    }

    #[test]
    fn extracts_attachment_metadata() {
        let raw = concat!(
            "From: sender@example.com\r\n",
            "Subject: With Attachment\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"bnd123\"\r\n",
            "\r\n",
            "--bnd123\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "See attached file.\r\n",
            "--bnd123\r\n",
            "Content-Type: application/pdf; name=\"report.pdf\"\r\n",
            "Content-Disposition: attachment; filename=\"report.pdf\"\r\n",
            "\r\n",
            "%PDF-1.4 dummy\r\n",
            "--bnd123--\r\n"
        );

        let parsed = parse_raw_email(raw.as_bytes()).expect("parse attachment");
        assert_eq!(parsed.attachments.len(), 1);
        let att = &parsed.attachments[0];
        assert!(!att.id.is_empty());
        assert_eq!(att.filename.as_deref(), Some("report.pdf"));
        assert_eq!(att.content_type, "application/pdf");
        assert_eq!(att.size_bytes, b"%PDF-1.4 dummy".len());
    }

    #[test]
    fn sanitize_html_strips_scripts_and_event_handlers() {
        let dirty = r#"<p onclick="alert(1)">Hello</p><script>evil()</script><img src="x" onerror="steal()">"#;
        let clean = sanitize_html(dirty);
        assert!(!clean.contains("<script>"));
        assert!(!clean.contains("onerror"));
        assert!(!clean.contains("onclick"));
        assert!(clean.contains("<p>Hello</p>"));
    }

    #[test]
    fn extract_inline_images_and_prepare_sanitized_html_for_browser() {
        let png_b64 = encode_base64(SAMPLE_PNG);
        let raw = format!(
            concat!(
                "From: hr@example.vn\r\n",
                "Subject: Inline CID Test\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: multipart/related; boundary=\"rel123\"\r\n",
                "\r\n",
                "--rel123\r\n",
                "Content-Type: text/html; charset=utf-8\r\n",
                "\r\n",
                "<table width=\"600\"><tr><td><img src=\"cid:image001.png\" onerror=\"evil()\" alt=\"Logo\"></td>",
                "<td><img src=\"data:text/html,bad\"><script>alert(1)</script></td></tr></table>\r\n",
                "--rel123\r\n",
                "Content-Type: image/png; name=\"image001.png\"\r\n",
                "Content-ID: <image001.png@01DB1234>\r\n",
                "Content-Disposition: inline; filename=\"image001.png\"\r\n",
                "Content-Transfer-Encoding: base64\r\n",
                "\r\n",
                "{png_b64}\r\n",
                "--rel123--\r\n"
            ),
            png_b64 = png_b64
        );

        let images = extract_inline_images(raw.as_bytes());
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].cid, "image001.png@01DB1234");
        assert_eq!(images[0].content_type, "image/png");
        assert_eq!(images[0].bytes, SAMPLE_PNG);

        let prepared = prepare_sanitized_html_for_browser(raw.as_bytes())
            .expect("prepare")
            .expect("html present");
        assert!(prepared.contains("<table"));
        assert!(prepared.contains("data:image/png;base64,"));
        assert!(!prepared.contains("<script>"));
        assert!(!prepared.contains("onerror"));
        assert!(!prepared.contains("data:text/html"));
    }

    #[test]
    fn rich_html_renders_bold_and_merges_orphan_bullets() {
        let html = concat!(
            "<p><b>Kính gửi Phòng DVKH, Phòng DEV, <b>Phòng Kỹ thuật - Hạ tầng,</b></b></p>",
            "<p><b>1. Đối với phần mềm InTest (Khối TH + THCS)</b></p>",
            "<ul>",
            "<li><p><b>Mã tổ chức:</b> Xã Phước Hải</p></li>",
            "<li><p><b>Org:</b></p></li>",
            "<li><p><b>Personal:</b> 24 key</p></li>",
            "<li><p><b>Hạn sử dụng:</b> 31/12/2026</p></li>",
            "</ul>",
            "<p>Link: <a href=\"https://huongviet.vn\">https://huongviet.vn</a></p>"
        );

        let paras = render_message_to_rich_paragraphs("", Some(html));
        let all_lines: Vec<&RichLine> = paras.iter().flat_map(|p| p.lines.iter()).collect();

        for line in &all_lines {
            let text: String = line.spans.iter().map(|s| s.text.as_str()).collect();
            assert!(!text.contains('*'), "unexpected '*' in rendered line: {text:?}");
        }

        assert!(
            all_lines[0].spans.iter().all(|s| s.bold),
            "expected all bold in line 0, got: {:?}",
            all_lines[0]
        );
        assert!(all_lines[1].spans.iter().all(|s| s.bold));

        let bullet_lines: Vec<&RichLine> = all_lines.iter().copied().filter(|l| l.is_bullet).collect();
        assert_eq!(bullet_lines.len(), 4);
        assert!(bullet_lines[0].spans.iter().any(|s| s.bold && s.text.contains("Mã tổ chức:")));
        assert!(bullet_lines[0].spans.iter().any(|s| !s.bold && s.text.contains("Xã Phước Hải")));
        assert!(bullet_lines[1].spans.iter().any(|s| s.bold && s.text.contains("Org:")));
        assert!(bullet_lines[2].spans.iter().any(|s| s.bold && s.text.contains("Personal:")));
        assert!(bullet_lines[3].spans.iter().any(|s| s.bold && s.text.contains("Hạn sử dụng:")));

        let link_line = all_lines.last().unwrap();
        assert!(link_line
            .spans
            .iter()
            .any(|s| s.link.as_deref() == Some("https://huongviet.vn")));
    }

    #[test]
    fn rich_plain_text_fallback_merges_orphan_bullets_and_thunderbird_bold() {
        let plain = concat!(
            "*Kính gửi Phòng DVKH, Phòng DEV, **Phòng Kỹ thuật - Hạ tầng,*\r\n\r\n",
            "*\r\n",
            "  *Mã tổ chức:* Xã Phước Hải\r\n",
            "*\r\n",
            "  *Org:*\r\n",
            "* *Personal:* 24 key\r\n",
            "Email: nhansu@huongviet.vn, Web: https://huongviet.vn.\r\n"
        );

        let paras = render_message_to_rich_paragraphs(plain, None);
        let all_lines: Vec<&RichLine> = paras.iter().flat_map(|p| p.lines.iter()).collect();

        for line in &all_lines {
            let text: String = line.spans.iter().map(|s| s.text.as_str()).collect();
            assert!(!text.contains('*'), "unexpected '*' in plain fallback line: {text:?}");
        }

        assert!(all_lines[0].spans.iter().any(|s| s.bold && s.text.contains("Kính gửi")));
        let bullets: Vec<&RichLine> = all_lines.iter().copied().filter(|l| l.is_bullet).collect();
        assert_eq!(bullets.len(), 3);
        assert!(bullets[0].spans.iter().any(|s| s.bold && s.text.contains("Mã tổ chức:")));
        assert!(bullets[2].spans.iter().any(|s| s.bold && s.text.contains("Personal:")));

        let last_line = all_lines.last().unwrap();
        assert!(last_line
            .spans
            .iter()
            .any(|s| s.link.as_deref() == Some("mailto:nhansu@huongviet.vn")));
        assert!(last_line
            .spans
            .iter()
            .any(|s| s.link.as_deref() == Some("https://huongviet.vn")));
    }

    #[test]
    fn rich_blocks_extracts_html_table_divider_and_long_italic_paragraph() {
        let long_italic = "Anh/Chị kiểm tra kỹ các thông tin liên quan đến ngày công thử việc, ngày công chính thức, ngày nghỉ phép năm và ngày nghỉ lễ trước khi phòng nhân sự chốt bảng lương tháng 12 năm 2026 cho toàn bộ tập đoàn.";
        let html = format!(
            concat!(
                "<p><i>{long_italic}</i></p>",
                "<hr>",
                "<table>",
                "<tr><th>Loại ngày công</th><th>Số ngày</th></tr>",
                "<tr><td>Ngày công thử việc</td><td><b>-</b></td></tr>",
                "<tr><td>Ngày công chính thức</td><td><b>23</b></td></tr>",
                "<tr><td>Ngày nghỉ phép năm</td><td><b>0</b></td></tr>",
                "<tr><td>Ngày nghỉ lễ</td><td><b>1</b></td></tr>",
                "</table>"
            ),
            long_italic = long_italic
        );

        let blocks = render_message_to_rich_blocks("", Some(&html));
        assert_eq!(blocks.len(), 3);

        match &blocks[0] {
            RichBlock::Paragraph(p) => {
                let text: String = p.lines[0].spans.iter().map(|s| s.text.as_str()).collect();
                assert_eq!(text, long_italic);
                assert!(p.lines[0].spans.iter().all(|s| s.italic));
            }
            other => panic!("expected Paragraph, got {other:?}"),
        }

        assert_eq!(blocks[1], RichBlock::Divider);

        match &blocks[2] {
            RichBlock::Table(table) => {
                assert_eq!(table.rows.len(), 5);
                assert!(table.rows[0].is_header);
                assert!(!table.rows[1].is_header);

                let cell_text = |row: usize, col: usize| -> String {
                    table.rows[row].cells[col]
                        .lines
                        .iter()
                        .flat_map(|l| l.iter())
                        .map(|s| s.text.as_str())
                        .collect()
                };

                assert_eq!(cell_text(0, 0), "Loại ngày công");
                assert_eq!(cell_text(0, 1), "Số ngày");
                assert_eq!(cell_text(1, 0), "Ngày công thử việc");
                assert_eq!(cell_text(1, 1), "-");
                assert_eq!(cell_text(2, 0), "Ngày công chính thức");
                assert_eq!(cell_text(2, 1), "23");
                assert!(table.rows[2].cells[1]
                    .lines
                    .iter()
                    .flat_map(|l| l.iter())
                    .all(|s| s.bold));
                assert_eq!(cell_text(3, 0), "Ngày nghỉ phép năm");
                assert_eq!(cell_text(3, 1), "0");
                assert_eq!(cell_text(4, 0), "Ngày nghỉ lễ");
                assert_eq!(cell_text(4, 1), "1");

                for row in &table.rows {
                    for cell in &row.cells {
                        for line in &cell.lines {
                            for span in line {
                                assert!(!span.text.contains('│'));
                                assert!(!span.text.contains('┼'));
                                assert!(!span.text.contains('─'));
                            }
                        }
                    }
                }
            }
            other => panic!("expected Table, got {other:?}"),
        }
    }

    #[test]
    fn utf8_tags_malformed_tables_and_edge_cases_never_panic() {
        let nasty_html = concat!(
            "<p>Mẫu <Đơn> và <ề> và <–> và <Cộng hòa> <b>đậm</b> <i>nghiêng</i></p>",
            "<table></table>",
            "<table><tr><td>1-col layout</td></tr></table>",
            "<table><tr><th>C1</th><th>C2</th><th>C3</th><th>C4</th><th>C5</th></tr>",
            "<tr><td>a</td><td>b</td><td>c</td><td>d</td><td>e</td></tr></table>",
            "<table><tr><td>unclosed table",
            "<img src=\"cid:weird(id)@x/y?z=1\">"
        );
        let blocks = render_message_to_rich_blocks("", Some(nasty_html));
        assert!(!blocks.is_empty());

        let nasty_plain = "*bold** *tiếng Việt đậm* *unclosed\n*\n  *một dòng*\n";
        let plain_blocks = render_message_to_rich_blocks(nasty_plain, None);
        assert!(!plain_blocks.is_empty());

        let raw_weird_cid = concat!(
            "From: a@b.vn\r\nSubject: Test\r\nMIME-Version: 1.0\r\n",
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<p><Đơn> <img src=\"cid:weird[1]@host\"></p>"
        );
        let prepared = prepare_sanitized_html_for_browser(raw_weird_cid.as_bytes()).unwrap();
        assert!(prepared.is_some());
    }

    #[test]
    fn html_blockquote_extracts_quote_block_without_gt_chars() {
        let html = concat!(
            "<p>Ok bạn, mình đã nhận được.</p>",
            "<blockquote><p>Kính gửi anh/chị,</p><p>Phòng Kỹ thuật đã cập nhật cấu hình.</p></blockquote>"
        );
        let blocks = render_message_to_rich_blocks("", Some(html));
        assert_eq!(blocks.len(), 2);

        match &blocks[1] {
            RichBlock::Quote { depth, paragraphs } => {
                assert_eq!(*depth, 1);
                assert_eq!(paragraphs.len(), 2);
                let p0: String = paragraphs[0].lines[0]
                    .spans
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect();
                let p1: String = paragraphs[1].lines[0]
                    .spans
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect();
                assert_eq!(p0, "Kính gửi anh/chị,");
                assert_eq!(p1, "Phòng Kỹ thuật đã cập nhật cấu hình.");
                assert!(!p0.contains('>'));
                assert!(!p1.contains('>'));
            }
            other => panic!("expected RichBlock::Quote, got {other:?}"),
        }
    }

    #[test]
    fn plain_text_reply_quotes_handle_leading_blank_gt_and_nested_depth() {
        let plain = concat!(
            "Đồng ý triển khai.\r\n\r\n",
            ">\r\n",
            "> Anh kiểm tra giúp:\r\n",
            "> \r\n",
            "> * *Server:* mail.huongviet.vn\r\n",
            ">> Tin nhắn cũ hơn\r\n",
            ">\r\n"
        );
        let blocks = render_message_to_rich_blocks(plain, None);
        assert_eq!(blocks.len(), 3);

        match &blocks[1] {
            RichBlock::Quote { depth, paragraphs } => {
                assert_eq!(*depth, 1);
                assert_eq!(paragraphs.len(), 2);
                assert!(paragraphs[1].lines[0].is_bullet);
                let bullet_text: String = paragraphs[1].lines[0]
                    .spans
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect();
                assert_eq!(bullet_text, "Server: mail.huongviet.vn");
            }
            other => panic!("expected Quote depth 1, got {other:?}"),
        }

        match &blocks[2] {
            RichBlock::Quote { depth, paragraphs } => {
                assert_eq!(*depth, 2);
                let txt: String = paragraphs[0].lines[0]
                    .spans
                    .iter()
                    .map(|s| s.text.as_str())
                    .collect();
                assert_eq!(txt, "Tin nhắn cũ hơn");
            }
            other => panic!("expected Quote depth 2, got {other:?}"),
        }
    }

    #[test]
    fn splits_thunderbird_html_reply_attribution_and_blockquote() {
        let html = concat!(
            "<p>Mình đã xác nhận số liệu ngày công.</p>",
            "<p>On Dec 10, 2026 at 10:42 AM, Minh Anh Nguyễn wrote:</p>",
            "<blockquote><p>Kính gửi team,</p><p>Báo cáo tuần 49.</p></blockquote>"
        );
        let blocks = render_message_to_rich_blocks("", Some(html));
        let split = split_quoted_reply_history(blocks);
        assert_eq!(split.primary.len(), 1);
        assert!(!split.quoted.is_empty());
        assert!(matches!(split.quoted.last(), Some(RichBlock::Quote { .. })));
    }

    #[test]
    fn splits_vietnamese_gmail_reply_with_gt_quotes() {
        let plain = concat!(
            "Đồng ý phương án này.\r\n\r\n",
            "Vào Th 5, 10 thg 12, 2026 lúc 10:42, Minh Anh đã viết:\r\n",
            "> Kính gửi team,\r\n",
            "> Nội dung gốc.\r\n"
        );
        let blocks = render_message_to_rich_blocks(plain, None);
        let split = split_quoted_reply_history(blocks);
        assert_eq!(split.primary.len(), 1);
        assert_eq!(split.quoted.len(), 2);
    }

    #[test]
    fn splits_outlook_original_message_separator() {
        let plain = concat!(
            "OK anh nhé.\r\n\r\n",
            "-----Original Message-----\r\n",
            "From: Minh Anh <minhanh@huongviet.vn>\r\n",
            "Sent: Thursday, December 10, 2026 10:42 AM\r\n",
            "Subject: Test\r\n\r\n",
            "Nội dung ban đầu.\r\n"
        );
        let blocks = render_message_to_rich_blocks(plain, None);
        let split = split_quoted_reply_history(blocks);
        assert_eq!(split.primary.len(), 1);
        assert!(!split.quoted.is_empty());
    }

    #[test]
    fn keeps_pure_quoted_email_in_primary_never_blank() {
        let plain = "> Tin nhắn chuyển tiếp không có lời mở đầu.\r\n> Dòng 2.\r\n";
        let blocks = render_message_to_rich_blocks(plain, None);
        let split = split_quoted_reply_history(blocks);
        assert!(!split.primary.is_empty());
        assert!(split.quoted.is_empty());
    }

    #[test]
    fn splits_outlook_from_sent_without_hr() {
        let plain = concat!(
            "Dear Phương,\r\nAnh gửi lại thông tin nhé.\r\n\r\n",
            "From: Nguyen Thi Phuong <phuongnt@huongvietgroup.com>\r\n",
            "Sent: Tuesday, December 1, 2026 2:05 PM\r\n",
            "To: Ngoc Nguyen <ngocnv@huongvietgroup.com>\r\n",
            "Subject: RE: Đề xuất\r\n\r\n",
            "Nội dung gốc.\r\n"
        );
        let blocks = render_message_to_rich_blocks(plain, None);
        let split = split_quoted_reply_history(blocks);
        assert_eq!(split.primary.len(), 1);
        assert!(!split.quoted.is_empty());
    }

    #[test]
    fn suppresses_noisy_cid_image_alt_text() {
        let html = concat!(
            "<html><body><table><tr>",
            "<td><img src=\"cid:image001.png@01D43002\" alt=\"Description: cid:image001.png@01D43002.612D3ED0\"></td>",
            "<td><b>Phòng Nhân Sự</b></td>",
            "</tr></table></body></html>"
        );
        let blocks = render_message_to_rich_blocks("", Some(html));
        let table = blocks
            .iter()
            .find_map(|b| match b {
                RichBlock::Table(t) => Some(t),
                _ => None,
            })
            .expect("expected table");
        assert_eq!(table.rows[0].cells[0].cids, vec!["image001.png@01d43002"]);
        let text_rendered: String = table.rows[0]
            .cells
            .iter()
            .flat_map(|c| c.lines.iter())
            .flat_map(|l| l.iter())
            .map(|s| s.text.as_str())
            .collect();
        assert!(!text_rendered.contains("Description: cid:"));
        assert!(!text_rendered.contains("image001.png"));
        assert!(text_rendered.contains("Phòng Nhân Sự"));
    }

    #[test]
    fn clean_snippet_text_strips_thunderbird_markers() {
        assert_eq!(
            clean_snippet_text("*Kính gửi Phòng DVKH, Phòng DEV, **Phòng Kỹ thuật -*"),
            "Kính gửi Phòng DVKH, Phòng DEV, Phòng Kỹ thuật -"
        );
    }

    #[test]
    fn extract_attachment_reads_exact_bytes_and_utf8_filename() {
        let raw = concat!(
            "From: sender@example.com\r\n",
            "To: receiver@example.com\r\n",
            "Subject: Attachment test\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"BOUND123\"\r\n\r\n",
            "--BOUND123\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "See attached.\r\n",
            "--BOUND123\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "Content-Disposition: attachment; filename=\"=?UTF-8?B?YsOhby1jYW8tbmfDoHkudHh0?=\"\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\n",
            "U25hcE1haWwgVVRGLTg6IMSQw6AgTuG6tW5nCg==\r\n",
            "--BOUND123--\r\n"
        );

        let parsed = parse_raw_email(raw.as_bytes()).expect("parse email");
        assert_eq!(parsed.attachments.len(), 1);
        let extracted = extract_attachment(raw.as_bytes(), 0).expect("extract attachment");
        assert_eq!(extracted.filename, "báo-cao-ngày.txt");
        assert_eq!(extracted.content_type, "text/plain");
        assert_eq!(extracted.bytes, b"SnapMail UTF-8: \xC4\x90\xC3\xA0 N\xE1\xBA\xB5ng\n");
        assert!(extract_attachment(raw.as_bytes(), 1).is_err());
    }

    #[test]
    fn signature_table_preserves_cid_in_cell_and_br_lines() {
        let html = concat!(
            "<html><body><table><tr>",
            "<td><img src=\"cid:image001.png\"></td>",
            "<td><b>NHÂN SỰ TẬP ĐOÀN</b><br>Địa chỉ: Hà Nội<br>SĐT: 024-123456<br>Email: hr@huongvietgroup.com<br>Website: https://huongvietgroup.com</td>",
            "</tr></table></body></html>"
        );
        let blocks = render_message_to_rich_blocks("", Some(html));
        let table = blocks
            .iter()
            .find_map(|b| match b {
                RichBlock::Table(t) => Some(t),
                _ => None,
            })
            .expect("expected RichBlock::Table");
        assert!(table.is_layout);
        assert_eq!(table.rows.len(), 1);
        assert_eq!(table.rows[0].cells.len(), 2);
        assert_eq!(table.rows[0].cells[0].cids, vec!["image001.png"]);
        assert!(table.rows[0].cells[1].lines.len() >= 5);
    }

    #[test]
    fn inline_cid_excluded_from_attachments_and_extract_index_matches() {
        let raw = concat!(
            "From: hr@huongvietgroup.com\r\n",
            "To: user@huongvietgroup.com\r\n",
            "Subject: Signature + PDF\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"MIXBND\"\r\n\r\n",
            "--MIXBND\r\n",
            "Content-Type: multipart/related; boundary=\"RELBND\"\r\n\r\n",
            "--RELBND\r\n",
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<html><body><p>Hello</p><img src=\"cid:image001.png\"></body></html>\r\n",
            "--RELBND\r\n",
            "Content-Type: image/png; name=\"logo.png\"\r\n",
            "Content-ID: <image001.png>\r\n",
            "Content-Disposition: inline; filename=\"logo.png\"\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\n",
            "iVBORw0KGgo=\r\n",
            "--RELBND--\r\n",
            "--MIXBND\r\n",
            "Content-Type: application/pdf; name=\"report.pdf\"\r\n",
            "Content-Disposition: attachment; filename=\"report.pdf\"\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\n",
            "JVBERi0xLjQK\r\n",
            "--MIXBND--\r\n"
        );

        let parsed = parse_raw_email(raw.as_bytes()).expect("parse");
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].filename.as_deref(), Some("report.pdf"));

        let inline_images = extract_inline_images(raw.as_bytes());
        assert_eq!(inline_images.len(), 1);
        assert_eq!(inline_images[0].cid, "image001.png");

        let extracted = extract_attachment(raw.as_bytes(), 0).expect("extract real attachment");
        assert_eq!(extracted.filename, "report.pdf");
        assert_eq!(extracted.bytes, b"%PDF-1.4\n");
        assert!(extract_attachment(raw.as_bytes(), 1).is_err());
    }

    #[test]
    fn parses_cc_header_list() {
        let raw = concat!(
            "From: Alice <alice@example.com>\r\n",
            "To: Bob <bob@example.com>\r\n",
            "Cc: Carol <carol@example.com>, dave@example.com\r\n",
            "Subject: Cc Test\r\n\r\n",
            "Hello\r\n"
        );
        let parsed = parse_raw_email(raw.as_bytes()).expect("parse email with cc");
        let cc = parsed.cc.expect("expected cc");
        assert!(cc.contains("carol@example.com"));
        assert!(cc.contains("dave@example.com"));

        let raw_no_cc = "From: a@b.com\r\nTo: c@d.com\r\nSubject: No Cc\r\n\r\nHi\r\n";
        let parsed_no_cc = parse_raw_email(raw_no_cc.as_bytes()).expect("parse email without cc");
        assert!(parsed_no_cc.cc.is_none());
    }

    #[test]
    fn attachment_image_not_duplicated_inline_and_text_cid_untouched() {
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
        let raw = concat!(
            "From: a@example.com\r\n",
            "To: b@example.com\r\n",
            "Subject: Inline vs Attachment\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"MIX\"\r\n\r\n",
            "--MIX\r\n",
            "Content-Type: text/html; charset=utf-8\r\n\r\n",
            "<p>See logo <img src=\"cid:logo@example.com\"> and mention cid:logo@example.com in text.</p>\r\n",
            "--MIX\r\n",
            "Content-Type: image/png; name=\"logo.png\"\r\n",
            "Content-ID: <logo@example.com>\r\n",
            "Content-Disposition: inline; filename=\"logo.png\"\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\n",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==\r\n",
            "--MIX\r\n",
            "Content-Type: image/png; name=\"photo.png\"\r\n",
            "Content-Disposition: attachment; filename=\"photo.png\"\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\n",
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==\r\n",
            "--MIX--\r\n"
        );
        let _ = png_b64;

        let inline = extract_inline_images(raw.as_bytes());
        assert_eq!(inline.len(), 1);
        assert_eq!(inline[0].cid, "logo@example.com");

        let parsed = parse_raw_email(raw.as_bytes()).expect("parse");
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].filename.as_deref(), Some("photo.png"));

        let html = prepare_sanitized_html_for_browser(raw.as_bytes())
            .expect("html")
            .expect("some html");
        assert!(html.contains("src=\"data:image/png;base64,"));
        assert!(html.contains("mention cid:logo@example.com in text"));
    }

    #[test]
    fn nested_table_uppercase_vietnamese_quote_multipart_and_snippet_asterisks() {
        let html = concat!(
            "<table><tr><td>OuterBefore",
            "<table><tr><td>InnerCell</td></tr></table>",
            "OuterAfter</td></tr></table>"
        );
        let blocks = rich::render_message_to_rich_blocks("", Some(html));
        let all_text = format!("{blocks:?}");
        assert!(all_text.contains("OuterBefore"));
        assert!(all_text.contains("InnerCell"));
        assert!(all_text.contains("OuterAfter"));

        let vi_quote = "Phản hồi mới\r\n\r\n-----\r\nTỪ: Alice <alice@example.com>\r\nĐẾN: Bob <bob@example.com>\r\n\r\nNội dung cũ";
        let quote_blocks = rich::render_message_to_rich_blocks(vi_quote, None);
        let split = rich::split_quoted_reply_history(quote_blocks);
        assert!(!split.quoted.is_empty());

        let multipart_raw = concat!(
            "From: a@example.com\r\n",
            "To: b@example.com\r\n",
            "Subject: Multipart\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"B1\"\r\n\r\n",
            "--B1\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "First part\r\n",
            "--B1\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n\r\n",
            "Second part\r\n",
            "--B1--\r\n"
        );
        let parsed = parse_raw_email(multipart_raw.as_bytes()).expect("multipart");
        assert!(parsed.plain_body.contains("First part"));
        assert!(parsed.plain_body.contains("Second part"));

        let snippet = clean_snippet_text("Card ****1234 total 2 * 3 = 6 for **VIP** *item*");
        assert_eq!(snippet, "Card ****1234 total 2 * 3 = 6 for VIP item");
    }
}
