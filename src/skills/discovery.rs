//! Port of `src/skills/discovery`.
use crate::diagnostics::{Diagnostic, Result};
use crate::skills::frontmatter_fast::parse_frontmatter_async;
use crate::skills::plugin_manifest::{
    append_plugin_name, get_plugin_groupings, get_plugin_skill_paths,
};
use crate::skills::sanitize::{sanitize_metadata, strip_terminal_escapes};
use crate::skills::{lexical_join, normalize_joined};
use crate::types::Skill;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const CONTAINER_SKIP_DIRS: &[&str] = &["node_modules", ".git", "__pycache__"];
const SKIP_DIRS: &[&str] = &["node_modules", ".git", "__pycache__", "dist", "build"];
const STANDARD_SKILL_DIRS: &[&str] = &[
    "skills",
    "skills/.curated",
    "skills/.experimental",
    "skills/.system",
];
const DEFAULT_CONTAINER_DEPTH: usize = 3;
const FALLBACK_MAX_DEPTH: usize = 5;

fn agent_project_skill_dirs() -> Vec<String> {
    let mut set: HashSet<String> = HashSet::new();
    for d in crate::agents::definitions::AGENT_PROJECT_SKILL_DIRS {
        if *d != "skills" {
            set.insert(d.to_string());
        }
    }
    let mut list: Vec<String> = set.into_iter().collect();
    list.sort();
    list
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiscoverSkillsOptions {
    pub include_internal: bool,
    pub full_depth: bool,
    pub include_duplicate_names: bool,
    pub known_skill_dirs: Vec<String>,
    pub skip_full_search: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseSkillMdOptions {
    pub include_internal: bool,
    pub silent_missing: bool,
}

pub fn should_install_internal_skills() -> bool {
    match std::env::var("INSTALL_INTERNAL_SKILLS") {
        Ok(v) => v == "1" || v == "true",
        Err(_) => false,
    }
}

pub fn is_internal_skill(metadata: &Value) -> bool {
    metadata_is_internal(metadata.as_object())
}

fn metadata_is_internal(obj: Option<&serde_json::Map<String, Value>>) -> bool {
    match obj.and_then(|obj| obj.get("internal")) {
        Some(Value::Bool(true)) => true,
        Some(Value::String(s)) => s == "true" || s == "1",
        _ => false,
    }
}

// ---- path helpers (Upstream `path` semantics on POSIX) ----

fn resolve_path(path: &Path) -> PathBuf {
    crate::utils::paths::normalize_path(path)
}

fn relative_path(base: &Path, target: &Path) -> String {
    let from = resolve_path(base);
    let to = resolve_path(target);
    let from_parts: Vec<String> = from
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let to_parts: Vec<String> = to
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut out: Vec<String> = Vec::new();
    for _ in common..from_parts.len() {
        out.push("..".to_string());
    }
    out.extend(to_parts[common..].iter().cloned());
    out.join("/")
}

fn normalize_skill_name(name: &str) -> String {
    let lowered = name.to_lowercase();
    let mut out = String::with_capacity(lowered.len());
    let mut in_run = false;
    for c in lowered.chars() {
        if c.is_whitespace() || c == '_' {
            if !in_run {
                out.push('-');
                in_run = true;
            }
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

fn normalize_relative_path(rel: &str) -> String {
    let mut out = String::with_capacity(rel.len());
    let mut prev_slash = false;
    for c in rel.chars() {
        let c = if c == std::path::MAIN_SEPARATOR {
            '/'
        } else {
            c
        };
        if c == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(c);
    }
    out
}

fn path_basename(path: &str) -> String {
    match Path::new(path).file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => String::new(),
    }
}

fn path_dirname(path: &str) -> String {
    match Path::new(path).parent() {
        Some(p) => {
            let s = p.to_string_lossy().into_owned();
            if s.is_empty() {
                ".".to_string()
            } else {
                s
            }
        }
        None => ".".to_string(),
    }
}

pub fn is_subpath_safe(base_path: &Path, subpath: &str) -> bool {
    #[cfg(windows)]
    if Path::new(subpath).components().any(|part| {
        matches!(
            part,
            std::path::Component::Prefix(_) | std::path::Component::RootDir
        )
    }) {
        return false;
    }
    let normalized_base = resolve_path(base_path);
    let target = lexical_join(base_path, &[subpath]);
    let normalized_target = resolve_path(&target);
    normalized_target == normalized_base || normalized_target.starts_with(&normalized_base)
}

// ---- directory entries ----

#[derive(Clone)]
struct EntryInfo {
    name: String,
    is_dir: bool,
    is_symlink: bool,
    is_file: bool,
}

fn read_entries(dir: &Path) -> Option<Vec<EntryInfo>> {
    let read = std::fs::read_dir(dir).ok()?;
    let mut entries = Vec::new();
    for entry in read.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        entries.push(EntryInfo {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir: ft.is_dir(),
            is_symlink: ft.is_symlink(),
            is_file: ft.is_file(),
        });
    }
    Some(entries)
}

fn find_skill_md_in_entries(dir: &Path, entries: &[EntryInfo]) -> Option<PathBuf> {
    let mut fallback: Option<String> = None;
    for entry in entries {
        if entry.name.to_lowercase() != "skill.md" {
            continue;
        }
        let full = dir.join(&entry.name);
        let is_file = entry.is_file
            || (entry.is_symlink
                && std::fs::metadata(&full)
                    .map(|m| m.is_file())
                    .unwrap_or(false));
        if !is_file {
            continue;
        }
        if entry.name == "SKILL.md" {
            return Some(full);
        }
        if fallback
            .as_deref()
            .is_none_or(|fb| entry.name.as_str() < fb)
        {
            fallback = Some(entry.name.clone());
        }
    }
    fallback.map(|name| dir.join(name))
}

/// Locate the SKILL.md entrypoint in `dir` case-insensitively, preferring `SKILL.md`.
pub fn find_skill_md_file(dir: &Path) -> Option<PathBuf> {
    let entries = read_entries(dir)?;
    find_skill_md_in_entries(dir, &entries)
}

pub fn has_skill_md(dir: &Path) -> bool {
    find_skill_md_file(dir).is_some()
}

pub fn get_skill_display_name(skill: &Skill) -> String {
    if !skill.name.is_empty() {
        skill.name.clone()
    } else {
        path_basename(&skill.path)
    }
}

pub fn is_skill_glob(query: &str) -> bool {
    if query
        .chars()
        .any(|c| matches!(c, '*' | '?' | '[' | ']' | '{' | '}'))
    {
        return true;
    }
    let chars: Vec<char> = query.chars().collect();
    chars
        .windows(2)
        .any(|w| matches!(w[0], '!' | '+' | '@') && w[1] == '(')
}

fn warn_skipped(skill_md_path: &str, reason: &str) {
    let diag = Diagnostic::new(
        "SKILLS_SKILL_SKIPPED",
        format!(
            "⚠ Skipped {} — {}",
            sanitize_metadata(skill_md_path),
            strip_terminal_escapes(reason)
        ),
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::diagnostics::warn(&diag)
    }));
    if result.is_err() {
        eprintln!("{}", diag.message);
    }
}

fn js_truthy_missing(value: Option<&Value>) -> bool {
    match value {
        None => true,
        Some(Value::Null) => true,
        Some(Value::Bool(b)) => !b,
        Some(Value::Number(n)) => n.as_i64().map(|i| i == 0).unwrap_or_else(|| {
            n.as_u64()
                .map(|u| u == 0)
                .unwrap_or_else(|| n.as_f64().map(|f| f == 0.0).unwrap_or(false))
        }),
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    }
}

fn js_typeof(value: Option<&Value>) -> &'static str {
    match value {
        None | Some(Value::Null) => {
            if matches!(value, Some(Value::Null)) {
                "object"
            } else {
                "undefined"
            }
        }
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) | Some(Value::Object(_)) => "object",
    }
}

