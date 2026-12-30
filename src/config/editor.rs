use crate::config::paths::CONFIG_SCHEMA_URL;
use crate::config::schema::{
    parse_well_known_max_index_bytes_value, CONFIG_KEY_PATHS, MAX_SAFE_INTEGER,
    MINIMUM_AGE_EXPECTED,
};
use crate::diagnostics::{Diagnostic, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigScope {
    Local,
    Global,
}

pub fn assert_valid_config_key(key: &str) -> Result<()> {
    if !CONFIG_KEY_PATHS.contains(&key) {
        return Err(Diagnostic::new(
            "SKILLS_CONFIG_UNKNOWN_SET_KEY",
            format!("Unknown config key: {}", key),
        ));
    }
    Ok(())
}

fn invalid_option(key: &str, expected: &str) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_INVALID_OPTION_VALUE",
        format!("{} must be {}", key, expected),
    )
}

fn parse_boolean_value(raw: &str, key: &str) -> Result<bool> {
    let lower = raw.trim().to_lowercase();
    if lower == "true" || lower == "1" || lower == "yes" {
        return Ok(true);
    }
    if lower == "false" || lower == "0" || lower == "no" {
        return Ok(false);
    }
    Err(invalid_option(key, "'true' or 'false'"))
}

fn parse_list_input(raw_values: &[String]) -> Vec<String> {
    let mut items: Vec<String> = Vec::new();
    for part in raw_values {
        for token in part.split(',') {
            let trimmed = token.trim();
            if !trimmed.is_empty() && !items.iter().any(|item| item == trimmed) {
                items.push(trimmed.to_string());
            }
        }
    }
    items
}

pub fn parse_config_set_value(key: &str, raw_values: &[String]) -> Result<Value> {
    if raw_values.is_empty() {
        return Err(Diagnostic::new(
            "SKILLS_OPTION_REQUIRES_VALUE",
            format!("{} requires a value", key),
        ));
    }
    let single = |key: &str| -> Result<String> {
        if raw_values.len() > 1 {
            return Err(invalid_option(key, "a single value"));
        }
        Ok(raw_values[0].clone())
    };

    match key {
        "scope" => {
            let value = single(key)?;
            if value != "project" && value != "global" {
                return Err(invalid_option(key, "'project' or 'global'"));
            }
            Ok(Value::String(value))
        }
        "mode" => {
            let value = single(key)?;
            if value != "auto" && value != "symlink" && value != "copy" {
                return Err(invalid_option(key, "'auto', 'symlink', or 'copy'"));
            }
            Ok(Value::String(value))
        }
        "gitignore" => {
            let value = single(key)?.trim().to_lowercase();
            if value == "auto" || value == "true" {
                Ok(Value::String("auto".to_string()))
            } else if value == "always" {
                Ok(Value::String("always".to_string()))
            } else if value == "false" || value == "never" {
                Ok(Value::Bool(false))
            } else {
                Err(invalid_option(key, "'auto', 'always', true, or false"))
            }
        }
        "duplicates" => {
            let value = single(key)?;
            if value != "first" && value != "error" {
                return Err(invalid_option(key, "'first' or 'error'"));
            }
            Ok(Value::String(value))
        }
        "symlinks" => {
            let value = single(key)?;
            if value != "follow" && value != "reject" {
                return Err(invalid_option(key, "'follow' or 'reject'"));
            }
            Ok(Value::String(value))
        }
        "lockfile" | "fullDepth" | "includeInternal" | "audit" | "audit.enabled"
        | "git.verifiedOnly" => Ok(Value::Bool(parse_boolean_value(&single(key)?, key)?)),
        "audit.exclude" => {
            let items = parse_list_input(raw_values);
            if items.is_empty() {
                return Err(invalid_option(
                    key,
                    "one or more owner/repo or owner/repo@skill entries",
                ));
            }
            Ok(Value::Array(items.into_iter().map(Value::String).collect()))
        }
        "exclude" => {
            let mut items: Vec<String> = Vec::new();
            for raw in raw_values {
                for pattern in crate::skills::discovery::split_exclude_patterns(raw) {
                    if !items.contains(&pattern) {
                        items.push(pattern);
                    }
                }
            }
            if items.is_empty() {
                return Err(invalid_option(
                    key,
                    "one or more skill names or glob patterns",
                ));
            }
            Ok(Value::Array(items.into_iter().map(Value::String).collect()))
        }
        "agents.include" | "agents.exclude" | "agents.default" => {
            let items = parse_list_input(raw_values);
            if items.is_empty() {
                return Err(invalid_option(key, "one or more valid agent IDs"));
            }
            let invalid: Vec<String> = items
                .iter()
                .filter(|id| !crate::agents::definitions::is_valid_agent_id(id))
                .cloned()
                .collect();
            if !invalid.is_empty() {
                return Err(Diagnostic::new(
                    "SKILLS_INVALID_AGENTS",
                    format!("Invalid agents: {}", invalid.join(", ")),
                ));
            }
            Ok(Value::Array(items.into_iter().map(Value::String).collect()))
        }
        "wellKnown.maxIndexSize" => {
            let value = single(key)?.trim().to_string();
            if parse_well_known_max_index_bytes_value(&Value::String(value.clone())).is_none() {
                return Err(invalid_option(
                    key,
                    "a positive byte size up to 64MiB (e.g. 8MiB, 512KiB, or 2097152)",
                ));
            }
            if value.chars().all(|c| c.is_ascii_digit()) && !value.is_empty() {
                match value.parse::<i64>() {
                    Ok(number) => Ok(Value::Number(number.into())),
                    Err(_) => Ok(Value::String(value)),
                }
            } else {
                Ok(Value::String(value))
            }
        }
        "git.minimumAge" => {
            let raw = single(key)?;
            let raw = raw.trim();
            raw.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| raw.parse::<u64>().ok())
                .flatten()
                .filter(|minutes| *minutes <= MAX_SAFE_INTEGER)
                .map(Value::from)
                .ok_or_else(|| invalid_option(key, MINIMUM_AGE_EXPECTED))
        }
        "git.submodules" => {
            let value = single(key)?;
            if value == "same-host" || value == "all" {
                Ok(Value::String(value))
            } else {
                Err(invalid_option(key, "'same-host' or 'all'"))
            }
        }
        _ => Err(invalid_option(key, "a value")),
    }
}

