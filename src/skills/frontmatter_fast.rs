//! Port of `src/skills/frontmatter-fast`.
//! Byte offsets are returned (Rust slicing), where upstream returned string indices.

use serde_json::{Map, Value};

const MAX_FAST_LINE_LENGTH: usize = 8192;
const UNSAFE_KEYS: &[&str] = &["__proto__", "constructor", "prototype"];

/// Byte offset of the opening `---` after BOM/blank lines/HTML comments.
pub fn frontmatter_offset(raw: &str) -> usize {
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0usize;
    if i < chars.len() && chars[i] == '\u{feff}' {
        i = 1;
    }
    while i < chars.len() {
        let ch = chars[i];
        if ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n' {
            i += 1;
            continue;
        }
        if starts_with_at(&chars, i, "<!--") {
            match find_subslice(&chars, i + 4, "-->") {
                Some(end) => {
                    i = end + 3;
                    continue;
                }
                None => return 0,
            }
        }
        break;
    }
    if i == 0 || i > chars.len() {
        return 0;
    }
    if i == chars.len() {
        // Trailing whitespace/comments only; upstream checks the last char consumed.
        if chars[i - 1] == '\n' || chars[i - 1] == '\u{feff}' {
            return byte_offset(raw, i);
        }
        return 0;
    }
    if chars[i - 1] == '\n' || chars[i - 1] == '\u{feff}' {
        byte_offset(raw, i)
    } else {
        0
    }
}

fn starts_with_at(chars: &[char], at: usize, pat: &str) -> bool {
    let pat: Vec<char> = pat.chars().collect();
    chars.len() >= at + pat.len() && chars[at..at + pat.len()] == pat[..]
}

