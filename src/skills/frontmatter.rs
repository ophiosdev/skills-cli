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

fn yaml_stringify_name(name: &str) -> String {
    if yaml_plain_safe(name) {
        format!("name: {name}")
    } else {
        format!("name: {}", serde_json::to_string(name).unwrap_or_default())
    }
}

fn is_name_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("name") else {
        return false;
    };
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    rest.starts_with(':')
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
    let name_line = yaml_stringify_name(name);
    let mut lines = js_split_lines(yaml_body);
    match lines.iter().position(|l| is_name_line(l)) {
        None => lines.insert(0, name_line),
        Some(idx) => {
            let mut end = idx + 1;
            while end < lines.len() && (lines[end].starts_with(' ') || lines[end].starts_with('\t'))
            {
                end += 1;
            }
            lines.splice(idx..end, [name_line]);
        }
    }
    let mut out = String::with_capacity(raw.len());
    out.push_str(&raw[..offset]);
    out.push_str(open_delimiter);
    out.push_str(&lines.join(eol));
    out.push_str(close_delimiter);
    out.push_str(&tail[match_end..]);
    Ok(out)
}