// --- Line-preserving YAML editing -----------------------------------------

#[derive(Debug, Clone)]
struct LineInfo {
    text: String,
    indent: usize,
    is_blank: bool,
    is_comment: bool,
}

fn line_info(text: &str) -> LineInfo {
    let indent = text.len() - text.trim_start_matches(' ').len();
    let trimmed = text.trim_start();
    LineInfo {
        text: text.to_string(),
        indent,
        is_blank: trimmed.is_empty(),
        is_comment: trimmed.starts_with('#'),
    }
}

fn parse_key_line(text: &str) -> Option<(String, String)> {
    // Returns (key, rest_after_colon) for mapping lines, skipping comments,
    // blanks, and sequence items.
    let trimmed = text.trim_start_matches(' ');
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("- ") || trimmed == "-"
    {
        return None;
    }
    // Find colon that separates key (not inside quotes/flow at depth 0).
    let mut in_single = false;
    let mut in_double = false;
    let chars = trimmed.char_indices();
    for (index, ch) in chars {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            ':' if !in_single && !in_double => {
                let after = &trimmed[index + 1..];
                if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
                    let mut key = trimmed[..index].trim().to_string();
                    if (key.starts_with('"') && key.ends_with('"') && key.len() >= 2)
                        || (key.starts_with('\'') && key.ends_with('\'') && key.len() >= 2)
                    {
                        key = key[1..key.len() - 1].to_string();
                    }
                    return Some((key, after.trim_start().to_string()));
                }
            }
            _ => {}
        }
    }
    None
}

