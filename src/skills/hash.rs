//! Port of `src/skills/hash`.
use crate::diagnostics::{Diagnostic, Result};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HashedFile {
    pub path: String,
    pub content: Vec<u8>,
}

const EXCLUDE_FILES: &[&str] = &["metadata.json"];
const EXCLUDE_DIRS: &[&str] = &[".git", "__pycache__", "__pypackages__"];

fn diag(message: String) -> Diagnostic {
    Diagnostic::new("SKILLS_HASH_FAILED", message)
}

/// Whether the installer leaves out an entry named `name`.
pub fn is_excluded(name: &str, is_directory: bool) -> bool {
    EXCLUDE_FILES.contains(&name) || (is_directory && EXCLUDE_DIRS.contains(&name))
}

/// `is_excluded()` for a file path relative to the skill folder.
pub fn is_excluded_path(relative_path: &str) -> bool {
    let parts: Vec<&str> = relative_path
        .split(['\\', '/'])
        .filter(|p| !p.is_empty())
        .collect();
    let len = parts.len();
    parts
        .iter()
        .enumerate()
        .any(|(index, part)| is_excluded(part, index < len - 1))
}

fn normalize_line_endings(content: &[u8]) -> Vec<u8> {
    if content.contains(&0) {
        return content.to_vec();
    }
    if !content.windows(2).any(|w| w == b"\r\n") {
        return content.to_vec();
    }
    let mut out = Vec::with_capacity(content.len());
    let mut i = 0;
    while i < content.len() {
        if content[i] == b'\r' && i + 1 < content.len() && content[i + 1] == b'\n' {
            out.push(b'\n');
            i += 2;
        } else {
            out.push(content[i]);
            i += 1;
        }
    }
    out
}

/// Hash a skill's files: sorted by UTF-8 path bytes, framed `path NUL len NUL content`.
pub fn hash_skill_files(files: &[HashedFile]) -> Result<String> {
    let mut entries: Vec<(Vec<u8>, Vec<u8>)> = files
        .iter()
        .map(|f| {
            (
                f.path.replace('\\', "/").into_bytes(),
                normalize_line_endings(&f.content),
            )
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (path, content) in &entries {
        hasher.update(path);
        hasher.update(b"\0");
        hasher.update(content.len().to_string().as_bytes());
        hasher.update(b"\0");
        hasher.update(content);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Hash the files the installer would write for the skill folder at `skill_dir`.
pub fn compute_skill_folder_hash(skill_dir: &Path) -> Result<String> {
    hash_skill_files(&collect_skill_folder_files(skill_dir)?)
}

/// Compute the same deterministic hash for one skill entry file.
pub fn compute_skill_file_hash(skill_dir: &Path, skill_file_name: &str) -> Result<String> {
    let content =
        std::fs::read(skill_dir.join(skill_file_name)).map_err(|e| diag(format!("{e}")))?;
    hash_skill_files(&[HashedFile {
        path: skill_file_name.to_string(),
        content,
    }])
}

fn clone_root(skill_dir: &Path) -> Option<PathBuf> {
    // `find_clone_root` is owned by `sources::clone_marker`; tolerate its stub.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::sources::clone_marker::find_clone_root(skill_dir)
    }));
    result.unwrap_or_default()
}

/// The root symlinks may point into without being skipped.
pub fn link_root(skill_dir: &Path) -> Result<PathBuf> {
    if let Some(root) = clone_root(skill_dir) {
        return Ok(root);
    }
    std::fs::canonicalize(skill_dir).map_err(|e| diag(format!("{e}")))
}

/// Whether `target` is `root` or lives inside it, outside any `.git` folder.
pub fn is_allowed_link_target(root: &Path, target: &Path) -> bool {
    if target != root && !target.starts_with(root) {
        return false;
    }
    match target.strip_prefix(root) {
        Ok(rel) => !rel
            .components()
            .any(|c| c.as_os_str().to_string_lossy().to_lowercase() == ".git"),
        Err(_) => false,
    }
}

struct DirEntry {
    name: String,
    is_dir: bool,
    is_symlink: bool,
    is_file: bool,
    path: PathBuf,
}

/// The files `compute_skill_folder_hash()` hashes for the skill folder at `skill_dir`.
pub fn collect_skill_folder_files(skill_dir: &Path) -> Result<Vec<HashedFile>> {
    let real_skill_dir = std::fs::canonicalize(skill_dir).map_err(|e| diag(format!("{e}")))?;
    let root = clone_root(skill_dir).unwrap_or_else(|| real_skill_dir.clone());
    let mut files = Vec::new();
    let ancestors = HashSet::new();
    collect_files(
        skill_dir,
        &real_skill_dir,
        "",
        &root,
        &ancestors,
        &mut files,
    )?;
    Ok(files)
}

fn collect_files(
    dir: &Path,
    real_dir: &Path,
    prefix: &str,
    root: &Path,
    ancestors: &HashSet<PathBuf>,
    results: &mut Vec<HashedFile>,
) -> Result<()> {
    if ancestors.contains(real_dir) {
        return Ok(());
    }
    let mut branch = ancestors.clone();
    branch.insert(real_dir.to_path_buf());
    let read = std::fs::read_dir(dir).map_err(|e| diag(format!("{e}")))?;
    let mut entries: Vec<DirEntry> = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| diag(format!("{e}")))?;
        let ft = entry.file_type().map_err(|e| diag(format!("{e}")))?;
        entries.push(DirEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir: ft.is_dir(),
            is_symlink: ft.is_symlink(),
            is_file: ft.is_file(),
            path: entry.path(),
        });
    }
    for entry in entries {
        if is_excluded(&entry.name, entry.is_dir) {
            continue;
        }
        let relative_path = format!("{prefix}{}", entry.name);
        let mut is_directory = entry.is_dir;
        let mut child_real: Option<PathBuf> = None;
        if entry.is_symlink {
            let target = match std::fs::canonicalize(&entry.path) {
                Ok(t) => t,
                Err(_) => continue,
            };
            if !is_allowed_link_target(root, &target) {
                continue;
            }
            is_directory = target.is_dir();
            if is_directory && is_excluded(&entry.name, true) {
                continue;
            }
            child_real = Some(target);
        } else if !is_directory && !entry.is_file {
            continue;
        }
        if is_directory {
            let child_real_dir = child_real.unwrap_or_else(|| real_dir.join(&entry.name));
            collect_files(
                &entry.path,
                &child_real_dir,
                &format!("{relative_path}/"),
                root,
                &branch,
                results,
            )?;
        } else {
            let content = std::fs::read(&entry.path).map_err(|e| diag(format!("{e}")))?;
            results.push(HashedFile {
                path: relative_path,
                content,
            });
        }
    }
    Ok(())
}
