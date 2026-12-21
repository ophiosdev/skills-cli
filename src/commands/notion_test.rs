use crate::diagnostics::{Diagnostic, Result};
use crate::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use crate::skills::sanitize::{sanitize_metadata, sanitize_name, strip_terminal_escapes};
use crate::ui::color::PC;
use serde::{Deserialize, Serialize};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct NotionPack {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version_id: String,
    #[serde(
        rename = "skillCount",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub skill_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NotionDownloadRoot {
    pub url: String,
    pub root_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PreparedNotionSkillSource {
    pub root_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub downloads: Vec<NotionDownloadRoot>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PreparedNotionPackSource {
    pub pack_count: usize,
    pub skill_count: usize,
    pub downloads: Vec<NotionDownloadRoot>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NotionPackSelectorOptions {
    pub yes: bool,
    pub list: bool,
    pub skill: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NtnApiOptions {
    pub timeout_ms: Option<u64>,
}

const NOTION_API_VERSION: &str = "2026-03-11";
const NTN_TIMEOUT_MS: u64 = 30_000;
const NTN_MAX_BUFFER_BYTES: usize = 10 * 1024 * 1024;
const NOTION_DOWNLOAD_MAX_BYTES: u64 = 50 * 1024 * 1024;
const NOTION_EXTRACT_MAX_BYTES: u64 = 100 * 1024 * 1024;
const NOTION_EXTRACT_MAX_FILES: usize = 5000;
const NOTION_PACK_URL_PREFIX: &str = "notion://packs/";

fn diag(code: &str, message: String) -> Diagnostic {
    Diagnostic::new(code, message)
}

fn missing_field(field: &str, response: &str) -> Diagnostic {
    diag(
        "SKILLS_NOTION_RESPONSE_MISSING_FIELD",
        format!("Notion Agent Plugins {response} is missing {field}"),
    )
}

fn invalid_field(field: &str, response: &str) -> Diagnostic {
    diag(
        "SKILLS_NOTION_RESPONSE_INVALID_FIELD",
        format!("Notion Agent Plugins {response} has an invalid {field}"),
    )
}

fn require_string(value: Option<&serde_json::Value>, field: &str) -> Result<String> {
    match value {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Ok(s.clone()),
        _ => Err(missing_field(field, "response")),
    }
}

/// encodeURIComponent (leaves A-Za-z0-9 - _ . ! ~ * ' ( ) untouched).
fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(b) = u8::from_str_radix(hex, 16) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_allowed_directory_url(value: &str) -> bool {
    let Some(rest) = value.split_once("://") else {
        return false;
    };
    let (scheme, after) = rest;
    let host = after
        .split('/')
        .next()
        .unwrap_or("")
        .split('@')
        .next_back()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    // Strip brackets for [::1] handling below by comparing raw authority.
    let authority = after.split('/').next().unwrap_or("");
    let host_only = authority.rsplit('@').next().unwrap_or("");
    let hostname = if host_only.starts_with('[') {
        host_only
            .split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or(host_only.to_string())
    } else {
        host.to_string()
    };
    match scheme {
        "https" => true,
        "http" => matches!(hostname.as_str(), "localhost" | "127.0.0.1" | "[::1]"),
        _ => false,
    }
}

fn download_directory(url: &str) -> Result<crate::sources::download::DownloadedSource> {
    crate::sources::download::download_source(
        url,
        &crate::sources::download::DownloadSourceOptions {
            download_max_bytes: Some(NOTION_DOWNLOAD_MAX_BYTES),
            extract_max_bytes: Some(NOTION_EXTRACT_MAX_BYTES),
            extract_max_files: Some(NOTION_EXTRACT_MAX_FILES),
        },
    )
}

struct NtnOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    status: Option<i32>,
}

fn run_ntn_raw(args: &[String], timeout_ms: u64) -> Result<String> {
    if std::env::var("SKILLS_DEBUG").as_deref() == Ok("1") {
        eprintln!("[notion] ntn {}", args.join(" "));
    }
    let mut child = Command::new("ntn")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                diag(
                    "SKILLS_NOTION_CLI_MISSING",
                    "Notion CLI (ntn) is required. Install it from:\nhttps://developers.notion.com/cli/get-started/overview\nThen run `ntn login`.".to_string(),
                )
            } else {
                diag(
                    "SKILLS_NOTION_CLI_START_FAILED",
                    format!("Unable to start ntn: {}", strip_terminal_escapes(&e.to_string())),
                )
            }
        })?;

    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = out_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = err_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let secs = if timeout_ms % 1000 == 0 {
                        (timeout_ms / 1000).to_string()
                    } else {
                        format!("{}", timeout_ms as f64 / 1000.0)
                    };
                    return Err(diag(
                        "SKILLS_NOTION_API_TIMEOUT",
                        format!("ntn api timed out after {secs} seconds"),
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                return Err(diag(
                    "SKILLS_NOTION_CLI_START_FAILED",
                    format!(
                        "Unable to start ntn: {}",
                        strip_terminal_escapes(&e.to_string())
                    ),
                ))
            }
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    let output = NtnOutput {
        stdout,
        stderr,
        status: status.and_then(|s| s.code()),
    };
    // Size check applies to combined output (upstream appends both streams).
    if output.stdout.len() + output.stderr.len() > NTN_MAX_BUFFER_BYTES {
        return Err(diag(
            "SKILLS_NOTION_API_OUTPUT_TOO_LARGE",
            "ntn api output exceeded 10 MiB".to_string(),
        ));
    }
    if output.status == Some(0) {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr_text = strip_terminal_escapes(&String::from_utf8_lossy(&output.stderr))
        .trim()
        .to_string();
    let message = if !stderr_text.is_empty() {
        format!("ntn api failed: {stderr_text}")
    } else {
        match output.status {
            Some(code) => format!("ntn api failed with exit code {code}"),
            None => "ntn api failed with exit code unknown".to_string(),
        }
    };
    Err(diag("SKILLS_NOTION_API_FAILED", message))
}

fn fetch_notion_json(args: &[String], label: &str, timeout_ms: u64) -> Result<serde_json::Value> {
    let mut full_args: Vec<String> = vec!["api".to_string()];
    full_args.extend(args.iter().cloned());
    full_args.push("--notion-version".to_string());
    full_args.push(NOTION_API_VERSION.to_string());
    let output = run_ntn_raw(&full_args, timeout_ms)?;
    serde_json::from_str(&output).map_err(|_| {
        diag(
            "SKILLS_NOTION_INVALID_JSON",
            format!("ntn returned invalid JSON for {label}"),
        )
    })
}

fn timeout_of(options: &NtnApiOptions) -> u64 {
    options.timeout_ms.unwrap_or(NTN_TIMEOUT_MS)
}

pub fn run_ntn_api(args: &[String]) -> Result<Vec<serde_json::Value>> {
    let output = run_ntn_raw(args, NTN_TIMEOUT_MS)?;
    match serde_json::from_str::<serde_json::Value>(&output) {
        Ok(serde_json::Value::Array(items)) => Ok(items),
        Ok(other) => Ok(vec![other]),
        Err(_) => Err(diag(
            "SKILLS_NOTION_INVALID_JSON",
            "ntn returned invalid JSON".to_string(),
        )),
    }
}

fn parse_pack(value: &serde_json::Value) -> Result<Option<NotionPack>> {
    let Some(obj) = value.as_object() else {
        return Err(diag(
            "SKILLS_NOTION_INVALID_PACK",
            "Notion Agent Plugins response contains an invalid pack".to_string(),
        ));
    };
    let Some(name_raw) = obj.get("name").and_then(|v| v.as_str()) else {
        return Err(missing_field("pack.name", "response"));
    };
    let name = sanitize_metadata(name_raw);
    if name.is_empty() {
        return Ok(None);
    }
    let description = match obj.get("description") {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => sanitize_metadata(s),
        Some(_) => return Err(invalid_field("pack.description", "response")),
    };
    Ok(Some(NotionPack {
        id: require_string(obj.get("id"), "pack.id")?,
        name,
        description,
        version_id: require_string(obj.get("version_id"), "pack.version_id")?,
        skill_count: None,
    }))
}

pub fn fetch_notion_packs(options: &NtnApiOptions) -> Result<Vec<NotionPack>> {
    let mut packs = Vec::new();
    let mut seen_cursors: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut query_args = vec!["/v1/ai/plugins".to_string(), "page_size==100".to_string()];
        if let Some(c) = &cursor {
            query_args.push(format!("start_cursor=={c}"));
        }
        let value = fetch_notion_json(&query_args, "the Notion packs list", timeout_of(options))?;
        let Some(obj) = value.as_object() else {
            return Err(diag(
                "SKILLS_NOTION_INVALID_LIST_RESPONSE",
                "Notion Agent Plugins list response is invalid".to_string(),
            ));
        };
        let Some(results) = obj.get("results").and_then(|v| v.as_array()) else {
            return Err(diag(
                "SKILLS_NOTION_INVALID_LIST_RESPONSE",
                "Notion Agent Plugins list response is invalid".to_string(),
            ));
        };
        let has_more = match obj.get("has_more") {
            Some(serde_json::Value::Bool(b)) => *b,
            _ => return Err(missing_field("has_more", "list response")),
        };
        let next_cursor: Option<String> = match obj.get("next_cursor") {
            Some(serde_json::Value::Null) | None => None,
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(_) => return Err(invalid_field("next_cursor", "list response")),
        };
        for item in results {
            if let Some(pack) = parse_pack(item)? {
                packs.push(pack);
            }
        }
        if !has_more {
            break;
        }
        let Some(next) = next_cursor else {
            return Err(diag(
                "SKILLS_NOTION_INVALID_CURSOR",
                "Notion Agent Plugins pagination returned an invalid cursor".to_string(),
            ));
        };
        if next.is_empty() || seen_cursors.contains(&next) {
            return Err(diag(
                "SKILLS_NOTION_INVALID_CURSOR",
                "Notion Agent Plugins pagination returned an invalid cursor".to_string(),
            ));
        }
        seen_cursors.push(next.clone());
        cursor = Some(next);
    }
    Ok(packs)
}

struct NotionDirectory {
    id: String,
    version_id: String,
    url: String,
}

fn parse_directory(value: &serde_json::Value, label: &str) -> Result<NotionDirectory> {
    let invalid = || {
        diag(
            "SKILLS_NOTION_INVALID_DIRECTORY_RESPONSE",
            format!("Notion {label} directory response is invalid"),
        )
    };
    let Some(obj) = value.as_object() else {
        return Err(invalid());
    };
    let url = require_string(obj.get("url"), &format!("{label} directory url"))?;
    if !is_allowed_directory_url(&url) {
        return Err(invalid());
    }
    Ok(NotionDirectory {
        id: require_string(obj.get("id"), &format!("{label} directory id"))?,
        version_id: require_string(
            obj.get("version_id"),
            &format!("{label} directory version_id"),
        )?,
        url,
    })
}

fn fetch_pack_directory_internal(
    pack: &NotionPack,
    options: &NtnApiOptions,
) -> Result<NotionDirectory> {
    let endpoint = format!("/v1/ai/plugins/{}", encode_component(&pack.id));
    let label = format!(
        "Notion pack {}",
        serde_json::to_string(&pack.name).unwrap_or_default()
    );
    let value = fetch_notion_json(&[endpoint], &label, timeout_of(options))?;
    let directory = parse_directory(&value, "pack")?;
    if directory.id != pack.id || directory.version_id != pack.version_id {
        return Err(diag(
            "SKILLS_NOTION_PACK_CHANGED",
            format!(
                "Notion pack {} changed while preparing installation",
                serde_json::to_string(&pack.name).unwrap_or_default()
            ),
        ));
    }
    Ok(directory)
}

pub fn fetch_notion_pack_directory(
    pack: &NotionPack,
    options: &NtnApiOptions,
) -> Result<Vec<String>> {
    let directory = fetch_pack_directory_internal(pack, options)?;
    Ok(vec![directory.url])
}

pub fn fetch_notion_workspace_name(options: &NtnApiOptions) -> Result<Option<String>> {
    let result = (|| -> Result<Option<String>> {
        let value = fetch_notion_json(
            &["/v1/users/me".to_string()],
            "the Notion workspace",
            timeout_of(options),
        )?;
        let workspace = value
            .get("bot")
            .and_then(|bot| bot.get("workspace_name"))
            .and_then(|v| v.as_str());
        match workspace {
            Some(name) if !name.is_empty() => Ok(Some(sanitize_metadata(name))),
            _ => Ok(None),
        }
    })();
    Ok(result.ok().flatten())
}

pub fn is_notion_source(source: &str) -> bool {
    source.to_lowercase() == "notion"
}

pub fn notion_pack_url(pack_id: &str) -> String {
    format!("{}{}", NOTION_PACK_URL_PREFIX, encode_component(pack_id))
}

fn parse_notion_pack_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix(NOTION_PACK_URL_PREFIX)?;
    let decoded = percent_decode(rest);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

pub fn notion_page_url(page_id: &str) -> String {
    format!("https://www.notion.so/{}", page_id.replace('-', ""))
}

pub fn is_notion_pack_url(url: &str) -> bool {
    parse_notion_pack_url(url).is_some()
}

fn is_hex32(s: &str) -> bool {
    s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_dashed_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts[0].len() == 8
        && parts[1].len() == 4
        && parts[2].len() == 4
        && parts[3].len() == 4
        && parts[4].len() == 12
        && parts
            .iter()
            .all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

pub fn parse_notion_skill_url(source: &str) -> Option<serde_json::Value> {
    let (scheme, after) = source.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let (authority, path) = match after.split_once('/') {
        Some((a, p)) => (a, p),
        None => (after, ""),
    };
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_lowercase();
    let host_ok = host == "notion.so"
        || host == "notion.com"
        || host.ends_with(".notion.so")
        || host.ends_with(".notion.com");
    if !host_ok {
        return None;
    }
    let path_only = path.split(['?', '#']).next().unwrap_or("");
    let last_segment = path_only.split('/').rfind(|s| !s.is_empty())?;
    let decoded = percent_decode(last_segment).to_lowercase();
    // Dashed UUID at the end, preceded by start or '-'.
    let hex: String = if decoded.len() >= 36 {
        let tail = &decoded[decoded.len() - 36..];
        if is_dashed_uuid(tail) {
            let before_ok = decoded.len() == 36 || decoded.as_bytes()[decoded.len() - 37] == b'-';
            if before_ok {
                tail.replace('-', "")
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let hex = if hex.is_empty() {
        if decoded.len() >= 32 {
            let tail = &decoded[decoded.len() - 32..];
            let before_ok = decoded.len() == 32 || decoded.as_bytes()[decoded.len() - 33] == b'-';
            if is_hex32(tail) && before_ok {
                tail.to_string()
            } else {
                return None;
            }
        } else {
            return None;
        }
    } else {
        hex
    };
    let formatted = format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    );
    Some(serde_json::Value::String(formatted))
}

pub fn download_notion_url(url: &str) -> Result<PathBuf> {
    if let Some(pack_id) = parse_notion_pack_url(url) {
        let options = NtnApiOptions::default();
        let packs = fetch_notion_packs(&options)?;
        let Some(pack) = packs.iter().find(|p| p.id == pack_id) else {
            return Err(diag(
                "SKILLS_NOTION_NO_MATCHING_PACKS",
                format!("No matching Notion packs found for: {pack_id}"),
            ));
        };
        let directory = fetch_pack_directory_internal(pack, &options)?;
        let downloaded = download_directory(&directory.url)?;
        return Ok(downloaded.root_dir);
    }
    if let Some(serde_json::Value::String(page_id)) = parse_notion_skill_url(url) {
        let prepared = fetch_notion_skill_directory(&page_id)?;
        return Ok(prepared.root_dir);
    }
    Err(diag(
        "SKILLS_DOWNLOAD_NOT_A_SKILL",
        "Downloaded URL is not a valid SKILL.md file or supported archive".to_string(),
    ))
}

fn fetch_skill_directory_internal(
    page_id: &str,
    options: &NtnApiOptions,
) -> Result<NotionDirectory> {
    let endpoint = format!("/v1/ai/skills/{}", encode_component(page_id));
    let label = format!("Notion skill {page_id}");
    let value = fetch_notion_json(&[endpoint], &label, timeout_of(options))?;
    parse_directory(&value, "skill")
}

pub fn fetch_notion_skill_directory(page_id: &str) -> Result<PreparedNotionSkillSource> {
    let options = NtnApiOptions::default();
    let directory = fetch_skill_directory_internal(page_id, &options)?;
    let downloaded = download_directory(&directory.url)?;
    Ok(PreparedNotionSkillSource {
        root_dir: downloaded.root_dir.clone(),
        temp_dir: downloaded.temp_dir,
        downloads: vec![NotionDownloadRoot {
            url: notion_page_url(page_id),
            root_dir: downloaded.root_dir,
        }],
    })
}

pub fn prepare_notion_skill_source(page_id: &str) -> Result<PreparedNotionSkillSource> {
    let options = NtnApiOptions::default();
    let directory = fetch_skill_directory_internal(page_id, &options)?;
    let workspace = fetch_notion_workspace_name(&options).ok().flatten();
    let downloaded = download_directory(&directory.url)?;
    let _ = workspace;
    Ok(PreparedNotionSkillSource {
        root_dir: downloaded.root_dir.clone(),
        temp_dir: downloaded.temp_dir,
        downloads: vec![NotionDownloadRoot {
            url: notion_page_url(page_id),
            root_dir: downloaded.root_dir,
        }],
    })
}

fn mkdtemp_prefix(prefix: &str) -> Result<PathBuf> {
    let base = std::env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    for i in 0..1000u32 {
        let candidate = base.join(format!("{}{}-{}-{}", prefix, std::process::id(), nanos, i));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(diag("SKILLS_IO_ERROR", e.to_string()));
            }
        }
    }
    Err(diag(
        "SKILLS_IO_ERROR",
        "could not create temp directory".to_string(),
    ))
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest).map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
    for entry in std::fs::read_dir(src).map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))? {
        let entry = entry.map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        let ft = entry
            .file_type()
            .map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        if ft.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        }
    }
    Ok(())
}