fn split_inline_comment(rest: &str) -> (&str, Option<String>) {
    // Comment starts at a '#' preceded by whitespace (or at start).
    let bytes = rest.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    for index in 0..bytes.len() {
        let ch = bytes[index] as char;
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single
                && !in_double
                && (index == 0 || bytes[index - 1] == b' ' || bytes[index - 1] == b'\t') =>
            {
                let comment = rest[index..].trim_end().to_string();
                return (rest[..index].trim_end(), Some(comment));
            }
            _ => {}
        }
    }
    (rest.trim_end(), None)
}

fn block_end(lines: &[LineInfo], start: usize) -> usize {
    let key_indent = lines[start].indent;
    let mut end = start + 1;
    let mut cursor = start + 1;
    while cursor < lines.len() {
        let line = &lines[cursor];
        if line.is_blank {
            // Include blank only if a later line still belongs to the block.
            let mut lookahead = cursor + 1;
            let mut belongs = false;
            while lookahead < lines.len() {
                let next = &lines[lookahead];
                if next.is_blank {
                    lookahead += 1;
                    continue;
                }
                if next.is_comment {
                    // Comment lines do not extend the block by themselves.
                    break;
                }
                belongs = next.indent > key_indent
                    || (next.indent == key_indent
                        && (next.text.trim_start().starts_with("- ")
                            || next.text.trim_start() == "-"));
                break;
            }
            if belongs {
                end = cursor + 1;
                cursor += 1;
                continue;
            }
            break;
        }
        if line.is_comment {
            if line.indent > key_indent {
                end = cursor + 1;
                cursor += 1;
                continue;
            }
            break;
        }
        let trimmed = line.text.trim_start_matches(' ');
        let is_sequence = trimmed.starts_with("- ") || trimmed == "-";
        if line.indent > key_indent || (line.indent == key_indent && is_sequence) {
            end = cursor + 1;
            cursor += 1;
            continue;
        }
        break;
    }
    end
}

fn find_top_key(lines: &[LineInfo], key: &str) -> Option<usize> {
    lines.iter().position(|line| {
        line.indent == 0
            && !line.is_blank
            && !line.is_comment
            && parse_key_line(&line.text)
                .map(|(found, _)| found == key)
                .unwrap_or(false)
    })
}

fn find_child_key(
    lines: &[LineInfo],
    parent: usize,
    parent_end: usize,
    key: &str,
) -> Option<usize> {
    (parent + 1..parent_end).find(|index| {
        !lines[*index].is_blank
            && !lines[*index].is_comment
            && parse_key_line(&lines[*index].text)
                .map(|(found, _)| found == key)
                .unwrap_or(false)
    })
}

fn child_indent(lines: &[LineInfo], parent: usize, parent_end: usize, fallback: usize) -> usize {
    for line in lines
        .iter()
        .skip(parent + 1)
        .take(parent_end.saturating_sub(parent + 1))
    {
        if !line.is_blank && !line.is_comment && parse_key_line(&line.text).is_some() {
            return line.indent;
        }
    }
    fallback
}

fn render_scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => render_yaml_string(text),
        other => serde_yaml::to_string(&serde_yaml::Value::String(other.to_string()))
            .unwrap_or_default()
            .trim()
            .to_string(),
    }
}

fn render_yaml_string(text: &str) -> String {
    let yaml_value = serde_yaml::Value::String(text.to_string());
    let rendered = serde_yaml::to_string(&yaml_value).unwrap_or_default();
    // serde_yaml emits a document; strip a leading "---\n" if present and the
    // trailing newline. Multi-line strings would be quoted by serde_yaml.
    let without_marker = rendered.strip_prefix("---\n").unwrap_or(&rendered);
    without_marker.trim_end_matches('\n').to_string()
}

