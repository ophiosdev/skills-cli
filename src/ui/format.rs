//! Mirrors `src/ui/format`.

use std::path::{Path, PathBuf};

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
    full_path.display().to_string()
}

fn join_display(prefix: &str, rest: &Path) -> String {
    if rest.as_os_str().is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}/{}", rest.display())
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
