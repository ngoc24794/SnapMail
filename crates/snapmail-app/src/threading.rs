use std::collections::{HashMap, HashSet};

use snapmail_core::MessageHeader;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub msg_index: usize,
    pub depth: u8,
    pub is_thread_root: bool,
    pub child_count: usize,
    pub has_unread_descendant: bool,
}

fn normalize_msg_id(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| c == '<' || c == '>')
        .trim()
        .to_ascii_lowercase()
}

fn collect_ancestor_ids(msg: &MessageHeader) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(ref refs) = msg.references_header {
        for tok in refs.split_whitespace() {
            let norm = normalize_msg_id(tok);
            if !norm.is_empty() && !ids.contains(&norm) {
                ids.push(norm);
            }
        }
    }
    if let Some(ref irt) = msg.in_reply_to {
        for tok in irt.split_whitespace() {
            let norm = normalize_msg_id(tok);
            if !norm.is_empty() && !ids.contains(&norm) {
                ids.push(norm);
            }
        }
    }
    ids
}

fn strip_reply_prefix(s: &str) -> Option<&str> {
    let lower = s.to_lowercase();
    for prefix in [
        "re:",
        "fwd:",
        "fw:",
        "aw:",
        "tr:",
        "sv:",
        "trả lời:",
        "chuyển tiếp:",
    ] {
        if let Some(rest_lower) = lower.strip_prefix(prefix) {
            let consumed = lower.len() - rest_lower.len();
            return Some(s[consumed..].trim_start());
        }
    }
    for base in ["re", "fwd", "fw", "aw", "tr", "sv"] {
        if lower.starts_with(base) {
            let after_base = &s[base.len()..];
            if let Some(close_char) = after_base.chars().next().and_then(|ch| match ch {
                '[' => Some(']'),
                '(' => Some(')'),
                _ => None,
            }) {
                if let Some(end_idx) = after_base[1..].find(close_char) {
                    let inner = &after_base[1..1 + end_idx];
                    if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit()) {
                        let rest = &after_base[1 + end_idx + 1..];
                        if let Some(after_colon) = rest.strip_prefix(':') {
                            return Some(after_colon.trim_start());
                        }
                    }
                }
            }
        }
    }
    None
}

fn strip_leading_bracket_tag(s: &str) -> Option<&str> {
    if !s.starts_with('[') {
        return None;
    }
    let close = s.find(']')?;
    if close <= 1 {
        return None;
    }
    let rest = s[close + 1..].trim_start();
    (!rest.is_empty()).then_some(rest)
}

fn has_reply_or_forward_prefix(subject: &str) -> bool {
    let mut s = subject.trim();
    loop {
        if strip_reply_prefix(s).is_some() {
            return true;
        }
        if let Some(rest) = strip_leading_bracket_tag(s) {
            s = rest;
            continue;
        }
        return false;
    }
}

