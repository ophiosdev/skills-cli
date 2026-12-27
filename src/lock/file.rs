use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LockFileShape {
    pub version: u64,
    #[serde(default)]
    pub skills: Map<String, Value>,
}

static RANDOM_COUNTER: AtomicU64 = AtomicU64::new(0);

fn random_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let counter = RANDOM_COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let mixed = nanos ^ counter.rotate_left(23) ^ ((std::process::id() as u64) << 32);
    format!("{:012x}", mixed & 0xFFFF_FFFF_FFFF)
}

pub fn is_io_error_code(code: &str, codes: &[&str]) -> bool {
    codes.contains(&code)
}

pub(crate) fn io_diagnostic(error: &std::io::Error) -> Diagnostic {
    Diagnostic::new("SKILLS_IO_ERROR", error.to_string())
}

pub(crate) fn invalid_lock_diagnostic(code: &str, path: &Path, reason: &str) -> Diagnostic {
    Diagnostic::new(
        code,
        format!(
            "Invalid {}: {}. Fix or delete the file, then retry.",
            path.display(),
            reason
        ),
    )
}

pub(crate) fn invalid_code_for_lock_path(path: &Path) -> &'static str {
    match path.file_name().and_then(|n| n.to_str()) {
        Some(".skill-lock.json") => "SKILLS_INVALID_GLOBAL_LOCK",
        _ => "SKILLS_INVALID_LOCAL_LOCK",
    }
}

fn busy_diagnostic(path: &Path) -> Diagnostic {
    match path.file_name().and_then(|n| n.to_str()) {
        Some(p) if p.starts_with(".skill-lock.json") => Diagnostic::new(
            "SKILLS_GLOBAL_LOCK_BUSY",
            format!(
                "Timed out waiting for {}: another skills process is updating the global skill lock. If none is running, delete the file, then retry.",
                path.display()
            ),
        ),
        _ => Diagnostic::new(
            "SKILLS_LOCAL_LOCK_BUSY",
            format!(
                "Timed out waiting for {}: another skills process is updating skills-lock.json. If none is running, delete the file, then retry.",
                path.display()
            ),
        ),
    }
}

/// Read and shape-validate a lock file as raw JSON.
/// `Ok(None)` when the file does not exist; JSON/shape problems become
/// `invalid_code`; other I/O errors propagate as `SKILLS_IO_ERROR`.
pub(crate) fn read_lock_json(path: &Path, invalid_code: &str) -> Result<Option<Value>> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_diagnostic(&error)),
    };
    let parsed: Value = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(error) => {
            return Err(invalid_lock_diagnostic(
                invalid_code,
                path,
                &error.to_string(),
            ));
        }
    };
    let is_shape = parsed.is_object()
        && parsed
            .get("version")
            .map(|v| v.is_number())
            .unwrap_or(false)
        && parsed.get("skills").map(|v| v.is_object()).unwrap_or(false);
    if !is_shape {
        return Err(invalid_lock_diagnostic(
            invalid_code,
            path,
            "expected an object with \"version\" and \"skills\"",
        ));
    }
    if let Some(skills) = parsed.get("skills").and_then(|v| v.as_object()) {
        if let Some(bad) = skills.iter().find(|(_, entry)| !entry.is_object()) {
            return Err(invalid_lock_diagnostic(
                invalid_code,
                path,
                &format!(
                    "skill entry \"{}\" is not an object",
                    crate::skills::sanitize::sanitize_metadata(bad.0)
                ),
            ));
        }
    }
    Ok(Some(parsed))
}

pub fn read_lock_file(path: &Path) -> Result<LockFileShape> {
    let code = invalid_code_for_lock_path(path);
    match read_lock_json(path, code)? {
        None => Ok(LockFileShape::default()),
        Some(value) => {
            let version = value
                .get("version")
                .and_then(|v| {
                    v.as_u64().or_else(|| {
                        v.as_f64().and_then(|f| {
                            if f.fract() == 0.0 && f >= 0.0 {
                                Some(f as u64)
                            } else {
                                None
                            }
                        })
                    })
                })
                .unwrap_or(0);
            let mut skills = Map::new();
            if let Some(obj) = value.get("skills").and_then(|v| v.as_object()) {
                for (key, entry) in obj {
                    skills.insert(key.clone(), entry.clone());
                }
            }
            Ok(LockFileShape { version, skills })
        }
    }
}

/// Recursively rebuild a JSON value with object keys sorted at every level.
pub(crate) fn sort_json_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map
                .iter()
                .map(|(key, entry)| (key.clone(), sort_json_value(entry)))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let mut sorted = Map::new();
            for (key, entry) in entries {
                sorted.insert(key, entry);
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_json_value).collect()),
        other => other.clone(),
    }
}

pub(crate) fn stringify_sorted_value(value: &Value) -> Result<String> {
    serde_json::to_string_pretty(&sort_json_value(value))
        .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))
}

