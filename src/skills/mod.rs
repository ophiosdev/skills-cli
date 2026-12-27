pub mod discovery;
pub mod frontmatter;
pub mod frontmatter_fast;
pub mod hash;
pub mod list_state;
pub mod package_field;
pub mod pipeline;
pub mod plugin_manifest;
pub mod relocation;
pub mod sanitize;
pub mod targets;

use std::path::{Path, PathBuf};

/// Lexically normalize a `/`-joined path, keeping leading `..` when relative.
pub(crate) fn normalize_joined(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if matches!(out.last(), Some(&last) if last != "..") {
                    out.pop();
                } else if !absolute {
                    out.push("..");
                }
            }
            s => out.push(s),
        }
    }
    let joined = out.join("/");
    if absolute {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// Upstream `path.join` for the parts used here.
pub(crate) fn lexical_join(base: &Path, parts: &[&str]) -> PathBuf {
    let mut s = base.to_string_lossy().into_owned();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        if !s.is_empty() && !s.ends_with('/') {
            s.push('/');
        }
        s.push_str(part);
    }
    // Verbatim Windows paths do not treat `/` as a separator.
    #[cfg(windows)]
    let s = s.replace('/', "\\");
    if s.is_empty() {
        PathBuf::from(".")
    } else {
        #[cfg(windows)]
        {
            crate::utils::paths::normalize_path(Path::new(&s))
        }
        #[cfg(not(windows))]
        {
            PathBuf::from(normalize_joined(&s))
        }
    }
}