fn find_subslice(chars: &[char], start: usize, pat: &str) -> Option<usize> {
    let pat: Vec<char> = pat.chars().collect();
    if pat.is_empty() || chars.len() < pat.len() {
        return None;
    }
    let mut i = start;
    while i + pat.len() <= chars.len() {
        if chars[i..i + pat.len()] == pat[..] {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn byte_offset(raw: &str, char_idx: usize) -> usize {
    raw.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(raw.len())
}

/// End offset of a closing delimiter whose `---` starts at `at`, matching
/// `---[ \t]*(?:\r?\n|$)`. `None` when other text follows on that line.
pub(crate) fn match_closing_delimiter(s: &str, at: usize) -> Option<usize> {
    let after = s.get(at..)?.strip_prefix("---")?;
    let rest = after.trim_start_matches([' ', '\t']);
    let end = s.len() - rest.len();
    if rest.starts_with("\r\n") {
        Some(end + 2)
    } else if rest.starts_with('\n') {
        Some(end + 1)
    } else if rest.is_empty() {
        Some(end)
    } else {
        None
    }
}

/// End offset of an opening delimiter at the start of `s`, matching
/// `---[ \t]*\r?\n`.
pub(crate) fn match_opening_delimiter(s: &str) -> Option<usize> {
    match_closing_delimiter(s, 0).filter(|end| s[..*end].ends_with('\n'))
}

/// (body_start, body_end, content_start) as byte offsets into `raw`.
pub(crate) fn match_frontmatter_parts(raw: &str) -> Option<(usize, usize, usize)> {
    let offset = frontmatter_offset(raw);
    let s = &raw[offset..];
    let bytes = s.as_bytes();
    let body_start = match_opening_delimiter(s)?;
    // Find the first standalone closing `---` line at or after body_start.
    let mut p = body_start;
    while p < bytes.len() {
        if bytes[p] == b'\n' {
            if let Some(content_start) = match_closing_delimiter(s, p + 1) {
                let mut body_end = p;
                if body_end > body_start && bytes[body_end - 1] == b'\r' {
                    body_end -= 1;
                }
                return Some((
                    offset + body_start,
                    offset + body_end,
                    offset + content_start,
                ));
            }
        }
        p += 1;
    }
    None
}

/// Byte range of the YAML body, if frontmatter matched.
pub fn match_frontmatter(raw: &str) -> Option<(usize, usize)> {
    match_frontmatter_parts(raw).map(|(start, end, _)| (start, end))
}

fn is_ascii_spaces_only(value: &str) -> bool {
    value.bytes().all(|byte| byte == b' ')
}

fn is_simple_key(key: &str) -> bool {
    let mut chars = key.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

/// (key, raw value) where `None` value means the line ended at the colon.
fn parse_simple_key_value(content: &str) -> Option<(String, Option<String>)> {
    let colon = content.find(':')?;
    if colon == 0 {
        return None;
    }
    let key = &content[..colon];
    if !is_simple_key(key) || is_yaml_keyword(key) {
        return None;
    }
    let after = colon + 1;
    if after == content.len() {
        return Some((key.to_string(), None));
    }
    if content.as_bytes()[after] != b' ' {
        return None;
    }
    let mut value_start = after + 1;
    let bytes = content.as_bytes();
    while value_start < content.len() && bytes[value_start] == b' ' {
        value_start += 1;
    }
    Some((key.to_string(), Some(content[value_start..].to_string())))
}

enum Scalar {
    Text(String),
    Bool(bool),
}

fn is_yaml_keyword(val: &str) -> bool {
    matches!(
        val.to_ascii_lowercase().as_str(),
        "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off"
    )
}

fn is_yaml_number_like(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix('+').or_else(|| lower.strip_prefix('-')) {
        r
    } else {
        lower.as_str()
    };
    if rest.starts_with(".inf") || rest.starts_with(".nan") {
        return true;
    }
    let mut chs = rest.chars();
    match chs.next() {
        Some(c) if c.is_ascii_digit() => true,
        Some('.') => matches!(chs.next(), Some(c) if c.is_ascii_digit()),
        _ => false,
    }
}

/// `None` = bail to the full YAML parser.
fn parse_simple_scalar(raw: &str) -> Option<Scalar> {
    // Only ASCII spaces: YAML 1.2 keeps other Unicode whitespace in the value.
    let val = raw.trim_end_matches(' ');
    if val.is_empty() {
        return None;
    }
    let first = val.chars().next()?;
    if first == '"' {
        if val.chars().count() < 2 || !val.ends_with('"') {
            return None;
        }
        let inner = &val[1..val.len() - 1];
        if inner.contains('"') || inner.contains('\\') {
            return None;
        }
        return Some(Scalar::Text(inner.to_string()));
    }
    if first == '\'' {
        if val.chars().count() < 2 || !val.ends_with('\'') {
            return None;
        }
        let inner = &val[1..val.len() - 1];
        if inner.contains('\'') {
            return None;
        }
        return Some(Scalar::Text(inner.to_string()));
    }
    const LEADING: &[char] = &[
        '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@',
        '`',
    ];
    if LEADING.contains(&first)
        || val.contains(": ")
        || val.contains(" #")
        || val.ends_with(':')
        || val == "---"
        || val == "..."
    {
        return None;
    }
    if val == "true" {
        return Some(Scalar::Bool(true));
    }
    if val == "false" {
        return Some(Scalar::Bool(false));
    }
    if is_yaml_keyword(val) || is_yaml_number_like(val) {
        return None;
    }
    Some(Scalar::Text(val.to_string()))
}

fn scalar_value(scalar: Scalar) -> Value {
    match scalar {
        Scalar::Text(t) => Value::String(t),
        Scalar::Bool(b) => Value::Bool(b),
    }
}

/// Split like upstream `split(/\r?\n/)`.
/// Conservative fast-path parser for simple flat (or 1-level nested) YAML.
pub fn try_fast_parse_simple_yaml(body: &str) -> Option<Map<String, Value>> {
    if body.contains('\t') {
        return None;
    }
    let lines = crate::skills::frontmatter::js_split_lines(body);
    let mut result: Map<String, Value> = Map::new();
    let mut current_key: Option<String> = None;
    let mut current_has_keys = false;
    let mut current_indent: i64 = -1;
    for line in &lines {
        if line.encode_utf16().count() > MAX_FAST_LINE_LENGTH
            || line.contains('\r')
            || line.contains('\u{85}')
            || line.contains('\u{2028}')
            || line.contains('\u{2029}')
        {
            return None;
        }
        if is_ascii_spaces_only(line) {
            continue;
        }
        let mut indent = 0usize;
        while indent < line.len() && line.as_bytes()[indent] == b' ' {
            indent += 1;
        }
        let content = &line[indent..];
        if content.starts_with('#') {
            return None;
        }
        if indent == 0 {
            if current_key.is_some() && !current_has_keys {
                return None;
            }
            current_key = None;
            current_has_keys = false;
            current_indent = -1;
            let (key, raw_val) = parse_simple_key_value(content)?;
            if UNSAFE_KEYS.contains(&key.as_str()) || result.contains_key(&key) {
                return None;
            }
            match raw_val {
                None => {
                    result.insert(key.clone(), Value::Object(Map::new()));
                    current_key = Some(key);
                }
                Some(ref v) if is_ascii_spaces_only(v) => {
                    result.insert(key.clone(), Value::Object(Map::new()));
                    current_key = Some(key);
                }
                Some(v) => {
                    let parsed = parse_simple_scalar(&v)?;
                    result.insert(key, scalar_value(parsed));
                }
            }
        } else {
            let cur_key = current_key.clone()?;
            if current_indent == -1 {
                current_indent = indent as i64;
            } else if indent as i64 != current_indent {
                return None;
            }
            let (key, raw_val) = parse_simple_key_value(content)?;
            let raw_val = raw_val?;
            if UNSAFE_KEYS.contains(&key.as_str()) {
                return None;
            }
            let parsed = parse_simple_scalar(&raw_val)?;
            let map = result.get_mut(&cur_key).and_then(|v| v.as_object_mut())?;
            if map.contains_key(&key) {
                return None;
            }
            map.insert(key, scalar_value(parsed));
            current_has_keys = true;
        }
    }
    if current_key.is_some() && !current_has_keys {
        return None;
    }
    Some(result)
}

/// Frontmatter parser avoiding the full YAML parser on the fast path.
pub fn parse_frontmatter_async(
    raw: &str,
) -> crate::diagnostics::Result<crate::skills::frontmatter::ParsedFrontmatter> {
    crate::skills::frontmatter::parse_frontmatter(raw)
}
