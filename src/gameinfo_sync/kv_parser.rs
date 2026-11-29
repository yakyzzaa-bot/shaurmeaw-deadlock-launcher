//! Помощники разбора и точечной замены для Valve KeyValues (`gameinfo.gi` / VDF).

use std::collections::HashMap;

// ============================================================ KeyValues-парсер

/// Ищет тело `{ ... }` секции `name` на глубине 0 в `text`.
pub fn find_section_body(text: &str, name: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut last_token: Option<&str> = None;

    while i < len {
        let b = bytes[i];
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'"' {
            let start = i + 1;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' {
                    let char_len = text[i + 1..].chars().next().map_or(0, char::len_utf8);
                    i += 1 + char_len;
                    continue;
                }
                if bytes[i] == b'"' {
                    break;
                }
                i += 1;
            }
            let end = i.min(len);
            if depth == 0 {
                last_token = Some(&text[start..end]);
            }
            if i < len {
                i += 1;
            }
            continue;
        }

        if b == b'{' {
            if depth == 0 && last_token.is_some_and(|t| t.eq_ignore_ascii_case(name)) {
                let body_start = i + 1;
                let mut inner_depth = 1usize;
                let mut j = body_start;
                while j < len {
                    let jb = bytes[j];
                    if jb == b'/' && j + 1 < len && bytes[j + 1] == b'/' {
                        j += 2;
                        while j < len && bytes[j] != b'\n' {
                            j += 1;
                        }
                        continue;
                    }
                    if jb == b'"' {
                        j += 1;
                        while j < len {
                            if bytes[j] == b'\\' {
                                let char_len = text[j + 1..].chars().next().map_or(0, char::len_utf8);
                                j += 1 + char_len;
                                continue;
                            }
                            if bytes[j] == b'"' {
                                break;
                            }
                            j += 1;
                        }
                        if j < len {
                            j += 1;
                        }
                        continue;
                    }
                    if jb == b'{' {
                        inner_depth += 1;
                    } else if jb == b'}' {
                        inner_depth -= 1;
                        if inner_depth == 0 {
                            return Some((body_start, j));
                        }
                    }
                    j += 1;
                }
                return None;
            }
            depth += 1;
            last_token = None;
            i += 1;
            continue;
        }

        if b == b'}' {
            depth = depth.saturating_sub(1);
            last_token = None;
            i += 1;
            continue;
        }

        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        let start = i;
        while i < len
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'{' | b'}' | b'"')
        {
            if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
                break;
            }
            i += 1;
        }
        if depth == 0 && start < i {
            last_token = Some(&text[start..i]);
        }
    }

    None
}

