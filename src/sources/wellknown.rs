//! Port of `src/sources/wellknown`.
//!
//! The Rust stub shapes flatten upstream discriminated unions: `NormalizedWellKnownEntry`
//! carries only name/description/source_url/digest, and `WellKnownSkillEntry`
//! is the raw index entry. Internally a richer `InternalEntry` keeps the
//! version-specific fields; legacy file lists are recovered from the index
//! when a caller supplies only a stripped entry.
use crate::diagnostics::{Diagnostic, Result};
use crate::skills::discovery::{is_internal_skill, should_install_internal_skills};
use crate::skills::frontmatter::parse_frontmatter;
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::archive::{
    has_drive_prefix, read_zip_archive_full, ArchiveLimits, ArchivePathTracker,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const DEFAULT_MAX_INDEX_BYTES: u64 = 1048576;
pub const MAX_WELLKNOWN_INDEX_BYTES: u64 = 67108864;
pub const WELLKNOWN_MAX_INDEX_EXPECTED: &str =
    "a positive byte size up to 64MiB (e.g. 8MiB, 512KiB, or 2097152)";

const DISCOVERY_SCHEMA_V2: &str = "https://schemas.agentskills.io/discovery/0.2.0/schema.json";
const WELL_KNOWN_PATHS: [&str; 2] = [".well-known/agent-skills", ".well-known/skills"];
const INDEX_FILE: &str = "index.json";
const MAX_ARCHIVE_UNPACKED_BYTES: u64 = 50 * 1024 * 1024;
const MAX_ARCHIVE_FILES: usize = 1000;
const MAX_SKILL_MD_BYTES: u64 = 2 * 1024 * 1024;
const TAR_BLOCK_BYTES: usize = 512;
const MAX_TAR_BYTES: u64 = MAX_ARCHIVE_UNPACKED_BYTES + (MAX_ARCHIVE_FILES as u64 + 4) * 512;
const DISCOVERY_TIMEOUT_MS: u64 = 10_000;
const FILE_FETCH_TIMEOUT_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteSkill {
    pub name: String,
    pub description: String,
    pub content: String,
    pub install_name: String,
    pub source_url: String,
    pub metadata: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProviderMatch {
    pub matches: bool,
    pub source_identifier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownSkillEntry {
    pub source: Option<serde_json::Value>,
    pub name: String,
    pub description: String,
    pub url: Option<String>,
    pub digest: Option<String>,
    pub ty: Option<String>,
}

pub type WellKnownIndex = Vec<WellKnownSkillEntry>;
pub type WellKnownIndexV1 = Vec<WellKnownSkillEntry>;
pub type WellKnownIndexV2 = Vec<WellKnownSkillEntry>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownFileContent {
    pub content: String,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NormalizedWellKnownEntry {
    pub name: String,
    pub description: String,
    pub source_url: String,
    pub digest: Option<String>,
    /// Where a pack entry was taken from (`{ repo, skill, treeHash }`).
    pub source: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownSkill {
    pub files: HashMap<String, WellKnownFileContent>,
    pub executables: HashSet<String>,
    pub index_entry: WellKnownSkillEntry,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiscoveredWellKnownSkill {
    pub file_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FetchAllSkillsOptions {
    pub include_internal: bool,
    pub max_index_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HostProvider;

#[derive(Debug)]
pub struct WellKnownProvider;

pub const WELL_KNOWN_PROVIDER: WellKnownProvider = WellKnownProvider;

// ---------------------------------------------------------------------------
// Internal entry model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum EntryKind {
    V1 {
        files: Vec<String>,
        directory_url: String,
        skill_md_url: String,
    },
    V2 {
        ty: String,
        artifact_url: String,
        digest: String,
    },
}

#[derive(Debug, Clone)]
struct InternalEntry {
    name: String,
    description: String,
    kind: EntryKind,
    index_entry: WellKnownSkillEntry,
}

impl InternalEntry {
    fn source_url(&self) -> String {
        match &self.kind {
            EntryKind::V1 { skill_md_url, .. } => skill_md_url.clone(),
            EntryKind::V2 { artifact_url, .. } => artifact_url.clone(),
        }
    }
    fn digest(&self) -> Option<String> {
        match &self.kind {
            EntryKind::V2 { digest, .. } => Some(digest.clone()),
            EntryKind::V1 { .. } => None,
        }
    }
    fn to_normalized(&self) -> NormalizedWellKnownEntry {
        NormalizedWellKnownEntry {
            source: self.index_entry.source.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            source_url: self.source_url(),
            digest: self.digest(),
        }
    }
}

struct Candidate {
    entries: Vec<InternalEntry>,
    resolved_base_url: String,
    #[allow(dead_code)]
    resolved_well_known_path: String,
    #[allow(dead_code)]
    index_url: String,
}

struct DiscoveredInternal {
    skill: WellKnownSkill,
    file_paths: Vec<String>,
    entry: InternalEntry,
    loaded: Option<WellKnownSkill>,
}

// ---------------------------------------------------------------------------
// Diagnostics helpers
// ---------------------------------------------------------------------------

fn diag(code: &str, message: String) -> Diagnostic {
    Diagnostic::new(code, message)
}
fn index_too_large(url: &str, max: u64) -> Diagnostic {
    diag(
        "SKILLS_WELLKNOWN_INDEX_TOO_LARGE",
        format!(
            "Well-known skills index at {url} is larger than the {} limit. Set wellKnown.maxIndexSize to a larger value (for example `skills config set wellKnown.maxIndexSize 8MiB`).",
            format_bytes(max)
        ),
    )
}
fn wellknown_archive_too_large() -> Diagnostic {
    diag(
        "SKILLS_WELLKNOWN_ARCHIVE_TOO_LARGE",
        "Archive exceeds maximum unpacked size".to_string(),
    )
}
fn wellknown_archive_too_many() -> Diagnostic {
    diag(
        "SKILLS_WELLKNOWN_ARCHIVE_TOO_MANY_FILES",
        "Archive contains too many files".to_string(),
    )
}
fn invalid_archive(reason: &str) -> Diagnostic {
    diag("SKILLS_ARCHIVE_INVALID", reason.to_string())
}
fn index_not_found() -> Diagnostic {
    diag(
        "SKILLS_WELLKNOWN_INDEX_NOT_FOUND",
        "No skills found at this URL. Make sure the server has a /.well-known/agent-skills/index.json or /.well-known/skills/index.json file.".to_string(),
    )
}

pub(crate) fn format_bytes(bytes: u64) -> String {
    for (unit, divisor) in [
        ("GiB", 1024u64.pow(3)),
        ("MiB", 1024u64.pow(2)),
        ("KiB", 1024),
    ] {
        if bytes % divisor == 0 {
            return format!("{} {}", bytes / divisor, unit);
        }
    }
    format!("{bytes} bytes")
}

// ---------------------------------------------------------------------------
// URL helpers (no `url` crate available)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ParsedUrl {
    scheme: String,
    authority: String,
    hostname: String,
    path: String,
    query: Option<String>,
}

fn scheme_of(url: &str) -> Option<String> {
    let colon = url.find(':')?;
    let scheme = &url[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

fn parse_url(url: &str) -> Option<ParsedUrl> {
    let scheme = scheme_of(url)?;
    // scheme_of is case-insensitive-lowering; need the original separator.
    let rest = url.get(scheme.len() + 1..)?;
    let rest = rest.strip_prefix("//")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority_raw = &rest[..authority_end];
    if authority_raw.is_empty() {
        return None;
    }
    let authority = match authority_raw.rfind('@') {
        Some(at) => &authority_raw[at + 1..],
        None => authority_raw,
    };
    if authority.is_empty() {
        return None;
    }
    let hostname = if let Some(stripped) = authority.strip_prefix('[') {
        let end = stripped.find(']')?;
        stripped[..end].to_ascii_lowercase()
    } else {
        authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    if hostname.is_empty() {
        return None;
    }
    let tail = &rest[authority_end..];
    let (path_part, query) = match tail.find('?') {
        Some(q) => {
            let after = &tail[q + 1..];
            let query_end = after.find('#').unwrap_or(after.len());
            (&tail[..q], Some(after[..query_end].to_string()))
        }
        None => (tail.split('#').next().unwrap_or(""), None),
    };
    Some(ParsedUrl {
        scheme,
        authority: authority.to_string(),
        hostname,
        path: path_part.to_string(),
        query,
    })
}

fn origin_of(parsed: &ParsedUrl) -> String {
    format!("{}://{}", parsed.scheme, parsed.authority)
}

fn remove_dot_segments(path: &str) -> String {
    let absolute = path.starts_with('/');
    let trailing_slash = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    let mut result = String::new();
    if absolute {
        result.push('/');
    }
    result.push_str(&out.join("/"));
    if trailing_slash && !out.is_empty() && !result.ends_with('/') {
        result.push('/');
    }
    if result.is_empty() && absolute {
        result.push('/');
    }
    result
}

fn resolve_url(rel: &str, base: &str) -> Option<String> {
    if rel.chars().any(|c| c == ' ' || c.is_control()) {
        return None;
    }
    if let Some(scheme) = scheme_of(rel) {
        if rel[scheme.len() + 1..].starts_with("//") {
            let parsed = parse_url(rel)?;
            let mut out = format!(
                "{}://{}{}",
                parsed.scheme,
                parsed.authority,
                remove_dot_segments(&parsed.path)
            );
            if out.ends_with('/') && parsed.path.is_empty() {
                out.pop();
            }
            if let Some(q) = parsed.query {
                out.push('?');
                out.push_str(&q);
            }
            return Some(out);
        }
        return Some(rel.to_string());
    }
    let base_parsed = parse_url(base)?;
    if let Some(rest) = rel.strip_prefix("//") {
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if authority.is_empty() {
            return None;
        }
        let tail = &rest[authority_end..];
        let (path_part, query) = match tail.find('?') {
            Some(q) => (
                &tail[..q],
                Some(tail[q + 1..].split('#').next().unwrap_or("").to_string()),
            ),
            None => (tail.split('#').next().unwrap_or(""), None),
        };
        let mut out = format!(
            "{}://{}{}",
            base_parsed.scheme,
            authority,
            remove_dot_segments(path_part)
        );
        if let Some(q) = query {
            out.push('?');
            out.push_str(&q);
        }
        return Some(out);
    }
    let (path_part, query, has_query) = match rel.find('?') {
        Some(q) => {
            let after = &rel[q + 1..];
            (
                &rel[..q],
                Some(after.split('#').next().unwrap_or("").to_string()),
                true,
            )
        }
        None => (rel.split('#').next().unwrap_or(""), None, false),
    };
    let merged = if path_part.is_empty() {
        if base_parsed.path.is_empty() {
            "/".to_string()
        } else {
            base_parsed.path.clone()
        }
    } else if path_part.starts_with('/') {
        remove_dot_segments(path_part)
    } else {
        let dir = match base_parsed.path.rfind('/') {
            Some(idx) => &base_parsed.path[..=idx],
            None => "/",
        };
        remove_dot_segments(&format!("{dir}{path_part}"))
    };
    let mut out = format!("{}{}", origin_of(&base_parsed), merged);
    if has_query {
        if let Some(q) = query {
            out.push('?');
            out.push_str(&q);
        }
    } else if path_part.is_empty() {
        if let Some(q) = &base_parsed.query {
            out.push('?');
            out.push_str(q);
        }
    }
    Some(out)
}

fn is_allowed_artifact_url(artifact_url: &str, index_url: &str) -> bool {
    match scheme_of(artifact_url).as_deref() {
        Some("https") => true,
        Some("http") => scheme_of(index_url).as_deref() == Some("http"),
        _ => false,
    }
}

fn strip_one_trailing_slash(s: &str) -> &str {
    s.strip_suffix('/').unwrap_or(s)
}

// ---------------------------------------------------------------------------
// Index size limit (runtime singleton; env ignored)
// ---------------------------------------------------------------------------

fn runtime_cell() -> &'static Mutex<Option<u64>> {
    static CELL: OnceLock<Mutex<Option<u64>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

pub fn parse_well_known_max_index_bytes(value: &Value) -> u64 {
    match value {
        Value::Number(n) => {
            let Some(amount) = n.as_f64() else { return 0 };
            if amount.fract() == 0.0 && amount > 0.0 && amount <= MAX_WELLKNOWN_INDEX_BYTES as f64 {
                amount as u64
            } else {
                0
            }
        }
        Value::String(s) => {
            let trimmed = s.trim();
            // ^(\d+(?:\.\d+)?)\s*([a-z]+)?$/i
            let bytes = trimmed.as_bytes();
            let mut i = 0usize;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == 0 {
                return 0;
            }
            if i < bytes.len() && bytes[i] == b'.' {
                let frac_start = i + 1;
                let mut j = frac_start;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j == frac_start {
                    return 0;
                }
                i = j;
            }
            let amount_str = &trimmed[..i];
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let unit_str = &trimmed[i..];
            if !unit_str.bytes().all(|b| b.is_ascii_alphabetic()) {
                return 0;
            }
            let amount: f64 = match amount_str.parse() {
                Ok(v) => v,
                Err(_) => return 0,
            };
            let multiplier: f64 = if unit_str.is_empty() {
                1.0
            } else {
                match unit_str.to_ascii_lowercase().as_str() {
                    "b" => 1.0,
                    "kb" => 1000.0,
                    "kib" => 1024.0,
                    "mb" => 1000f64.powi(2),
                    "mib" => 1024f64.powi(2),
                    "gb" => 1000f64.powi(3),
                    "gib" => 1024f64.powi(3),
                    _ => return 0,
                }
            };
            if multiplier == 1.0 && amount.fract() != 0.0 {
                return 0;
            }
            let raw = amount * multiplier;
            if !raw.is_finite() || raw <= 0.0 || raw > MAX_WELLKNOWN_INDEX_BYTES as f64 {
                return 0;
            }
            let floored = raw.floor();
            if floored > 0.0 {
                floored as u64
            } else {
                0
            }
        }
        _ => 0,
    }
}

pub fn set_well_known_max_index_bytes(bytes: Option<u64>) {
    if let Ok(mut guard) = runtime_cell().lock() {
        *guard = bytes;
    }
}

pub fn get_well_known_max_index_bytes() -> u64 {
    runtime_cell()
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or(DEFAULT_MAX_INDEX_BYTES)
}

pub fn well_known_entry_source_url(entry: &NormalizedWellKnownEntry) -> String {
    entry.source_url.clone()
}

pub fn compute_well_known_skill_digest(skill: &WellKnownSkill) -> String {
    if let Some(digest) = &skill.index_entry.digest {
        if !digest.is_empty() {
            return digest.clone();
        }
    }
    let mut paths: Vec<String> = skill.files.keys().cloned().collect();
    paths.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let mut hasher = Sha256::new();
    for path in &paths {
        hasher.update(path.as_bytes());
        hasher.update(b"\0");
        hasher.update(skill.files[path].content.as_bytes());
        hasher.update(b"\0");
    }
    format!("sha256:{:x}", hasher.finalize())
}

// ---------------------------------------------------------------------------
// HTTP plumbing
// ---------------------------------------------------------------------------

enum FetchErr {
    Diag(Diagnostic),
    #[allow(dead_code)]
    Other(String),
}

struct HttpResp {
    status: u16,
    content_type: String,
    content_length: Option<u64>,
    reader: Box<dyn Read + Send>,
}

fn http_get(
    url: &str,
    headers: &[(String, String)],
    timeout: Duration,
) -> std::result::Result<HttpResp, String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut request = agent.get(url);
    for (name, value) in headers {
        request = request.header(name.as_str(), value.as_str());
    }
    let response = request.call().map_err(|e| e.to_string())?;
    let (parts, body) = response.into_parts();
    let status = parts.status.as_u16();
    let content_type = parts
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let content_length = parts
        .headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let t = v.trim();
            t.parse::<u64>().ok().or_else(|| {
                if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
                    Some(u64::MAX)
                } else {
                    None
                }
            })
        });
    Ok(HttpResp {
        status,
        content_type,
        content_length,
        reader: Box::new(body.into_reader()),
    })
}

fn read_response_bytes(
    resp: &mut HttpResp,
    max_bytes: u64,
    too_large: Diagnostic,
) -> std::result::Result<Vec<u8>, FetchErr> {
    if let Some(declared) = resp.content_length {
        if declared > max_bytes {
            return Err(FetchErr::Diag(too_large));
        }
    }
    let mut out: Vec<u8> = Vec::new();
    let mut total: u64 = 0;
    let mut buf = [0u8; 32 * 1024];
    loop {
        match resp.reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total = total.saturating_add(n as u64);
                if total > max_bytes {
                    return Err(FetchErr::Diag(too_large));
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(e) => return Err(FetchErr::Other(e.to_string())),
        }
    }
    Ok(out)
}

fn sha256_prefixed(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{:x}", hasher.finalize())
}

// ---------------------------------------------------------------------------
// Index fetching / normalization
// ---------------------------------------------------------------------------

fn valid_skill_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 || name.contains("--") {
        return false;
    }
    let valid_char = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if !name.chars().all(valid_char) {
        return false;
    }
    let Some(first) = name.chars().next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    if name.len() > 1 {
        let Some(last) = name.chars().last() else {
            return false;
        };
        if !(last.is_ascii_lowercase() || last.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn as_non_empty_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(|v| v.as_str()).filter(|s| !s.is_empty())
}

fn has_valid_base_fields(record: &Map<String, Value>) -> bool {
    let Some(name) = as_non_empty_str(record.get("name")) else {
        return false;
    };
    if !valid_skill_name(name) {
        return false;
    }
    as_non_empty_str(record.get("description")).is_some()
}

fn is_safe_legacy_file_path(value: &Value) -> Option<String> {
    let path = value.as_str()?;
    if path.is_empty() {
        return None;
    }
    let first = path.chars().next()?;
    if first == '/' || first == '\\' || path.contains('\0') || path.contains("..") {
        return None;
    }
    Some(path.to_string())
}

fn parse_v1_entry(value: &Value) -> Option<(String, String, Vec<String>)> {
    let record = value.as_object()?;
    if !has_valid_base_fields(record) {
        return None;
    }
    let name = as_non_empty_str(record.get("name"))?;
    let description = as_non_empty_str(record.get("description"))?;
    let files_value = record.get("files")?.as_array()?;
    if files_value.is_empty() {
        return None;
    }
    let mut files = Vec::with_capacity(files_value.len());
    for f in files_value {
        files.push(is_safe_legacy_file_path(f)?);
    }
    if !files.iter().any(|f| f.eq_ignore_ascii_case("skill.md")) {
        return None;
    }
    Some((name.to_string(), description.to_string(), files))
}

fn valid_digest_format(digest: &str) -> bool {
    let Some(hex) = digest.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse_v2_entry(value: &Value) -> Option<(String, String, String, String, String)> {
    let record = value.as_object()?;
    if !has_valid_base_fields(record) {
        return None;
    }
    let description = as_non_empty_str(record.get("description"))?;
    let name = as_non_empty_str(record.get("name"))?;
    if description.encode_utf16().count() > 1024 {
        return None;
    }
    let ty = record.get("type")?.as_str()?;
    if ty != "skill-md" && ty != "archive" {
        return None;
    }
    let url = as_non_empty_str(record.get("url"))?;
    let digest = as_non_empty_str(record.get("digest"))?;
    if !valid_digest_format(digest) {
        return None;
    }
    // URL must be resolvable absolute-or-relative.
    resolve_url(
        url,
        "https://example.com/.well-known/agent-skills/index.json",
    )?;
    Some((
        name.to_string(),
        description.to_string(),
        ty.to_string(),
        url.to_string(),
        digest.to_string(),
    ))
}

fn normalize_index(
    raw: &Value,
    index_url: &str,
    well_known_path: &str,
) -> Option<Vec<InternalEntry>> {
    let record = raw.as_object()?;
    let skills = record.get("skills")?.as_array()?;

    if let Some(schema) = record.get("$schema") {
        if schema.as_str() == Some(DISCOVERY_SCHEMA_V2) {
            let mut entries = Vec::new();
            for entry in skills {
                let Some((name, description, ty, url, digest)) = parse_v2_entry(entry) else {
                    continue;
                };
                let Some(artifact_url) = resolve_url(&url, index_url) else {
                    continue;
                };
                if !is_allowed_artifact_url(&artifact_url, index_url) {
                    continue;
                }
                entries.push(InternalEntry {
                    index_entry: WellKnownSkillEntry {
                        source: entry.get("source").cloned(),
                        name: name.clone(),
                        description: description.clone(),
                        url: Some(url),
                        digest: Some(digest.clone()),
                        ty: Some(ty.clone()),
                    },
                    name,
                    description,
                    kind: EntryKind::V2 {
                        ty,
                        artifact_url,
                        digest,
                    },
                });
            }
            if entries.is_empty() {
                return None;
            }
            return Some(entries);
        }
        return None;
    }

    // Legacy v0.1.0 (absent $schema).
    let parsed = parse_url(index_url)?;
    let marker = format!("/{well_known_path}/{INDEX_FILE}");
    let prefix_len = parsed.path.len().checked_sub(marker.len())?;
    let prefix = &parsed.path[..prefix_len];
    let base_url = format!("{}://{}{}", parsed.scheme, parsed.authority, prefix);
    let base_trimmed = strip_one_trailing_slash(&base_url);
    let mut entries = Vec::new();
    for entry in skills {
        let (name, description, files) = parse_v1_entry(entry)?;
        let directory_url = format!("{base_trimmed}/{well_known_path}/{name}");
        let skill_md_url = format!("{directory_url}/SKILL.md");
        entries.push(InternalEntry {
            index_entry: WellKnownSkillEntry {
                source: entry.get("source").cloned(),
                name: name.clone(),
                description: description.clone(),
                url: None,
                digest: None,
                ty: None,
            },
            name,
            description,
            kind: EntryKind::V1 {
                files,
                directory_url,
                skill_md_url,
            },
        });
    }
    Some(entries)
}

enum ProbeOutcome {
    Candidate(Candidate),
    RateLimited(String),
    TooLarge { error: Diagnostic, scoped: bool },
    None,
}

fn probe_one(
    index_url: String,
    resolved_base_url: String,
    well_known_path: String,
    source_base_url: String,
    max_index_bytes: u64,
    update_check: bool,
    is_pack_page: bool,
) -> ProbeOutcome {
    let headers: Vec<(String, String)> = if update_check {
        vec![("X-Skills-Update-Check".to_string(), "1".to_string())]
    } else {
        Vec::new()
    };
    let mut resp = match http_get(
        &index_url,
        &headers,
        Duration::from_millis(DISCOVERY_TIMEOUT_MS),
    ) {
        Ok(r) => r,
        Err(_) => return ProbeOutcome::None,
    };
    if !(200..300).contains(&resp.status) {
        if resp.status == 429 && is_pack_page && resolved_base_url == source_base_url {
            return ProbeOutcome::RateLimited(index_url);
        }
        return ProbeOutcome::None;
    }
    let bytes = match read_response_bytes(
        &mut resp,
        max_index_bytes,
        index_too_large(&index_url, max_index_bytes),
    ) {
        Ok(b) => b,
        Err(FetchErr::Diag(d)) => {
            return ProbeOutcome::TooLarge {
                scoped: resolved_base_url == source_base_url,
                error: d,
            };
        }
        Err(FetchErr::Other(_)) => return ProbeOutcome::None,
    };
    let raw: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return ProbeOutcome::None,
    };
    let Some(entries) = normalize_index(&raw, &index_url, &well_known_path) else {
        return ProbeOutcome::None;
    };
    ProbeOutcome::Candidate(Candidate {
        entries,
        resolved_base_url,
        resolved_well_known_path: well_known_path,
        index_url,
    })
}

fn is_skills_sh_pack_page(parsed: &ParsedUrl) -> bool {
    if parsed.hostname != "skills.sh" && parsed.hostname != "www.skills.sh" {
        return false;
    }
    // /^\/p\/[^/]+/
    let mut parts = parsed.path.split('/');
    // path starts with '/' so first is ""
    let _ = parts.next();
    if parts.next() != Some("p") {
        return false;
    }
    matches!(parts.next(), Some(seg) if !seg.is_empty())
}

fn fetch_index_candidates(
    base_url: &str,
    max_index_bytes_opt: Option<u64>,
    update_check: bool,
) -> Result<Vec<Candidate>> {
    let max_index_bytes = max_index_bytes_opt.unwrap_or_else(get_well_known_max_index_bytes);
    let Some(parsed) = parse_url(base_url) else {
        return Ok(Vec::new());
    };
    let base_path = strip_one_trailing_slash(&parsed.path).to_string();
    let root_origin = origin_of(&parsed);
    let source_base_url = format!("{root_origin}{base_path}");
    let is_pack_page = is_skills_sh_pack_page(&parsed);

    let mut urls: Vec<(String, String, String)> = Vec::new(); // (index_url, resolved_base, wkpath)
    for wkpath in WELL_KNOWN_PATHS {
        urls.push((
            format!("{source_base_url}/{wkpath}/{INDEX_FILE}"),
            source_base_url.clone(),
            wkpath.to_string(),
        ));
        if !base_path.is_empty() {
            urls.push((
                format!("{root_origin}/{wkpath}/{INDEX_FILE}"),
                root_origin.clone(),
                wkpath.to_string(),
            ));
        }
    }

    // Probe all candidates in parallel, collect in priority order (upstream Promise.all).
    let outcomes: Vec<ProbeOutcome> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(urls.len());
        for (index_url, resolved_base, wkpath) in &urls {
            let index_url = index_url.clone();
            let resolved_base = resolved_base.clone();
            let wkpath = wkpath.clone();
            let source_base = source_base_url.clone();
            handles.push(scope.spawn(move || {
                probe_one(
                    index_url,
                    resolved_base,
                    wkpath,
                    source_base,
                    max_index_bytes,
                    update_check,
                    is_pack_page,
                )
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or(ProbeOutcome::None))
            .collect()
    });

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut rate_limited_url: Option<String> = None;
    let mut scoped_too_large: Option<Diagnostic> = None;
    let mut index_too_large_err: Option<Diagnostic> = None;
    for outcome in outcomes {
        match outcome {
            ProbeOutcome::Candidate(c) => candidates.push(c),
            ProbeOutcome::RateLimited(url) => {
                if rate_limited_url.is_none() {
                    rate_limited_url = Some(url);
                }
            }
            ProbeOutcome::TooLarge { error, scoped } => {
                if scoped {
                    if scoped_too_large.is_none() {
                        scoped_too_large = Some(error);
                    }
                } else if index_too_large_err.is_none() {
                    index_too_large_err = Some(error);
                }
            }
            ProbeOutcome::None => {}
        }
    }

    let has_scoped_candidate = candidates
        .iter()
        .any(|c| c.resolved_base_url == source_base_url);
    if let Some(error) = scoped_too_large {
        if !has_scoped_candidate {
            return Err(error);
        }
    }
    if let Some(error) = index_too_large_err {
        if candidates.is_empty() {
            return Err(error);
        }
    }
    if let Some(url) = rate_limited_url {
        if !has_scoped_candidate {
            return Err(diag(
                "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED",
                format!("Well-known skills index at {url} was rate limited (HTTP 429)."),
            ));
        }
    }
    Ok(candidates)
}

// ---------------------------------------------------------------------------
// Skill parsing
// ---------------------------------------------------------------------------

fn skill_content(skill: &WellKnownSkill) -> String {
    skill
        .files
        .get("SKILL.md")
        .map(|f| f.content.clone())
        .unwrap_or_default()
}

fn skill_metadata_value(skill: &WellKnownSkill) -> Value {
    let content = skill_content(skill);
    if let Ok(parsed) = parse_frontmatter(&content) {
        if let Some(meta) = parsed.data.get("metadata") {
            if meta.is_object() {
                return meta.clone();
            }
        }
    }
    Value::Null
}

fn parse_well_known_skill(
    content: &str,
    entry: &InternalEntry,
    files: HashMap<String, WellKnownFileContent>,
    executables: HashSet<String>,
) -> Option<WellKnownSkill> {
    let parsed = parse_frontmatter(content).ok()?;
    let name = parsed.data.get("name")?.as_str()?;
    let description = parsed.data.get("description")?.as_str()?;
    let _ = description;
    Some(WellKnownSkill {
        name: sanitize_metadata(name),
        files,
        executables,
        index_entry: entry.index_entry.clone(),
    })
}

fn to_remote_skill(entry: &InternalEntry, skill: &WellKnownSkill) -> RemoteSkill {
    let content = skill_content(skill);
    let mut description = entry.description.clone();
    let mut metadata: Option<Map<String, Value>> = None;
    if let Ok(parsed) = parse_frontmatter(&content) {
        if let Some(desc) = parsed.data.get("description").and_then(|v| v.as_str()) {
            description = sanitize_metadata(desc);
        }
        if let Some(Value::Object(map)) = parsed.data.get("metadata").cloned() {
            metadata = Some(map);
        }
    }
    RemoteSkill {
        name: skill.name.clone(),
        description,
        content,
        install_name: entry.name.clone(),
        source_url: entry.source_url(),
        metadata,
    }
}

// ---------------------------------------------------------------------------
// Legacy fetch
// ---------------------------------------------------------------------------

fn discover_legacy(entry: &InternalEntry) -> Option<DiscoveredInternal> {
    let EntryKind::V1 {
        files: entry_files,
        skill_md_url,
        ..
    } = &entry.kind
    else {
        return None;
    };
    let mut resp = http_get(
        skill_md_url,
        &[],
        Duration::from_millis(FILE_FETCH_TIMEOUT_MS),
    )
    .ok()?;
    if !(200..300).contains(&resp.status) {
        return None;
    }
    let bytes =
        read_response_bytes(&mut resp, MAX_SKILL_MD_BYTES, wellknown_archive_too_large()).ok()?;
    let content = String::from_utf8_lossy(&bytes).into_owned();
    let mut files: HashMap<String, WellKnownFileContent> = HashMap::new();
    files.insert(
        "SKILL.md".to_string(),
        WellKnownFileContent {
            content: content.clone(),
            executable: false,
        },
    );
    let skill = parse_well_known_skill(&content, entry, files, HashSet::new())?;
    let other_files: Vec<String> = entry_files
        .iter()
        .filter(|f| !f.eq_ignore_ascii_case("skill.md"))
        .cloned()
        .collect();
    let mut file_paths = vec!["SKILL.md".to_string()];
    file_paths.extend(other_files);
    Some(DiscoveredInternal {
        skill,
        file_paths,
        entry: entry.clone(),
        loaded: None,
    })
}

fn file_fetch_failed(skill: &str, path: &str, status: Option<u16>) -> Diagnostic {
    let status_part = match status {
        Some(s) => format!(" (HTTP {s})."),
        None => ".".to_string(),
    };
    diag(
        "SKILLS_WELLKNOWN_FILE_FETCH_FAILED",
        format!(
            "Failed to download \"{}\" for skill \"{}\"{status_part} The skill cannot be installed without all listed files.",
            sanitize_metadata(path),
            sanitize_metadata(skill)
        ),
    )
}

fn load_legacy(disc: &DiscoveredInternal) -> Result<WellKnownSkill> {
    if let Some(loaded) = &disc.loaded {
        return Ok(loaded.clone());
    }
    let EntryKind::V1 {
        files: entry_files,
        directory_url,
        ..
    } = &disc.entry.kind
    else {
        return Ok(disc.skill.clone());
    };
    let other_files: Vec<String> = entry_files
        .iter()
        .filter(|f| !f.eq_ignore_ascii_case("skill.md"))
        .cloned()
        .collect();
    let mut budget: u64 = disc
        .skill
        .files
        .get("SKILL.md")
        .map(|f| f.content.len() as u64)
        .unwrap_or(0);
    let mut files = disc.skill.files.clone();
    for file_path in &other_files {
        let url = format!("{directory_url}/{file_path}");
        let mut resp = match http_get(&url, &[], Duration::from_millis(FILE_FETCH_TIMEOUT_MS)) {
            Ok(r) => r,
            Err(_) => return Err(file_fetch_failed(&disc.entry.name, file_path, None)),
        };
        let status = resp.status;
        if !(200..300).contains(&status) {
            return Err(file_fetch_failed(&disc.entry.name, file_path, Some(status)));
        }
        let max_allowed = MAX_ARCHIVE_UNPACKED_BYTES.saturating_sub(budget);
        let bytes = match read_response_bytes(&mut resp, max_allowed, wellknown_archive_too_large())
        {
            Ok(b) => b,
            Err(_) => return Err(file_fetch_failed(&disc.entry.name, file_path, None)),
        };
        budget += bytes.len() as u64;
        files.insert(
            file_path.clone(),
            WellKnownFileContent {
                content: String::from_utf8_lossy(&bytes).into_owned(),
                executable: false,
            },
        );
    }
    let mut skill = disc.skill.clone();
    skill.files = files;
    Ok(skill)
}

// ---------------------------------------------------------------------------
// Artifact (v2) fetch
// ---------------------------------------------------------------------------

struct ArtifactData {
    content_type: String,
    bytes: Vec<u8>,
    digest: String,
}

fn fetch_artifact_once(
    url: &str,
    headers: &[(String, String)],
) -> std::result::Result<Option<ArtifactData>, FetchErr> {
    let mut resp = match http_get(url, headers, Duration::from_millis(FILE_FETCH_TIMEOUT_MS)) {
        Ok(r) => r,
        Err(e) => return Err(FetchErr::Other(e)),
    };
    if !(200..300).contains(&resp.status) {
        return Ok(None);
    }
    let content_type = resp.content_type.clone();
    let bytes = read_response_bytes(
        &mut resp,
        MAX_ARCHIVE_UNPACKED_BYTES,
        wellknown_archive_too_large(),
    )?;
    let digest = sha256_prefixed(&bytes);
    Ok(Some(ArtifactData {
        content_type,
        bytes,
        digest,
    }))
}

type ExtractArchiveResult = Result<(Vec<(String, Vec<u8>)>, HashSet<String>)>;

fn extract_archive(bytes: &[u8], artifact_url: &str, content_type: &str) -> ExtractArchiveResult {
    let url_lower = artifact_url.to_ascii_lowercase();
    let is_zip = content_type.contains("application/zip")
        || url_lower.ends_with(".zip")
        || (bytes.len() >= 2 && bytes[0] == 0x50 && bytes[1] == 0x4b);
    if is_zip {
        let (entries, executables) = read_zip_archive_full(
            bytes,
            &ArchiveLimits {
                max_extracted_bytes: MAX_ARCHIVE_UNPACKED_BYTES,
                max_entries: MAX_ARCHIVE_FILES,
            },
        )?;
        return Ok((
            entries.into_iter().map(|e| (e.path, e.contents)).collect(),
            executables,
        ));
    }
    let is_tar_gz = content_type.contains("application/gzip")
        || content_type.contains("application/x-gzip")
        || url_lower.ends_with(".tar.gz")
        || url_lower.ends_with(".tgz")
        || (bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b);
    if is_tar_gz {
        return extract_tar_gz_internal(bytes);
    }
    Err(diag(
        "SKILLS_ARCHIVE_UNSUPPORTED_FORMAT",
        "Unsupported archive format".to_string(),
    ))
}

fn fetch_artifact_skill(entry: &InternalEntry) -> Result<Option<WellKnownSkill>> {
    let EntryKind::V2 {
        ty,
        artifact_url,
        digest: expected,
    } = &entry.kind
    else {
        return Ok(None);
    };
    let initial = match fetch_artifact_once(artifact_url, &[]) {
        Ok(Some(d)) => d,
        Ok(None) => return Ok(None),
        Err(_) => return Ok(None),
    };
    let mut data = initial;
    if data.digest != *expected {
        let retry_headers = vec![("Accept-Encoding".to_string(), "identity".to_string())];
        match fetch_artifact_once(artifact_url, &retry_headers) {
            Ok(Some(retry)) if retry.digest == *expected => {
                data = retry;
            }
            Ok(Some(retry)) => {
                return Err(diag(
                    "SKILLS_WELLKNOWN_DIGEST_MISMATCH",
                    format!(
                        "Digest mismatch for skill '{}': expected {}, received {}.",
                        entry.name, expected, retry.digest
                    ),
                ));
            }
            _ => {
                return Err(diag(
                    "SKILLS_WELLKNOWN_DIGEST_MISMATCH",
                    format!(
                        "Digest mismatch for skill '{}': expected {}, received {}.",
                        entry.name, expected, data.digest
                    ),
                ));
            }
        }
    }

    let (files_vec, executables): (Vec<(String, Vec<u8>)>, HashSet<String>) = if ty == "skill-md" {
        (
            vec![("SKILL.md".to_string(), data.bytes.clone())],
            HashSet::new(),
        )
    } else {
        match extract_archive(&data.bytes, artifact_url, &data.content_type) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        }
    };

    let Some((_, skill_md_bytes)) = files_vec.iter().find(|(p, _)| p == "SKILL.md") else {
        return Ok(None);
    };
    let content = String::from_utf8_lossy(skill_md_bytes).into_owned();
    let mut files: HashMap<String, WellKnownFileContent> = HashMap::new();
    for (path, bytes) in &files_vec {
        let file_content = if path == "SKILL.md" {
            content.clone()
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        };
        files.insert(
            path.clone(),
            WellKnownFileContent {
                content: file_content,
                executable: executables.contains(path),
            },
        );
    }
    Ok(parse_well_known_skill(&content, entry, files, executables))
}

fn fetch_skill_internal(entry: &InternalEntry) -> Result<Option<WellKnownSkill>> {
    match &entry.kind {
        EntryKind::V1 { .. } => {
            let Some(disc) = discover_legacy(entry) else {
                return Ok(None);
            };
            Ok(Some(load_legacy(&disc)?))
        }
        EntryKind::V2 { .. } => fetch_artifact_skill(entry),
    }
}

// ---------------------------------------------------------------------------
// tar.gz extraction (upstream manual parser semantics)
// ---------------------------------------------------------------------------

fn read_tar_string(buffer: &[u8], offset: usize, length: usize) -> String {
    let slice = &buffer[offset..offset + length];
    let end = slice.iter().position(|b| *b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn parse_tar_int(text: &str) -> Option<i64> {
    // parseInt(text.trim(), 8) (upstream): leading octal digits after optional sign.
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (sign, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let mut value: i64 = 0;
    let mut seen = false;
    for c in digits.chars() {
        let Some(d) = c.to_digit(8) else { break };
        seen = true;
        value = value.checked_mul(8)?.checked_add(i64::from(d))?;
    }
    if seen {
        Some(sign * value)
    } else {
        None
    }
}

fn normalize_tar_path(raw_path: &str) -> Option<String> {
    if raw_path.is_empty()
        || raw_path.starts_with('/')
        || raw_path.starts_with('\\')
        || raw_path.contains('\\')
        || raw_path.contains('\0')
    {
        return None;
    }
    let bytes = raw_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let parts: Vec<&str> = raw_path.split('/').collect();
    if parts.contains(&"..") {
        return None;
    }
    let normalized = parts
        .into_iter()
        .filter(|p| !p.is_empty() && *p != ".")
        .collect::<Vec<_>>()
        .join("/");
    if normalized.is_empty() || has_drive_prefix(&normalized) {
        None
    } else {
        Some(normalized)
    }
}

fn extract_tar_gz_internal(bytes: &[u8]) -> ExtractArchiveResult {
    let decoder = flate2::read::GzDecoder::new(bytes).take(MAX_TAR_BYTES + 1);
    let mut tar: Vec<u8> = Vec::new();
    let mut decoder = decoder;
    decoder.read_to_end(&mut tar).map_err(|e| {
        // Non-size gunzip failures surface as a generic throw in upstream; the
        // artifact flow swallows them, direct callers see an invalid archive.
        diag("SKILLS_ARCHIVE_INVALID", e.to_string())
    })?;
    if tar.len() as u64 > MAX_TAR_BYTES {
        return Err(wellknown_archive_too_large());
    }

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut executables: HashSet<String> = HashSet::new();
    let mut path_tracker = ArchivePathTracker::default();
    let mut total_bytes: u64 = 0;
    let mut offset: usize = 0;

    while offset + TAR_BLOCK_BYTES <= tar.len() {
        let header = &tar[offset..offset + TAR_BLOCK_BYTES];
        if header.iter().all(|b| *b == 0) {
            break;
        }
        let name = read_tar_string(header, 0, 100);
        let mode = parse_tar_int(&read_tar_string(header, 100, 8)).unwrap_or(0);
        let size_text = read_tar_string(header, 124, 12);
        let size_trimmed = size_text.trim();
        let size: i64 = if size_trimmed.is_empty() {
            0
        } else {
            match parse_tar_int(size_trimmed) {
                Some(v) => v,
                None => return Err(invalid_archive("Invalid tar entry size")),
            }
        };
        let type_flag = header[156];
        let prefix = read_tar_string(header, 345, 155);
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if size < 0 {
            return Err(invalid_archive("Invalid tar entry size"));
        }
        let size = usize::try_from(size).map_err(|_| invalid_archive("Invalid tar entry size"))?;
        offset += TAR_BLOCK_BYTES;

        if type_flag == 0x32 || type_flag == 0x31 {
            // '2' symlink, '1' hard link
            return Err(diag(
                "SKILLS_ARCHIVE_LINK_ENTRY",
                "Archive links are not supported".to_string(),
            ));
        }

        if type_flag == 0 || type_flag == 0x30 {
            if offset.checked_add(size).is_none_or(|end| end > tar.len()) {
                return Err(invalid_archive("Truncated tar archive"));
            }
            let Some(normalized_path) = normalize_tar_path(&path) else {
                return Err(diag(
                    "SKILLS_WELLKNOWN_ARCHIVE_UNSAFE_PATH",
                    format!("Unsafe archive path: {}", sanitize_metadata(&path)),
                ));
            };
            path_tracker.add_file(&normalized_path)?;
            total_bytes += size as u64;
            if total_bytes > MAX_ARCHIVE_UNPACKED_BYTES {
                return Err(wellknown_archive_too_large());
            }
            if files.len() >= MAX_ARCHIVE_FILES {
                return Err(wellknown_archive_too_many());
            }
            let content = tar[offset..offset + size].to_vec();
            if mode & 0o111 != 0 {
                executables.insert(normalized_path.clone());
            }
            files.push((normalized_path, content));
        }

        offset = offset.saturating_add(
            size.div_ceil(TAR_BLOCK_BYTES)
                .saturating_mul(TAR_BLOCK_BYTES),
        );
    }

    if !files.iter().any(|(p, _)| p == "SKILL.md") {
        return Err(diag(
            "SKILLS_ARCHIVE_MISSING_SKILL_MD",
            "Archive missing root SKILL.md".to_string(),
        ));
    }
    Ok((files, executables))
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

fn discover_internal(
    base_url: &str,
    include_internal: bool,
    max_index_bytes: Option<u64>,
) -> Result<Vec<DiscoveredInternal>> {
    let candidates = fetch_index_candidates(base_url, max_index_bytes, false)?;

    let scope: Option<(String, String)> = parse_url(base_url).and_then(|parsed| {
        let scope_path = strip_one_trailing_slash(&parsed.path).to_string();
        if scope_path.is_empty() {
            None
        } else {
            Some((scope_path, origin_of(&parsed)))
        }
    });

    let scoped_candidates: Vec<&Candidate> = match &scope {
        Some((_, root_url)) => candidates
            .iter()
            .filter(|c| c.resolved_base_url != *root_url)
            .collect(),
        None => candidates.iter().collect(),
    };

    let include_internal = include_internal || should_install_internal_skills();

    for candidate in &scoped_candidates {
        let mut loaded: Vec<DiscoveredInternal> = Vec::new();
        for entry in &candidate.entries {
            match &entry.kind {
                EntryKind::V1 { .. } => {
                    if let Some(disc) = discover_legacy(entry) {
                        loaded.push(disc);
                    }
                }
                EntryKind::V2 { .. } => {
                    if let Some(skill) = fetch_artifact_skill(entry)? {
                        let mut file_paths: Vec<String> = skill.files.keys().cloned().collect();
                        file_paths.sort();
                        loaded.push(DiscoveredInternal {
                            skill: skill.clone(),
                            file_paths,
                            entry: entry.clone(),
                            loaded: Some(skill),
                        });
                    }
                }
            }
        }
        let skills: Vec<DiscoveredInternal> = loaded
            .into_iter()
            .filter(|disc| {
                include_internal || !is_internal_skill(&skill_metadata_value(&disc.skill))
            })
            .collect();
        if !skills.is_empty() {
            return Ok(skills);
        }
    }

    if let Some((scope_path, root_url)) = &scope {
        if scoped_candidates.len() < candidates.len() {
            return Err(diag(
                "SKILLS_WELLKNOWN_SCOPE_NOT_FOUND",
                format!(
                    "No skills found for the scoped path '{scope_path}' on {root_url}. Not falling back to the root skills index because that would install every skill the host publishes. Check the URL, or run 'skills add {root_url}' to install from the root index."
                ),
            ));
        }
    }
    Ok(Vec::new())
}

// ---------------------------------------------------------------------------
// Entry reconstruction helpers for the flattened public shapes
// ---------------------------------------------------------------------------

fn infer_ty_from_url(url: &str) -> String {
    let lower_path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .to_ascii_lowercase();
    if lower_path.ends_with(".zip")
        || lower_path.ends_with(".tar.gz")
        || lower_path.ends_with(".tgz")
    {
        "archive".to_string()
    } else {
        "skill-md".to_string()
    }
}

fn find_in_index(base_url: &str, name: &str) -> Option<InternalEntry> {
    let candidates = fetch_index_candidates(base_url, None, false).ok()?;
    for candidate in &candidates {
        for entry in &candidate.entries {
            if entry.name == name {
                return Some(entry.clone());
            }
        }
    }
    None
}

fn internal_from_normalized(
    base_url: &str,
    normalized: &NormalizedWellKnownEntry,
) -> InternalEntry {
    if let Some(digest) = &normalized.digest {
        let ty = infer_ty_from_url(&normalized.source_url);
        return InternalEntry {
            index_entry: WellKnownSkillEntry {
                source: None,
                name: normalized.name.clone(),
                description: normalized.description.clone(),
                url: Some(normalized.source_url.clone()),
                digest: Some(digest.clone()),
                ty: Some(ty.clone()),
            },
            name: normalized.name.clone(),
            description: normalized.description.clone(),
            kind: EntryKind::V2 {
                ty,
                artifact_url: normalized.source_url.clone(),
                digest: digest.clone(),
            },
        };
    }
    if let Some(found) = find_in_index(base_url, &normalized.name) {
        return found;
    }
    let skill_md_url = normalized.source_url.clone();
    let directory_url =
        if skill_md_url.len() >= 8 && skill_md_url.to_ascii_lowercase().ends_with("/skill.md") {
            skill_md_url[..skill_md_url.len() - 8].to_string()
        } else {
            skill_md_url.clone()
        };
    InternalEntry {
        index_entry: WellKnownSkillEntry {
            source: None,
            name: normalized.name.clone(),
            description: normalized.description.clone(),
            url: None,
            digest: None,
            ty: None,
        },
        name: normalized.name.clone(),
        description: normalized.description.clone(),
        kind: EntryKind::V1 {
            files: vec!["SKILL.md".to_string()],
            directory_url,
            skill_md_url,
        },
    }
}

fn internal_from_raw_entry(base_url: &str, raw: &WellKnownSkillEntry) -> InternalEntry {
    if raw.ty.is_some() || raw.digest.is_some() || raw.url.is_some() {
        let url_raw = raw.url.clone().unwrap_or_default();
        // Resolve like the index-relative artifact URL (upstream artifactUrl).
        let base_trimmed = strip_one_trailing_slash(base_url);
        let index_base = if base_trimmed.contains(".well-known") {
            base_trimmed.to_string()
        } else {
            format!("{base_trimmed}/.well-known/agent-skills/{INDEX_FILE}")
        };
        let artifact_url = resolve_url(&url_raw, &index_base).unwrap_or_else(|| url_raw.clone());
        let ty = raw.ty.clone().unwrap_or_else(|| "skill-md".to_string());
        return InternalEntry {
            index_entry: raw.clone(),
            name: raw.name.clone(),
            description: raw.description.clone(),
            kind: EntryKind::V2 {
                ty,
                artifact_url,
                digest: raw.digest.clone().unwrap_or_default(),
            },
        };
    }
    if let Some(found) = find_in_index(base_url, &raw.name) {
        return found;
    }
    let base_trimmed = strip_one_trailing_slash(base_url);
    let directory_url = format!("{base_trimmed}/.well-known/agent-skills/{}", raw.name);
    InternalEntry {
        index_entry: raw.clone(),
        name: raw.name.clone(),
        description: raw.description.clone(),
        kind: EntryKind::V1 {
            files: vec!["SKILL.md".to_string()],
            skill_md_url: format!("{}/SKILL.md", directory_url),
            directory_url,
        },
    }
}

// ---------------------------------------------------------------------------
// Provider
// ---------------------------------------------------------------------------

impl WellKnownProvider {
    pub fn fetch_all_skills(
        &self,
        base_url: &str,
        options: &FetchAllSkillsOptions,
    ) -> Result<Vec<RemoteSkill>> {
        let discovered =
            discover_internal(base_url, options.include_internal, options.max_index_bytes)?;
        let mut out = Vec::with_capacity(discovered.len());
        for disc in &discovered {
            let skill = if let Some(loaded) = &disc.loaded {
                loaded.clone()
            } else {
                load_legacy(disc)?
            };
            out.push(to_remote_skill(&disc.entry, &skill));
        }
        Ok(out)
    }

    pub fn discover_skills(&self, base_url: &str) -> Result<Vec<DiscoveredWellKnownSkill>> {
        let discovered = discover_internal(base_url, false, None)?;
        Ok(discovered
            .into_iter()
            .map(|d| DiscoveredWellKnownSkill {
                file_paths: d.file_paths,
            })
            .collect())
    }
}

impl WellKnownProvider {
    pub fn matches(&self, url: &str) -> ProviderMatch {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return ProviderMatch {
                matches: false,
                source_identifier: None,
            };
        }
        match parse_url(url) {
            Some(parsed) => {
                if ["github.com", "gitlab.com", "huggingface.co"]
                    .contains(&parsed.hostname.as_str())
                {
                    ProviderMatch {
                        matches: false,
                        source_identifier: None,
                    }
                } else {
                    ProviderMatch {
                        matches: true,
                        source_identifier: Some(format!("wellknown/{}", parsed.hostname)),
                    }
                }
            }
            None => ProviderMatch {
                matches: false,
                source_identifier: None,
            },
        }
    }

    pub fn source_identifier(&self, url: &str) -> Option<String> {
        match parse_url(url) {
            Some(parsed) => {
                let host = parsed
                    .hostname
                    .strip_prefix("www.")
                    .unwrap_or(&parsed.hostname);
                Some(host.to_string())
            }
            None => Some("unknown".to_string()),
        }
    }

    pub fn to_raw_url(&self, base_url: &str, path: &str) -> String {
        let joined = if path.is_empty() {
            base_url.to_string()
        } else {
            format!(
                "{}/{}",
                strip_one_trailing_slash(base_url),
                path.strip_prefix('/').unwrap_or(path)
            )
        };
        if joined.to_ascii_lowercase().ends_with("/skill.md") {
            return joined;
        }
        let Some(parsed) = parse_url(&joined) else {
            return joined;
        };
        // /\/.well-known\/(?:agent-skills|skills)\/([^/]+)\/?$/
        let mut explicit_name: Option<String> = None;
        for wkpath in WELL_KNOWN_PATHS {
            let marker = format!("/{wkpath}/");
            if let Some(pos) = parsed.path.find(&marker) {
                let rest = &parsed.path[pos + marker.len()..];
                let seg = rest.strip_suffix('/').unwrap_or(rest);
                if !seg.is_empty() && !seg.contains('/') {
                    explicit_name = Some(seg.to_string());
                    break;
                }
            }
        }
        let (base_path, suffix) = if let Some(name) = &explicit_name {
            // basePath = pathname.replace(/\/.well-known\/(agent-skills|skills)\/.*$/, '')
            let mut cut: Option<usize> = None;
            for wkpath in WELL_KNOWN_PATHS {
                let m = format!("/{wkpath}/");
                if let Some(pos) = parsed.path.find(&m) {
                    cut = Some(pos);
                    break;
                }
            }
            let bp = match cut {
                Some(pos) => parsed.path[..pos].to_string(),
                None => parsed.path.clone(),
            };
            (bp, format!("{name}/SKILL.md"))
        } else {
            (
                strip_one_trailing_slash(&parsed.path).to_string(),
                INDEX_FILE.to_string(),
            )
        };
        format!(
            "{}://{}{}/{}/{}",
            parsed.scheme, parsed.authority, base_path, WELL_KNOWN_PATHS[0], suffix
        )
    }

    pub fn fetch_skill(
        &self,
        base_url: &str,
        entry: &NormalizedWellKnownEntry,
    ) -> Result<RemoteSkill> {
        let internal = internal_from_normalized(base_url, entry);
        match fetch_skill_internal(&internal)? {
            Some(skill) => Ok(to_remote_skill(&internal, &skill)),
            None => Err(index_not_found()),
        }
    }

    pub fn fetch_skill_by_entry(
        &self,
        base_url: &str,
        entry: &WellKnownSkillEntry,
    ) -> Result<WellKnownSkill> {
        let internal = internal_from_raw_entry(base_url, entry);
        match fetch_skill_internal(&internal)? {
            Some(skill) => Ok(skill),
            None => Err(index_not_found()),
        }
    }

    pub fn fetch_index(&self, base_url: &str) -> Result<Vec<NormalizedWellKnownEntry>> {
        let candidates = fetch_index_candidates(base_url, None, false)?;
        match candidates.first() {
            Some(candidate) => Ok(candidate
                .entries
                .iter()
                .map(|e| e.to_normalized())
                .collect()),
            None => Ok(Vec::new()),
        }
    }

    pub fn extract_tar_gz(&self, bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
        Ok(extract_tar_gz_internal(bytes)?.0)
    }
}