fn render_value_lines(
    key: &str,
    value: &Value,
    indent: usize,
    inline_comment: Option<&str>,
) -> Vec<String> {
    let pad = " ".repeat(indent);
    let comment_suffix = inline_comment
        .map(|comment| format!(" {}", comment))
        .unwrap_or_default();
    match value {
        Value::Array(items) if !items.is_empty() => {
            let mut out = vec![format!("{}{}:{}", pad, key, comment_suffix)];
            let item_pad = " ".repeat(indent + 2);
            for item in items {
                out.push(format!("{}- {}", item_pad, render_scalar(item)));
            }
            out
        }
        Value::Array(_) => vec![format!("{}{}: []{}", pad, key, comment_suffix)],
        Value::Object(obj) if !obj.is_empty() => {
            let mut out = vec![format!("{}{}:{}", pad, key, comment_suffix)];
            for (sub_key, sub_value) in obj {
                out.extend(render_value_lines(sub_key, sub_value, indent + 2, None));
            }
            out
        }
        Value::Object(_) => vec![format!("{}{}: {{}}{}", pad, key, comment_suffix)],
        scalar => vec![format!(
            "{}{}: {}{}",
            pad,
            key,
            render_scalar(scalar),
            comment_suffix
        )],
    }
}

fn insert_lines(lines: &mut Vec<String>, at: usize, new_lines: Vec<String>) {
    for (offset, line) in new_lines.into_iter().enumerate() {
        lines.insert(at + offset, line);
    }
}

/// The value of a top-level section, checked to be something nested keys can be
/// edited in. An empty section (`agents:`) counts as unset and returns `None`.
fn editable_section(
    lines: &[String],
    section: &str,
    file_path: &Path,
) -> Result<Option<serde_yaml::Value>> {
    let content = crate::config::loader::escape_raw_controls_for_yaml(&lines.join("\n"));
    let document: serde_yaml::Value = serde_yaml::from_str(&content).unwrap_or_default();
    match document.get(section) {
        None | Some(serde_yaml::Value::Null) => Ok(None),
        Some(value @ serde_yaml::Value::Mapping(_)) => Ok(Some(value.clone())),
        // `audit: true` is shorthand for `audit.enabled`.
        Some(value @ serde_yaml::Value::Bool(_)) if section == "audit" => Ok(Some(value.clone())),
        Some(_) => Err(Diagnostic::new(
            "SKILLS_CONFIG_PARSE_ERROR",
            format!(
                "Invalid YAML in {}: \"{}\" must be a YAML mapping (object)",
                file_path.display(),
                section
            ),
        )),
    }
}

/// Rewrite a one-line `section: {a: b}` as an indented block, so the line-based
/// edits below can change one key and keep the others.
fn expand_flow_section(lines: &mut Vec<String>, section: &str, value: &serde_yaml::Value) {
    let infos: Vec<LineInfo> = lines.iter().map(|line| line_info(line)).collect();
    let Some(index) = find_top_key(&infos, section) else {
        return;
    };
    let (_, rest) = parse_key_line(&lines[index]).unwrap_or_default();
    let (scalar_part, comment) = split_inline_comment(&rest);
    let is_empty = value.as_mapping().is_some_and(|map| map.is_empty());
    if !scalar_part.trim().starts_with('{') || is_empty {
        return;
    }
    let end = block_end(&infos, index);
    let json = serde_json::to_value(value).unwrap_or_default();
    let rendered = render_value_lines(section, &json, 0, comment.as_deref());
    lines.splice(index..end, rendered);
}

