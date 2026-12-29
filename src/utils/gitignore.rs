//! Mirrors `src/utils/gitignore` (synchronous port).
//!
//! upstream `GitignoreRule` carries a compiled `RegExp`; with no regex crate in
//! the dependency set the rule stores the processed pattern plus an
//! `anchored` flag and matching is a small segment-glob matcher below.

use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GitignoreMode {
    /// upstream `'never'`.
    Off,
    #[default]
    /// upstream `'auto'`.
    Managed,
    /// upstream `'always'`.
    All,
}

pub const GITIGNORE_START_MARKER: &str = "# skills:start";
pub const GITIGNORE_END_MARKER: &str = "# skills:end";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ManagedBlock {
    pub start_line: usize,
    pub end_line: usize,
    pub entries: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitignoreRule {
    pub negated: bool,
    pub dir_only: bool,
    /// Pattern after `!`, trailing `/` and one leading `/` stripping.
    pub pattern: String,
    /// A slash at the beginning or middle anchors to the `.gitignore` dir.
    pub anchored: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SyncedSkillPath {
    /// POSIX path relative to cwd, without leading or trailing slash.
    pub rel_path: String,
    /// Whether the path is a real directory on disk.
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateSyncGitignoreResult {
    pub status: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AddPathsToGitignoreOptions {
    pub cwd: PathBuf,
    pub paths: Vec<SyncedSkillPath>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateSyncGitignoreOptions {
    pub cwd: PathBuf,
    pub mode: GitignoreMode,
    pub frozen: bool,
    pub dry_run: bool,
    pub current_paths: Vec<SyncedSkillPath>,
    /// upstream `activeSkillNames`.
    pub active_skill_names: HashSet<String>,
    /// upstream `preservedSkillNames`.
    pub preserved_skill_names: HashSet<String>,
    /// upstream `prunedPaths` (exact relative POSIX paths, dry-run only).
    pub pruned_paths: HashSet<String>,
    /// upstream `knownSkillsDirs`.
    pub known_skills_dirs: HashSet<String>,
}

// Synthetic sibling name used to probe whether a negated path sits inside an ignored parent dir.
const PROBE_NAME: &str = "x7f3a9c2e";

fn to_posix(s: &str) -> String {
    s.replace('\\', "/")
}

fn strip_slashes(value: &str) -> &str {
    value.trim_matches('/')
}

fn is_relative_path_inside(rel_path: &str) -> bool {
    !rel_path.is_empty()
        && rel_path != "."
        && !rel_path.starts_with("..")
        && !Path::new(rel_path).is_absolute()
}

fn empty_result(status: &str) -> UpdateSyncGitignoreResult {
    UpdateSyncGitignoreResult {
        status: status.to_string(),
        added: Vec::new(),
        removed: Vec::new(),
    }
}

fn io_diag(e: &std::io::Error) -> Diagnostic {
    Diagnostic::new("SKILLS_GITIGNORE_IO_ERROR", e.to_string())
}

#[cfg(target_os = "linux")]
const O_NOFOLLOW: i32 = 0o400000;
#[cfg(target_os = "macos")]
const O_NOFOLLOW: i32 = 0x0100;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const O_NOFOLLOW: i32 = 0;
#[cfg(target_os = "linux")]
const O_NONBLOCK: i32 = 0o4000;
#[cfg(target_os = "macos")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const O_NONBLOCK: i32 = 0;

enum RegularRead {
    Missing,
    Unsafe,
    Ok(String),
}

fn is_unsafe_open_error(error: &std::io::Error, allow_enxio: bool) -> bool {
    // ELOOP=40, EMLINK=31, EISDIR=21, ENXIO=6 (Linux/macOS agree on these).
    match error.raw_os_error() {
        Some(40 | 31 | 21) => true,
        Some(6) => allow_enxio,
        _ => false,
    }
}

fn open_regular(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    if write {
        opts.write(true).create(true);
    } else {
        opts.read(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(O_NOFOLLOW | O_NONBLOCK);
    }
    opts.open(path)
}

/// Read `path` only when it is a regular file (never following a symlink or
/// blocking on a FIFO/special file).
fn read_regular_file_if_exists(path: &Path) -> Result<RegularRead> {
    use std::io::Read;
    match std::fs::symlink_metadata(path) {
        Ok(stats) => {
            if !stats.file_type().is_file() {
                return Ok(RegularRead::Unsafe);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RegularRead::Missing);
        }
        Err(error) => return Err(io_diag(&error)),
    }
    match open_regular(path, false) {
        Ok(mut file) => {
            let fd_stats = file.metadata().map_err(|e| io_diag(&e))?;
            if !fd_stats.is_file() {
                return Ok(RegularRead::Unsafe);
            }
            let mut content = String::new();
            file.read_to_string(&mut content).map_err(|e| io_diag(&e))?;
            Ok(RegularRead::Ok(content))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(RegularRead::Missing),
        Err(error) if is_unsafe_open_error(&error, false) => Ok(RegularRead::Unsafe),
        Err(error) => Err(io_diag(&error)),
    }
}

/// Write `content` to `path` without following symlinks or writing to
/// non-regular files. Returns false when the target is unsafe.
fn write_regular_file(path: &Path, content: &str) -> Result<bool> {
    use std::io::{Seek, Write};
    match std::fs::symlink_metadata(path) {
        Ok(stats) => {
            if !stats.file_type().is_file() {
                return Ok(false);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_diag(&error)),
    }
    match open_regular(path, true) {
        Ok(mut file) => {
            let fd_stats = file.metadata().map_err(|e| io_diag(&e))?;
            if !fd_stats.is_file() {
                return Ok(false);
            }
            file.set_len(0).map_err(|e| io_diag(&e))?;
            file.seek(std::io::SeekFrom::Start(0))
                .map_err(|e| io_diag(&e))?;
            file.write_all(content.as_bytes())
                .map_err(|e| io_diag(&e))?;
            Ok(true)
        }
        Err(error) if is_unsafe_open_error(&error, true) => Ok(false),
        Err(error) => Err(io_diag(&error)),
    }
}

fn component_tokens(path: &Path) -> Vec<String> {
    path.components()
        .map(|c| match c {
            Component::RootDir => "/".to_string(),
            Component::Normal(part) => part.to_string_lossy().into_owned(),
            other => other.as_os_str().to_string_lossy().into_owned(),
        })
        .collect()
}

/// Upstream `path.relative` (both sides resolved first), POSIX separators;
/// `""` when equal.
fn relative_posix(from: &Path, to: &Path) -> String {
    let from = crate::utils::paths::resolve_lexical(from);
    let to = crate::utils::paths::resolve_lexical(to);
    let from_tokens = component_tokens(&from);
    let to_tokens = component_tokens(&to);
    let mut common = 0;
    while common < from_tokens.len()
        && common < to_tokens.len()
        && from_tokens[common] == to_tokens[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_tokens.len() {
        parts.push("..".to_string());
    }
    parts.extend(to_tokens[common..].iter().cloned());
    parts.join("/")
}

fn posix_dirname(p: &str) -> String {
    let trimmed = p.trim_end_matches('/');
    match trimmed.rfind('/') {
        None => ".".to_string(),
        Some(0) => "/".to_string(),
        Some(i) => trimmed[..i].to_string(),
    }
}

fn posix_basename(p: &str) -> String {
    let trimmed = p.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(i) => trimmed[i + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

fn trim_trailing_blank_lines(lines: &mut Vec<String>) {
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
}

fn add_candidate(candidates: &mut Vec<(String, bool)>, rel_path: &str, is_dir: bool) {
    if let Some(existing) = candidates.iter_mut().find(|(p, _)| p == rel_path) {
        existing.1 = existing.1 && is_dir;
    } else {
        candidates.push((rel_path.to_string(), is_dir));
    }
}

/// Walk up from `cwd` looking for `.git` (directory in standard repos or
/// file in worktrees/submodules). Returns the repository root.
pub fn find_git_root(cwd: &Path) -> Option<PathBuf> {
    let mut dir = crate::utils::paths::resolve_lexical(cwd);
    loop {
        if dir.join(".git").exists() {
            return Some(dir);
        }
        let parent = dir.parent()?;
        dir = parent.to_path_buf();
    }
}

fn split_lines(content: &str) -> (Vec<String>, &'static str) {
    let eol: &'static str = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let normalized = content.replace("\r\n", "\n");
    let mut lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
    if normalized.ends_with('\n') {
        lines.pop();
    }
    (lines, eol)
}

enum BlockLookup {
    None,
    Malformed,
    Block(ManagedBlock),
}

fn find_block(lines: &[String]) -> BlockLookup {
    let Some(start_line) = lines
        .iter()
        .position(|l| l.trim() == GITIGNORE_START_MARKER)
    else {
        return BlockLookup::None;
    };
    let Some(end_line) = lines
        .iter()
        .enumerate()
        .find(|(i, l)| *i > start_line && l.trim() == GITIGNORE_END_MARKER)
        .map(|(i, _)| i)
    else {
        return BlockLookup::Malformed;
    };
    let entries = lines[start_line + 1..end_line]
        .iter()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    BlockLookup::Block(ManagedBlock {
        start_line,
        end_line,
        entries,
    })
}

/// Locate the `# skills:start` ... `# skills:end` managed section.
/// `None` covers both absent and malformed (no matching end marker).
pub fn find_managed_block(lines: &[String]) -> Option<ManagedBlock> {
    match find_block(lines) {
        BlockLookup::Block(block) => Some(block),
        _ => None,
    }
}

/// Return `.gitignore` content with the managed block removed.
pub fn strip_managed_block(content: &str) -> String {
    let (lines, eol) = split_lines(content);
    let BlockLookup::Block(block) = find_block(&lines) else {
        return content.to_string();
    };
    let mut kept: Vec<String> = lines[..block.start_line].to_vec();
    kept.extend(lines[block.end_line + 1..].iter().cloned());
    kept.join(eol)
}

/// Compute updated `.gitignore` content for `entries`. `None` when no
/// file exists and `entries` is empty, or when markers are malformed.
pub fn update_managed_block(existing_content: Option<&str>, entries: &[String]) -> Option<String> {
    let mut sorted: Vec<String> = entries.to_vec();
    sorted.sort();
    sorted.dedup();
    let mut managed_block: Vec<String> = vec![GITIGNORE_START_MARKER.to_string()];
    managed_block.extend(sorted.iter().cloned());
    managed_block.push(GITIGNORE_END_MARKER.to_string());

    let Some(existing_content) = existing_content else {
        if sorted.is_empty() {
            return None;
        }
        let mut lines = managed_block;
        lines.push(String::new());
        return Some(lines.join("\n"));
    };

    let (lines, eol) = split_lines(existing_content);
    let format_lines = |output: &[String]| format!("{}{eol}", output.join(eol));

    match find_block(&lines) {
        BlockLookup::Malformed => None,
        BlockLookup::Block(block) => {
            let before: Vec<String> = lines[..block.start_line].to_vec();
            let after: Vec<String> = lines[block.end_line + 1..].to_vec();
            if !sorted.is_empty() {
                let mut out = before;
                out.extend(managed_block);
                out.extend(after);
                return Some(format_lines(&out));
            }
            let has_before = before.iter().any(|l| !l.trim().is_empty());
            let has_after = after.iter().any(|l| !l.trim().is_empty());
            if !has_before && !has_after {
                return Some(String::new());
            }
            if !has_after {
                let mut trimmed = before;
                trim_trailing_blank_lines(&mut trimmed);
                return Some(format_lines(&trimmed));
            }
            if !has_before {
                let mut rest = after;
                while rest.first().is_some_and(|l| l.trim().is_empty()) {
                    rest.remove(0);
                }
                return Some(format_lines(&rest));
            }
            let mut rest = after;
            if before[before.len() - 1].trim().is_empty() && rest[0].trim().is_empty() {
                rest.remove(0);
            }
            let mut out = before;
            out.extend(rest);
            Some(format_lines(&out))
        }
        BlockLookup::None => {
            if sorted.is_empty() {
                return Some(existing_content.to_string());
            }
            let has_existing = lines.iter().any(|l| !l.trim().is_empty());
            if has_existing {
                let mut head = lines;
                trim_trailing_blank_lines(&mut head);
                let mut out = head;
                out.push(String::new());
                out.extend(managed_block);
                Some(format_lines(&out))
            } else {
                Some(format_lines(&managed_block))
            }
        }
    }
}

fn is_unescaped_at(s: &str, index: usize) -> bool {
    let bytes = s.as_bytes();
    let mut backslashes = 0;
    let mut i = index;
    while i > 0 && bytes[i - 1] == b'\\' {
        backslashes += 1;
        i -= 1;
    }
    backslashes % 2 == 0
}

fn compile_opt(raw_line: &str) -> Option<GitignoreRule> {
    let without_cr = raw_line.strip_suffix('\r').unwrap_or(raw_line);
    if without_cr.is_empty() || without_cr.starts_with('#') {
        return None;
    }
    let mut end = without_cr.len();
    while end > 0 && without_cr.as_bytes()[end - 1] == b' ' && is_unescaped_at(without_cr, end - 1)
    {
        end -= 1;
    }
    let mut line = &without_cr[..end];
    let negated = line.starts_with('!');
    if negated {
        line = &line[1..];
    }
    let dir_only = line.ends_with('/') && is_unescaped_at(line, line.len() - 1);
    if dir_only {
        line = &line[..line.len() - 1];
    }
    // Per gitignore(5): a slash at the beginning or middle anchors.
    let anchored = line.contains('/');
    if let Some(stripped) = line.strip_prefix('/') {
        line = stripped;
    }
    if line.is_empty() || !has_valid_bracket_expressions(line) {
        return None;
    }
    Some(GitignoreRule {
        negated,
        dir_only,
        pattern: line.to_string(),
        anchored,
    })
}

/// Compile a single `.gitignore` line into a rule; comments/blank lines
/// yield the default (empty-pattern) rule.
pub fn compile_gitignore_rule(raw_line: &str) -> GitignoreRule {
    compile_opt(raw_line).unwrap_or_default()
}

/// Parse all active rules from `.gitignore` file text.
pub fn parse_gitignore_rules(content: &str) -> Vec<GitignoreRule> {
    // Git skips a leading UTF-8 BOM.
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    content.split('\n').filter_map(compile_opt).collect()
}

type CharClass = (bool, Vec<(char, char)>, usize);

fn next_unescaped_closing_brackets(pat: &[char]) -> Vec<Option<usize>> {
    let mut closing = vec![false; pat.len()];
    let mut backslashes = 0;
    for (index, ch) in pat.iter().enumerate() {
        if *ch == '\\' {
            backslashes += 1;
            continue;
        }
        if *ch == ']' && backslashes % 2 == 0 {
            closing[index] = true;
        }
        backslashes = 0;
    }

    let mut next = None;
    let mut out = vec![None; pat.len() + 1];
    for index in (0..pat.len()).rev() {
        if closing[index] {
            next = Some(index);
        }
        out[index] = next;
    }
    out
}

fn posix_class_ranges(name: &str) -> Option<&'static [(char, char)]> {
    match name {
        "alnum" => Some(&[('a', 'z'), ('A', 'Z'), ('0', '9')]),
        "alpha" => Some(&[('a', 'z'), ('A', 'Z')]),
        "blank" => Some(&[(' ', ' '), ('\t', '\t')]),
        "cntrl" => Some(&[('\0', '\u{1f}'), ('\u{7f}', '\u{7f}')]),
        "digit" => Some(&[('0', '9')]),
        "graph" => Some(&[('!', '~')]),
        "lower" => Some(&[('a', 'z')]),
        "print" => Some(&[(' ', '~')]),
        "punct" => Some(&[('!', '/'), (':', '@'), ('[', '`'), ('{', '~')]),
        "space" => Some(&[(' ', ' '), ('\t', '\n'), ('\r', '\r')]),
        "upper" => Some(&[('A', 'Z')]),
        "xdigit" => Some(&[('0', '9'), ('a', 'f'), ('A', 'F')]),
        _ => None,
    }
}

fn parse_class(pat: &[char], start: usize, next_closing: &[Option<usize>]) -> Option<CharClass> {
    let mut cursor = start + 1;
    let mut negated = false;
    if cursor < pat.len() && (pat[cursor] == '!' || pat[cursor] == '^') {
        negated = true;
        cursor += 1;
    }
    let mut items = Vec::new();
    if cursor < pat.len() && pat[cursor] == ']' {
        items.push((']', ']'));
        cursor += 1;
    }

    while cursor < pat.len() {
        if pat[cursor] == ']' {
            return Some((negated, items, cursor + 1));
        }

        if pat[cursor] == '[' && pat.get(cursor + 1) == Some(&':') {
            let close = next_closing.get(cursor + 2).copied().flatten()?;
            if close > cursor + 2 && pat[close - 1] == ':' {
                let name: String = pat[cursor + 2..close - 1].iter().collect();
                items.extend_from_slice(posix_class_ranges(&name)?);
                cursor = close + 1;
                continue;
            }
        }

        let low = if pat[cursor] == '\\' {
            cursor += 1;
            let ch = *pat.get(cursor)?;
            cursor += 1;
            ch
        } else {
            let ch = pat[cursor];
            cursor += 1;
            ch
        };

        if cursor + 1 < pat.len() && pat[cursor] == '-' && pat[cursor + 1] != ']' {
            cursor += 1;
            let high = if pat[cursor] == '\\' {
                cursor += 1;
                let ch = *pat.get(cursor)?;
                cursor += 1;
                ch
            } else {
                let ch = pat[cursor];
                cursor += 1;
                ch
            };
            // Git treats a backwards range as its first character only.
            items.push((low, high.max(low)));
        } else {
            items.push((low, low));
        }
    }
    None
}

fn has_valid_bracket_expressions(pattern: &str) -> bool {
    if !pattern.contains('[') {
        return true;
    }
    let pat: Vec<char> = pattern.chars().collect();
    let next_closing = next_unescaped_closing_brackets(&pat);
    let mut index = 0;
    while index < pat.len() {
        if pat[index] == '\\' {
            index = (index + 2).min(pat.len());
        } else if pat[index] == '[' {
            let Some((_, _, next)) = parse_class(&pat, index, &next_closing) else {
                return false;
            };
            index = next;
        } else {
            index += 1;
        }
    }
    true
}

fn segment_match(
    pat: &[char],
    text: &[char],
    pi: usize,
    ti: usize,
    next_closing: &[Option<usize>],
    memo: &mut std::collections::HashMap<(usize, usize), bool>,
) -> bool {
    if let Some(&v) = memo.get(&(pi, ti)) {
        return v;
    }
    let result = if pi == pat.len() {
        ti == text.len()
    } else {
        match pat[pi] {
            '*' => {
                (ti..=text.len()).any(|k| segment_match(pat, text, pi + 1, k, next_closing, memo))
            }
            '?' => ti < text.len() && segment_match(pat, text, pi + 1, ti + 1, next_closing, memo),
            '[' => match parse_class(pat, pi, next_closing) {
                Some((negated, items, next)) => {
                    ti < text.len()
                        && text[ti] != '/'
                        && (items
                            .iter()
                            .any(|&(lo, hi)| lo <= text[ti] && text[ti] <= hi)
                            != negated)
                        && segment_match(pat, text, next, ti + 1, next_closing, memo)
                }
                None => false,
            },
            '\\' => {
                if pi + 1 < pat.len() {
                    ti < text.len()
                        && text[ti] == pat[pi + 1]
                        && segment_match(pat, text, pi + 2, ti + 1, next_closing, memo)
                } else {
                    ti < text.len()
                        && text[ti] == '\\'
                        && segment_match(pat, text, pi + 1, ti + 1, next_closing, memo)
                }
            }
            c => {
                ti < text.len()
                    && text[ti] == c
                    && segment_match(pat, text, pi + 1, ti + 1, next_closing, memo)
            }
        }
    };
    memo.insert((pi, ti), result);
    result
}

fn segment_glob_match(pat_segment: &str, text_segment: &str) -> bool {
    let pat: Vec<char> = pat_segment.chars().collect();
    let text: Vec<char> = text_segment.chars().collect();
    let next_closing = if pat.contains(&'[') {
        next_unescaped_closing_brackets(&pat)
    } else {
        Vec::new()
    };
    segment_match(
        &pat,
        &text,
        0,
        0,
        &next_closing,
        &mut std::collections::HashMap::new(),
    )
}

fn path_match(pat: &[String], text: &[String], pi: usize, ti: usize) -> bool {
    if pi == pat.len() {
        return ti == text.len();
    }
    if pat[pi] == "**" {
        if pi == pat.len() - 1 {
            // Trailing `/**` (`/.+`) needs at least one segment; a
            // standalone `**` matches everything.
            return pi == 0 || ti < text.len();
        }
        // Leading `**/` or middle `/**/`: zero or more segments.
        return (ti..=text.len()).any(|k| path_match(pat, text, pi + 1, k));
    }
    ti < text.len()
        && segment_glob_match(&pat[pi], &text[ti])
        && path_match(pat, text, pi + 1, ti + 1)
}

fn rule_matches(rule: &GitignoreRule, rel_posix: &str) -> bool {
    if rule.pattern.is_empty() {
        return false;
    }
    let pat: Vec<String> = rule.pattern.split('/').map(str::to_string).collect();
    let text: Vec<String> = rel_posix.split('/').map(str::to_string).collect();
    if rule.anchored {
        path_match(&pat, &text, 0, 0)
    } else {
        (0..text.len().max(1)).any(|start| path_match(&pat, &text[start..], 0, 0))
    }
}

#[derive(PartialEq)]
enum EvalState {
    Ignored,
    Negated,
    Unmatched,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UserGitignoreChecker {
    pub cwd: PathBuf,
    pub git_root: Option<PathBuf>,
    /// Cwd `.gitignore` content with the managed block stripped.
    pub cwd_gitignore_content: Option<String>,
}

impl UserGitignoreChecker {
    pub fn new(cwd: &Path, git_root: Option<&Path>, cwd_gitignore_content: Option<&str>) -> Self {
        Self {
            cwd: crate::utils::paths::resolve_lexical(cwd),
            git_root: git_root.map(crate::utils::paths::resolve_lexical),
            cwd_gitignore_content: cwd_gitignore_content.map(strip_managed_block),
        }
    }

    fn top_dir(&self) -> PathBuf {
        self.git_root.clone().unwrap_or_else(|| self.cwd.clone())
    }

    fn rules_for_dir(&self, dir: &Path) -> Vec<GitignoreRule> {
        let resolved = crate::utils::paths::resolve_lexical(dir);
        // A missing/unreadable .gitignore contributes no rules.
        let disk_content;
        let content = if resolved == self.cwd {
            self.cwd_gitignore_content.as_deref()
        } else {
            disk_content = match read_regular_file_if_exists(&resolved.join(".gitignore")) {
                Ok(RegularRead::Ok(content)) => Some(content),
                _ => None,
            };
            disk_content.as_deref()
        };
        content.map(parse_gitignore_rules).unwrap_or_default()
    }

    fn evaluate_at(&self, target_abs: &Path, is_dir: bool, up_to_dir: &Path) -> EvalState {
        let top = self.top_dir();
        let rel_from_top = relative_posix(&top, up_to_dir);
        let mut dirs = vec![top.clone()];
        if !rel_from_top.is_empty() && rel_from_top != "." && !rel_from_top.starts_with("..") {
            let mut current = top;
            for segment in rel_from_top.split('/') {
                current.push(segment);
                dirs.push(current.clone());
            }
        }
        let mut state = EvalState::Unmatched;
        for base_dir in &dirs {
            let rules = self.rules_for_dir(base_dir);
            if rules.is_empty() {
                continue;
            }
            let rel = relative_posix(base_dir, target_abs);
            if rel.is_empty() || rel.starts_with("..") {
                continue;
            }
            for rule in &rules {
                if (!rule.dir_only || is_dir) && rule_matches(rule, &rel) {
                    state = if rule.negated {
                        EvalState::Negated
                    } else {
                        EvalState::Ignored
                    };
                }
            }
        }
        state
    }

    fn evaluate_path(&self, rel_path: &str, is_dir: bool) -> EvalState {
        let target_abs = crate::utils::paths::resolve_lexical(&self.cwd.join(rel_path));
        let top = self.top_dir();
        let rel_from_top = relative_posix(&top, &target_abs);
        if rel_from_top.is_empty() || rel_from_top.starts_with("..") {
            return EvalState::Unmatched;
        }
        let segments: Vec<&str> = rel_from_top.split('/').collect();
        let mut current = top.clone();
        for segment in &segments[..segments.len().saturating_sub(1)] {
            let child = current.join(*segment);
            if self.evaluate_at(&child, true, &current) == EvalState::Ignored {
                return EvalState::Ignored;
            }
            current = child;
        }
        let parent = target_abs.parent().map(Path::to_path_buf).unwrap_or(top);
        self.evaluate_at(&target_abs, is_dir, &parent)
    }

    /// Whether `rel_path` (POSIX, relative to `cwd`) is ignored by user
    /// `.gitignore` rules, following git's top-down pruning semantics.
    pub fn is_path_ignored(&self, rel_path: &str, is_dir: bool) -> bool {
        self.evaluate_path(rel_path, is_dir) == EvalState::Ignored
    }

    /// Whether a synced skill path is already covered by user rules —
    /// directly ignored, or explicitly negated inside an ignored folder.
    pub fn is_covered_by_user_rules(&self, rel_path: &str, is_dir: bool) -> bool {
        let state = self.evaluate_path(rel_path, is_dir);
        if state == EvalState::Ignored {
            return true;
        }
        if state != EvalState::Negated {
            return false;
        }
        let parent = posix_dirname(rel_path);
        if parent.is_empty() || parent == "." {
            return false;
        }
        self.evaluate_path(&format!("{parent}/{PROBE_NAME}"), is_dir) == EvalState::Ignored
    }
}

/// Normalize a relative path into a `.gitignore` entry anchored at cwd.
pub fn format_gitignore_entry(rel_path: &Path) -> String {
    let raw = rel_path.display().to_string();
    let posix = if cfg!(windows) { to_posix(&raw) } else { raw };
    format!("/{}", strip_slashes(&posix))
}

/// Extract the relative POSIX path from a managed-block entry.
pub fn parse_managed_entry_path(entry: &str) -> Option<String> {
    let stripped = strip_slashes(entry.trim());
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Whether any directory between `cwd` and `dirname(dest)` is a symlink.
pub fn has_symlink_parent_dir(dest: &Path, cwd: &Path) -> bool {
    let cwd_resolved = crate::utils::paths::resolve_lexical(cwd);
    let dest_resolved = crate::utils::paths::resolve_lexical(dest);
    let Some(parent) = dest_resolved.parent() else {
        return false;
    };
    let rel_parent = relative_posix(&cwd_resolved, parent);
    if !is_relative_path_inside(&rel_parent) {
        return false;
    }
    let mut current = cwd_resolved;
    for segment in rel_parent.split('/') {
        current.push(segment);
        if std::fs::symlink_metadata(&current)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

/// Inspect absolute paths written inside `cwd` and return normalized
/// POSIX entries for paths that exist and sit under no symlinked parent.
pub fn collect_installed_paths_for_gitignore(cwd: &Path, paths: &[String]) -> Vec<SyncedSkillPath> {
    let cwd_resolved = crate::utils::paths::resolve_lexical(cwd);
    let mut seen: HashSet<String> = HashSet::new();
    let mut candidates: Vec<(String, bool)> = Vec::new();
    for dest in paths {
        if !seen.insert(dest.clone()) {
            continue;
        }
        let dest_resolved = crate::utils::paths::resolve_lexical(Path::new(dest));
        let rel = relative_posix(&cwd_resolved, &dest_resolved);
        if !is_relative_path_inside(&rel) {
            continue;
        }
        if let Ok(stats) = std::fs::symlink_metadata(&dest_resolved) {
            if !has_symlink_parent_dir(&dest_resolved, &cwd_resolved) {
                add_candidate(&mut candidates, &rel, stats.is_dir());
            }
        }
    }
    candidates
        .into_iter()
        .map(|(rel_path, is_dir)| SyncedSkillPath { rel_path, is_dir })
        .collect()
}

fn reconcile_managed_gitignore(
    cwd: &Path,
    paths: &[SyncedSkillPath],
    decide_previous_entry: &dyn Fn(&str, Option<&Metadata>) -> Option<bool>,
    dry_run: bool,
    skip_when_no_git_or_file: bool,
) -> Result<UpdateSyncGitignoreResult> {
    let gitignore_path = cwd.join(".gitignore");
    let git_root = find_git_root(cwd);
    let existing_content: Option<String> = match read_regular_file_if_exists(&gitignore_path)? {
        RegularRead::Unsafe => return Ok(empty_result("unsafe")),
        RegularRead::Ok(content) => Some(content),
        RegularRead::Missing => None,
    };

    if skip_when_no_git_or_file && git_root.is_none() && existing_content.is_none() {
        return Ok(empty_result("skipped"));
    }

    let previous_entries: Vec<String> = match existing_content.as_deref() {
        Some(content) => {
            let (lines, _) = split_lines(content);
            match find_block(&lines) {
                BlockLookup::Malformed => return Ok(empty_result("malformed")),
                BlockLookup::Block(block) => block.entries,
                BlockLookup::None => Vec::new(),
            }
        }
        None => Vec::new(),
    };

    let mut candidates: Vec<(String, bool)> = Vec::new();
    for path in paths {
        if let Some(normalized) = parse_managed_entry_path(&path.rel_path) {
            add_candidate(&mut candidates, &normalized, path.is_dir);
        }
    }
    for entry in &previous_entries {
        let Some(normalized) = parse_managed_entry_path(entry) else {
            continue;
        };
        if candidates.iter().any(|(p, _)| p == &normalized) {
            continue;
        }
        let stats =
            std::fs::symlink_metadata(crate::utils::paths::resolve_lexical(&cwd.join(&normalized)))
                .ok();
        if let Some(keep_as_dir) = decide_previous_entry(&normalized, stats.as_ref()) {
            candidates.push((normalized, keep_as_dir));
        }
    }

    let checker = UserGitignoreChecker::new(cwd, git_root.as_deref(), existing_content.as_deref());
    let mut desired_entries: Vec<String> = Vec::new();
    for (rel_path, is_dir) in &candidates {
        if !checker.is_covered_by_user_rules(rel_path, *is_dir) {
            desired_entries.push(format!("/{}", strip_slashes(rel_path)));
        }
    }
    desired_entries.sort();

    let next_content = update_managed_block(existing_content.as_deref(), &desired_entries);
    let Some(next_content) = next_content else {
        return Ok(empty_result("unchanged"));
    };
    if existing_content.as_deref() == Some(next_content.as_str()) {
        return Ok(empty_result("unchanged"));
    }

    if !dry_run && !write_regular_file(&gitignore_path, &next_content)? {
        return Ok(empty_result("unsafe"));
    }

    let status = if existing_content.is_none() {
        "created"
    } else {
        "updated"
    };
    Ok(UpdateSyncGitignoreResult {
        status: status.to_string(),
        added: desired_entries
            .iter()
            .filter(|e| !previous_entries.contains(e))
            .cloned()
            .collect(),
        removed: previous_entries
            .iter()
            .filter(|e| !desired_entries.contains(e))
            .cloned()
            .collect(),
    })
}

/// Add installed skill paths into the managed section of `cwd/.gitignore`,
/// preserving existing managed entries and skipping user-ignored paths.
pub fn add_paths_to_gitignore(
    options: &AddPathsToGitignoreOptions,
) -> Result<UpdateSyncGitignoreResult> {
    if options.paths.is_empty() {
        return Ok(empty_result("unchanged"));
    }
    reconcile_managed_gitignore(
        &options.cwd,
        &options.paths,
        &|_normalized, stats| Some(stats.map(|s| s.is_dir()).unwrap_or(false)),
        false,
        false,
    )
}

/// Reconcile `cwd/.gitignore` with the current set of synced skill paths.
pub fn update_sync_gitignore(
    options: &UpdateSyncGitignoreOptions,
) -> Result<UpdateSyncGitignoreResult> {
    if options.mode == GitignoreMode::Off
        || (options.mode == GitignoreMode::Managed && options.frozen)
    {
        return Ok(empty_result("skipped"));
    }
    let known = &options.known_skills_dirs;
    let active = &options.active_skill_names;
    let preserved = &options.preserved_skill_names;
    let pruned = &options.pruned_paths;
    let dry_run = options.dry_run;
    reconcile_managed_gitignore(
        &options.cwd,
        &options.current_paths,
        &move |normalized_path: &str, stats: Option<&Metadata>| {
            if !known.contains(&posix_dirname(normalized_path)) {
                return Some(stats.map(|s| s.is_dir()).unwrap_or(false));
            }
            if let Some(stats) = stats {
                if dry_run && pruned.contains(normalized_path) {
                    return None;
                }
                return Some(stats.is_dir());
            }
            let skill_name = posix_basename(normalized_path);
            let is_still_relevant = active.contains(&skill_name) || preserved.contains(&skill_name);
            if is_still_relevant {
                Some(false)
            } else {
                None
            }
        },
        dry_run,
        options.mode == GitignoreMode::Managed,
    )
}