pub fn parse_skill_md(
    skill_md_path: &Path,
    options: &ParseSkillMdOptions,
) -> Result<Option<Skill>> {
    let path_str = skill_md_path.to_string_lossy().into_owned();
    let content = match std::fs::read_to_string(skill_md_path) {
        Ok(c) => c,
        Err(e) => {
            if options.silent_missing
                && matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                )
            {
                return Ok(None);
            }
            warn_skipped(&path_str, &format!("failed to read file: {e}"));
            return Ok(None);
        }
    };
    let parsed = match parse_frontmatter_async(&content) {
        Ok(p) => p,
        Err(e) => {
            warn_skipped(&path_str, &format!("YAML parse error: {}", e.message));
            return Ok(None);
        }
    };
    let data = &parsed.data;
    let mut missing: Vec<&str> = Vec::new();
    for field in ["name", "description"] {
        if js_truthy_missing(data.get(field)) {
            missing.push(field);
        }
    }
    if !missing.is_empty() {
        warn_skipped(
            &path_str,
            &format!(
                "missing required frontmatter field(s): {}",
                missing.join(", ")
            ),
        );
        return Ok(None);
    }
    let name_value = data.get("name");
    let desc_value = data.get("description");
    let (Some(name_raw), Some(desc_raw)) = (
        name_value.and_then(|v| v.as_str()),
        desc_value.and_then(|v| v.as_str()),
    ) else {
        warn_skipped(
            &path_str,
            &format!(
                "frontmatter \"name\" and \"description\" must be strings (got {} and {})",
                js_typeof(name_value),
                js_typeof(desc_value)
            ),
        );
        return Ok(None);
    };
    let name = sanitize_metadata(name_raw);
    let description = sanitize_metadata(desc_raw);
    let mut empty_fields: Vec<&str> = Vec::new();
    if name.is_empty() {
        empty_fields.push("name");
    }
    if description.is_empty() {
        empty_fields.push("description");
    }
    if !empty_fields.is_empty() {
        warn_skipped(
            &path_str,
            &format!(
                "empty required frontmatter field(s): {}",
                empty_fields.join(", ")
            ),
        );
        return Ok(None);
    }
    let metadata = data.get("metadata").and_then(|v| v.as_object().cloned());
    if metadata_is_internal(metadata.as_ref())
        && !should_install_internal_skills()
        && !options.include_internal
    {
        return Ok(None);
    }
    let skill_md_file_name = path_basename(&path_str);
    Ok(Some(Skill {
        name,
        description,
        path: path_dirname(&path_str),
        raw_content: Some(content),
        plugin_name: None,
        plugin_names: Vec::new(),
        metadata,
        renamed_from: None,
        skill_md_file: if skill_md_file_name != "SKILL.md" {
            Some(skill_md_file_name)
        } else {
            None
        },
    }))
}

// ---- glob matching (Upstream `posix.matchesGlob` semantics) ----

