//! Port of `src/sources/download`: direct SKILL.md / archive downloads
//! with wire-byte and extraction limits, path-traversal and link safety,
//! and the `SKILLS_DOWNLOAD_URL` transport-rewrite seam.
use crate::diagnostics::{Diagnostic, Result, REJECTED_ARCHIVE_DIAGNOSTIC_CODES};
use crate::lock::global::{get_gitea_token, gitea_authorization_header};
use crate::skills::frontmatter_fast::parse_frontmatter_async;
use crate::sources::archive::{
    has_drive_prefix, read_zip_archive_full, unsafe_archive_path, ArchiveLimits, ArchivePathTracker,
};
use crate::utils::concurrency::parse_strict_positive;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

const DEFAULT_DOWNLOAD_MAX_BYTES: u64 = 10 * 1024 * 1024;
const DEFAULT_EXTRACT_MAX_BYTES: u64 = 25 * 1024 * 1024;
const DEFAULT_EXTRACT_MAX_FILES: u64 = 1000;
const FETCH_TIMEOUT_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadedSource {
    pub root_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub kind: String,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadSourceOptions {
    pub download_max_bytes: Option<u64>,
    pub extract_max_bytes: Option<u64>,
    pub extract_max_files: Option<usize>,
}

#[derive(Clone, Copy)]
struct DownloadLimits {
    download_max_bytes: u64,
    extract_max_bytes: u64,
    extract_max_files: u64,
}

fn diag(code: &str, message: String) -> Diagnostic {
    Diagnostic::new(code, message)
}

/// `parseInt(s, 10)` prefix semantics (upstream); None when NaN.
fn parse_int_prefix(s: &str) -> Option<i64> {
    let trimmed = s.trim_start();
    let (sign, rest) = if let Some(r) = trimmed.strip_prefix('-') {
        (-1i64, r)
    } else if let Some(r) = trimmed.strip_prefix('+') {
        (1i64, r)
    } else {
        (1i64, trimmed)
    };
    let mut value: i64 = 0;
    let mut seen = false;
    for c in rest.chars() {
        let Some(d) = c.to_digit(10) else { break };
        seen = true;
        value = value.saturating_mul(10).saturating_add(i64::from(d));
    }
    if seen {
        Some(sign * value)
    } else {
        None
    }
}

fn resolve_limit(env_name: &str, option_value: Option<u64>, fallback: u64) -> u64 {
    let default_value = match option_value {
        Some(v) if v > 0 => v,
        _ => fallback,
    };
    if let Ok(env_value) = std::env::var(env_name) {
        if let Some(parsed) = parse_strict_positive(&env_value) {
            return parsed;
        }
    }
    default_value
}

fn resolve_extract_files_limit(options: &DownloadSourceOptions) -> u64 {
    let opt = options
        .extract_max_files
        .and_then(|v| u64::try_from(v).ok());
    resolve_limit("SKILLS_EXTRACT_MAX_FILES", opt, DEFAULT_EXTRACT_MAX_FILES)
}

// ---------------------------------------------------------------------------
// URL helpers (seam rewrite + Gitea host detection)
// ---------------------------------------------------------------------------

struct UrlParts {
    scheme: String,
    authority: String,
    hostname: String,
    path_and_query: String,
}

fn split_url(url: &str) -> Option<UrlParts> {
    let scheme_end = url.find("://")?;
    let scheme = &url[..scheme_end];
    if scheme.is_empty()
        || scheme
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphabetic())
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority_raw = &rest[..authority_end];
    let authority = match authority_raw.rfind('@') {
        Some(at) => &authority_raw[at + 1..],
        None => authority_raw,
    };
    if authority.is_empty() {
        return None;
    }
    let hostname = if let Some(stripped) = authority.strip_prefix('[') {
        stripped
            .split(']')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    } else {
        authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let tail = &rest[authority_end..];
    let path_and_query = tail.split('#').next().unwrap_or("").to_string();
    Some(UrlParts {
        scheme: scheme.to_ascii_lowercase(),
        authority: authority.to_string(),
        hostname,
        path_and_query,
    })
}

/// `SKILLS_DOWNLOAD_URL` seam: rewrite scheme+authority only, preserving
/// the original path and query (transport rewrite, never lock identity).
fn rewrite_transport_url(url: &str) -> String {
    let Ok(seam) = std::env::var("SKILLS_DOWNLOAD_URL") else {
        return url.to_string();
    };
    let seam_trimmed = seam.trim();
    if seam_trimmed.is_empty() {
        return url.to_string();
    }
    let (Some(seam_parts), Some(orig)) = (split_url(seam_trimmed), split_url(url)) else {
        return url.to_string();
    };
    let seam_base = format!(
        "{}://{}{}",
        seam_parts.scheme,
        seam_parts.authority,
        seam_parts.path_and_query.trim_end_matches('/')
    );
    let path = if orig.path_and_query.is_empty() {
        "/".to_string()
    } else if orig.path_and_query.starts_with('/') {
        orig.path_and_query.clone()
    } else {
        format!("/{}", orig.path_and_query)
    };
    format!("{seam_base}{path}")
}

fn gitea_download_headers(original_url: &str) -> Vec<(String, String)> {
    let Some(parts) = split_url(original_url) else {
        return Vec::new();
    };
    if !crate::sources::gitea_host::is_gitea_host(&parts.hostname) {
        return Vec::new();
    }
    let token = get_gitea_token();
    match gitea_authorization_header(token.as_deref()) {
        Some(auth) => vec![("Authorization".to_string(), auth)],
        None => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Download to file with wire-byte limit
// ---------------------------------------------------------------------------

fn too_large_diag(max_bytes: u64) -> Diagnostic {
    diag(
        "SKILLS_DOWNLOAD_TOO_LARGE",
        format!(
            "Download is larger than {max_bytes} bytes. Set SKILLS_DOWNLOAD_MAX_BYTES to override."
        ),
    )
}

fn download_to_file(
    transport_url: &str,
    original_url: &str,
    target_file: &Path,
    max_bytes: u64,
) -> Result<()> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(FETCH_TIMEOUT_MS)))
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut request = agent.get(transport_url);
    for (name, value) in gitea_download_headers(original_url) {
        request = request.header(name, value);
    }
    let response = match request.call() {
        Ok(r) => r,
        Err(e) => {
            return Err(diag(
                "SKILLS_DOWNLOAD_HTTP_ERROR",
                format!("Download failed: {e}"),
            ));
        }
    };
    let (parts, body) = response.into_parts();
    let status = parts.status.as_u16();
    if !(200..300).contains(&status) {
        return Err(diag(
            "SKILLS_DOWNLOAD_HTTP_ERROR",
            format!("Download failed with HTTP {status}"),
        ));
    }
    if let Some(raw_len) = parts.headers.get("content-length") {
        if let Ok(text) = raw_len.to_str() {
            if let Some(declared) = parse_int_prefix(text) {
                if declared > 0 && declared as u64 > max_bytes {
                    return Err(too_large_diag(max_bytes));
                }
            }
        }
    }
    let mut reader = body.into_reader();
    let mut file = std::fs::File::create(target_file).map_err(|e| {
        diag(
            "SKILLS_DOWNLOAD_HTTP_ERROR",
            format!("Download failed: {e}"),
        )
    })?;
    let mut downloaded: u64 = 0;
    let mut buf = [0u8; 32 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                downloaded = downloaded.saturating_add(n as u64);
                if downloaded > max_bytes {
                    return Err(too_large_diag(max_bytes));
                }
                file.write_all(&buf[..n]).map_err(|e| {
                    diag(
                        "SKILLS_DOWNLOAD_HTTP_ERROR",
                        format!("Download failed: {e}"),
                    )
                })?;
            }
            Err(e) => {
                return Err(diag(
                    "SKILLS_DOWNLOAD_HTTP_ERROR",
                    format!(
                        "Download failed: incomplete response body (truncated, unexpected EOF; content-length mismatch): {e}"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn is_valid_skill_markdown(file_path: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(file_path) else {
        return false;
    };
    match parse_frontmatter_async(&content) {
        Ok(parsed) => {
            parsed.data.get("name").is_some_and(|v| v.is_string())
                && parsed
                    .data
                    .get("description")
                    .is_some_and(|v| v.is_string())
        }
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// Path safety (lexical, Upstream resolve/normalize semantics)
// ---------------------------------------------------------------------------

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => out.push("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(seg) => out.push(seg),
            Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    out
}

fn is_path_safe(base_path: &Path, target_path: &Path) -> bool {
    let base = lexical_normalize(base_path);
    let target = lexical_normalize(target_path);
    if target == base {
        return true;
    }
    let mut prefix = base.as_os_str().to_os_string();
    prefix.push(std::path::MAIN_SEPARATOR.to_string());
    target
        .as_os_str()
        .to_string_lossy()
        .starts_with(&prefix.to_string_lossy().into_owned())
}

fn validate_archive_path(entry_path: &str) -> Option<String> {
    if entry_path.is_empty() || entry_path.contains('\0') {
        return None;
    }
    let path = entry_path.replace('\\', "/");
    if path.starts_with('/') || has_drive_prefix(&path) || path.split('/').any(|p| p == "..") {
        return None;
    }
    let normalized = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/");
    if has_drive_prefix(&normalized) {
        return None;
    }
    if path.ends_with('/') && !normalized.is_empty() {
        return Some(format!("{normalized}/"));
    }
    Some(normalized)
}

#[cfg(unix)]
fn effective_exec_mode() -> u32 {
    // upstream writeFile(path, data, { mode: 0o755 }) creates 0o755 & ~umask.
    // Infer the umask from a freshly-created probe file (0o666 & ~umask).
    static UMASK: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let umask = *UMASK.get_or_init(|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let probe = std::env::temp_dir()
                .join(format!("skills-download-umask-{}-{n}", std::process::id()));
            if std::fs::write(&probe, b"").is_ok() {
                let mode = std::fs::metadata(&probe)
                    .map(|m| m.permissions().mode() & 0o777)
                    .unwrap_or(0o644);
                let _ = std::fs::remove_file(&probe);
                0o666 & !mode
            } else {
                0o022
            }
        }
        #[cfg(not(unix))]
        {
            0o022
        }
    });
    0o755 & !umask
}

fn write_extracted_file(target: &Path, contents: &[u8], executable: bool) -> Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            diag(
                "SKILLS_ARCHIVE_INVALID",
                format!("Invalid zip archive: {e}"),
            )
        })?;
    }
    std::fs::write(target, contents).map_err(|e| {
        diag(
            "SKILLS_ARCHIVE_INVALID",
            format!("Invalid zip archive: {e}"),
        )
    })?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            target,
            std::fs::Permissions::from_mode(effective_exec_mode()),
        );
    }
    #[cfg(not(unix))]
    let _ = executable;
    Ok(())
}