pub fn stringify_lock(lock: &LockFileShape) -> Result<String> {
    let value = serde_json::to_value(lock)
        .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
    stringify_sorted_value(&value)
}

/// Write any serializable lock value with sorted keys and a trailing newline.
pub(crate) fn write_lock_value(path: &Path, value: &Value) -> Result<()> {
    write_file_atomic(path, &format!("{}\n", stringify_sorted_value(value)?))
}

pub(crate) fn write_serializable_lock<T: Serialize>(path: &Path, lock: &T) -> Result<()> {
    let value = serde_json::to_value(lock)
        .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
    write_lock_value(path, &value)
}

pub fn write_lock_file(path: &Path, lock: &LockFileShape) -> Result<()> {
    write_file_atomic(path, &format!("{}\n", stringify_lock(lock)?))
}

pub fn write_file_atomic(path: &Path, content: &str) -> Result<()> {
    // Preserve write-permission errors on read-only lock files across POSIX
    // (where rename mutates the parent dir).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            if metadata.permissions().mode() & 0o222 == 0 {
                return Err(io_diagnostic(&std::io::Error::from_raw_os_error(13)));
            }
        }
    }
    #[cfg(not(unix))]
    {
        if let Ok(metadata) = std::fs::metadata(path) {
            if metadata.permissions().readonly() {
                let error =
                    std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Permission denied");
                return Err(io_diagnostic(&error));
            }
        }
    }

    // Replace a symlink's target rather than replacing the symlink itself.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let temp_path = PathBuf::from(format!(
        "{}.{}.{}.tmp",
        target.display(),
        std::process::id(),
        random_suffix()
    ));
    let write_result = (|| -> std::io::Result<()> {
        std::fs::write(&temp_path, content)?;
        #[cfg(windows)]
        {
            let mut attempt = 1;
            loop {
                match std::fs::rename(&temp_path, &target) {
                    Ok(()) => return Ok(()),
                    // Stable stand-in for the nightly-only
                    // ErrorKind::Uncategorized name: retry on access-denied
                    // kind plus raw codes 5 (ERROR_ACCESS_DENIED), 32
                    // (ERROR_SHARING_VIOLATION), 303 (ERROR_DELETE_PENDING).
                    Err(error)
                        if attempt < 5
                            && (error.kind() == std::io::ErrorKind::PermissionDenied
                                || matches!(error.raw_os_error(), Some(5 | 32 | 303))) =>
                    {
                        std::thread::sleep(Duration::from_millis(15 * attempt));
                        attempt += 1;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        #[cfg(not(windows))]
        {
            std::fs::rename(&temp_path, &target)
        }
    })();
    match write_result {
        Ok(()) => Ok(()),
        Err(error) => {
            // Best-effort temp cleanup; the original write error is returned.
            let _ = std::fs::remove_file(&temp_path);
            Err(io_diagnostic(&error))
        }
    }
}

fn break_stale_lock(mutex_path: &Path, stale_modified: SystemTime) {
    let claimed_path = PathBuf::from(format!(
        "{}.{}.{}.stale",
        mutex_path.display(),
        std::process::id(),
        random_suffix()
    ));
    if std::fs::rename(mutex_path, &claimed_path).is_err() {
        return;
    }
    if let Ok(moved) = std::fs::metadata(&claimed_path) {
        if let Ok(moved_modified) = moved.modified() {
            if moved_modified != stale_modified {
                // Best-effort restore if the lock was refreshed after the claim.
                let _ = std::fs::hard_link(&claimed_path, mutex_path);
            }
        }
    }
    // Best-effort cleanup of the claimed stale lock; callers retry acquisition.
    let _ = std::fs::remove_file(&claimed_path);
}

struct MutexGuard(PathBuf);
impl Drop for MutexGuard {
    fn drop(&mut self) {
        // Best-effort unlock in Drop: must never panic, even unwinding.
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn with_file_lock<T>(path: &Path, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    let mutex_path = PathBuf::from(format!("{}.lock", absolute.display()));
    let deadline = Instant::now() + Duration::from_millis(10_000);

    loop {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&mutex_path)
        {
            Ok(_handle) => break,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Ok(metadata) = std::fs::metadata(&mutex_path) {
                    if let Ok(modified) = metadata.modified() {
                        if modified
                            .elapsed()
                            .map(|age| age > Duration::from_millis(5_000))
                            .unwrap_or(false)
                        {
                            break_stale_lock(&mutex_path, modified);
                            continue;
                        }
                    }
                }
                if Instant::now() >= deadline {
                    return Err(busy_diagnostic(&mutex_path));
                }
                let jitter = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| (d.subsec_nanos() % 15) as u64)
                    .unwrap_or(0);
                std::thread::sleep(Duration::from_millis(10 + jitter));
            }
            #[cfg(windows)]
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                // Previous holder may still be deleting the mutex.
                if Instant::now() >= deadline {
                    return Err(busy_diagnostic(&mutex_path));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(io_diagnostic(&error)),
        }
    }

    let _guard = MutexGuard(mutex_path);
    f()
}