fn find_character_class_end(chars: &[char], start: usize) -> Option<usize> {
    let negated = matches!(chars.get(start + 1), Some('!') | Some('^'));
    let first_member = start + if negated { 2 } else { 1 };
    let mut i = first_member;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        } else if chars[i] == '[' && chars.get(i + 1) == Some(&':') {
            // POSIX class [:name:]
            let inner_start = i + 2;
            let mut close: Option<usize> = None;
            let mut j = inner_start;
            while j + 1 < chars.len() {
                if chars[j] == ':' && chars[j + 1] == ']' {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close) = close {
                let name: String = chars[inner_start..close].iter().collect();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic()) {
                    i = close + 2;
                    continue;
                }
            }
            i += 1;
            continue;
        } else if chars[i] == ']' && i > first_member {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn posix_class_matches(name: &str, c: char) -> bool {
    match name.to_ascii_lowercase().as_str() {
        "alpha" => c.is_alphabetic(),
        "digit" => c.is_numeric(),
        "alnum" => c.is_alphanumeric(),
        "space" => c.is_whitespace(),
        "upper" => c.is_uppercase(),
        "lower" => c.is_lowercase(),
        "blank" => c == ' ' || c == '\t',
        "cntrl" => c.is_control(),
        "graph" => !c.is_whitespace() && !c.is_control(),
        "print" => !c.is_control(),
        "punct" => c.is_ascii_punctuation(),
        "xdigit" => c.is_ascii_hexdigit(),
        "word" => c.is_alphanumeric() || c == '_',
        _ => false,
    }
}

fn class_matches(chars: &[char], start: usize, end: usize, c: char) -> bool {
    let mut i = start + 1;
    let mut negated = false;
    if matches!(chars.get(i), Some('!') | Some('^')) {
        negated = true;
        i += 1;
    }
    let mut matched = false;
    while i < end {
        // POSIX class
        if chars[i] == '[' && chars.get(i + 1) == Some(&':') {
            let inner_start = i + 2;
            let mut close: Option<usize> = None;
            let mut j = inner_start;
            while j + 1 < end {
                if chars[j] == ':' && chars[j + 1] == ']' {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close) = close {
                let name: String = chars[inner_start..close].iter().collect();
                if posix_class_matches(&name, c) {
                    matched = true;
                }
                i = close + 2;
                continue;
            }
        }
        let lo = if chars[i] == '\\' && i + 1 < end {
            let v = chars[i + 1];
            i += 2;
            v
        } else {
            let v = chars[i];
            i += 1;
            v
        };
        // Range?
        if i < end && chars[i] == '-' && i + 1 < end {
            let hi_raw = i + 1;
            let (hi, next_i) = if chars[hi_raw] == '\\' && hi_raw + 1 < end {
                (chars[hi_raw + 1], hi_raw + 2)
            } else {
                (chars[hi_raw], hi_raw + 1)
            };
            if lo <= c && c <= hi {
                matched = true;
            }
            i = next_i;
        } else if c == lo {
            matched = true;
        }
    }
    matched != negated
}

fn parse_extglob(pattern: &[char], open: usize) -> Option<(Vec<Vec<char>>, usize)> {
    // pattern[open] == '('; find matching ')'.
    let mut depth = 0usize;
    let mut i = open;
    let mut close: Option<usize> = None;
    while i < pattern.len() {
        match pattern[i] {
            '\\' => i += 1,
            '[' => {
                if let Some(end) = find_character_class_end(pattern, i) {
                    i = end;
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let close = close?;
    // Split inner on top-level '|'.
    let mut alts: Vec<Vec<char>> = Vec::new();
    let mut cur: Vec<char> = Vec::new();
    let mut depth = 0usize;
    let mut j = open + 1;
    while j < close {
        let c = pattern[j];
        if c == '\\' && j + 1 < close {
            cur.push(c);
            cur.push(pattern[j + 1]);
            j += 2;
            continue;
        }
        if c == '[' {
            if let Some(end) = find_character_class_end(pattern, j) {
                let stop = (end + 1).min(close);
                cur.extend_from_slice(&pattern[j..stop]);
                j = stop;
                continue;
            }
        }
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            '|' if depth == 0 => {
                alts.push(std::mem::take(&mut cur));
                j += 1;
                continue;
            }
            _ => {}
        }
        cur.push(c);
        j += 1;
    }
    alts.push(cur);
    Some((alts, close + 1))
}

fn alt_full_match(alt: &[char], text: &[char]) -> bool {
    let mut memo: HashSet<(usize, usize)> = HashSet::new();
    glob_match_here(alt, 0, text, 0, &mut memo)
}

fn extglob_consume_one(
    alts: &[Vec<char>],
    after: usize,
    pattern: &[char],
    text: &[char],
    ti: usize,
    memo: &mut HashSet<(usize, usize)>,
    allow_empty: bool,
) -> bool {
    let start = if allow_empty { ti } else { ti + 1 };
    let mut tj = start;
    while tj <= text.len() {
        if alts.iter().any(|alt| alt_full_match(alt, &text[ti..tj]))
            && glob_match_here(pattern, after, text, tj, memo)
        {
            return true;
        }
        tj += 1;
    }
    false
}

fn extglob_repeat(
    alts: &[Vec<char>],
    after: usize,
    pattern: &[char],
    text: &[char],
    ti: usize,
    memo: &mut HashSet<(usize, usize)>,
    visited: &mut HashSet<usize>,
) -> bool {
    if glob_match_here(pattern, after, text, ti, memo) {
        return true;
    }
    if !visited.insert(ti) {
        return false;
    }
    let mut tj = ti + 1;
    while tj <= text.len() {
        if alts.iter().any(|alt| alt_full_match(alt, &text[ti..tj]))
            && extglob_repeat(alts, after, pattern, text, tj, memo, visited)
        {
            return true;
        }
        tj += 1;
    }
    false
}

fn glob_match_here(
    pattern: &[char],
    pi: usize,
    text: &[char],
    ti: usize,
    memo: &mut HashSet<(usize, usize)>,
) -> bool {
    if memo.contains(&(pi, ti)) {
        return false;
    }
    let result = glob_match_inner(pattern, pi, text, ti, memo);
    if !result {
        memo.insert((pi, ti));
    }
    result
}

fn glob_match_inner(
    pattern: &[char],
    pi: usize,
    text: &[char],
    ti: usize,
    memo: &mut HashSet<(usize, usize)>,
) -> bool {
    if pi >= pattern.len() {
        return ti == text.len();
    }
    let c = pattern[pi];
    // Extglob forms ?(...) *(...) +(...) @(...) !(...)
    if matches!(c, '?' | '*' | '+' | '@' | '!') && pattern.get(pi + 1) == Some(&'(') {
        if let Some((alts, after)) = parse_extglob(pattern, pi + 1) {
            return match c {
                '@' => extglob_consume_one(&alts, after, pattern, text, ti, memo, true),
                '?' => {
                    glob_match_here(pattern, after, text, ti, memo)
                        || extglob_consume_one(&alts, after, pattern, text, ti, memo, true)
                }
                '*' => {
                    let mut visited = HashSet::new();
                    extglob_repeat(&alts, after, pattern, text, ti, memo, &mut visited)
                }
                '+' => {
                    // One occurrence (possibly empty) then zero-or-more.
                    let mut tj = ti;
                    let mut found = false;
                    while tj <= text.len() && !found {
                        if alts.iter().any(|alt| alt_full_match(alt, &text[ti..tj])) {
                            let mut visited = HashSet::new();
                            if extglob_repeat(&alts, after, pattern, text, tj, memo, &mut visited) {
                                found = true;
                            }
                        }
                        tj += 1;
                    }
                    found
                }
                '!' => {
                    let mut tj = ti;
                    let mut found = false;
                    while tj <= text.len() && !found {
                        if tj > ti && text[tj - 1] == '/' {
                            break;
                        }
                        let segment = &text[ti..tj];
                        if !alts.iter().any(|alt| alt_full_match(alt, segment))
                            && glob_match_here(pattern, after, text, tj, memo)
                        {
                            found = true;
                        }
                        tj += 1;
                    }
                    found
                }
                _ => unreachable!(),
            };
        }
    }
    match c {
        '*' => {
            let mut j = pi;
            while j < pattern.len() && pattern[j] == '*' {
                j += 1;
            }
            let star_count = j - pi;
            if star_count >= 2 {
                if pattern.get(j) == Some(&'/') {
                    // `**/` matches zero or more path segments.
                    if glob_match_here(pattern, j + 1, text, ti, memo) {
                        return true;
                    }
                    let mut tj = ti;
                    while tj < text.len() {
                        if text[tj] == '/' && glob_match_here(pattern, j + 1, text, tj + 1, memo) {
                            return true;
                        }
                        tj += 1;
                    }
                    false
                } else {
                    let mut tj = ti;
                    loop {
                        if glob_match_here(pattern, j, text, tj, memo) {
                            return true;
                        }
                        if tj >= text.len() {
                            return false;
                        }
                        tj += 1;
                    }
                }
            } else {
                let mut tj = ti;
                loop {
                    if glob_match_here(pattern, pi + 1, text, tj, memo) {
                        return true;
                    }
                    if tj >= text.len() || text[tj] == '/' {
                        return false;
                    }
                    tj += 1;
                }
            }
        }
        '?' => {
            ti < text.len()
                && text[ti] != '/'
                && glob_match_here(pattern, pi + 1, text, ti + 1, memo)
        }
        '[' => match find_character_class_end(pattern, pi) {
            Some(end) => {
                ti < text.len()
                    && text[ti] != '/'
                    && class_matches(pattern, pi, end, text[ti])
                    && glob_match_here(pattern, end + 1, text, ti + 1, memo)
            }
            None => {
                ti < text.len()
                    && text[ti] == '['
                    && glob_match_here(pattern, pi + 1, text, ti + 1, memo)
            }
        },
        '\\' => {
            if pi + 1 < pattern.len() {
                ti < text.len()
                    && text[ti] == pattern[pi + 1]
                    && glob_match_here(pattern, pi + 2, text, ti + 1, memo)
            } else {
                ti < text.len()
                    && text[ti] == '\\'
                    && glob_match_here(pattern, pi + 1, text, ti + 1, memo)
            }
        }
        _ => {
            ti < text.len() && text[ti] == c && glob_match_here(pattern, pi + 1, text, ti + 1, memo)
        }
    }
}

/// Expand one brace group (with a top-level comma); `None` if none applies.
fn expand_braces(pattern: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                i += 2;
                continue;
            }
            '[' => {
                if let Some(end) = find_character_class_end(&chars, i) {
                    i = end + 1;
                    continue;
                }
                i += 1;
                continue;
            }
            '{' => {
                // Find matching close.
                let mut depth = 0usize;
                let mut j = i;
                let mut close: Option<usize> = None;
                while j < chars.len() {
                    match chars[j] {
                        '\\' => j += 1,
                        '[' => {
                            if let Some(end) = find_character_class_end(&chars, j) {
                                j = end;
                            }
                        }
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                close = Some(j);
                                break;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let close = close?;
                // Split inner on top-level commas.
                let mut alts: Vec<String> = Vec::new();
                let mut cur = String::new();
                let mut depth = 0usize;
                let mut k = i + 1;
                let mut any_comma = false;
                while k < close {
                    let c = chars[k];
                    // Upstream's brace expansion splits on commas even after a
                    // backslash (`{one\,two,three}` -> `one\`, `two`, `three`).
                    if c == '[' {
                        if let Some(end) = find_character_class_end(&chars, k) {
                            let stop = (end + 1).min(close);
                            for &ch in &chars[k..stop] {
                                cur.push(ch);
                            }
                            k = stop;
                            continue;
                        }
                    }
                    match c {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        ',' if depth == 0 => {
                            any_comma = true;
                            alts.push(std::mem::take(&mut cur));
                            k += 1;
                            continue;
                        }
                        _ => {}
                    }
                    cur.push(c);
                    k += 1;
                }
                if !any_comma {
                    i += 1;
                    continue;
                }
                alts.push(cur);
                let prefix: String = chars[..i].iter().collect();
                let suffix: String = chars[close + 1..].iter().collect();
                return Some(
                    alts.iter()
                        .map(|alt| format!("{prefix}{alt}{suffix}"))
                        .collect(),
                );
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

fn glob_match_text(text: &str, pattern: &str) -> bool {
    if let Some(expanded) = expand_braces(pattern) {
        return expanded.iter().any(|p| glob_match_text(text, p));
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut memo: HashSet<(usize, usize)> = HashSet::new();
    glob_match_here(&p, 0, &t, 0, &mut memo)
}

pub fn match_skill_glob(query: &str, skill_name: &str) -> bool {
    glob_match_text(&skill_name.to_lowercase(), &query.to_lowercase())
}

// ---- skill name matching / filtering ----

fn match_name_indices(
    skills: &[Skill],
    input: &str,
    names_of: &dyn Fn(&Skill) -> Vec<String>,
) -> Vec<usize> {
    let lower_input = input.to_lowercase();
    let exact: Vec<usize> = skills
        .iter()
        .enumerate()
        .filter(|(_, s)| names_of(s).iter().any(|n| n.to_lowercase() == lower_input))
        .map(|(i, _)| i)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let normalized_input = normalize_skill_name(input);
    skills
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            names_of(s)
                .iter()
                .any(|n| normalize_skill_name(n) == normalized_input)
        })
        .map(|(i, _)| i)
        .collect()
}

fn skill_matches_name(skill: &Skill, input: &str) -> bool {
    !match_name_indices(std::slice::from_ref(skill), input, &|s: &Skill| {
        vec![get_skill_display_name(s)]
    })
    .is_empty()
}

pub fn filter_skills(skills: &[Skill], input_names: &[String]) -> Vec<Skill> {
    let mut matched: HashSet<usize> = HashSet::new();
    for input in input_names {
        for idx in match_name_indices(skills, input, &|s: &Skill| vec![get_skill_display_name(s)]) {
            matched.insert(idx);
        }
    }
    skills
        .iter()
        .enumerate()
        .filter(|(i, _)| matched.contains(i))
        .map(|(_, s)| s.clone())
        .collect()
}

fn skill_matches_glob_selector(skill: &Skill, selector: &str) -> bool {
    (!metadata_is_internal(skill.metadata.as_ref()) || should_install_internal_skills())
        && match_skill_glob(selector, &get_skill_display_name(skill))
}

pub fn filter_skills_for_add(skills: &[Skill], selectors: &[String]) -> Vec<Skill> {
    let mut matched: HashSet<usize> = HashSet::new();
    for selector in selectors {
        let named = match_name_indices(skills, selector, &|s: &Skill| {
            vec![get_skill_display_name(s)]
        });
        if !named.is_empty() || !is_skill_glob(selector) {
            for idx in named {
                matched.insert(idx);
            }
        } else {
            for (idx, skill) in skills.iter().enumerate() {
                if skill_matches_glob_selector(skill, selector) {
                    matched.insert(idx);
                }
            }
        }
    }
    skills
        .iter()
        .enumerate()
        .filter(|(i, _)| matched.contains(i))
        .map(|(_, s)| s.clone())
        .collect()
}

/// Whether `skill` is removed by any exclusion pattern (adapted bool shape).
pub fn match_skill_exclusions(skill: &Skill, patterns: &[String]) -> bool {
    for pattern in patterns {
        if pattern == "*" {
            return true;
        }
        let name = pattern.replace("\\,", ",");
        if skill_matches_name(skill, &name) {
            return true;
        }
        if is_skill_glob(pattern) && match_skill_glob(pattern, &get_skill_display_name(skill)) {
            return true;
        }
    }
    false
}

pub fn split_exclude_patterns(value: &str) -> Vec<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut braces: Vec<usize> = Vec::new();
    let mut extglobs: Vec<usize> = Vec::new();
    let mut commas: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            i += 1;
        } else if c == '[' {
            if let Some(end) = find_character_class_end(&chars, i) {
                i = end;
            }
        } else if c == ',' {
            commas.push(i);
        } else if c == '{' {
            braces.push(i);
        } else if matches!(c, '?' | '*' | '+' | '@' | '!') && chars.get(i + 1) == Some(&'(') {
            extglobs.push(i);
            i += 1;
        } else if c == '}' || c == ')' {
            let stack = if c == '}' { &mut braces } else { &mut extglobs };
            if let Some(start) = stack.pop() {
                while matches!(commas.last(), Some(&last) if last > start) {
                    commas.pop();
                }
            }
        }
        i += 1;
    }
    let mut start = 0usize;
    commas.push(chars.len());
    let mut out = Vec::new();
    for end in commas {
        let segment: String = chars[start..end].iter().collect();
        let pattern = segment.trim().to_string();
        start = end + 1;
        if !pattern.is_empty() {
            out.push(pattern);
        }
    }
    out
}

// ---- discovery ----

fn source_locked_skill_names(
    base_path: &Path,
    within: &dyn Fn(&Path) -> bool,
) -> Result<Vec<String>> {
    // Confinement first (upstream discovery): a symlinked skills-lock.json
    // escaping the base must not be read at all.
    let lock_path = base_path.join("skills-lock.json");
    if let Ok(real_lock) = std::fs::canonicalize(&lock_path) {
        if !within(&real_lock) {
            return Ok(Vec::new());
        }
    }
    // Prefer the lock module when implemented.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::lock::local::read_local_lock(Some(base_path), false)
    }));
    match result {
        Ok(Ok(lock)) => return Ok(lock.skills.keys().cloned().collect()),
        Ok(Err(e)) => {
            if e.code == "SKILLS_INVALID_LOCAL_LOCK" {
                return Ok(Vec::new());
            }
            return Err(e);
        }
        Err(_) => {}
    }
    // Fallback while `lock::local` is a stub: read the lock file directly.
    let lock_path = base_path.join("skills-lock.json");
    let real_lock = match std::fs::canonicalize(&lock_path) {
        Ok(p) => p,
        Err(_) => return Ok(Vec::new()),
    };
    if !within(&real_lock) {
        return Ok(Vec::new());
    }
    let content = match std::fs::read_to_string(&real_lock) {
        Ok(c) => c,
        Err(_) => return Ok(Vec::new()),
    };
    let parsed: Value = match serde_json::from_str(&content) {
        Ok(v) => v,
        Err(_) => return Ok(Vec::new()),
    };
    match parsed.get("skills").and_then(|v| v.as_object()) {
        Some(map) => Ok(map.keys().cloned().collect()),
        None => Ok(Vec::new()),
    }
}

fn parse_skills_sh_paths(content: &str) -> Vec<String> {
    let Ok(config) = serde_json::from_str::<Value>(content) else {
        return Vec::new();
    };
    if !config.is_object() {
        return Vec::new();
    }
    let Some(Value::Array(paths)) = config.get("paths").cloned() else {
        return Vec::new();
    };
    let mut result: Vec<String> = Vec::new();
    for entry in paths {
        let Some(entry) = entry.as_str() else {
            continue;
        };
        if !entry.starts_with("./") || entry.contains('\\') {
            continue;
        }
        let normalized = normalize_joined(entry);
        if normalized.is_empty()
            || normalized == "."
            || normalized == ".."
            || normalized.starts_with("../")
            || normalized.starts_with('/')
        {
            continue;
        }
        if !result.contains(&normalized) {
            result.push(normalized);
        }
    }
    result
}

fn skills_sh_search_dirs(base_path: &Path) -> Vec<PathBuf> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::sources::skills_sh::get_skills_sh_search_dirs(base_path)
    }));
    if let Ok(dirs) = result {
        return dirs;
    }
    // Fallback while `sources::skills_sh` is a stub.
    let Ok(real_base) = std::fs::canonicalize(base_path) else {
        return Vec::new();
    };
    let Ok(real_config) = std::fs::canonicalize(base_path.join("skills.sh.json")) else {
        return Vec::new();
    };
    if real_config != real_base && !real_config.starts_with(&real_base) {
        return Vec::new();
    }
    let Ok(content) = std::fs::read_to_string(&real_config) else {
        return Vec::new();
    };
    parse_skills_sh_paths(&content)
        .iter()
        .map(|dir| lexical_join(base_path, &[dir]))
        .collect()
}