/// Находит байтовый индекс закрывающей кавычки `"` после открывающей,
/// пропуская `\"` и `\\` с сохранением границ UTF-8 символов.
pub fn find_closing_quote(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            let char_len = s[i + 1..].chars().next().map_or(0, char::len_utf8);
            i += 1 + char_len;
            continue;
        }
        if bytes[i] == b'"' {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[derive(Default)]
pub(super) struct KvLineTracker {
    depth: usize,
    in_quotes: bool,
}

impl KvLineTracker {
    /// Обновляет глубину скобок и состояние кавычек на строке VDF, возвращая
    /// `(prev_depth, next_depth, started_in_quotes)`.
    pub(super) fn advance(&mut self, line: &str) -> (usize, usize, bool) {
        let prev_depth = self.depth;
        let started_in_quotes = self.in_quotes;
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if self.in_quotes {
                if bytes[i] == b'\\' {
                    let char_len = line[i + 1..].chars().next().map_or(0, char::len_utf8);
                    i += 1 + char_len;
                    continue;
                }
                if bytes[i] == b'"' {
                    self.in_quotes = false;
                }
                i += 1;
                continue;
            }
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                break;
            }
            match bytes[i] {
                b'"' => self.in_quotes = true,
                b'{' => self.depth += 1,
                b'}' => self.depth = self.depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
        (prev_depth, self.depth, started_in_quotes)
    }
}

pub(super) fn extract_top_level_kvs(body: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut tracker = KvLineTracker::default();
    for line in body.lines() {
        let (prev_depth, next_depth, started_in_quotes) = tracker.advance(line);
        if prev_depth == 0 && next_depth == 0 && !started_in_quotes {
            if let Some((k, v)) = parse_kv_pair(line) {
                out.push((k, v, line.to_owned()));
            }
        }
    }
    out
}

pub(super) fn extract_top_level_kvs_map(body: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for (k, v, _) in extract_top_level_kvs(body) {
        map.insert(k.to_ascii_lowercase(), v);
    }
    map
}

pub(super) fn parse_kv_pair(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with("//") {
        return None;
    }

    let (key, after_key) = if let Some(inner) = trimmed.strip_prefix('"') {
        let end = find_closing_quote(inner)?;
        (&inner[..end], &inner[end + 1..])
    } else {
        let mut end = 0usize;
        let bytes = trimmed.as_bytes();
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(bytes[end], b'{' | b'}' | b'"')
        {
            if bytes[end] == b'/' && end + 1 < bytes.len() && bytes[end + 1] == b'/' {
                break;
            }
            end += 1;
        }
        if end == 0 {
            return None;
        }
        (&trimmed[..end], &trimmed[end..])
    };

    let after_ws = after_key.trim_start();
    if after_ws.is_empty() || after_ws.starts_with("//") || after_ws.starts_with('{') {
        return None;
    }

    let val = if let Some(inner) = after_ws.strip_prefix('"') {
        let end = find_closing_quote(inner)?;
        inner[..end].trim()
    } else {
        let mut end = 0usize;
        let bytes = after_ws.as_bytes();
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(bytes[end], b'{' | b'}' | b'"')
        {
            if bytes[end] == b'/' && end + 1 < bytes.len() && bytes[end + 1] == b'/' {
                break;
            }
            end += 1;
        }
        if end == 0 {
            return None;
        }
        after_ws[..end].trim()
    };

    Some((key.to_owned(), val.to_owned()))
}

pub(super) fn map_top_level_lines<F>(body: &str, mut f: F) -> String
where
    F: FnMut(&str) -> String,
{
    let mut out = String::with_capacity(body.len());
    let mut tracker = KvLineTracker::default();
    for chunk in body.split_inclusive('\n') {
        let (line, nl) = if let Some(stripped) = chunk.strip_suffix('\n') {
            (stripped, "\n")
        } else {
            (chunk, "")
        };
        let (prev_depth, next_depth, started_in_quotes) = tracker.advance(line);
        if prev_depth == 0 && next_depth == 0 && !started_in_quotes {
            out.push_str(&f(line));
        } else {
            out.push_str(line);
        }
        out.push_str(nl);
    }
    out
}

pub(super) fn replace_kv_line(line: &str, key: &str, new_val: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") {
        return None;
    }
    let prefix_len = line.len() - trimmed.len();

    let after_key = strip_quoted_key(trimmed, key).or_else(|| strip_bare_key(trimmed, key))?;

    let ws_len = after_key.len() - after_key.trim_start().len();
    if ws_len == 0 {
        return None;
    }
    let val_start = &after_key[ws_len..];
    if val_start.starts_with('{') || val_start.starts_with("//") || val_start.is_empty() {
        return None;
    }

    let key_part_len = trimmed.len() - after_key.len();
    let before_val = &line[..prefix_len + key_part_len + ws_len];

    if let Some(after_open) = val_start.strip_prefix('"') {
        let close_idx = find_closing_quote(after_open)?;
        let after_val = &after_open[close_idx + 1..];
        Some(format!("{before_val}\"{new_val}\"{after_val}"))
    } else {
        let mut end = 0usize;
        let vb = val_start.as_bytes();
        while end < vb.len() && !vb[end].is_ascii_whitespace() {
            if vb[end] == b'/' && end + 1 < vb.len() && vb[end + 1] == b'/' {
                break;
            }
            end += 1;
        }
        if end == 0 {
            return None;
        }
        let after_val = &val_start[end..];
        let need_quotes = new_val.is_empty()
            || new_val
                .bytes()
                .any(|b| b.is_ascii_whitespace() || matches!(b, b'{' | b'}' | b'"'));
        if need_quotes {
            Some(format!("{before_val}\"{new_val}\"{after_val}"))
        } else {
            Some(format!("{before_val}{new_val}{after_val}"))
        }
    }
}

