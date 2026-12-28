//! Mirrors `src/ui/format`.

use std::path::{Path, PathBuf, MAIN_SEPARATOR_STR};

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

/// Shortens a path for display: replaces homedir with `~` and cwd with `.`.
/// Only whole path segments match, so `/Users/alex` is not shortened under
/// `HOME=/Users/al` (`Path::strip_prefix` is component-wise).
pub fn shorten_path(full_path: &Path, cwd: &Path) -> String {
    if let Some(home) = home_dir() {
        if let Ok(rest) = full_path.strip_prefix(&home) {
            return join_display("~", rest);
        }
    }
    if let Ok(rest) = full_path.strip_prefix(cwd) {
        return join_display(".", rest);
    }
    native_display(full_path)
}

/// Agent folders are declared with `/` (`.claude/skills`) and `Path::join`
/// keeps that, so Windows paths can mix separators. Upstream's `join`
/// normalizes them; do the same for display. No-op where `/` is native.
fn native_display(path: &Path) -> String {
    path.display().to_string().replace('/', MAIN_SEPARATOR_STR)
}

/// Like `shorten_path`, but omits the leading `./` for project-relative
/// paths (e.g. `.agents/skills`).
pub fn format_display_path(full_path: &Path, cwd: &Path) -> String {
    let shortened = shorten_path(full_path, cwd);
    match shortened.strip_prefix("./") {
        Some(rest) => rest.to_string(),
        None => shortened,
    }
}

/// `1 skill`, `2 skills`.
pub fn pluralize(count: usize, singular: &str) -> String {
    pluralize_as(count, singular, &format!("{singular}s"))
}

/// `pluralize` for words that do not just take an `s`.
pub fn pluralize_as(count: usize, singular: &str, plural: &str) -> String {
    format!("{count} {}", if count == 1 { singular } else { plural })
}

fn join_display(prefix: &str, rest: &Path) -> String {
    if rest.as_os_str().is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}/{}", native_display(rest))
    }
}

/// Formats a list of items, truncating if too many.
pub fn format_list(items: &[String], max_show: usize) -> String {
    if items.len() <= max_show {
        items.join(", ")
    } else {
        format!(
            "{} +{} more",
            items[..max_show].join(", "),
            items.len() - max_show
        )
    }
}

/// `"kebab-case"` -> `"Kebab Case"`, for plugin group headers.
/// Plugin names come from manifests in installed repositories, so strip
/// terminal escapes before they reach the terminal.
pub fn kebab_to_title(name: &str) -> String {
    crate::skills::sanitize::sanitize_metadata(name)
        .split('-')
        .map(capitalize_word)
        .collect::<Vec<_>>()
        .join(" ")
}

fn capitalize_word(word: &str) -> String {
    match word.chars().next() {
        None => String::new(),
        Some(first) => {
            let mut out: String = first.to_uppercase().collect();
            out.push_str(&word[first.len_utf8()..]);
            out
        }
    }
}