#[derive(Clone)]
struct Candidate {
    #[allow(dead_code)]
    skill_dir: PathBuf,
    skill_md_path: PathBuf,
    real_skill_md: PathBuf,
}

#[derive(Debug, Clone)]
pub struct SkillSearchDir {
    pub dir: PathBuf,
    pub depth: usize,
    pub is_plugin_skill_dir: bool,
}

type EntriesCache = HashMap<PathBuf, Option<Vec<EntryInfo>>>;

fn read_dir_entries_cached(cache: &mut EntriesCache, dir: &Path) -> Option<Vec<EntryInfo>> {
    match cache.get(dir) {
        Some(v) => v.clone(),
        None => {
            let value = read_entries(dir);
            cache.insert(dir.to_path_buf(), value.clone());
            value
        }
    }
}

/// Resolve a relative container path to its real on-disk casing via readdir
/// rather than realpath (case-insensitive filesystems keep repo casing
/// without dereferencing symlinks). When `within` is omitted, missing paths
/// and symlinks keep their remaining segments for lexical resolution.
fn resolve_real_case_with(
    cache: &mut EntriesCache,
    base: &Path,
    rel: &str,
    within: Option<&dyn Fn(&Path) -> bool>,
) -> Option<PathBuf> {
    let segments: Vec<&str> = rel
        .split(['\\', '/'])
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let mut current = base.to_path_buf();
    for (i, segment) in segments.iter().enumerate() {
        let entries = read_dir_entries_cached(cache, &current);
        let lower = segment.to_lowercase();
        let matched = entries.as_ref().and_then(|list| {
            list.iter()
                .filter(|e| e.is_dir || e.is_symlink)
                .find(|e| e.name == *segment)
                .or_else(|| {
                    list.iter()
                        .filter(|e| e.is_dir || e.is_symlink)
                        .find(|e| e.name.to_lowercase() == lower)
                })
                .map(|e| (e.name.clone(), e.is_symlink))
        });
        let Some((match_name, is_symlink)) = matched else {
            return match within {
                Some(_) => None,
                None => {
                    let mut out = current.clone();
                    for rest in &segments[i..] {
                        out.push(rest);
                    }
                    Some(out)
                }
            };
        };
        let next = current.join(&match_name);
        if is_symlink {
            match within {
                None => {
                    let mut out = next;
                    for rest in &segments[i + 1..] {
                        out.push(rest);
                    }
                    return Some(out);
                }
                Some(is_within) => {
                    let real_next = std::fs::canonicalize(&next).ok()?;
                    if !is_within(&real_next) {
                        return None;
                    }
                }
            }
        }
        current = next;
    }
    Some(current)
}