fn skill_md_rel_path(root: &Path, skill: &crate::types::Skill) -> String {
    let skill_path = Path::new(&skill.path);
    let rel = path_relative(root, skill_path);
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if rel_str.to_lowercase().ends_with("skill.md") {
        format!("./{rel_str}")
    } else if rel_str.is_empty() || rel_str == "." {
        "./.".to_string()
    } else {
        format!("./{rel_str}")
    }
}

fn path_relative(base: &Path, target: &Path) -> PathBuf {
    let base_parts: Vec<String> = base
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let target_parts: Vec<String> = target
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let mut common = 0;
    while common < base_parts.len()
        && common < target_parts.len()
        && base_parts[common] == target_parts[common]
    {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..base_parts.len() {
        out.push("..");
    }
    for part in &target_parts[common..] {
        out.push(part);
    }
    out
}

/// TTY-only pack picker: reads keypresses from stdin (space toggles,
/// arrows/Ctrl-N/Ctrl-P move, Enter submits, Ctrl-C cancels).
/// Returns None on cancel/EOF.
fn prompt_select_packs(sorted: &[NotionPack]) -> Option<Vec<usize>> {
    // Raw mode so single keypresses deliver without Enter (cooked stdin
    // would line-buffer them); no-op when stdin is a pipe.
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    use std::io::Read as _;
    let mut selected: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut cursor = 0usize;
    let stdin = std::io::stdin();
    let render = |selected: &std::collections::HashSet<usize>, cursor: usize| {
        let mut out = String::from("Select Notion packs to install (space to toggle)\n");
        for (i, pack) in sorted.iter().enumerate() {
            let mark = if selected.contains(&i) { "●" } else { "○" };
            let pointer = if i == cursor { "❯" } else { " " };
            out.push_str(&format!("{} {} {}\n", pointer, mark, pack.name));
        }
        if crate::ui::prompts::stdout_is_tty() {
            // Raw mode: driver will not translate \n, emit CRLF explicitly.
            print!("{}", out.replace('\n', "\r\n"));
        } else {
            print!("{out}");
        }
        let _ = std::io::stdout().flush();
    };
    render(&selected, cursor);
    let mut byte = [0u8; 1];
    loop {
        let n = {
            let mut lock = stdin.lock();
            lock.read(&mut byte).unwrap_or(0)
        };
        if n == 0 {
            return None;
        }
        match byte[0] {
            0x03 => return None, // Ctrl-C
            0x0e => {
                if cursor + 1 < sorted.len() {
                    cursor += 1;
                }
            }
            0x10 => {
                cursor = cursor.saturating_sub(1);
            }
            b' ' => {
                if !selected.remove(&cursor) {
                    selected.insert(cursor);
                }
            }
            b'\r' | b'\n' => {
                if selected.is_empty() {
                    continue;
                }
                let mut idx: Vec<usize> = selected.into_iter().collect();
                idx.sort_unstable();
                return Some(idx);
            }
            0x1b => {
                // Escape sequence: consume following bytes.
                let mut b2 = [0u8; 1];
                let mut lk = stdin.lock();
                if lk.read(&mut b2).unwrap_or(0) == 0 {
                    return None;
                }
                let mut b3 = [0u8; 1];
                let _ = lk.read(&mut b3);
                match b3[0] {
                    b'A' => cursor = cursor.saturating_sub(1),
                    b'B' => {
                        if cursor + 1 < sorted.len() {
                            cursor += 1;
                        }
                    }
                    _ => return None,
                }
            }
            _ => continue,
        }
        render(&selected, cursor);
    }
}

pub fn prepare_notion_pack_source() -> Result<PreparedNotionPackSource> {
    let options = NtnApiOptions::default();
    let packs = fetch_notion_packs(&options)?;
    let _workspace = fetch_notion_workspace_name(&options).ok().flatten();
    if packs.is_empty() {
        return Err(diag(
            "SKILLS_NOTION_NO_PACKS",
            "Notion returned no packs for the authenticated workspace".to_string(),
        ));
    }
    let mut sorted = packs.clone();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));

    // The stub signature carries no selector options, so `--list` (upstream
    // PrepareNotionPackSourceOptions.list) is detected from argv: print the
    // pack list like upstream and stage one placeholder skill per pack so the
    // caller's list flow can render it without downloading anything.
    let list_mode = std::env::args().any(|a| a == "--list" || a == "-l");
    if list_mode {
        println!();
        println!("{}", PC.bold("Available Notion packs"));
        for pack in &sorted {
            println!("{}", PC.cyan(&pack.name));
            if !pack.description.is_empty() {
                println!("  {}", pack.description);
            }
        }
        println!("Select a pack by running the command without --list.");

        let staging = mkdtemp_prefix("skills-notion-")?;
        let packs_dir = staging.join("packs");
        let mut downloads: Vec<NotionDownloadRoot> = Vec::with_capacity(sorted.len());
        let mut manifest_plugins: Vec<serde_json::Value> = Vec::with_capacity(sorted.len());
        for (index, pack) in sorted.iter().enumerate() {
            let sanitized = sanitize_name(&pack.name);
            let truncated: String = sanitized.chars().take(100).collect();
            let directory_name = format!("pack-{}-{}", index + 1, truncated);
            let pack_dir = packs_dir.join(&directory_name);
            let skill_dir = pack_dir.join("skills").join(&sanitized);
            std::fs::create_dir_all(&skill_dir)
                .map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
            let description = if pack.description.is_empty() {
                "Notion plugin pack".to_string()
            } else {
                pack.description.clone()
            };
            let yaml_name = serde_yaml::to_string(&serde_json::json!(pack.name))
                .unwrap_or_else(|_| pack.name.clone())
                .trim_end()
                .to_string();
            let yaml_desc = serde_yaml::to_string(&serde_json::json!(description))
                .unwrap_or_else(|_| description.clone())
                .trim_end()
                .to_string();
            std::fs::write(
                skill_dir.join("SKILL.md"),
                format!("---\nname: {yaml_name}\ndescription: {yaml_desc}\n---\n"),
            )
            .map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
            downloads.push(NotionDownloadRoot {
                url: notion_pack_url(&pack.id),
                root_dir: pack_dir,
            });
            manifest_plugins.push(serde_json::json!({
                "name": pack.name,
                "source": format!("./{directory_name}"),
                "skills": [format!("./skills/{sanitized}/SKILL.md")],
            }));
        }
        let manifest_dir = staging.join(".claude-plugin");
        std::fs::create_dir_all(&manifest_dir)
            .map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        let manifest = serde_json::json!({
            "metadata": {"pluginRoot": "./packs"},
            "plugins": manifest_plugins,
        });
        let mut text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
        text.push('\n');
        std::fs::write(manifest_dir.join("marketplace.json"), text)
            .map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        return Ok(PreparedNotionPackSource {
            pack_count: sorted.len(),
            skill_count: sorted.len(),
            downloads,
        });
    }

    // upstream: non-TTY stdin selects every pack (no prompt).
    let selected_packs: Vec<NotionPack> = if !std::io::stdin().is_terminal() {
        packs.clone()
    } else {
        match prompt_select_packs(&sorted) {
            Some(idxs) => idxs.iter().map(|i| sorted[*i].clone()).collect(),
            None => {
                return Err(diag(
                    "SKILLS_PROMPT_REQUIRES_TTY",
                    "Interactive prompt required but stdin is not a TTY. Nothing was installed. Use --agent <name> (or --agent '*') and -y to run non-interactively.".to_string(),
                ));
            }
        }
    };

    println!(
        "Selected {} Notion pack{}",
        selected_packs.len(),
        if selected_packs.len() == 1 { "" } else { "s" }
    );
    for pack in &selected_packs {
        println!("{}", PC.cyan(&pack.name));
    }

    let staging = mkdtemp_prefix("skills-notion-")?;
    let packs_dir = staging.join("packs");
    let mut downloads: Vec<NotionDownloadRoot> = Vec::new();
    let mut manifest_plugins: Vec<serde_json::Value> = Vec::new();
    let mut skill_count = 0usize;

    let result: Result<()> = (|| {
        std::fs::create_dir_all(&packs_dir).map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        for (index, pack) in selected_packs.iter().enumerate() {
            let prepare_one = (|| -> Result<()> {
                let directory = fetch_pack_directory_internal(pack, &options)?;
                let downloaded = download_directory(&directory.url)?;
                let root_dir = downloaded.root_dir.clone();
                let temp_dir = downloaded.temp_dir.clone();
                let outcome = (|| -> Result<()> {
                    let skills = discover_skills(
                        &root_dir,
                        None,
                        &DiscoverSkillsOptions {
                            include_internal: true,
                            full_depth: true,
                            ..Default::default()
                        },
                    )?;
                    if skills.is_empty() {
                        return Err(diag(
                            "SKILLS_NOTION_PACK_NO_SKILLS",
                            "pack contains no valid skills".to_string(),
                        ));
                    }
                    let sanitized = sanitize_name(&pack.name);
                    let truncated: String = sanitized.chars().take(100).collect();
                    let directory_name = format!("pack-{}-{}", index + 1, truncated);
                    let target = packs_dir.join(&directory_name);
                    if target.exists() {
                        return Err(diag(
                            "SKILLS_NOTION_PACK_PREPARE_FAILED",
                            format!("Notion pack {} already exists", pack.name),
                        ));
                    }
                    copy_dir_recursive(&root_dir, &target)?;
                    downloads.push(NotionDownloadRoot {
                        url: notion_pack_url(&pack.id),
                        root_dir: target,
                    });
                    let skill_paths: Vec<String> = skills
                        .iter()
                        .map(|s| skill_md_rel_path(&root_dir, s))
                        .collect();
                    manifest_plugins.push(serde_json::json!({
                        "name": pack.name,
                        "source": format!("./{directory_name}"),
                        "skills": skill_paths,
                    }));
                    skill_count += skills.len();
                    Ok(())
                })();
                let _ = crate::sources::git::cleanup_temp_dir(&temp_dir);
                outcome
            })();
            if let Err(e) = prepare_one {
                return Err(diag(
                    "SKILLS_NOTION_PACK_PREPARE_FAILED",
                    format!(
                        "Failed to prepare Notion pack {}: {}",
                        serde_json::to_string(&pack.name).unwrap_or_default(),
                        e.message
                    ),
                ));
            }
        }
        let manifest_dir = staging.join(".claude-plugin");
        std::fs::create_dir_all(&manifest_dir)
            .map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        let manifest = serde_json::json!({
            "metadata": {"pluginRoot": "./packs"},
            "plugins": manifest_plugins,
        });
        let mut text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
        text.push('\n');
        std::fs::write(manifest_dir.join("marketplace.json"), text)
            .map_err(|e| diag("SKILLS_IO_ERROR", e.to_string()))?;
        Ok(())
    })();

    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    Ok(PreparedNotionPackSource {
        pack_count: selected_packs.len(),
        skill_count,
        downloads,
    })
}
