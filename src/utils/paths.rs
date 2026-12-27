use std::path::{Component, Path, PathBuf};

/// Lexically resolve `candidate` against `base` and normalize `.`/`..`.
pub(crate) fn resolve_path(base: &Path, candidate: &Path) -> PathBuf {
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        base.join(candidate)
    };
    normalize_path(&joined)
}

pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Lexically absolutize `path` against the process cwd (no symlink chasing).
pub(crate) fn resolve_lexical(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    out
}

/// Lexically join `target` onto `base` (when relative) and fold `.`/`..`.
pub(crate) fn resolve_lexical_join(base: &Path, target: &Path) -> PathBuf {
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::RootDir => out.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
            Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    out
}

/// `tryRealpathSync`: resolved path, `''` on ENOENT, or `null` otherwise.
pub(crate) fn try_realpath_sync(target: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(target).ok()
}

pub(crate) fn is_within_root(real_root: &Path, resolved: &Path) -> bool {
    resolved == real_root || resolved.starts_with(real_root)
}

fn is_realpath_within(real_root: &Path, target: &Path) -> bool {
    match try_realpath_sync(target) {
        Some(resolved) => is_within_root(real_root, &resolved),
        None => false,
    }
}

pub(crate) fn is_skill_within(real_root: &Path, skill_dir: &Path, skill_md_file: &str) -> bool {
    is_realpath_within(real_root, skill_dir)
        && is_realpath_within(real_root, &skill_dir.join(skill_md_file))
}

/// Path rendering with native separators (multi-component rel joins can
/// otherwise leave `/` segments in Windows paths).
pub(crate) fn display_path(path: &Path) -> String {
    let s = path.display().to_string();
    if cfg!(windows) {
        s.replace('/', "\\")
    } else {
        s
    }
}