fn get_skill_search_dirs_inner(
    cache: &mut EntriesCache,
    search_path: &Path,
    within: Option<&dyn Fn(&Path) -> bool>,
) -> Vec<SkillSearchDir> {
    let skills_sh_dirs = skills_sh_search_dirs(search_path);
    let plugin_skill_paths = get_plugin_skill_paths(search_path);
    let mut container_dirs: Vec<PathBuf> = Vec::new();
    for dir in STANDARD_SKILL_DIRS
        .iter()
        .copied()
        .chain(agent_project_skill_dirs().iter().map(|s| s.as_str()))
    {
        if let Some(p) = resolve_real_case_with(cache, search_path, dir, within) {
            container_dirs.push(p);
        }
    }
    container_dirs.extend(skills_sh_dirs);

    // A search path that is itself a `skills` dir is a container (walked deep)
    // unless it has its own `skills/` subdir.
    let mut search_path_is_container = false;
    if path_basename(&resolve_path(search_path).to_string_lossy()) == "skills" {
        let entries = read_dir_entries_cached(cache, search_path);
        let skills_entry = entries
            .as_ref()
            .and_then(|list| list.iter().find(|e| e.name == "skills"));
        let mut has_skills_subdir = false;
        if let Some(entry) = skills_entry {
            if entry.is_dir {
                has_skills_subdir = true;
            } else if entry.is_symlink {
                if let Some(is_within) = within {
                    if let Ok(real) = std::fs::canonicalize(search_path.join("skills")) {
                        has_skills_subdir = is_within(&real)
                            && std::fs::metadata(&real)
                                .map(|m| m.is_dir())
                                .unwrap_or(false);
                    }
                }
            }
        }
        search_path_is_container = !has_skills_subdir;
    }

    let mut candidates: Vec<SkillSearchDir> = vec![SkillSearchDir {
        dir: search_path.to_path_buf(),
        depth: if search_path_is_container {
            DEFAULT_CONTAINER_DEPTH
        } else {
            1
        },
        is_plugin_skill_dir: false,
    }];
    for dir in container_dirs {
        candidates.push(SkillSearchDir {
            dir,
            depth: DEFAULT_CONTAINER_DEPTH,
            is_plugin_skill_dir: false,
        });
    }
    for dir in plugin_skill_paths {
        candidates.push(SkillSearchDir {
            dir,
            depth: 1,
            is_plugin_skill_dir: true,
        });
    }

    // Deduplicate while preserving priority order.
    let mut by_dir: HashMap<PathBuf, usize> = HashMap::new();
    let mut out: Vec<SkillSearchDir> = Vec::new();
    for entry in candidates {
        match by_dir.get(&entry.dir) {
            Some(&idx) => {
                let existing = &mut out[idx];
                if entry.depth > existing.depth {
                    existing.depth = entry.depth;
                    existing.is_plugin_skill_dir = false;
                } else if entry.is_plugin_skill_dir
                    && existing.depth <= 1
                    && entry.dir != search_path
                {
                    existing.is_plugin_skill_dir = true;
                }
            }
            None => {
                by_dir.insert(entry.dir.clone(), out.len());
                out.push(entry);
            }
        }
    }
    out
}