fn edit_set(lines: &mut Vec<String>, key: &str, value: &Value, file_path: &Path) -> Result<()> {
    let parts: Vec<&str> = key.split('.').collect();
    let section_value = if parts.len() == 2 {
        editable_section(lines, parts[0], file_path)?
    } else {
        None
    };
    if let Some(section_value) = &section_value {
        expand_flow_section(lines, parts[0], section_value);
    }
    let infos: Vec<LineInfo> = lines.iter().map(|line| line_info(line)).collect();

    if parts.len() == 1 {
        let target = parts[0];
        if let Some(index) = find_top_key(&infos, target) {
            let end = block_end(&infos, index);
            let (_, rest) = parse_key_line(&lines[index]).unwrap_or_default();
            let (_, comment) = split_inline_comment(&rest);
            let rendered =
                render_value_lines(target, value, infos[index].indent, comment.as_deref());
            lines.splice(index..end, rendered);
        } else {
            let rendered = render_value_lines(target, value, 0, None);
            append_block(lines, rendered);
        }
        return Ok(());
    }

    // Two-part paths (all valid config keys are at most two deep).
    let parent_key = parts[0];
    let child_key = parts[1];
    if let Some(parent_index) = find_top_key(&infos, parent_key) {
        let parent_end = block_end(&infos, parent_index);
        let (_, rest) = parse_key_line(&lines[parent_index]).unwrap_or_default();
        let (scalar_part, parent_comment) = split_inline_comment(&rest);
        if scalar_part.trim() == "{}" {
            let mut rendered = vec![format!(
                "{}:{}",
                parent_key,
                parent_comment
                    .as_ref()
                    .map(|c| format!(" {}", c))
                    .unwrap_or_default()
            )];
            rendered.extend(render_value_lines(child_key, value, 2, None));
            lines.splice(parent_index..parent_index + 1, rendered);
            return Ok(());
        }
        let parent_is_scalar = !scalar_part.trim().is_empty()
            && !matches!(section_value, Some(serde_yaml::Value::Mapping(_)));
        if parent_is_scalar {
            // `audit: <bool>` expands to a map that keeps `enabled`; the only
            // other scalar that gets here is an explicit null (`agents: ~`).
            let mut rendered = vec![format!(
                "{}:{}",
                parent_key,
                parent_comment
                    .as_ref()
                    .map(|c| format!(" {}", c))
                    .unwrap_or_default()
            )];
            if parent_key == "audit" {
                if let Ok(enabled) = scalar_part.trim().parse::<bool>() {
                    rendered.extend(render_value_lines(
                        "enabled",
                        &Value::Bool(enabled),
                        2,
                        None,
                    ));
                }
            }
            rendered.extend(render_value_lines(child_key, value, 2, None));
            lines.splice(parent_index..parent_index + 1, rendered);
            return Ok(());
        }
        if let Some(child_index) = find_child_key(&infos, parent_index, parent_end, child_key) {
            let child_end = block_end(&infos, child_index);
            let (_, child_rest) = parse_key_line(&lines[child_index]).unwrap_or_default();
            let (_, comment) = split_inline_comment(&child_rest);
            let rendered = render_value_lines(
                child_key,
                value,
                infos[child_index].indent,
                comment.as_deref(),
            );
            lines.splice(child_index..child_end, rendered);
        } else {
            let indent = child_indent(
                &infos,
                parent_index,
                parent_end,
                infos[parent_index].indent + 2,
            );
            // Insert after the last content line of the parent block.
            let mut insert_at = parent_end;
            while insert_at > parent_index + 1 {
                let previous = &infos[insert_at - 1];
                if !previous.is_blank && !previous.is_comment {
                    break;
                }
                insert_at -= 1;
            }
            let rendered = render_value_lines(child_key, value, indent, None);
            insert_lines(lines, insert_at, rendered);
        }
    } else {
        let mut rendered = vec![format!("{}:", parent_key)];
        rendered.extend(render_value_lines(child_key, value, 2, None));
        append_block(lines, rendered);
    }
    Ok(())
}

fn append_block(lines: &mut Vec<String>, rendered: Vec<String>) {
    // Drop trailing blank lines, append, so content ends with a newline when
    // joined (serialize adds the final newline).
    while lines
        .last()
        .map(|line| line.trim().is_empty())
        .unwrap_or(false)
    {
        lines.pop();
    }
    lines.extend(rendered);
}

