use html2text::render::text_renderer::{RichAnnotation, TaggedLine, TextDecorator};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichLine {
    pub spans: Vec<RichSpan>,
    pub is_bullet: bool,
    pub indent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichParagraph {
    pub lines: Vec<RichLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RichTableCell {
    pub lines: Vec<Vec<RichSpan>>,
    pub cids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichTableRow {
    pub is_header: bool,
    pub cells: Vec<RichTableCell>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichTable {
    pub rows: Vec<RichTableRow>,
    pub is_layout: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RichBlock {
    Paragraph(RichParagraph),
    Table(RichTable),
    Quote {
        depth: u8,
        paragraphs: Vec<RichParagraph>,
    },
    Divider,
}

#[derive(Clone, Default)]
struct SnapDecorator;

impl TextDecorator for SnapDecorator {
    type Annotation = RichAnnotation;

    fn decorate_link_start(&mut self, url: &str) -> (String, Self::Annotation) {
        (String::new(), RichAnnotation::Link(url.to_string()))
    }

    fn decorate_link_end(&mut self) -> String {
        String::new()
    }

    fn decorate_em_start(&self) -> (String, Self::Annotation) {
        (String::new(), RichAnnotation::Emphasis)
    }

    fn decorate_em_end(&self) -> String {
        String::new()
    }

    fn decorate_strong_start(&self) -> (String, Self::Annotation) {
        (String::new(), RichAnnotation::Strong)
    }

    fn decorate_strong_end(&self) -> String {
        String::new()
    }

    fn decorate_strikeout_start(&self) -> (String, Self::Annotation) {
        (String::new(), RichAnnotation::Strikeout)
    }

    fn decorate_strikeout_end(&self) -> String {
        String::new()
    }

    fn decorate_code_start(&self) -> (String, Self::Annotation) {
        (String::new(), RichAnnotation::Code)
    }

    fn decorate_code_end(&self) -> String {
        String::new()
    }

    fn decorate_preformat_first(&self) -> Self::Annotation {
        RichAnnotation::Preformat(false)
    }

    fn decorate_preformat_cont(&self) -> Self::Annotation {
        RichAnnotation::Preformat(true)
    }

    fn decorate_image(&mut self, _src: &str, title: &str) -> (String, Self::Annotation) {
        let lower = title.trim().to_ascii_lowercase();
        let is_noisy_cid = lower.starts_with("description: cid:")
            || lower.starts_with("cid:")
            || (lower.starts_with("image")
                && !lower.contains(' ')
                && (lower.ends_with(".png")
                    || lower.ends_with(".jpg")
                    || lower.ends_with(".jpeg")
                    || lower.ends_with(".gif")));
        let out_title = if is_noisy_cid {
            String::new()
        } else {
            title.to_string()
        };
        (out_title, RichAnnotation::Image(String::new()))
    }

    fn header_prefix(&self, _level: usize) -> String {
        String::new()
    }

    fn quote_prefix(&self) -> String {
        "> ".to_string()
    }

    fn unordered_item_prefix(&self) -> String {
        "• ".to_string()
    }

    fn ordered_item_prefix(&self, i: i64) -> String {
        format!("{i}. ")
    }

    fn make_subblock_decorator(&self) -> Self {
        Self
    }

    fn finalise(&mut self, _links: Vec<String>) -> Vec<TaggedLine<Self::Annotation>> {
        Vec::new()
    }
}

pub fn render_message_to_rich_paragraphs(
    plain_body: &str,
    html_body: Option<&str>,
) -> Vec<RichParagraph> {
    render_message_to_rich_blocks(plain_body, html_body)
        .into_iter()
        .filter_map(|b| match b {
            RichBlock::Paragraph(p) => Some(p),
            _ => None,
        })
        .collect()
}

pub fn render_message_to_rich_blocks(plain_body: &str, html_body: Option<&str>) -> Vec<RichBlock> {
    match html_body.map(str::trim).filter(|s| !s.is_empty()) {
        Some(html) => render_html_to_blocks(html),
        None => render_plain_to_blocks(plain_body),
    }
}

fn render_plain_to_blocks(plain_body: &str) -> Vec<RichBlock> {
    let raw_lines = plain_text_to_rich_lines(plain_body);
    raw_lines_to_blocks(raw_lines)
}

fn is_divider_text(text: &str) -> bool {
    let t = text.trim();
    t.chars().count() >= 3 && t.chars().all(|c| matches!(c, '-' | '_' | '=' | '─'))
}

enum HtmlSegment {
    Html(String),
    Table(String),
    Hr,
}

fn render_html_to_blocks(html: &str) -> Vec<RichBlock> {
    let segments = split_html_segments(html);
    let mut blocks = Vec::new();

    for seg in segments {
        match seg {
            HtmlSegment::Hr => blocks.push(RichBlock::Divider),
            HtmlSegment::Html(chunk) => {
                if !chunk.trim().is_empty() {
                    let normalized_html = normalize_html_bold_italic_tags(&chunk);
                    let tagged = html2text::config::with_decorator(SnapDecorator)
                        .lines_from_read(normalized_html.as_bytes(), 1000)
                        .unwrap_or_default();
                    let raw_lines = tagged_lines_to_rich_lines(tagged);
                    blocks.extend(raw_lines_to_blocks(raw_lines));
                }
            }
            HtmlSegment::Table(table_html) => {
                if let Some(table) = parse_html_table(&table_html) {
                    let max_cols = table.rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
                    let has_cids = table
                        .rows
                        .iter()
                        .any(|r| r.cells.iter().any(|c| !c.cids.is_empty()));
                    if max_cols >= 2 || has_cids {
                        blocks.push(RichBlock::Table(table));
                    } else {
                        for row in table.rows {
                            for cell in row.cells {
                                if !cell.lines.is_empty() {
                                    blocks.push(RichBlock::Paragraph(RichParagraph {
                                        lines: cell
                                            .lines
                                            .into_iter()
                                            .map(|spans| RichLine {
                                                spans,
                                                is_bullet: false,
                                                indent: 0,
                                            })
                                            .collect(),
                                    }));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    blocks
}

fn count_and_strip_quote_prefix(spans: &mut Vec<RichSpan>) -> u8 {
    let text = combined_line_text(spans);
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut depth = 0u8;

    while i < bytes.len() && depth < 4 {
        let mut ws = i;
        while ws < bytes.len() && bytes[ws] == b' ' {
            ws += 1;
        }
        if ws < bytes.len() && bytes[ws] == b'>' {
            depth += 1;
            i = ws + 1;
            if i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
        } else {
            break;
        }
    }

    if depth > 0 {
        strip_prefix_from_spans(spans, i);
    }
    depth
}

fn raw_lines_to_blocks(raw_lines: Vec<RichLine>) -> Vec<RichBlock> {
    let mut annotated: Vec<(u8, RichLine)> = Vec::with_capacity(raw_lines.len());
    for mut line in raw_lines {
        let depth = count_and_strip_quote_prefix(&mut line.spans);
        annotated.push((depth, line));
    }

    let mut blocks = Vec::new();
    let mut i = 0usize;

    while i < annotated.len() {
        let (depth, _) = annotated[i];

        if depth > 0 {
            let target_depth = depth;
            let mut quote_lines: Vec<RichLine> = Vec::new();
            while i < annotated.len() {
                let (d, ref line) = annotated[i];
                if d == target_depth {
                    quote_lines.push(line.clone());
                    i += 1;
                } else if d == 0 && combined_line_text(&line.spans).trim().is_empty() {
                    let next_same_depth = annotated[i + 1..]
                        .iter()
                        .find(|(nd, nl)| {
                            *nd > 0 || !combined_line_text(&nl.spans).trim().is_empty()
                        })
                        .is_some_and(|(nd, _)| *nd == target_depth);
                    if next_same_depth {
                        quote_lines.push(RichLine {
                            spans: Vec::new(),
                            is_bullet: false,
                            indent: 0,
                        });
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }

            while quote_lines
                .first()
                .is_some_and(|l| combined_line_text(&l.spans).trim().is_empty())
            {
                quote_lines.remove(0);
            }
            while quote_lines
                .last()
                .is_some_and(|l| combined_line_text(&l.spans).trim().is_empty())
            {
                quote_lines.pop();
            }

            let paragraphs = normalize_rich_lines(quote_lines);
            if !paragraphs.is_empty() {
                blocks.push(RichBlock::Quote {
                    depth: target_depth,
                    paragraphs,
                });
            }
        } else {
            let mut plain_lines: Vec<RichLine> = Vec::new();
            while i < annotated.len() && annotated[i].0 == 0 {
                let text = combined_line_text(&annotated[i].1.spans);
                if is_divider_text(&text) {
                    if !plain_lines.is_empty() {
                        for p in normalize_rich_lines(std::mem::take(&mut plain_lines)) {
                            blocks.push(RichBlock::Paragraph(p));
                        }
                    }
                    blocks.push(RichBlock::Divider);
                } else {
                    plain_lines.push(annotated[i].1.clone());
                }
                i += 1;
            }
            if !plain_lines.is_empty() {
                for p in normalize_rich_lines(plain_lines) {
                    blocks.push(RichBlock::Paragraph(p));
                }
            }
        }
    }

    blocks
}

fn render_html_chunk_to_paragraphs(html_chunk: &str) -> Vec<RichParagraph> {
    if html_chunk.trim().is_empty() {
        return Vec::new();
    }
    let normalized_html = normalize_html_bold_italic_tags(html_chunk);
    let tagged = html2text::config::with_decorator(SnapDecorator)
        .lines_from_read(normalized_html.as_bytes(), 1000)
        .unwrap_or_default();
    let raw_lines = tagged_lines_to_rich_lines(tagged);
    normalize_rich_lines(raw_lines)
}

fn starts_with_tag_ci(slice: &str, tag: &str) -> bool {
    let bytes = slice.as_bytes();
    let tag_bytes = tag.as_bytes();
    let Some(prefix) = bytes.get(1..1 + tag_bytes.len()) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(tag_bytes) {
        return false;
    }
    matches!(
        bytes.get(1 + tag_bytes.len()).copied(),
        Some(b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n')
    )
}

fn split_html_segments(html: &str) -> Vec<HtmlSegment> {
    let mut segments = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut chunk_start = 0;
    let mut table_depth = 0usize;
    let mut table_start = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &html[i..];
            if starts_with_tag_ci(rest, "table") {
                if table_depth == 0 {
                    if i > chunk_start {
                        segments.push(HtmlSegment::Html(html[chunk_start..i].to_string()));
                    }
                    table_start = i;
                }
                table_depth += 1;
                if let Some(gt) = rest.find('>') {
                    i += gt + 1;
                    continue;
                }
            } else if starts_with_tag_ci(rest, "/table") && table_depth > 0 {
                table_depth -= 1;
                if let Some(gt) = rest.find('>') {
                    i += gt + 1;
                    if table_depth == 0 {
                        segments.push(HtmlSegment::Table(html[table_start..i].to_string()));
                        chunk_start = i;
                    }
                    continue;
                }
            } else if table_depth == 0 && starts_with_tag_ci(rest, "hr") {
                if i > chunk_start {
                    segments.push(HtmlSegment::Html(html[chunk_start..i].to_string()));
                }
                segments.push(HtmlSegment::Hr);
                if let Some(gt) = rest.find('>') {
                    i += gt + 1;
                    chunk_start = i;
                    continue;
                }
            }
        }
        let ch = html[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    if table_depth > 0 {
        segments.push(HtmlSegment::Table(html[table_start..].to_string()));
    } else if chunk_start < html.len() {
        segments.push(HtmlSegment::Html(html[chunk_start..].to_string()));
    }

    segments
}

fn parse_html_table(table_html: &str) -> Option<RichTable> {
    let mut rows = Vec::new();
    let bytes = table_html.as_bytes();
    let mut i = 0;
    let mut in_thead = false;
    let mut in_tr = false;
    let mut tr_is_header = false;
    let mut current_cells: Vec<RichTableCell> = Vec::new();
    let mut tr_saw_th = false;
    let mut tr_saw_td = false;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &table_html[i..];
            if starts_with_tag_ci(rest, "thead") {
                in_thead = true;
            } else if starts_with_tag_ci(rest, "/thead") {
                in_thead = false;
            } else if starts_with_tag_ci(rest, "tr") {
                in_tr = true;
                tr_is_header = in_thead;
                current_cells.clear();
                tr_saw_th = false;
                tr_saw_td = false;
            } else if starts_with_tag_ci(rest, "/tr") && in_tr {
                in_tr = false;
                if !current_cells.is_empty() {
                    let is_header = tr_is_header || (tr_saw_th && !tr_saw_td);
                    rows.push(RichTableRow {
                        is_header,
                        cells: std::mem::take(&mut current_cells),
                    });
                }
            } else if in_tr && (starts_with_tag_ci(rest, "th") || starts_with_tag_ci(rest, "td")) {
                let is_th = starts_with_tag_ci(rest, "th");
                if is_th {
                    tr_saw_th = true;
                } else {
                    tr_saw_td = true;
                }
                if let Some(gt) = rest.find('>') {
                    let cell_start = i + gt + 1;
                    let close_tag = if is_th { "/th" } else { "/td" };
                    let cell_end = find_closing_tag_ci(&table_html[cell_start..], close_tag)
                        .map(|rel| cell_start + rel)
                        .unwrap_or(table_html.len());
                    let cell_html = &table_html[cell_start..cell_end];
                    let cell = parse_cell_html(cell_html, is_th || tr_is_header);
                    current_cells.push(cell);
                    i = cell_end;
                    continue;
                }
            }
        }
        let ch = table_html[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    if rows.is_empty() {
        return None;
    }

    let max_cols = rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
    for row in &mut rows {
        while row.cells.len() < max_cols {
            row.cells.push(RichTableCell::default());
        }
    }

    let has_header_row = rows.iter().any(|r| r.is_header);
    let has_any_cid = rows
        .iter()
        .any(|r| r.cells.iter().any(|c| !c.cids.is_empty()));
    let has_explicit_border = table_has_nonzero_border(table_html);
    let has_image_only_col = rows.len() <= 2
        && rows
            .iter()
            .any(|r| r.cells.iter().any(|c| !c.cids.is_empty() || c.lines.is_empty()));
    let is_layout = !has_header_row && (has_any_cid || !has_explicit_border || has_image_only_col);

    Some(RichTable { rows, is_layout })
}

fn table_has_nonzero_border(table_html: &str) -> bool {
    let Some(gt) = table_html.find('>') else {
        return false;
    };
    let open_tag = table_html[..gt].to_ascii_lowercase();
    if let Some(pos) = open_tag.find("border=") {
        let val = open_tag[pos + 7..]
            .trim_start_matches(['"', '\'', ' '])
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>();
        if let Ok(n) = val.parse::<u32>() {
            return n > 0;
        }
    }
    false
}

fn extract_cell_cids(cell_html: &str) -> Vec<String> {
    let mut cids = Vec::new();
    let bytes = cell_html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].len() >= 4 && bytes[i..i + 4].eq_ignore_ascii_case(b"src=") {
            // Ensure word boundary before "src=" so "xsrc=" doesn't match
            let boundary_ok = i == 0
                || matches!(
                    bytes[i - 1],
                    b' ' | b'\t' | b'\r' | b'\n' | b'<'
                );
            if boundary_ok {
                let mut after_eq = cell_html[i + 4..].trim_start_matches([' ', '\t', '\r', '\n']);
                if let Some(q) = after_eq.strip_prefix('"').or_else(|| after_eq.strip_prefix('\'')) {
                    after_eq = q.trim_start();
                }
                if after_eq.len() >= 4 && after_eq.as_bytes()[..4].eq_ignore_ascii_case(b"cid:") {
                    let after_cid = &after_eq[4..];
                    let end = after_cid
                        .find(['"', '\'', ' ', '>', '\t', '\r', '\n', ';', ')'])
                        .unwrap_or(after_cid.len());
                    let cid = after_cid[..end]
                        .trim()
                        .trim_start_matches('<')
                        .trim_end_matches('>')
                        .trim()
                        .to_ascii_lowercase();
                    if !cid.is_empty() && !cids.contains(&cid) {
                        cids.push(cid);
                    }
                }
                i += 4;
                continue;
            }
        }
        let ch = cell_html[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    cids
}

fn parse_cell_html(cell_html: &str, force_bold: bool) -> RichTableCell {
    let cids = extract_cell_cids(cell_html);
    let paras = render_html_chunk_to_paragraphs(cell_html);
    let mut lines: Vec<Vec<RichSpan>> = Vec::new();
    for p in paras {
        for line in p.lines {
            let mut spans = line.spans;
            if force_bold {
                for span in &mut spans {
                    span.bold = true;
                }
            }
            trim_trailing_whitespace(&mut spans);
            let merged = merge_adjacent_spans(spans);
            if !merged.is_empty() {
                lines.push(merged);
            }
        }
    }
    RichTableCell { lines, cids }
}

fn find_closing_tag_ci(haystack: &str, close_tag: &str) -> Option<usize> {
    let open_tag = close_tag.trim_start_matches('/');
    let bytes = haystack.as_bytes();
    let mut depth: usize = 1;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if !open_tag.is_empty() && starts_with_tag_ci(&haystack[i..], open_tag) {
                depth += 1;
            } else if starts_with_tag_ci(&haystack[i..], close_tag) {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        let ch = haystack[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    None
}

fn normalize_html_bold_italic_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if bytes.get(i..i + 3).is_some_and(|b| b.eq_ignore_ascii_case(b"<b>")) {
                out.push_str("<strong>");
                i += 3;
                continue;
            }
            if bytes.get(i..i + 3).is_some_and(|b| b.eq_ignore_ascii_case(b"<b ")) {
                out.push_str("<strong ");
                i += 3;
                continue;
            }
            if bytes.get(i..i + 4).is_some_and(|b| b.eq_ignore_ascii_case(b"</b>")) {
                out.push_str("</strong>");
                i += 4;
                continue;
            }
            if bytes.get(i..i + 3).is_some_and(|b| b.eq_ignore_ascii_case(b"<i>")) {
                out.push_str("<em>");
                i += 3;
                continue;
            }
            if bytes.get(i..i + 3).is_some_and(|b| b.eq_ignore_ascii_case(b"<i ")) {
                out.push_str("<em ");
                i += 3;
                continue;
            }
            if bytes.get(i..i + 4).is_some_and(|b| b.eq_ignore_ascii_case(b"</i>")) {
                out.push_str("</em>");
                i += 4;
                continue;
            }
        }
        let ch = html[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn tagged_lines_to_rich_lines(tagged: Vec<TaggedLine<Vec<RichAnnotation>>>) -> Vec<RichLine> {
    let mut lines = Vec::with_capacity(tagged.len());
    for line in tagged {
        let mut spans = Vec::new();
        for ts in line.tagged_strings() {
            if ts.s.is_empty() {
                continue;
            }
            let mut bold = false;
            let mut italic = false;
            let mut link = None;
            for ann in &ts.tag {
                match ann {
                    RichAnnotation::Strong => bold = true,
                    RichAnnotation::Emphasis => italic = true,
                    RichAnnotation::Link(url) if !url.trim().is_empty() => {
                        link = Some(url.clone());
                    }
                    _ => {}
                }
            }
            spans.push(RichSpan {
                text: ts.s.clone(),
                bold,
                italic,
                link,
            });
        }
        trim_trailing_whitespace(&mut spans);
        lines.push(RichLine {
            spans,
            is_bullet: false,
            indent: 0,
        });
    }
    lines
}

fn plain_text_to_rich_lines(plain_body: &str) -> Vec<RichLine> {
    let normalized = plain_body.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .lines()
        .map(|raw_line| {
            let trimmed = raw_line.trim_end();
            let spans = if trimmed.is_empty() {
                Vec::new()
            } else {
                parse_thunderbird_bold(trimmed)
            };
            RichLine {
                spans,
                is_bullet: false,
                indent: 0,
            }
        })
        .collect()
}

fn parse_thunderbird_bold(line: &str) -> Vec<RichSpan> {
    let leading_ws_len = line.len() - line.trim_start().len();
    let (leading_ws, content) = line.split_at(leading_ws_len);

    if matches!(content, "*" | "-" | "•") {
        return vec![RichSpan {
            text: line.to_string(),
            bold: false,
            italic: false,
            link: None,
        }];
    }

    let mut out = Vec::new();
    let mut rest = content;
    if !leading_ws.is_empty() {
        out.push(RichSpan {
            text: leading_ws.to_string(),
            bold: false,
            italic: false,
            link: None,
        });
    }
    if let Some(after_bullet) = rest.strip_prefix("* ") {
        out.push(RichSpan {
            text: "* ".to_string(),
            bold: false,
            italic: false,
            link: None,
        });
        rest = after_bullet;
    }

    let mut plain_buf = String::new();
    let mut i = 0;

    while i < rest.len() {
        let slice = &rest[i..];

        if let Some(after_double) = slice.strip_prefix("**") {
            if !after_double.starts_with(char::is_whitespace) {
                if let Some(close_rel) = find_closing_marker(after_double, "**") {
                    if !plain_buf.is_empty() {
                        out.push(plain_span(std::mem::take(&mut plain_buf)));
                    }
                    let inner = &after_double[..close_rel];
                    out.push(RichSpan {
                        text: inner.to_string(),
                        bold: true,
                        italic: false,
                        link: None,
                    });
                    i += 2 + close_rel + 2;
                    continue;
                }
            }
        }

        if let Some(after_single) = slice.strip_prefix('*') {
            if !after_single.starts_with(char::is_whitespace) && !after_single.starts_with('*') {
                if let Some(close_rel) = find_closing_marker(after_single, "*") {
                    if !plain_buf.is_empty() {
                        out.push(plain_span(std::mem::take(&mut plain_buf)));
                    }
                    let inner = after_single[..close_rel].replace("**", "");
                    if !inner.is_empty() {
                        out.push(RichSpan {
                            text: inner,
                            bold: true,
                            italic: false,
                            link: None,
                        });
                    }
                    i += 1 + close_rel + 1;
                    continue;
                }
            }
        }

        let ch = slice.chars().next().unwrap();
        plain_buf.push(ch);
        i += ch.len_utf8();
    }

    if !plain_buf.is_empty() {
        out.push(plain_span(plain_buf));
    }
    out
}

fn find_closing_marker(haystack: &str, marker: &str) -> Option<usize> {
    let mut search_from = 0;
    while let Some(pos) = haystack[search_from..].find(marker) {
        let abs = search_from + pos;
        if marker == "*" {
            let next_is_star = haystack[abs + 1..].starts_with('*');
            let prev_is_star = abs > 0 && haystack[..abs].ends_with('*');
            if next_is_star || prev_is_star {
                search_from = abs + 1;
                continue;
            }
        }
        if abs > 0 {
            let before = &haystack[..abs];
            if before.chars().next_back().is_some_and(|c| !c.is_whitespace()) {
                return Some(abs);
            }
        }
        search_from = abs + marker.len();
    }
    None
}

fn plain_span(text: String) -> RichSpan {
    RichSpan {
        text,
        bold: false,
        italic: false,
        link: None,
    }
}

fn trim_trailing_whitespace(spans: &mut Vec<RichSpan>) {
    while let Some(last) = spans.last_mut() {
        let trimmed_len = last.text.trim_end().len();
        if trimmed_len == 0 {
            spans.pop();
        } else {
            last.text.truncate(trimmed_len);
            break;
        }
    }
}

fn trim_leading_whitespace(spans: &mut Vec<RichSpan>) {
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start().to_string();
        if trimmed.is_empty() {
            spans.remove(0);
        } else {
            first.text = trimmed;
            break;
        }
    }
}

fn combined_line_text(spans: &[RichSpan]) -> String {
    let mut out = String::new();
    for s in spans {
        out.push_str(&s.text);
    }
    out
}

fn strip_prefix_from_spans(spans: &mut Vec<RichSpan>, mut count: usize) {
    while count > 0 && !spans.is_empty() {
        let first_len = spans[0].text.len();
        if first_len <= count {
            count -= first_len;
            spans.remove(0);
        } else {
            let mut safe_idx = count;
            while safe_idx < spans[0].text.len() && !spans[0].text.is_char_boundary(safe_idx) {
                safe_idx += 1;
            }
            spans[0].text = spans[0].text[safe_idx..].to_string();
            count = 0;
        }
    }
}

fn normalize_rich_lines(raw_lines: Vec<RichLine>) -> Vec<RichParagraph> {
    let mut merged: Vec<Option<RichLine>> = Vec::with_capacity(raw_lines.len());
    let mut i = 0;

    while i < raw_lines.len() {
        let mut line = raw_lines[i].clone();
        let text = combined_line_text(&line.spans);
        let trimmed = text.trim();

        if trimmed.is_empty() {
            merged.push(None);
            i += 1;
            continue;
        }

        if matches!(trimmed, "*" | "-" | "•") {
            let mut j = i + 1;
            while j < raw_lines.len() && combined_line_text(&raw_lines[j].spans).trim().is_empty() {
                j += 1;
            }
            if j < raw_lines.len() {
                let mut next_line = raw_lines[j].clone();
                trim_leading_whitespace(&mut next_line.spans);
                next_line.is_bullet = true;
                next_line.indent = 1;
                next_line.spans = detect_links_in_spans(next_line.spans);
                merged.push(Some(next_line));
                i = j + 1;
                continue;
            }
        }

        let leading_ws = text.len() - text.trim_start().len();
        let after_ws = &text[leading_ws..];
        let bullet_prefix_len = if after_ws.starts_with("* ") {
            Some(leading_ws + 2)
        } else if after_ws.starts_with("• ") {
            Some(leading_ws + "• ".len())
        } else if after_ws.starts_with("- ") && leading_ws > 0 {
            Some(leading_ws + 2)
        } else {
            None
        };

        if let Some(prefix_bytes) = bullet_prefix_len {
            strip_prefix_from_spans(&mut line.spans, prefix_bytes);
            trim_leading_whitespace(&mut line.spans);
            line.is_bullet = true;
            line.indent = 1;
        }

        line.spans = detect_links_in_spans(line.spans);
        merged.push(Some(line));
        i += 1;
    }

    let mut paragraphs: Vec<RichParagraph> = Vec::new();
    let mut current: Vec<RichLine> = Vec::new();

    for idx in 0..merged.len() {
        match &merged[idx] {
            Some(line) => current.push(line.clone()),
            None => {
                let prev_is_bullet = current.last().is_some_and(|l| l.is_bullet);
                let next_is_bullet = merged[idx + 1..]
                    .iter()
                    .find_map(|m| m.as_ref())
                    .is_some_and(|l| l.is_bullet);
                if prev_is_bullet && next_is_bullet {
                    continue;
                }
                if !current.is_empty() {
                    paragraphs.push(RichParagraph {
                        lines: std::mem::take(&mut current),
                    });
                }
            }
        }
    }
    if !current.is_empty() {
        paragraphs.push(RichParagraph { lines: current });
    }

    paragraphs
}

fn detect_links_in_spans(spans: Vec<RichSpan>) -> Vec<RichSpan> {
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        if span.link.is_some() {
            out.push(span);
        } else {
            for (text, link) in tokenize_links(&span.text) {
                if !text.is_empty() {
                    out.push(RichSpan {
                        text,
                        bold: span.bold,
                        italic: span.italic,
                        link,
                    });
                }
            }
        }
    }
    merge_adjacent_spans(out)
}

fn merge_adjacent_spans(spans: Vec<RichSpan>) -> Vec<RichSpan> {
    let mut out: Vec<RichSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(prev) = out.last_mut() {
            if prev.bold == span.bold && prev.italic == span.italic && prev.link == span.link {
                prev.text.push_str(&span.text);
                continue;
            }
        }
        out.push(span);
    }
    out
}

fn strip_trailing_punct(token: &str) -> (&str, &str) {
    let mut end = token.len();
    for (idx, ch) in token.char_indices().rev() {
        if matches!(ch, ')' | '.' | ',' | ';' | ']' | '!' | '?' | ':') {
            end = idx;
        } else {
            break;
        }
    }
    (&token[..end], &token[end..])
}

fn is_valid_email_token(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !local.contains(char::is_whitespace)
        && !domain.contains(char::is_whitespace)
}

pub fn tokenize_links(line: &str) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut plain_buf = String::new();
    let mut i = 0;

    while i < line.len() {
        let rest = &line[i..];
        let is_http = rest.starts_with("https://") || rest.starts_with("http://");

        if is_http {
            let token_end = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
                .unwrap_or(rest.len());
            let (clean, trailing) = strip_trailing_punct(&rest[..token_end]);
            if !clean.is_empty() {
                if !plain_buf.is_empty() {
                    out.push((std::mem::take(&mut plain_buf), None));
                }
                out.push((clean.to_string(), Some(clean.to_string())));
                plain_buf.push_str(trailing);
                i += token_end;
                continue;
            }
        }

        let ch = rest.chars().next().unwrap();
        if !ch.is_whitespace() && !matches!(ch, '(' | '<' | '[' | '"' | '\'') {
            let at_word_start = i == 0
                || line[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|prev| prev.is_whitespace() || matches!(prev, '(' | '<' | '[' | ':'));
            if at_word_start {
                let token_end = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
                    .unwrap_or(rest.len());
                let candidate = &rest[..token_end];
                if candidate.contains('@') && !candidate.contains("://") {
                    let (clean, trailing) = strip_trailing_punct(candidate);
                    if is_valid_email_token(clean) {
                        if !plain_buf.is_empty() {
                            out.push((std::mem::take(&mut plain_buf), None));
                        }
                        out.push((clean.to_string(), Some(format!("mailto:{clean}"))));
                        plain_buf.push_str(trailing);
                        i += token_end;
                        continue;
                    }
                }
            }
        }

        plain_buf.push(ch);
        i += ch.len_utf8();
    }

    if !plain_buf.is_empty() {
        out.push((plain_buf, None));
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitRichMessage {
    pub primary: Vec<RichBlock>,
    pub quoted: Vec<RichBlock>,
}

pub fn split_quoted_reply_history(blocks: Vec<RichBlock>) -> SplitRichMessage {
    if blocks.is_empty() {
        return SplitRichMessage {
            primary: blocks,
            quoted: Vec::new(),
        };
    }

    // 1. Check for explicit separator lines, Divider + From:/Từ:, or From:/Từ: + Sent:/Date:
    for idx in 0..blocks.len() {
        if let RichBlock::Paragraph(ref para) = blocks[idx] {
            if let Some(split_line) = para
                .lines
                .iter()
                .position(|l| is_explicit_quote_separator(&line_plain_text(l)))
            {
                return apply_block_split(blocks, idx, split_line);
            }
            for (line_idx, line) in para.lines.iter().enumerate() {
                if is_from_header_line(&line_plain_text(line)) {
                    let next_line = next_non_empty_line_after(&blocks, idx, line_idx);
                    if next_line
                        .as_deref()
                        .is_some_and(is_sent_or_date_header_line)
                    {
                        return apply_block_split(blocks, idx, line_idx);
                    }
                }
            }
        }
        if matches!(blocks[idx], RichBlock::Divider) {
            if let Some(RichBlock::Paragraph(next_para)) = blocks.get(idx + 1) {
                if let Some(first_non_empty) = next_para
                    .lines
                    .iter()
                    .map(line_plain_text)
                    .find(|s| !s.trim().is_empty())
                {
                    let lower = first_non_empty.trim_start().to_lowercase();
                    if lower.starts_with("from:") || lower.starts_with("từ:") {
                        return apply_block_split(blocks, idx, 0);
                    }
                }
            }
        }
    }

    // 2. Check for trailing Quote sequence + optional preceding attribution line
    let mut quote_start = None;
    let mut idx = blocks.len();
    while idx > 0 {
        idx -= 1;
        match &blocks[idx] {
            RichBlock::Quote { .. } => {
                quote_start = Some(idx);
            }
            RichBlock::Divider => {
                if quote_start.is_none() {
                    break;
                }
            }
            RichBlock::Paragraph(p) if is_blank_paragraph(p) => {
                if quote_start.is_none() {
                    break;
                }
            }
            _ => break,
        }
    }

    if let Some(q_start) = quote_start {
        let mut split_block = q_start;
        let mut split_line = 0usize;

        // Look backwards past any blank paragraph / divider for an attribution line
        let mut prev = q_start;
        while prev > 0 {
            prev -= 1;
            match &blocks[prev] {
                RichBlock::Divider => continue,
                RichBlock::Paragraph(p) if is_blank_paragraph(p) => continue,
                RichBlock::Paragraph(p) => {
                    if let Some(attr_line) = find_trailing_attribution_line(p) {
                        split_block = prev;
                        split_line = attr_line;
                    }
                    break;
                }
                _ => break,
            }
        }

        return apply_block_split(blocks, split_block, split_line);
    }

    SplitRichMessage {
        primary: blocks,
        quoted: Vec::new(),
    }
}

fn apply_block_split(
    blocks: Vec<RichBlock>,
    split_block: usize,
    split_line: usize,
) -> SplitRichMessage {
    let mut primary = Vec::new();
    let mut quoted = Vec::new();

    for (idx, block) in blocks.iter().cloned().enumerate() {
        if idx < split_block {
            primary.push(block);
        } else if idx > split_block {
            quoted.push(block);
        } else if split_line > 0 {
            if let RichBlock::Paragraph(mut para) = block {
                let tail_lines = para.lines.split_off(split_line);
                if !is_blank_paragraph(&para) {
                    primary.push(RichBlock::Paragraph(para));
                }
                if !tail_lines.is_empty() {
                    quoted.push(RichBlock::Paragraph(RichParagraph { lines: tail_lines }));
                }
            } else {
                quoted.push(block);
            }
        } else {
            quoted.push(block);
        }
    }

    if !has_nonempty_content(&primary) {
        return SplitRichMessage {
            primary: blocks,
            quoted: Vec::new(),
        };
    }

    SplitRichMessage { primary, quoted }
}

fn line_plain_text(line: &RichLine) -> String {
    line.spans.iter().map(|s| s.text.as_str()).collect()
}

fn is_blank_paragraph(para: &RichParagraph) -> bool {
    para.lines
        .iter()
        .all(|l| line_plain_text(l).trim().is_empty())
}

fn has_nonempty_content(blocks: &[RichBlock]) -> bool {
    blocks.iter().any(|b| match b {
        RichBlock::Paragraph(p) => !is_blank_paragraph(p),
        RichBlock::Table(t) => !t.rows.is_empty(),
        RichBlock::Quote { paragraphs, .. } => paragraphs.iter().any(|p| !is_blank_paragraph(p)),
        RichBlock::Divider => false,
    })
}

fn is_from_header_line(line: &str) -> bool {
    let lower = line.trim_start().to_lowercase();
    lower.starts_with("from:") || lower.starts_with("từ:")
}

fn is_sent_or_date_header_line(line: &str) -> bool {
    let lower = line.trim_start().to_lowercase();
    lower.starts_with("sent:")
        || lower.starts_with("date:")
        || lower.starts_with("ngày:")
        || lower.starts_with("đã gửi:")
}

fn next_non_empty_line_after(
    blocks: &[RichBlock],
    block_idx: usize,
    line_idx: usize,
) -> Option<String> {
    if let RichBlock::Paragraph(ref para) = blocks[block_idx] {
        for l in &para.lines[line_idx + 1..] {
            let txt = line_plain_text(l);
            if !txt.trim().is_empty() {
                return Some(txt);
            }
        }
    }
    for b in &blocks[block_idx + 1..] {
        match b {
            RichBlock::Paragraph(p) => {
                for l in &p.lines {
                    let txt = line_plain_text(l);
                    if !txt.trim().is_empty() {
                        return Some(txt);
                    }
                }
            }
            RichBlock::Divider => continue,
            _ => break,
        }
    }
    None
}

fn is_explicit_quote_separator(line: &str) -> bool {
    let trimmed = line.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower.trim_matches('-').trim();
    matches!(
        stripped,
        "original message"
            | "tin nhắn gốc"
            | "forwarded message"
            | "tin nhắn được chuyển tiếp"
    ) && trimmed.starts_with("-----")
}

fn find_trailing_attribution_line(para: &RichParagraph) -> Option<usize> {
    let non_empty_end = para
        .lines
        .iter()
        .rposition(|l| !line_plain_text(l).trim().is_empty())?;

    // Check up to the last 4 lines joined together (handles wrapped attribution lines)
    let start_min = non_empty_end.saturating_sub(3);
    for start in (start_min..=non_empty_end).rev() {
        let joined = para.lines[start..=non_empty_end]
            .iter()
            .map(|l| line_plain_text(l).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if is_attribution_text(&joined) {
            return Some(start);
        }
    }
    None
}

fn is_attribution_text(text: &str) -> bool {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    let starts_ok = lower.starts_with("on ")
        || lower.starts_with("vào ")
        || lower.starts_with("ngày ")
        || lower.starts_with("lúc ");
    let ends_ok = lower.ends_with("wrote:") || lower.ends_with("đã viết:");
    starts_ok && ends_ok
}