/// Search dirs (with walk depths) used by skill discovery at `search_path`.
pub fn get_skill_search_dirs(search_path: &Path) -> Vec<SkillSearchDir> {
    let mut cache = HashMap::new();
    get_skill_search_dirs_inner(&mut cache, search_path, None)
}

struct DiscoverCtx<'a> {
    base_path: PathBuf,
    real_base: Option<PathBuf>,
    options: &'a DiscoverSkillsOptions,
    plugin_groupings: HashMap<PathBuf, Vec<String>>,
    agent_dirs: Vec<String>,
    locked_names: HashSet<String>,
    skills: Vec<Skill>,
    /// Kept skill per name (index into `skills`); a later skill with the
    /// same name only adds its plugin groups.
    kept_by_name: HashMap<String, usize>,
    parsed_paths: HashSet<PathBuf>,
    entries_cache: HashMap<PathBuf, Option<Vec<EntryInfo>>>,
}

impl<'a> DiscoverCtx<'a> {
    fn within_real_base(&self, target: &Path) -> bool {
        let Some(real_base) = &self.real_base else {
            return false;
        };
        target == real_base || target.starts_with(real_base)
    }

    fn is_installed_project_skill(&self, skill: &Skill) -> bool {
        if self.locked_names.is_empty() {
            return false;
        }
        let relative_dir =
            normalize_relative_path(&relative_path(&self.base_path, Path::new(&skill.path)));
        let is_agent_path = self
            .agent_dirs
            .iter()
            .any(|dir| relative_dir == *dir || relative_dir.starts_with(&format!("{dir}/")));
        if !is_agent_path {
            return false;
        }
        self.locked_names
            .contains(&normalize_skill_name(&skill.name))
            || self
                .locked_names
                .contains(&normalize_skill_name(&path_basename(&skill.path)))
    }

    fn enhance(&self, skill: &mut Skill) {
        if let Some(names) = self
            .plugin_groupings
            .get(&resolve_path(Path::new(&skill.path)))
        {
            skill.plugin_names = names.clone();
            skill.plugin_name = names.first().cloned();
        }
    }

    /// Duplicate skill names stay dropped, but their plugin groups merge
    /// into the kept skill. Returns true when merged (or a duplicate).
    fn merge_into_kept(&mut self, skill: &Skill) -> bool {
        if self.options.include_duplicate_names {
            return false;
        }
        let Some(&idx) = self.kept_by_name.get(&skill.name) else {
            return false;
        };
        let extra = self
            .plugin_groupings
            .get(&resolve_path(Path::new(&skill.path)))
            .cloned()
            .unwrap_or_default();
        let kept = &mut self.skills[idx];
        for name in &extra {
            append_plugin_name(&mut kept.plugin_names, name);
        }
        if kept.plugin_name.is_none() {
            kept.plugin_name = kept.plugin_names.first().cloned();
        }
        true
    }

    fn add_skill(&mut self, mut skill: Skill) {
        self.enhance(&mut skill);
        self.kept_by_name
            .insert(skill.name.clone(), self.skills.len());
        self.skills.push(skill);
    }

    /// Resolve a candidate SKILL.md to its real path and verify containment
    /// before treating a directory as a skill: external symlinks (existing
    /// or dangling targets) are ignored during traversal, while internal
    /// symlink aliases resolve to one real path for dedupe.
    fn resolve_contained_skill_md(
        &mut self,
        skill_dir: &Path,
        entries: Option<&[EntryInfo]>,
    ) -> Option<Candidate> {
        if self.real_base.is_none() {
            return None;
        }
        let cached;
        let dir_entries: &[EntryInfo] = match entries {
            Some(e) => e,
            None => {
                cached = self.cached_entries(skill_dir)?;
                &cached
            }
        };
        let mut candidates: Vec<&EntryInfo> = dir_entries
            .iter()
            .filter(|e| e.name.to_lowercase() == "skill.md" && (e.is_file || e.is_symlink))
            .collect();
        candidates.sort_by(|a, b| {
            if a.name == "SKILL.md" {
                std::cmp::Ordering::Less
            } else if b.name == "SKILL.md" {
                std::cmp::Ordering::Greater
            } else {
                a.name.cmp(&b.name)
            }
        });
        for entry in candidates {
            let (name, is_symlink) = (entry.name.clone(), entry.is_symlink);
            let skill_md_path = resolve_path(&skill_dir.join(&name));
            let Ok(real_skill_md) = std::fs::canonicalize(&skill_md_path) else {
                continue;
            };
            if !self.within_real_base(&real_skill_md) {
                continue;
            }
            if is_symlink
                && !std::fs::metadata(&real_skill_md)
                    .map(|m| m.is_file())
                    .unwrap_or(false)
            {
                continue;
            }
            return Some(Candidate {
                skill_dir: skill_dir.to_path_buf(),
                skill_md_path,
                real_skill_md,
            });
        }
        None
    }

    fn find_skill_dirs(&mut self, dir: &Path, depth: usize, max_depth: usize) -> Vec<Candidate> {
        if depth > max_depth {
            return Vec::new();
        }
        let entries = read_entries(dir).unwrap_or_default();
        let mut out: Vec<Candidate> = Vec::new();
        if let Some(contained) = self.resolve_contained_skill_md(dir, Some(&entries)) {
            out.push(contained);
        }
        for entry in &entries {
            if entry.is_dir && !SKIP_DIRS.contains(&entry.name.as_str()) {
                out.extend(self.find_skill_dirs(&dir.join(&entry.name), depth + 1, max_depth));
            }
        }
        out
    }

    fn collect_skill_dirs_in(
        &mut self,
        dir: &Path,
        max_depth: usize,
        depth: usize,
    ) -> Vec<Candidate> {
        let Some(entries) = self.cached_entries(dir) else {
            return Vec::new();
        };
        if entries.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for entry in &entries {
            if !entry.is_dir {
                continue;
            }
            let child_dir = dir.join(&entry.name);
            if let Some(contained) = self.resolve_contained_skill_md(&child_dir, None) {
                out.push(contained);
            } else if depth < max_depth && !CONTAINER_SKIP_DIRS.contains(&entry.name.as_str()) {
                out.extend(self.collect_skill_dirs_in(&child_dir, max_depth, depth + 1));
            }
        }
        out
    }