// ---------------------------------------------------------------------------
// Archive extraction
// ---------------------------------------------------------------------------

fn extract_zip(file_path: &Path, extract_dir: &Path, limits: DownloadLimits) -> Result<()> {
    let bytes = std::fs::read(file_path).map_err(|e| {
        diag(
            "SKILLS_ARCHIVE_INVALID",
            format!("Invalid zip archive: {e}"),
        )
    })?;
    let (files, executables) = read_zip_archive_full(
        &bytes,
        &ArchiveLimits {
            max_extracted_bytes: limits.extract_max_bytes,
            max_entries: limits.extract_max_files as usize,
        },
    )?;

    let mut entries: Vec<(String, PathBuf, Vec<u8>)> = Vec::with_capacity(files.len());
    for entry in &files {
        let target_path = extract_dir.join(&entry.path);
        if !is_path_safe(extract_dir, &target_path) {
            return Err(unsafe_archive_path(&entry.path));
        }
        entries.push((entry.path.clone(), target_path, entry.contents.clone()));
    }
    for (path, target_path, contents) in &entries {
        let executable = executables.contains(path);
        write_extracted_file(target_path, contents, executable)?;
    }
    Ok(())
}

// Tar extraction errors: rejected diagnostics propagate; anything else is
// treated by try_extract_archive as "not an archive".
enum TarExtractError {
    Rejected(Diagnostic),
    Generic(String),
}