pub fn normalize_thread_subject(subject: &str) -> String {
    let mut s = subject.trim();
    loop {
        if let Some(rest) = strip_reply_prefix(s) {
            s = rest;
            continue;
        }
        if let Some(rest) = strip_leading_bracket_tag(s) {
            s = rest;
            continue;
        }
        break;
    }
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub fn build_threaded_rows(
    messages: &[MessageHeader],
    visible_indices: &[usize],
    collapsed_roots: &HashSet<String>,
) -> Vec<ThreadRow> {
    if visible_indices.is_empty() {
        return Vec::new();
    }

    let n = visible_indices.len();
    let mut msg_id_to_pos: HashMap<String, usize> = HashMap::new();
    let mut subj_earliest: HashMap<String, (i64, usize)> = HashMap::new();
    let mut missing_ancestor_earliest: HashMap<String, (i64, usize)> = HashMap::new();

    for (pos, &msg_idx) in visible_indices.iter().enumerate() {
        let msg = &messages[msg_idx];
        if let Some(ref mid) = msg.message_id_header {
            let norm = normalize_msg_id(mid);
            if !norm.is_empty() {
                msg_id_to_pos.entry(norm).or_insert(pos);
            }
        }
        let norm_subj = normalize_thread_subject(&msg.subject);
        if !norm_subj.is_empty() && norm_subj != "(no subject)" {
            subj_earliest
                .entry(norm_subj)
                .and_modify(|entry| {
                    if msg.date_ts < entry.0 {
                        *entry = (msg.date_ts, pos);
                    }
                })
                .or_insert((msg.date_ts, pos));
        }
    }

    let mut ancestors_by_pos: Vec<Vec<String>> = Vec::with_capacity(n);
    for (pos, &msg_idx) in visible_indices.iter().enumerate() {
        let msg = &messages[msg_idx];
        let ancestors = collect_ancestor_ids(msg);
        for aid in &ancestors {
            if !msg_id_to_pos.contains_key(aid) {
                missing_ancestor_earliest
                    .entry(aid.clone())
                    .and_modify(|entry| {
                        if msg.date_ts < entry.0 {
                            *entry = (msg.date_ts, pos);
                        }
                    })
                    .or_insert((msg.date_ts, pos));
            }
        }
        ancestors_by_pos.push(ancestors);
    }

    let mut parent_of: Vec<Option<usize>> = vec![None; n];
    for (pos, &msg_idx) in visible_indices.iter().enumerate() {
        let msg = &messages[msg_idx];
        let mut parent = msg
            .in_reply_to
            .as_deref()
            .map(normalize_msg_id)
            .filter(|id| !id.is_empty())
            .and_then(|id| msg_id_to_pos.get(&id).copied());

        if parent.is_none() {
            if let Some(ref refs) = msg.references_header {
                parent = refs
                    .split_whitespace()
                    .rev()
                    .map(normalize_msg_id)
                    .filter(|id| !id.is_empty())
                    .find_map(|id| msg_id_to_pos.get(&id).copied());
            }
        }

        if parent.is_none() {
            for aid in &ancestors_by_pos[pos] {
                if let Some(&(_, earliest_pos)) = missing_ancestor_earliest.get(aid) {
                    if earliest_pos != pos {
                        parent = Some(earliest_pos);
                        break;
                    }
                }
            }
        }

        if parent.is_none() {
            let norm_subj = normalize_thread_subject(&msg.subject);
            if !norm_subj.is_empty() && norm_subj != "(no subject)" {
                if let Some(&(earliest_ts, earliest_pos)) = subj_earliest.get(&norm_subj) {
                    if earliest_pos != pos {
                        const SUBJECT_THREAD_WINDOW_SECS: i64 = 14 * 24 * 3600;
                        let earliest_msg = &messages[visible_indices[earliest_pos]];
                        let within_window =
                            (msg.date_ts - earliest_ts).abs() <= SUBJECT_THREAD_WINDOW_SECS;
                        let has_prefix = has_reply_or_forward_prefix(&msg.subject)
                            || has_reply_or_forward_prefix(&earliest_msg.subject);
                        if has_prefix || within_window {
                            parent = Some(earliest_pos);
                        }
                    }
                }
            }
        }

        if let Some(p) = parent {
            if p != pos && !would_create_cycle(&parent_of, pos, p) {
                parent_of[pos] = Some(p);
            }
        }
    }

    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut roots: Vec<usize> = Vec::new();
    for pos in 0..n {
        if let Some(p) = parent_of[pos] {
            children[p].push(pos);
        } else {
            roots.push(pos);
        }
    }

    for list in &mut children {
        list.sort_by_key(|&pos| (messages[visible_indices[pos]].date_ts, pos));
    }

    let mut root_infos: Vec<(i64, usize)> = roots
        .iter()
        .map(|&r| (subtree_max_date(r, &children, visible_indices, messages), r))
        .collect();
    root_infos.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut out = Vec::with_capacity(n);
    for (_, root_pos) in root_infos {
        let root_msg = &messages[visible_indices[root_pos]];
        let (desc_count, has_unread_desc) =
            subtree_stats(root_pos, &children, visible_indices, messages);

        out.push(ThreadRow {
            msg_index: visible_indices[root_pos],
            depth: 0,
            is_thread_root: true,
            child_count: desc_count,
            has_unread_descendant: has_unread_desc,
        });

        if !collapsed_roots.contains(&root_msg.id) {
            for &child in &children[root_pos] {
                push_dfs(child, 1, &children, visible_indices, &mut out);
            }
        }
    }

    out
}

fn would_create_cycle(parent_of: &[Option<usize>], child: usize, mut cur: usize) -> bool {
    let mut steps = 0;
    while let Some(p) = parent_of[cur] {
        if p == child || steps > parent_of.len() {
            return true;
        }
        cur = p;
        steps += 1;
    }
    false
}

fn subtree_max_date(
    pos: usize,
    children: &[Vec<usize>],
    visible_indices: &[usize],
    messages: &[MessageHeader],
) -> i64 {
    let mut max_ts = messages[visible_indices[pos]].date_ts;
    let mut stack = vec![pos];
    while let Some(cur) = stack.pop() {
        max_ts = max_ts.max(messages[visible_indices[cur]].date_ts);
        for &c in &children[cur] {
            stack.push(c);
        }
    }
    max_ts
}

fn subtree_stats(
    pos: usize,
    children: &[Vec<usize>],
    visible_indices: &[usize],
    messages: &[MessageHeader],
) -> (usize, bool) {
    let mut count = 0;
    let mut unread = false;
    let mut stack: Vec<usize> = children[pos].iter().copied().collect();
    while let Some(cur) = stack.pop() {
        count += 1;
        if !messages[visible_indices[cur]].is_read {
            unread = true;
        }
        for &c in &children[cur] {
            stack.push(c);
        }
    }
    (count, unread)
}

fn push_dfs(
    pos: usize,
    depth: u8,
    children: &[Vec<usize>],
    visible_indices: &[usize],
    out: &mut Vec<ThreadRow>,
) {
    let mut stack = vec![(pos, depth)];
    while let Some((cur, cur_depth)) = stack.pop() {
        out.push(ThreadRow {
            msg_index: visible_indices[cur],
            depth: cur_depth,
            is_thread_root: false,
            child_count: 0,
            has_unread_descendant: false,
        });
        let next_depth = cur_depth.saturating_add(1);
        for &c in children[cur].iter().rev() {
            stack.push((c, next_depth));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_msg(
        id: &str,
        subject: &str,
        date_ts: i64,
        is_read: bool,
        msg_id: Option<&str>,
        in_reply_to: Option<&str>,
        refs: Option<&str>,
    ) -> MessageHeader {
        MessageHeader {
            id: id.to_string(),
            account_id: "acc".to_string(),
            remote_uid: id.to_string(),
            subject: subject.to_string(),
            from_addr: "a@b.vn".to_string(),
            to_addr: "c@d.vn".to_string(),
            cc_addr: None,
            date_ts,
            snippet: String::new(),
            is_read,
            has_attachments: false,
            attachment_count: 0,
            message_id_header: msg_id.map(ToString::to_string),
            in_reply_to: in_reply_to.map(ToString::to_string),
            references_header: refs.map(ToString::to_string),
            folder: snapmail_core::FOLDER_INBOX.to_string(),
            is_starred: false,
            label_ids: Vec::new(),
        }
    }

    #[test]
    fn rfc5322_nested_depth_and_chronological_children() {
        let msgs = vec![
            mk_msg("m2", "Re: Root", 200, true, Some("id2"), Some("id1"), None),
            mk_msg("m3", "Re: Re: Root", 300, false, Some("id3"), None, Some("id1 id2")),
            mk_msg("m1", "Root", 100, true, Some("id1"), None, None),
        ];
        let rows = build_threaded_rows(&msgs, &[0, 1, 2], &HashSet::new());
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].msg_index, rows[0].depth, rows[0].child_count), (2, 0, 2));
        assert_eq!((rows[1].msg_index, rows[1].depth), (0, 1));
        assert_eq!((rows[2].msg_index, rows[2].depth), (1, 2));
    }

    #[test]
    fn subject_fallback_groups_re_fwd_prefixes() {
        assert_eq!(
            normalize_thread_subject("Re: Fwd: AW: TR: [ETC]Bản chạy..."),
            "bản chạy..."
        );
        let msgs = vec![
            mk_msg("r1", "Re: Fwd: [ETC]Bản chạy", 200, true, None, None, None),
            mk_msg("root", "[ETC]Bản chạy", 100, true, None, None, None),
        ];
        let rows = build_threaded_rows(&msgs, &[0, 1], &HashSet::new());
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].msg_index, rows[0].depth, rows[0].child_count), (1, 0, 1));
        assert_eq!((rows[1].msg_index, rows[1].depth), (0, 1));
    }

    #[test]
    fn sorts_roots_by_newest_activity_desc() {
        let msgs = vec![
            mk_msg("old_root", "Old", 50, true, Some("old1"), None, None),
            mk_msg("old_reply", "Re: Old", 500, true, Some("old2"), Some("old1"), None),
            mk_msg("mid_single", "Mid", 300, true, Some("mid1"), None, None),
        ];
        let rows = build_threaded_rows(&msgs, &[0, 1, 2], &HashSet::new());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].msg_index, 0);
        assert_eq!(rows[1].msg_index, 1);
        assert_eq!(rows[2].msg_index, 2);
    }

    #[test]
    fn collapsed_thread_hides_descendants_and_propagates_unread() {
        let msgs = vec![
            mk_msg("m1", "Root", 100, true, Some("id1"), None, None),
            mk_msg("m2", "Re: Root", 200, false, Some("id2"), Some("id1"), None),
        ];
        let mut collapsed = HashSet::new();
        collapsed.insert("m1".to_string());
        let rows = build_threaded_rows(&msgs, &[0, 1], &collapsed);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].msg_index, 0);
        assert_eq!(rows[0].child_count, 1);
        assert!(rows[0].has_unread_descendant);
    }

    #[test]
    fn jwz_sibling_grouping_when_root_missing() {
        let msgs = vec![
            mk_msg(
                "b",
                "Re: First Reply",
                200,
                true,
                Some("id-b"),
                Some("missing-root"),
                Some("missing-root"),
            ),
            mk_msg(
                "c",
                "Re: Second Reply Different Subject",
                300,
                true,
                Some("id-c"),
                Some("missing-root"),
                Some("missing-root"),
            ),
        ];
        let rows = build_threaded_rows(&msgs, &[0, 1], &HashSet::new());
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].msg_index, rows[0].depth, rows[0].child_count), (0, 0, 1));
        assert_eq!((rows[1].msg_index, rows[1].depth), (1, 1));
    }

    #[test]
    fn case_insensitive_message_id_matching() {
        let msgs = vec![
            mk_msg(
                "root",
                "Root",
                100,
                true,
                Some("<MSG-1@Example.COM>"),
                None,
                None,
            ),
            mk_msg(
                "reply",
                "Other Subject",
                200,
                true,
                Some("<MSG-2@Example.COM>"),
                Some("<msg-1@example.com>"),
                None,
            ),
        ];
        let rows = build_threaded_rows(&msgs, &[0, 1], &HashSet::new());
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].msg_index, rows[0].depth, rows[0].child_count), (0, 0, 1));
        assert_eq!((rows[1].msg_index, rows[1].depth), (1, 1));
    }

    #[test]
    fn normalize_thread_subject_strips_prefixes_and_bracket_tags() {
        assert_eq!(
            normalize_thread_subject("[all] Re: Thông báo"),
            "thông báo"
        );
        assert_eq!(
            normalize_thread_subject("Re: [all]   Thông báo"),
            "thông báo"
        );
        assert_eq!(
            normalize_thread_subject("[ETC] Bản chạy..."),
            "bản chạy..."
        );
        assert_eq!(
            normalize_thread_subject("Re: [ETC]Bản chạy..."),
            "bản chạy..."
        );
        assert_eq!(
            normalize_thread_subject("Trả lời: Re[2]: Chuyển tiếp: Kế hoạch"),
            "kế hoạch"
        );
        assert_eq!(normalize_thread_subject("[OnlyTag]"), "[onlytag]");
    }

    #[test]
    fn iterative_dfs_handles_deep_chain_without_stack_overflow() {
        let count = 500usize;
        let mut msgs = Vec::with_capacity(count);
        for i in 0..count {
            let id = format!("m{i}");
            let mid = format!("mid-{i}");
            let parent = (i > 0).then(|| format!("mid-{}", i - 1));
            msgs.push(mk_msg(
                &id,
                "Deep thread",
                1000 + i as i64,
                i != count - 1,
                Some(&mid),
                parent.as_deref(),
                None,
            ));
        }
        let indices: Vec<usize> = (0..count).collect();
        let rows = build_threaded_rows(&msgs, &indices, &HashSet::new());
        assert_eq!(rows.len(), count);
        assert_eq!(rows[0].msg_index, 0);
        assert!(rows[0].is_thread_root);
        assert_eq!(rows[0].child_count, count - 1);
        assert!(rows[0].has_unread_descendant);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[255].depth, 255);
        assert_eq!(rows[256].depth, 255);
    }

    #[test]
    fn unrelated_identical_subject_months_apart_without_prefix_stays_separate() {
        let day = 24 * 3600;
        let msgs = vec![
            mk_msg("m1", "Monthly Invoice", 1000, true, None, None, None),
            mk_msg(
                "m2",
                "Monthly Invoice",
                1000 + 30 * day,
                true,
                None,
                None,
                None,
            ),
            mk_msg(
                "m3",
                "Re: Monthly Invoice",
                1000 + 60 * day,
                true,
                None,
                None,
                None,
            ),
        ];
        let rows = build_threaded_rows(&msgs, &[0, 1, 2], &HashSet::new());
        assert_eq!(rows.len(), 3);
        let root_count = rows.iter().filter(|r| r.is_thread_root).count();
        assert_eq!(root_count, 2);
        // m3 ("Re: Monthly Invoice") threads under m1; m2 stays separate
        assert_eq!(rows[0].msg_index, 0);
        assert_eq!(rows[0].child_count, 1);
        assert_eq!(rows[1].msg_index, 2);
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[2].msg_index, 1);
        assert!(rows[2].is_thread_root);
        assert_eq!(rows[2].child_count, 0);
    }
}