    fn register(&mut self, candidates: Vec<Candidate>) {
        let mut to_parse: Vec<Candidate> = Vec::new();
        for cand in candidates {
            if !self.within_real_base(&cand.real_skill_md) {
                continue;
            }
            if self.parsed_paths.contains(&cand.real_skill_md) {
                continue;
            }
            self.parsed_paths.insert(cand.real_skill_md.clone());
            to_parse.push(cand);
        }
        if to_parse.is_empty() {
            return;
        }
        let mut parsed_skills: Vec<Skill> = Vec::new();
        for cand in &to_parse {
            if let Ok(Some(skill)) =
                parse_skill_md(&cand.skill_md_path, &parse_options_from(self.options))
            {
                parsed_skills.push(skill);
            }
        }
        for skill in parsed_skills {
            if self.is_installed_project_skill(&skill) || self.merge_into_kept(&skill) {
                continue;
            }
            self.add_skill(skill);
        }
    }

    fn cached_entries(&mut self, dir: &Path) -> Option<Vec<EntryInfo>> {
        match self.entries_cache.get(dir) {
            Some(v) => v.clone(),
            None => {
                let value = read_entries(dir);
                self.entries_cache.insert(dir.to_path_buf(), value.clone());
                value
            }
        }
    }

    fn resolve_real_case(&mut self, base: &Path, rel: &str) -> Option<PathBuf> {
        let real_base = self.real_base.clone();
        let within = move |target: &Path| -> bool {
            real_base
                .as_ref()
                .map(|rb| target == rb || target.starts_with(rb))
                .unwrap_or(false)
        };
        resolve_real_case_with(&mut self.entries_cache, base, rel, Some(&within))
    }
}

fn is_within_dir(real_base: Option<&Path>, real_target: &Path) -> bool {
    let Some(real_base) = real_base else {
        return false;
    };
    real_target == real_base || real_target.starts_with(real_base)
}

/// Parse only the SKILL.md files at `skill_paths` (relative to `base_path`).
/// Never walks or warns about unrelated skills; paths that escape `base_path`
/// (lexically or via symlinks) or no longer exist are returned in
/// `missing_paths` (as passed in) so callers can fall back to a full walk
/// for relocated skills.
pub fn discover_skills_at_paths(
    base_path: &Path,
    skill_paths: &[String],
    include_internal: bool,
) -> Result<(Vec<Skill>, Vec<String>)> {
    let real_base = std::fs::canonicalize(base_path).ok();
    let within = |target: &Path| is_within_dir(real_base.as_deref(), target);
    let locked_list = source_locked_skill_names(base_path, &within)?;
    let locked_names: HashSet<String> = locked_list
        .iter()
        .map(|n| normalize_skill_name(n))
        .collect();
    let plugin_groupings = get_plugin_groupings(base_path);

    let mut seen: HashSet<String> = HashSet::new();
    let mut unique_paths: Vec<(String, String)> = Vec::new();
    for skill_path in skill_paths {
        let normalized: String = {
            let slashed = skill_path.replace('\\', "/");
            let mut out = String::with_capacity(slashed.len());
            let mut prev_slash = false;
            for c in slashed.chars() {
                if c == '/' {
                    if prev_slash {
                        continue;
                    }
                    prev_slash = true;
                } else {
                    prev_slash = false;
                }
                out.push(c);
            }
            out
        };
        if seen.insert(normalized.clone()) {
            unique_paths.push((skill_path.clone(), normalized));
        }
    }

    let parse_options = ParseSkillMdOptions {
        include_internal,
        silent_missing: false,
    };
    let discover_options = DiscoverSkillsOptions {
        include_internal,
        ..Default::default()
    };
    let ctx = DiscoverCtx {
        base_path: base_path.to_path_buf(),
        real_base: real_base.clone(),
        options: &discover_options,
        plugin_groupings,
        agent_dirs: agent_project_skill_dirs(),
        locked_names,
        skills: Vec::new(),
        kept_by_name: HashMap::new(),
        parsed_paths: HashSet::new(),
        entries_cache: HashMap::new(),
    };

    let mut skills_out: Vec<Skill> = Vec::new();
    let mut missing_paths: Vec<String> = Vec::new();
    for (raw, normalized) in &unique_paths {
        let parsed: Option<Skill> = (|| {
            if real_base.is_none() || !is_subpath_safe(base_path, normalized) {
                return None;
            }
            let skill_md_path = resolve_path(&base_path.join(normalized));
            if Path::new(normalized)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                != Some("skill.md".to_string())
            {
                return None;
            }
            let skill_dir = skill_md_path.parent()?;
            let real_dir = std::fs::canonicalize(skill_dir).ok()?;
            let real_skill_md = std::fs::canonicalize(&skill_md_path).ok()?;
            if !std::fs::metadata(&skill_md_path).ok()?.is_file()
                || !within(&real_dir)
                || !within(&real_skill_md)
            {
                return None;
            }
            let skill = parse_skill_md(&skill_md_path, &parse_options)
                .ok()
                .flatten()?;
            if ctx.is_installed_project_skill(&skill) {
                return None;
            }
            Some(skill)
        })();
        match parsed {
            Some(mut skill) => {
                ctx.enhance(&mut skill);
                skills_out.push(skill);
            }
            None => missing_paths.push(raw.clone()),
        }
    }
    Ok((skills_out, missing_paths))
}

fn parse_options_from(options: &DiscoverSkillsOptions) -> ParseSkillMdOptions {
    ParseSkillMdOptions {
        include_internal: options.include_internal,
        silent_missing: false,
    }
}