fn extract_tar(
    file_path: &Path,
    extract_dir: &Path,
    limits: DownloadLimits,
) -> std::result::Result<(), TarExtractError> {
    let bytes = std::fs::read(file_path).map_err(|e| TarExtractError::Generic(e.to_string()))?;
    let is_gzip = bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b;
    if is_gzip {
        let decoder = flate2::read::GzDecoder::new(std::io::Cursor::new(bytes));
        extract_tar_archive(tar::Archive::new(decoder), extract_dir, limits)
    } else {
        extract_tar_archive(
            tar::Archive::new(std::io::Cursor::new(bytes)),
            extract_dir,
            limits,
        )
    }
}

fn extract_tar_archive<R: Read>(
    mut archive: tar::Archive<R>,
    extract_dir: &Path,
    limits: DownloadLimits,
) -> std::result::Result<(), TarExtractError> {
    let mut extracted_bytes: u64 = 0;
    let mut entry_count: u64 = 0;
    let mut path_tracker = ArchivePathTracker::default();

    let mut entries_iter = archive
        .entries()
        .map_err(|e| TarExtractError::Generic(e.to_string()))?;
    loop {
        let entry = match entries_iter.next() {
            Some(Ok(e)) => e,
            Some(Err(e)) => return Err(TarExtractError::Generic(e.to_string())),
            None => break,
        };
        let entry_path = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        let entry_size = entry.header().size().unwrap_or(0);
        let entry_type = entry.header().entry_type();

        let Some(safe_path) = validate_archive_path(&entry_path) else {
            return Err(TarExtractError::Rejected(unsafe_archive_path(&entry_path)));
        };
        let target = extract_dir.join(&safe_path);
        if !is_path_safe(extract_dir, &target) {
            return Err(TarExtractError::Rejected(unsafe_archive_path(&entry_path)));
        }

        entry_count = entry_count.saturating_add(1);
        if entry_count > limits.extract_max_files {
            return Err(TarExtractError::Rejected(diag(
                "SKILLS_ARCHIVE_TOO_MANY_FILES",
                format!(
                    "Archive contains too many files ({entry_count}). Maximum is {}. Set SKILLS_EXTRACT_MAX_FILES to override.",
                    limits.extract_max_files
                ),
            )));
        }
        extracted_bytes = extracted_bytes.saturating_add(entry_size);
        if extracted_bytes > limits.extract_max_bytes {
            return Err(TarExtractError::Rejected(diag(
                "SKILLS_ARCHIVE_TOO_LARGE",
                format!(
                    "Archive extracts to more than {} bytes. Set SKILLS_EXTRACT_MAX_BYTES to override.",
                    limits.extract_max_bytes
                ),
            )));
        }

        use tar::EntryType;
        let allowed = matches!(
            entry_type,
            EntryType::Regular | EntryType::Continuous | EntryType::Directory
        );
        if !allowed {
            continue;
        }
        // Old tar versions mark a folder as a file whose name ends in a slash.
        if entry_type == EntryType::Directory || entry_path.ends_with('/') {
            if !safe_path.is_empty() {
                std::fs::create_dir_all(&target)
                    .map_err(|e| TarExtractError::Generic(e.to_string()))?;
            }
            continue;
        }
        if safe_path.is_empty() || safe_path.ends_with('/') {
            return Err(TarExtractError::Rejected(unsafe_archive_path(&entry_path)));
        }
        path_tracker
            .add_file(&safe_path)
            .map_err(TarExtractError::Rejected)?;
        let mut contents: Vec<u8> = Vec::new();
        let mut entry = entry;
        entry
            .read_to_end(&mut contents)
            .map_err(|e| TarExtractError::Generic(e.to_string()))?;
        let executable = entry.header().mode().unwrap_or(0) & 0o111 != 0;
        write_extracted_file(&target, &contents, executable)
            .map_err(|e| TarExtractError::Generic(e.message))?;
    }
    Ok(())
}