fn edit_unset(lines: &mut Vec<String>, key: &str, file_path: &Path) -> Result<bool> {
    let parts: Vec<&str> = key.split('.').collect();
    let mut section_is_map = false;
    if parts.len() == 2 {
        let Some(section_value) = editable_section(lines, parts[0], file_path)? else {
            return Ok(false);
        };
        section_is_map = section_value.is_mapping();
        if section_is_map && section_value.get(parts[1]).is_none() {
            return Ok(false);
        }
        expand_flow_section(lines, parts[0], &section_value);
    }
    let infos: Vec<LineInfo> = lines.iter().map(|line| line_info(line)).collect();

    if parts.len() == 1 {
        let Some(index) = find_top_key(&infos, parts[0]) else {
            return Ok(false);
        };
        let end = block_end(&infos, index);
        lines.drain(index..end);
        return Ok(true);
    }

    let parent_key = parts[0];
    let child_key = parts[1];
    let Some(parent_index) = find_top_key(&infos, parent_key) else {
        return Ok(false);
    };
    let parent_end = block_end(&infos, parent_index);
    let (_, rest) = parse_key_line(&lines[parent_index]).unwrap_or_default();
    let (scalar_part, _) = split_inline_comment(&rest);
    if !section_is_map && !scalar_part.trim().is_empty() {
        // Scalar parent (e.g. `audit: false`).
        if parent_key == "audit" && child_key == "enabled" {
            lines.drain(parent_index..parent_end);
            return Ok(true);
        }
        return Ok(false);
    }
    let Some(child_index) = find_child_key(&infos, parent_index, parent_end, child_key) else {
        return Ok(false);
    };
    let child_end = block_end(&infos, child_index);
    lines.drain(child_index..child_end);

    // Prune the parent if it became an empty map.
    let infos_after: Vec<LineInfo> = lines.iter().map(|line| line_info(line)).collect();
    if let Some(new_parent_index) = find_top_key(&infos_after, parent_key) {
        let new_parent_end = block_end(&infos_after, new_parent_index);
        let has_content = (new_parent_index + 1..new_parent_end)
            .any(|index| !infos_after[index].is_blank && !infos_after[index].is_comment);
        if !has_content {
            lines.drain(new_parent_index..new_parent_end);
        }
    }
    Ok(true)
}

fn load_document_lines(file_path: &Path) -> Result<Vec<String>> {
    if !file_path.exists() {
        return Ok(vec![
            format!("# yaml-language-server: $schema={}", CONFIG_SCHEMA_URL),
            "{}".to_string(),
        ]);
    }
    let content = std::fs::read_to_string(file_path)
        .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
    // Validate syntax / root shape with serde_yaml.
    let parse_content = crate::config::loader::escape_raw_controls_for_yaml(&content);
    let parsed: std::result::Result<serde_yaml::Value, _> = serde_yaml::from_str(&parse_content);
    match parsed {
        Ok(serde_yaml::Value::Mapping(_)) => {}
        Ok(serde_yaml::Value::Null) => {
            // Empty document: upstream replaces null contents with an empty map.
            let mut lines: Vec<String> = content.lines().map(|line| line.to_string()).collect();
            if lines.is_empty() {
                lines.push("{}".to_string());
            }
            return Ok(lines);
        }
        Ok(_) => {
            return Err(Diagnostic::new(
                "SKILLS_CONFIG_PARSE_ERROR",
                format!(
                    "Invalid YAML in {}: config root must be a YAML mapping (object)",
                    file_path.display()
                ),
            ));
        }
        Err(error) => {
            let (line, col, detail) =
                crate::config::loader::describe_yaml_error(&parse_content, &error);
            let location = match (line, col) {
                (Some(line), Some(col)) => format!(":{}:{}", line, col),
                (Some(line), None) => format!(":{}", line),
                _ => String::new(),
            };
            return Err(Diagnostic::new(
                "SKILLS_CONFIG_PARSE_ERROR",
                format!(
                    "Invalid YAML in {}{}: {}",
                    file_path.display(),
                    location,
                    detail.trim()
                ),
            ));
        }
    }
    Ok(content.lines().map(|line| line.to_string()).collect())
}