pub fn discover_skills(
    base_path: &Path,
    subpath: Option<&str>,
    options: &DiscoverSkillsOptions,
) -> Result<Vec<Skill>> {
    if let Some(sub) = subpath {
        if !sub.is_empty() && !is_subpath_safe(base_path, sub) {
            return Err(Diagnostic::new(
                "SKILLS_SUBPATH_OUTSIDE_REPO",
                format!(
                    "Invalid subpath: \"{sub}\" resolves outside the repository directory. Subpath must not contain \"..\" segments that escape the base path."
                ),
            ));
        }
    }
    let real_base = std::fs::canonicalize(base_path).ok();
    let search_path: PathBuf = match subpath {
        Some(sub) if !sub.is_empty() => lexical_join(base_path, &[sub]),
        _ => base_path.to_path_buf(),
    };
    let within = |target: &Path| -> bool {
        match &real_base {
            Some(rb) => target == rb || target.starts_with(rb),
            None => false,
        }
    };
    let real_search_path = match subpath {
        Some(sub) if !sub.is_empty() => std::fs::canonicalize(&search_path).ok(),
        _ => real_base.clone(),
    };
    let search_within_base = real_search_path.as_ref().is_some_and(|p| within(p));
    let plugin_groupings = if search_within_base {
        get_plugin_groupings(&search_path)
    } else {
        HashMap::new()
    };
    let locked_list = source_locked_skill_names(base_path, &within)?;
    let locked_names: HashSet<String> = locked_list
        .iter()
        .map(|n| normalize_skill_name(n))
        .collect();
    let agent_dirs = agent_project_skill_dirs();

    let mut ctx = DiscoverCtx {
        base_path: base_path.to_path_buf(),
        real_base,
        options,
        plugin_groupings,
        agent_dirs: agent_dirs.clone(),
        locked_names,
        skills: Vec::new(),
        kept_by_name: HashMap::new(),
        parsed_paths: HashSet::new(),
        entries_cache: HashMap::new(),
    };

    if search_within_base {
        if let Some(root_md) = ctx.resolve_contained_skill_md(&search_path, None) {
            ctx.parsed_paths.insert(root_md.real_skill_md.clone());
            if let Some(skill) =
                parse_skill_md(&root_md.skill_md_path, &parse_options_from(options))
                    .unwrap_or_default()
            {
                if !ctx.is_installed_project_skill(&skill) {
                    ctx.add_skill(skill);
                    if !options.full_depth {
                        return Ok(ctx.skills);
                    }
                }
            }
        }
    }

    // Known skill dirs first (dedup priority for linked SKILL.md targets).
    if !options.known_skill_dirs.is_empty() {
        let mut known_candidates: Vec<Candidate> = Vec::new();
        for dir in &options.known_skill_dirs {
            if ctx.real_base.is_none() || !is_subpath_safe(base_path, dir) {
                continue;
            }
            let normalized = normalize_joined(dir);
            let Some(skill_dir) = ctx.resolve_real_case(base_path, &normalized) else {
                continue;
            };
            let real_dir = match std::fs::canonicalize(&skill_dir) {
                Ok(p) => p,
                Err(_) => continue,
            };
            if !ctx.within_real_base(&real_dir) {
                continue;
            }
            if let Some(contained) = ctx.resolve_contained_skill_md(&skill_dir, None) {
                known_candidates.push(contained);
            }
        }
        ctx.register(known_candidates);
    }

    if search_within_base {
        let real_base_for_within = ctx.real_base.clone();
        let within_fn = move |target: &Path| -> bool {
            real_base_for_within
                .as_ref()
                .map(|rb| target == rb || target.starts_with(rb))
                .unwrap_or(false)
        };
        let priority_search_dirs =
            get_skill_search_dirs_inner(&mut ctx.entries_cache, &search_path, Some(&within_fn));

        let mut all_candidates: Vec<Candidate> = Vec::new();
        for sd in &priority_search_dirs {
            let Ok(real_dir) = std::fs::canonicalize(&sd.dir) else {
                continue;
            };
            if !ctx.within_real_base(&real_dir) {
                continue;
            }
            // Plugin manifest entries may point to a skill dir or a parent of
            // `<name>/SKILL.md` dirs.
            if sd.is_plugin_skill_dir {
                if let Some(contained) = ctx.resolve_contained_skill_md(&sd.dir, None) {
                    all_candidates.push(contained);
                    continue;
                }
            }
            all_candidates.extend(ctx.collect_skill_dirs_in(&sd.dir, sd.depth, 1));
        }
        ctx.register(all_candidates);

        // Fall back to recursive search if nothing found, or if fullDepth is set.
        if !options.skip_full_search && (ctx.skills.is_empty() || options.full_depth) {
            let fallback_candidates = ctx.find_skill_dirs(&search_path, 0, FALLBACK_MAX_DEPTH);
            ctx.register(fallback_candidates);
        }
    }

    // Deterministic order matching upstream walk+collect on sorted
    // filesystems: discovery order must not depend on raw readdir order.
    ctx.skills.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(ctx.skills)
}

#[cfg(test)]
mod glob_tests {
    use super::*;

    fn skill_named(name: &str) -> Skill {
        Skill {
            name: name.to_string(),
            description: "desc".to_string(),
            path: std::env::temp_dir()
                .join("skill")
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn brace_expansion_splits_on_escaped_commas_like_upstream() {
        assert!(match_skill_glob("draft-{one\\,two,three}", "draft-two"));
        assert!(match_skill_glob("draft-{one\\,two,three}", "draft-three"));
        assert!(!match_skill_glob(
            "draft-{one\\,two,three}",
            "draft-one,two"
        ));
        assert!(!match_skill_glob("draft-{one\\,two,three}", "draft-one"));
    }

    #[test]
    fn extglob_alternatives_keep_inner_commas() {
        assert!(match_skill_glob("draft-@(one,two|three)", "draft-one,two"));
        assert!(match_skill_glob("draft-@(one,two|three)", "draft-three"));
        assert!(!match_skill_glob("draft-@(one,two|three)", "draft-one"));
        assert!(!match_skill_glob("draft-@(one,two|three)", "draft-two"));
    }

    #[test]
    fn split_patterns_keep_groups_intact() {
        assert_eq!(
            split_exclude_patterns("skip-{one,{two,three}}, literal-[a,b], escaped\\,comma"),
            vec!["skip-{one,{two,three}}", "literal-[a,b]", "escaped\\,comma"]
        );
        assert_eq!(
            split_exclude_patterns("skip-[(],beta,skip-me\\,comma"),
            vec!["skip-[(]", "beta", "skip-me\\,comma"]
        );
        assert_eq!(
            split_exclude_patterns("draft-@(one,two|three),beta"),
            vec!["draft-@(one,two|three)", "beta"]
        );
        assert_eq!(
            split_exclude_patterns("PART[--][[:DIGIT:],],other-[]a,b],beta"),
            vec!["PART[--][[:DIGIT:],]", "other-[]a,b]", "beta"]
        );
    }

    #[test]
    fn exclusions_match_ts_cases() {
        let excluded = |name: &str, patterns: &[&str]| {
            let pats: Vec<String> = patterns.iter().map(|s| s.to_string()).collect();
            match_skill_exclusions(&skill_named(name), &pats)
        };
        assert!(excluded("skip-(", &["skip-[(]"]));
        assert!(excluded("skip-me,comma", &["skip-me\\,comma"]));
        assert!(excluded("draft-@(one", &["draft-@(one"]));
        assert!(excluded("part-1", &["PART[--][[:DIGIT:],]"]));
        assert!(excluded("other-b", &["other-[]a,b]"]));
        assert!(excluded("partA", &["part[[:lower:]]"]));
        assert!(!excluded("part1", &["part[[:lower:]]"]));
        assert!(excluded("draft-one,two", &["draft-@(one,two|three)"]));
        assert!(!excluded("draft-one", &["draft-@(one,two|three)"]));
    }

    #[test]
    fn filter_for_add_glob_and_brace_rules() {
        let skills: Vec<Skill> = ["draft-one", "draft-one,two", "draft-two", "draft-three"]
            .iter()
            .map(|n| skill_named(n))
            .collect();
        let names = |v: &[Skill]| {
            let mut ns: Vec<String> = v.iter().map(|s| s.name.clone()).collect();
            ns.sort();
            ns
        };
        assert_eq!(
            names(&filter_skills_for_add(
                &skills,
                &["draft-{one\\,two,three}".to_string()]
            )),
            vec!["draft-three", "draft-two"]
        );
        assert_eq!(
            names(&filter_skills_for_add(
                &skills,
                &["draft-@(one,two|three)".to_string()]
            )),
            vec!["draft-one,two", "draft-three"]
        );
    }
}