fn is_rejected_archive(error: &Diagnostic) -> bool {
    REJECTED_ARCHIVE_DIAGNOSTIC_CODES.contains(&error.code.as_str())
}

fn try_extract_archive(
    file_path: &Path,
    extract_dir: &Path,
    limits: DownloadLimits,
) -> Result<bool> {
    let header: Vec<u8> = {
        let mut f = match std::fs::File::open(file_path) {
            Ok(f) => f,
            Err(_) => return Ok(false),
        };
        let mut buf = vec![0u8; 512];
        let mut filled = 0usize;
        loop {
            match f.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => {
                    filled += n;
                    if filled >= 512 {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        buf.truncate(filled);
        buf
    };
    let is_zip = header.len() >= 2 && header[0] == 0x50 && header[1] == 0x4b;

    let result: Result<()> = if is_zip {
        extract_zip(file_path, extract_dir, limits)
    } else {
        match extract_tar(file_path, extract_dir, limits) {
            Ok(()) => Ok(()),
            Err(TarExtractError::Rejected(d)) => Err(d),
            Err(TarExtractError::Generic(msg)) => Err(diag("SKILLS_ARCHIVE_INVALID", msg)),
        }
    };

    match result {
        Ok(()) => Ok(true),
        Err(error) => {
            let _ = std::fs::remove_dir_all(extract_dir);
            let _ = std::fs::create_dir_all(extract_dir);
            if is_rejected_archive(&error) {
                Err(error)
            } else {
                Ok(false)
            }
        }
    }
}

fn get_single_top_level_directory(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let visible: Vec<std::fs::DirEntry> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name() != "__MACOSX")
        .collect();
    if visible.len() != 1 {
        return None;
    }
    let only = &visible[0];
    let is_dir = only.file_type().map(|t| t.is_dir()).unwrap_or(false);
    if is_dir {
        Some(only.path())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// download_source
// ---------------------------------------------------------------------------

fn make_temp_dir() -> std::io::Result<PathBuf> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate =
            std::env::temp_dir().join(format!("skills-download-{}-{n}", std::process::id()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempts < 100 => {
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}

pub fn download_source(url: &str, options: &DownloadSourceOptions) -> Result<DownloadedSource> {
    let limits = DownloadLimits {
        download_max_bytes: resolve_limit(
            "SKILLS_DOWNLOAD_MAX_BYTES",
            options.download_max_bytes,
            DEFAULT_DOWNLOAD_MAX_BYTES,
        ),
        extract_max_bytes: resolve_limit(
            "SKILLS_EXTRACT_MAX_BYTES",
            options.extract_max_bytes,
            DEFAULT_EXTRACT_MAX_BYTES,
        ),
        extract_max_files: resolve_extract_files_limit(options),
    };

    let temp_dir = make_temp_dir().map_err(|e| {
        diag(
            "SKILLS_DOWNLOAD_HTTP_ERROR",
            format!("Download failed: {e}"),
        )
    })?;
    let downloaded_file = temp_dir.join("source.download");
    let extract_dir = temp_dir.join("extract");

    let run =
        |temp_dir: &Path, downloaded_file: &Path, extract_dir: &Path| -> Result<DownloadedSource> {
            let transport_url = rewrite_transport_url(url);
            download_to_file(
                &transport_url,
                url,
                downloaded_file,
                limits.download_max_bytes,
            )?;

            let size = std::fs::metadata(downloaded_file)
                .map(|m| m.len())
                .map_err(|e| {
                    diag(
                        "SKILLS_DOWNLOAD_HTTP_ERROR",
                        format!("Download failed: {e}"),
                    )
                })?;
            if size == 0 {
                return Err(diag(
                    "SKILLS_DOWNLOAD_EMPTY",
                    "Downloaded URL is empty".to_string(),
                ));
            }

            if is_valid_skill_markdown(downloaded_file) {
                let skill_dir = temp_dir.join("skill");
                std::fs::create_dir_all(&skill_dir).map_err(|e| {
                    diag(
                        "SKILLS_DOWNLOAD_HTTP_ERROR",
                        format!("Download failed: {e}"),
                    )
                })?;
                let bytes = std::fs::read(downloaded_file).map_err(|e| {
                    diag(
                        "SKILLS_DOWNLOAD_HTTP_ERROR",
                        format!("Download failed: {e}"),
                    )
                })?;
                std::fs::write(skill_dir.join("SKILL.md"), bytes).map_err(|e| {
                    diag(
                        "SKILLS_DOWNLOAD_HTTP_ERROR",
                        format!("Download failed: {e}"),
                    )
                })?;
                return Ok(DownloadedSource {
                    root_dir: skill_dir,
                    temp_dir: temp_dir.to_path_buf(),
                    kind: "skill-md".to_string(),
                });
            }

            std::fs::create_dir_all(extract_dir).map_err(|e| {
                diag(
                    "SKILLS_DOWNLOAD_HTTP_ERROR",
                    format!("Download failed: {e}"),
                )
            })?;
            if try_extract_archive(downloaded_file, extract_dir, limits)? {
                let root_dir = get_single_top_level_directory(extract_dir)
                    .unwrap_or_else(|| extract_dir.to_path_buf());
                return Ok(DownloadedSource {
                    root_dir,
                    temp_dir: temp_dir.to_path_buf(),
                    kind: "archive".to_string(),
                });
            }

            Err(diag(
                "SKILLS_DOWNLOAD_NOT_A_SKILL",
                "Downloaded URL is not a valid SKILL.md file or supported archive".to_string(),
            ))
        };

    match run(&temp_dir, &downloaded_file, &extract_dir) {
        Ok(source) => Ok(source),
        Err(error) => {
            let _ = std::fs::remove_dir_all(&temp_dir);
            Err(error)
        }
    }
}