fn serialize_lines(lines: &[String]) -> String {
    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn resolve_safe_write_target(file_path: &Path, scope: ConfigScope) -> Result<PathBuf> {
    if !file_path.exists() {
        return Ok(file_path.to_path_buf());
    }
    let target = std::fs::canonicalize(file_path).unwrap_or_else(|_| file_path.to_path_buf());
    if scope == ConfigScope::Local {
        let parent = file_path.parent().unwrap_or_else(|| Path::new("."));
        let base_dir = std::fs::canonicalize(parent).unwrap_or_else(|_| {
            crate::utils::paths::resolve_path(&std::env::current_dir().unwrap_or_default(), parent)
        });
        if !crate::utils::paths::normalize_path(&target)
            .starts_with(crate::utils::paths::normalize_path(&base_dir))
            && target != base_dir
        {
            return Err(Diagnostic::new(
                "SKILLS_CONFIG_PARSE_ERROR",
                format!(
                    "Invalid YAML in {}: local config symlink points outside the project directory",
                    file_path.display()
                ),
            ));
        }
    }
    Ok(target)
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn random_hex(bytes: usize) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let counter = TEMP_COUNTER.fetch_add(0x2545_F491_4F6C_DD1D, Ordering::Relaxed);
    let mixed = nanos ^ counter.rotate_left(17) ^ ((std::process::id() as u64) << 20);
    let mut out = String::new();
    for shift in (0..bytes * 2).rev() {
        let nibble = ((mixed >> (shift * 4)) & 0xF) as u32;
        out.push(char::from_digit(nibble, 16).unwrap_or('0'));
    }
    out
}

fn config_lock_busy(path: &Path) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_CONFIG_LOCK_BUSY",
        format!(
            "Timed out waiting for {}: another skills process is updating the config file. If none is running, delete the file, then retry.",
            path.display()
        ),
    )
}

fn with_config_lock<T>(
    file_path: &Path,
    scope: ConfigScope,
    f: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    let target = resolve_safe_write_target(file_path, scope)?;
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
        }
    }
    crate::lock::file::with_file_lock_as(&target, config_lock_busy, || f(&target))
}

fn atomic_write_target(target: &Path, content: &str) -> Result<()> {
    let parent = target
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let temp_path = parent.join(format!(
        ".skills-config-{}-{}.tmp",
        std::process::id(),
        random_hex(8)
    ));
    let write = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp_path)?;
        use std::io::Write;
        file.write_all(content.as_bytes())?;
        drop(file);
        std::fs::rename(&temp_path, target)
    })();
    if let Err(error) = write {
        // Best-effort temp cleanup; the original write error is returned.
        let _ = std::fs::remove_file(&temp_path);
        return Err(Diagnostic::new("SKILLS_IO_ERROR", error.to_string()));
    }
    Ok(())
}

pub fn set_config_value(
    file_path: &Path,
    key: &str,
    raw_values: &[String],
    scope: ConfigScope,
) -> Result<()> {
    assert_valid_config_key(key)?;
    if scope == ConfigScope::Local && crate::config::schema::is_global_only_key_path(key) {
        return Err(Diagnostic::new(
            "SKILLS_CONFIG_KEY_GLOBAL_ONLY",
            format!("\"{}\" can only be set in global config", key),
        ));
    }
    let parsed_value = parse_config_set_value(key, raw_values)?;
    with_config_lock(file_path, scope, |target| {
        let mut lines = load_document_lines(target)?;
        // A fresh "{}" placeholder line (missing/empty file) is replaced by
        // the first real key rather than kept.
        if lines.iter().any(|line| line.trim() == "{}") && lines.len() <= 2 {
            lines.retain(|line| line.trim() != "{}");
        }
        edit_set(&mut lines, key, &parsed_value, target)?;
        atomic_write_target(target, &serialize_lines(&lines))
    })
}

pub fn unset_config_value(file_path: &Path, key: &str, scope: ConfigScope) -> Result<()> {
    assert_valid_config_key(key)?;
    if !file_path.exists() {
        return Ok(());
    }
    with_config_lock(file_path, scope, |target| {
        if !target.exists() {
            return Ok(());
        }
        let mut lines = load_document_lines(target)?;
        if lines.iter().all(|line| line.trim() == "{}") {
            return Ok(());
        }
        if edit_unset(&mut lines, key, target)? {
            if lines.is_empty() {
                lines.push("{}".to_string());
            }
            atomic_write_target(target, &serialize_lines(&lines))?;
        }
        Ok(())
    })
}

