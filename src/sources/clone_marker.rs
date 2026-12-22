use crate::diagnostics::Result;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static CLONE_ROOTS: LazyLock<Mutex<HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn lock_roots() -> std::sync::MutexGuard<'static, HashSet<PathBuf>> {
    CLONE_ROOTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Record a directory created by `clone_repo()` as a trusted clone root for
/// the current process. Stored in memory (never on disk) so a local source
/// cannot forge clone provenance by shipping a marker file.
pub fn mark_clone(dir: &Path) -> Result<()> {
    if let Ok(real_path) = std::fs::canonicalize(dir) {
        lock_roots().insert(real_path);
    }
    Ok(())
}

pub fn unmark_clone(dir: &Path) -> Result<()> {
    let key =
        std::fs::canonicalize(dir).unwrap_or_else(|_| crate::utils::paths::resolve_lexical(dir));
    lock_roots().remove(&key);
    Ok(())
}

pub fn find_clone_root(path: &Path) -> Option<PathBuf> {
    let roots = lock_roots();
    if roots.is_empty() {
        return None;
    }
    let mut dir = std::fs::canonicalize(path).ok()?;
    loop {
        if roots.contains(&dir) {
            return Some(dir);
        }
        let git_entry_is_dir = std::fs::symlink_metadata(dir.join(".git"))
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        if git_entry_is_dir {
            return None;
        }
        let parent = dir.parent()?;
        if parent == dir {
            return None;
        }
        dir = parent.to_path_buf();
    }
}
