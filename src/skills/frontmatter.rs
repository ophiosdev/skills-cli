//! Port of `src/skills/frontmatter`.
use crate::diagnostics::{Diagnostic, Result};
use crate::skills::frontmatter_fast::{
    frontmatter_offset, match_frontmatter_parts, try_fast_parse_simple_yaml,
};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedFrontmatter {
    pub data: Map<String, Value>,
    pub content: String,
}

pub fn parse_frontmatter(raw: &str) -> Result<ParsedFrontmatter> {
    let matched = match_frontmatter_parts(raw);
    let (body_start, body_end, content_start) = match matched {
        Some(m) => m,
        None => {
            return Ok(ParsedFrontmatter {
                data: Map::new(),
                content: raw.to_string(),
            })
        }
    };
    let body = &raw[body_start..body_end];
    let content = raw[content_start..].to_string();
    if let Some(fast) = try_fast_parse_simple_yaml(body) {
        return Ok(ParsedFrontmatter {
            data: fast,
            content,
        });
    }
    let yaml_value: serde_yaml::Value = serde_yaml::from_str(body)
        .map_err(|e| Diagnostic::new("SKILLS_FRONTMATTER_PARSE_ERROR", e.to_string()))?;
    let data = match yaml_to_json(yaml_value) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    Ok(ParsedFrontmatter { data, content })
}

fn yaml_key_to_string(key: serde_yaml::Value) -> String {
    match key {
        serde_yaml::Value::Null => "null".to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::String(s) => s,
        other => serde_json::to_string(&yaml_to_json(other)).unwrap_or_default(),
    }
}

fn yaml_to_json(value: serde_yaml::Value) -> Value {
    match value {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                Value::Number(u.into())
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
            } else {
                Value::Null
            }
        }
        serde_yaml::Value::String(s) => Value::String(s),
        serde_yaml::Value::Sequence(items) => {
            Value::Array(items.into_iter().map(yaml_to_json).collect())
        }
        serde_yaml::Value::Mapping(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(yaml_key_to_string(k), yaml_to_json(v));
            }
            Value::Object(out)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json(tagged.value),
    }
}