pub(super) fn strip_quoted_key<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let inner = s.strip_prefix('"')?;
    let end = find_closing_quote(inner)?;
    let tok = &inner[..end];
    tok.eq_ignore_ascii_case(key).then_some(&inner[end + 1..])
}

pub(super) fn strip_bare_key<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    if s.len() < key.len() {
        return None;
    }
    let head = s.get(..key.len())?;
    if !head.eq_ignore_ascii_case(key) {
        return None;
    }
    let tail = &s[key.len()..];
    if tail.is_empty() || tail.starts_with(|c: char| c.is_ascii_whitespace() || c == '{') {
        Some(tail)
    } else {
        None
    }
}

pub(super) fn starts_with_key_token(trimmed: &str, key: &str) -> bool {
    strip_quoted_key(trimmed, key).is_some() || strip_bare_key(trimmed, key).is_some()
}

pub(super) fn parse_quoted_value(s: &str) -> Option<String> {
    let inner = s.strip_prefix('"')?;
    let end = find_closing_quote(inner)?;
    Some(inner[..end].to_owned())
}

pub(super) fn find_top_level_key_line_start(body: &str, key: &str) -> Option<usize> {
    let mut offset = 0usize;
    let mut tracker = KvLineTracker::default();
    for chunk in body.split_inclusive('\n') {
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        let (prev_depth, _, started_in_quotes) = tracker.advance(line);
        let trimmed = line.trim_start();
        if prev_depth == 0
            && !started_in_quotes
            && !trimmed.starts_with("//")
            && starts_with_key_token(trimmed, key)
        {
            return Some(offset);
        }
        offset += chunk.len();
    }
    None
}

pub(super) fn detect_line_indent<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    for line in body.lines() {
        let t = line.trim_start();
        if !t.starts_with("//") && starts_with_key_token(t, key) {
            return Some(&line[..line.len() - t.len()]);
        }
    }
    None
}

pub(super) fn detect_any_kv_indent(body: &str) -> Option<&str> {
    for line in body.lines() {
        let t = line.trim_start();
        if !t.is_empty() && !t.starts_with("//") && !t.starts_with('{') && !t.starts_with('}') {
            return Some(&line[..line.len() - t.len()]);
        }
    }
    None
}

pub(super) fn find_marker_block(text: &str, start_marker: &str, end_marker: &str) -> Option<(usize, usize)> {
    let s_pos = text.find(start_marker)?;
    let line_start = text[..s_pos].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let after_start = s_pos + start_marker.len();
    let e_rel = text[after_start..].find(end_marker)?;
    let e_pos = after_start + e_rel + end_marker.len();
    let block_end = text[e_pos..]
        .find('\n')
        .map(|off| e_pos + off + 1)
        .unwrap_or(text.len());
    Some((line_start, block_end))
}

pub(super) fn remove_marker_block(text: &str, start_marker: &str, end_marker: &str) -> String {
    let mut res = text.to_owned();
    while let Some((s, e)) = find_marker_block(&res, start_marker, end_marker) {
        let trimmed_before = res[..s].trim_end_matches('\n');
        let keep_nl = if trimmed_before.is_empty() { "" } else { "\n" };
        res = format!("{trimmed_before}{keep_nl}{}", &res[e..]);
    }
    res
}
