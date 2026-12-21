use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const SKILLS_SH_CONFIG_FILE: &str = "skills.sh.json";

// Mirrors how skills.sh reads a skill folder and hashes it for pack pins.
const BINARY_EXTENSIONS: &[&str] = &[
    ".png",
    ".jpg",
    ".jpeg",
    ".gif",
    ".webp",
    ".ico",
    ".pdf",
    ".zip",
    ".gz",
    ".tgz",
    ".mp4",
    ".mov",
    ".mp3",
    ".wav",
    ".woff",
    ".woff2",
    ".ttf",
    ".otf",
    ".wasm",
    ".parquet",
    ".arrow",
    ".pickle",
    ".pkl",
    ".npy",
    ".npz",
    ".model",
    ".onnx",
    ".pt",
    ".pth",
    ".h5",
    ".hdf5",
    ".safetensors",
];

const EXCLUDED_SEGMENTS: &[&str] = &[
    ".git",
    "node_modules",
    ".next",
    "dist",
    "build",
    "__pycache__",
    ".venv",
    "venv",
];

/// The root path of the skills.sh Pack containing this URL (`/p/<id>`).
pub fn get_skills_sh_pack_path(hostname: &str, pathname: &str) -> Option<String> {
    if hostname != "skills.sh" && hostname != "www.skills.sh" {
        return None;
    }
    let rest = pathname.strip_prefix("/p/")?;
    let segment = rest.split('/').next()?;
    if segment.is_empty() {
        None
    } else {
        Some(format!("/p/{segment}"))
    }
}

fn posix_normalize(path: &str) -> String {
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
            other => out.push(other),
        }
    }
    let joined = out.join("/");
    if absolute {
        if joined.is_empty() {
            "/".to_owned()
        } else {
            format!("/{joined}")
        }
    } else if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}

/// Parse the `paths` field of a skills.sh.json file into normalized,
/// repo-relative POSIX paths. Entries must start with './' and stay inside
/// the repo; repo-root entries are dropped. Invalid input yields [].
pub fn parse_skills_sh_paths(content: &str) -> Vec<String> {
    let Ok(config) = serde_json::from_str::<serde_json::Value>(content) else {
        return Vec::new();
    };
    let Some(obj) = config.as_object() else {
        return Vec::new();
    };
    let Some(paths) = obj.get("paths").and_then(|p| p.as_array()) else {
        return Vec::new();
    };
    let mut result: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for entry in paths {
        let Some(entry) = entry.as_str() else {
            continue;
        };
        // Backslashes are not separators on POSIX; reject them so Windows
        // cannot treat "./a\..\..\.." as a path traversal.
        if !entry.starts_with("./") || entry.contains('\\') {
            continue;
        }
        let normalized = posix_normalize(entry).trim_end_matches('/').to_owned();
        if normalized.is_empty()
            || normalized == "."
            || normalized == ".."
            || normalized.starts_with("../")
            || normalized.starts_with('/')
        {
            continue;
        }
        if seen.insert(normalized.clone()) {
            result.push(normalized);
        }
    }
    result
}

/// Read skills.sh.json from `base_path` and return the skill container
/// directories it declares. Returns [] when missing, invalid, or the
/// config file resolves (via symlink) outside `base_path`.
pub fn get_skills_sh_search_dirs(base_path: &Path) -> Vec<PathBuf> {
    let Ok(real_base) = std::fs::canonicalize(base_path) else {
        return Vec::new();
    };
    let config_path = base_path.join(SKILLS_SH_CONFIG_FILE);
    let Ok(real_config) = std::fs::canonicalize(&config_path) else {
        return Vec::new();
    };
    let base_str = real_base.to_string_lossy().into_owned();
    let base_prefix = if base_str.ends_with(std::path::MAIN_SEPARATOR) {
        base_str.clone()
    } else {
        format!("{base_str}{}", std::path::MAIN_SEPARATOR)
    };
    let config_str = real_config.to_string_lossy().into_owned();
    if config_str != base_str && !config_str.starts_with(&base_prefix) {
        return Vec::new();
    }
    let Ok(content) = std::fs::read_to_string(&real_config) else {
        return Vec::new();
    };
    parse_skills_sh_paths(&content)
        .into_iter()
        .map(|dir| base_path.join(dir))
        .collect()
}

fn get_extension(path: &str) -> String {
    let base_name = path.rsplit('/').next().unwrap_or("");
    let lower = base_name.to_lowercase();
    match lower.rfind('.') {
        Some(dot) => lower[dot..].to_owned(),
        None => String::new(),
    }
}

fn collect_files(root_dir: &Path, current_dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(current_dir) else {
        return;
    };
    let mut entries: Vec<_> = read.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let full_path = entry.path();
        // lstat: symlinks are skipped, as skills.sh only reads regular files.
        let Ok(link_info) = std::fs::symlink_metadata(&full_path) else {
            continue;
        };
        if link_info.file_type().is_symlink() {
            continue;
        }
        if link_info.is_dir() {
            if !EXCLUDED_SEGMENTS.contains(&name.as_str()) {
                collect_files(root_dir, &full_path, out);
            }
        } else if link_info.is_file() {
            let relative = full_path
                .strip_prefix(root_dir)
                .unwrap_or(&full_path)
                .to_string_lossy()
                .replace('\\', "/");
            if BINARY_EXTENSIONS.contains(&get_extension(&relative).as_str()) {
                continue;
            }
            out.push(full_path);
        }
    }
}

/// The skill folder's files as skills.sh reads them (text only, no
/// symlinks, no excluded dirs). Returns file paths in walk order.
pub fn collect_skills_sh_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files);
    files
}

/// Decimal bytes of `n` in `buf` (20 bytes cover any usize). Reused scratch
/// space, rewritten from the end on each call.
fn decimal_bytes(mut n: usize, buf: &mut [u8; 20]) -> &[u8] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    &buf[i..]
}

/// skills.sh unambiguous tree hash (`skills-sh-tree-v2`), which pack
/// pointers pin. Every path and body is length-prefixed and files sort by
/// path, so no two different trees share an input.
pub fn compute_skills_sh_tree_hash(files: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    let mut num_buf = [0u8; 20];
    hasher.update(b"skills-sh-tree-v2\n");
    hasher.update(decimal_bytes(sorted.len(), &mut num_buf));
    hasher.update(b"\n");
    for (path, contents) in sorted {
        hasher.update(decimal_bytes(path.len(), &mut num_buf));
        hasher.update(b"\n");
        hasher.update(path.as_bytes());
        hasher.update(decimal_bytes(contents.len(), &mut num_buf));
        hasher.update(b"\n");
        hasher.update(contents.as_bytes());
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for b in hasher.finalize() {
        out.push(HEX[usize::from(b >> 4)] as char);
        out.push(HEX[usize::from(b & 0xf)] as char);
    }
    out
}