fn yaml_plain_safe(name: &str) -> bool {
    if name.is_empty()
        || name.trim() != name
        || name
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}' || c == '\u{85}')
    {
        return false;
    }
    let Some(first) = name.chars().next() else {
        return false;
    };
    const LEADING: &[char] = &[
        '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`',
    ];
    if LEADING.contains(&first) || name.starts_with("- ") || name == "-" {
        return false;
    }
    if name.contains(": ")
        || name.contains(" #")
        || name.ends_with(':')
        || name == "---"
        || name == "..."
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off" | ".inf" | "-.inf" | ".nan"
    ) {
        return false;
    }
    // Number-like scalars must be quoted so they round-trip as strings.
    let rest = lower
        .strip_prefix('+')
        .or_else(|| lower.strip_prefix('-'))
        .unwrap_or(lower.as_str());
    let mut chs = rest.chars();
    if let Some(c) = chs.next() {
        if c.is_ascii_digit() {
            return false;
        }
        if c == '.' && matches!(chs.next(), Some(d) if d.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn yaml_scalar_value(name: &str) -> String {
    if yaml_plain_safe(name) {
        name.to_string()
    } else {
        serde_json::to_string(name).unwrap_or_default()
    }
}

/// Indent width in chars (spaces/tabs) of a line.
fn line_indent(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}

/// Byte offset of the `:` ending a top-level `name` key (quoted or plain)
/// at the given indent, or None.
fn name_key_colon(line: &str, indent: usize) -> Option<usize> {
    if line_indent(line) != indent {
        return None;
    }
    let rest = &line[line
        .char_indices()
        .nth(indent)
        .map(|(i, _)| i)
        .unwrap_or(line.len())..];
    let after_key = if let Some(end) = rest.strip_prefix('"').and_then(|r| r.find('"')) {
        if &rest[1..1 + end] != "name" {
            return None;
        }
        &rest[end + 2..]
    } else if let Some(end) = rest.strip_prefix('\'').and_then(|r| r.find('\'')) {
        if &rest[1..1 + end] != "name" {
            return None;
        }
        &rest[end + 2..]
    } else if let Some(r) = rest.strip_prefix("name") {
        if !r.is_empty() && !r.starts_with(|c: char| c.is_whitespace() || c == ':') {
            return None;
        }
        r
    } else {
        return None;
    };
    let trimmed = after_key.trim_start();
    if !trimmed.starts_with(':') {
        return None;
    }
    Some(line.len() - trimmed.len())
}

/// Replace only the frontmatter `name` value span (upstream
/// `parseDocument(...).get('name', true)` range replace), preserving the
/// key, inline comment, and line endings.
fn replace_name_value(body: &str, scalar: &str, eol: &str) -> String {
    let mut lines: Vec<(usize, &str)> = Vec::new(); // (byte start, content w/o eol)
    let mut start = 0;
    for piece in body.split_inclusive('\n') {
        let content = piece
            .strip_suffix("\r\n")
            .or_else(|| piece.strip_suffix('\n'))
            .unwrap_or(piece);
        lines.push((start, content));
        start += piece.len();
    }
    if lines.is_empty() {
        lines.push((0, ""));
    }
    let base_indent = lines
        .iter()
        .find(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .map(|(_, l)| line_indent(l));
    let Some(indent) = base_indent else {
        return format!("name: {scalar}{eol}{body}");
    };
    let Some(idx) = lines
        .iter()
        .position(|(_, l)| name_key_colon(l, indent).is_some())
    else {
        return format!("name: {scalar}{eol}{body}");
    };
    let (line_start, line) = lines[idx];
    let colon = name_key_colon(line, indent).unwrap();
    let mut value_start = colon + 1;
    while value_start < line.len()
        && (line.as_bytes()[value_start] == b' ' || line.as_bytes()[value_start] == b'\t')
    {
        value_start += 1;
    }
    let rest = &line[value_start..];
    // Empty value (optionally before an inline comment): insert after colon.
    if rest.is_empty() || rest.starts_with('#') {
        let mut out = String::with_capacity(body.len() + scalar.len() + 1);
        out.push_str(&body[..line_start + colon + 1]);
        out.push(' ');
        out.push_str(scalar);
        out.push_str(&body[line_start + colon + 1..]);
        return out;
    }
    // End of the value on its first line, excluding any inline comment.
    let first_end = if let Some(stripped) = rest.strip_prefix('"') {
        match find_unescaped(stripped, '"') {
            Some(pos) => value_start + 1 + pos + 1,
            None => line.trim_end().len(),
        }
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        match stripped.find('\'') {
            Some(pos) => value_start + 1 + pos + 1,
            None => line.trim_end().len(),
        }
    } else {
        let comment_at = find_inline_comment(rest);
        let end = comment_at.unwrap_or(rest.len());
        value_start + rest[..end].trim_end().len()
    };
    let has_comment = find_inline_comment(rest).is_some() && !rest.starts_with(['"', '\'']);
    let is_block = rest.starts_with(['>', '|']);
    // Span end: extend over continuation lines (blank or deeper indented)
    // for block scalars and plain multiline values without a comment.
    let mut span_end = line_start + first_end;
    if is_block || !has_comment {
        let mut last = idx;
        let mut j = idx + 1;
        while j < lines.len() {
            let l = lines[j].1;
            if l.trim().is_empty() || line_indent(l) > indent {
                if !l.trim().is_empty() {
                    last = j;
                }
                j += 1;
            } else {
                break;
            }
        }
        if last > idx {
            let (ls, l) = lines[last];
            span_end = ls + l.trim_end().len();
        }
    }
    let mut out = String::with_capacity(body.len() + scalar.len());
    out.push_str(&body[..line_start + value_start]);
    out.push_str(scalar);
    out.push_str(&body[span_end..]);
    out
}

fn find_unescaped(s: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            return Some(i);
        }
    }
    None
}

/// Byte index of an inline ` #` comment start in a plain scalar, if any.
fn find_inline_comment(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        if (bytes[i] == b' ' || bytes[i] == b'\t') && bytes[i - 1] != b'\\' {
            let mut j = i;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'#' {
                return Some(i);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Split like upstream `split(/\r?\n/)` (keeping a trailing `\r` not before `\n`).
pub(crate) fn js_split_lines(body: &str) -> Vec<String> {
    let pieces: Vec<&str> = body.split('\n').collect();
    let mut lines = Vec::with_capacity(pieces.len());
    for (idx, piece) in pieces.iter().enumerate() {
        if idx + 1 < pieces.len() {
            lines.push(piece.strip_suffix('\r').unwrap_or(piece).to_string());
        } else {
            lines.push(piece.to_string());
        }
    }
    lines
}

pub fn set_frontmatter_name(raw: &str, name: &str) -> Result<String> {
    let offset = frontmatter_offset(raw);
    let tail = &raw[offset..];
    // Match `^(---(\r?\n))([\s\S]*?)(\r?\n---(?:\r?\n|$))`.
    let open_end = if tail.starts_with("---\r\n") {
        Some(5)
    } else if tail.starts_with("---\n") {
        Some(4)
    } else {
        None
    };
    let Some(open_end) = open_end else {
        return Ok(raw.to_string());
    };
    let open_delimiter = &tail[..open_end];
    let eol = if open_delimiter.ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let bytes = tail.as_bytes();
    let mut close: Option<(usize, usize)> = None; // (sep_start, match_end)
    let mut p = open_end;
    while p < bytes.len() {
        if bytes[p] == b'\n' && tail[p + 1..].starts_with("---") {
            let after = p + 1 + 3;
            let match_end = if tail[after..].starts_with("\r\n") {
                Some(after + 2)
            } else if tail[after..].starts_with('\n') {
                Some(after + 1)
            } else if after == tail.len() {
                Some(after)
            } else {
                None
            };
            if let Some(match_end) = match_end {
                let sep_start = if p > open_end && bytes[p - 1] == b'\r' {
                    p - 1
                } else {
                    p
                };
                close = Some((sep_start, match_end));
                break;
            }
        }
        p += 1;
    }
    let Some((sep_start, match_end)) = close else {
        return Ok(raw.to_string());
    };
    let body_end = sep_start;
    let yaml_body = &tail[open_end..body_end];
    let close_delimiter = &tail[sep_start..match_end];
    let new_body = replace_name_value(yaml_body, &yaml_scalar_value(name), eol);
    let mut out = String::with_capacity(raw.len());
    out.push_str(&raw[..offset]);
    out.push_str(open_delimiter);
    out.push_str(&new_body);
    out.push_str(close_delimiter);
    out.push_str(&tail[match_end..]);
    Ok(out)
}