pub fn build_starter_config_template(scope: ConfigScope) -> String {
    if scope == ConfigScope::Global {
        return [
            format!("# yaml-language-server: $schema={}", CONFIG_SCHEMA_URL),
            "# Global skills CLI configuration".to_string(),
            "# Project settings take precedence for each key.".to_string(),
            "# Only the global config can set scope, telemetry, audit and git.".to_string(),
            "".to_string(),
            "# Default scope for commands: project | global".to_string(),
            "# scope: global".to_string(),
            "".to_string(),
            "# Install method: auto | symlink | copy".to_string(),
            "# mode: auto".to_string(),
            "".to_string(),
            "# Manage .gitignore entries for project skills: auto | always | false".to_string(),
            "# gitignore: auto".to_string(),
            "".to_string(),
            "# Security audit checks: true | false | { enabled, exclude }".to_string(),
            "# audit:".to_string(),
            "#   enabled: true".to_string(),
            "#   exclude:".to_string(),
            "#     - owner/repo".to_string(),
            "".to_string(),
            "# Skill names or glob patterns to skip when installing".to_string(),
            "# exclude: []".to_string(),
            "".to_string(),
            "# Git clone settings".to_string(),
            "# git:".to_string(),
            "#   submodules: same-host   # same-host | all".to_string(),
            "#   minimumAge: 0           # minutes, enables verification when positive".to_string(),
            "#   verifiedOnly: true      # require GitHub-verified commits".to_string(),
            "".to_string(),
            "# Target agent rules".to_string(),
            "# agents:".to_string(),
            "#   include: [claude-code, codex]".to_string(),
            "#   exclude: []".to_string(),
            "#   default: [claude-code]".to_string(),
            "".to_string(),
            "# Well-known discovery endpoints (default: 1MiB, max: 64MiB)".to_string(),
            "# wellKnown:".to_string(),
            "#   maxIndexSize: 1MiB".to_string(),
            "".to_string(),
        ]
        .join("\n");
    }

    [
        format!("# yaml-language-server: $schema={}", CONFIG_SCHEMA_URL),
        "# Project skills CLI configuration".to_string(),
        "# Set scope, telemetry, audit and git in the global config only.".to_string(),
        "".to_string(),
        "# Install method: auto | symlink | copy".to_string(),
        "# mode: auto".to_string(),
        "".to_string(),
        "# Update skills-lock.json on install/remove: true | false".to_string(),
        "# lockfile: true".to_string(),
        "".to_string(),
        "# Manage .gitignore entries for project skills: auto | always | false".to_string(),
        "# gitignore: auto".to_string(),
        "".to_string(),
        "# Strictness & discovery".to_string(),
        "# fullDepth: false".to_string(),
        "# includeInternal: false".to_string(),
        "# exclude: []".to_string(),
        "# duplicates: first   # first | error".to_string(),
        "# symlinks: follow    # follow | reject".to_string(),
        "".to_string(),
        "# Target agent rules".to_string(),
        "# agents:".to_string(),
        "#   include: [claude-code, codex]".to_string(),
        "#   exclude: []".to_string(),
        "#   default: [claude-code]".to_string(),
        "".to_string(),
        "# Well-known discovery endpoints (default: 1MiB, max: 64MiB)".to_string(),
        "# wellKnown:".to_string(),
        "#   maxIndexSize: 1MiB".to_string(),
        "".to_string(),
    ]
    .join("\n")
}

pub fn init_config_file(file_path: &Path, scope: ConfigScope, force: bool) -> Result<()> {
    if file_path.exists() && !force {
        return Err(Diagnostic::new(
            "SKILLS_CONFIG_FILE_EXISTS",
            format!("Config file already exists: {}", file_path.display()),
        ));
    }
    with_config_lock(file_path, scope, |target| {
        if target.exists() && !force {
            return Err(Diagnostic::new(
                "SKILLS_CONFIG_FILE_EXISTS",
                format!("Config file already exists: {}", file_path.display()),
            ));
        }
        atomic_write_target(target, &build_starter_config_template(scope))
    })
}
