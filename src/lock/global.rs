use crate::diagnostics::{Diagnostic, Result};
use crate::lock::file::{invalid_lock_diagnostic, read_lock_json, write_serializable_lock};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkillLockEntry {
    pub source: String,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(rename = "sourceUrl", default)]
    pub source_url: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(rename = "skillPath", default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(rename = "skillName", default, skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
    #[serde(rename = "skillFolderHash", default)]
    pub skill_folder_hash: String,
    #[serde(rename = "installedAt", default)]
    pub installed_at: String,
    #[serde(rename = "updatedAt", default)]
    pub updated_at: String,
    #[serde(
        rename = "pluginName",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub plugin_name: Option<String>,
    #[serde(
        rename = "sourceBaseUrl",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub source_base_url: Option<String>,
    #[serde(
        rename = "wellKnownDigest",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub well_known_digest: Option<String>,
    #[serde(
        rename = "installMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub install_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DismissedPrompts {
    #[serde(
        rename = "findSkillsPrompt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub find_skills_prompt: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkillLockFile {
    pub version: u64,
    #[serde(default)]
    pub skills: HashMap<String, SkillLockEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed: Option<DismissedPrompts>,
    #[serde(
        rename = "lastSelectedAgents",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub last_selected_agents: Option<Vec<String>>,
    #[serde(
        rename = "lastSelectedScope",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub last_selected_scope: Option<String>,
}

const AGENTS_DIR: &str = ".agents";
const LOCK_FILE: &str = ".skill-lock.json";
const CURRENT_VERSION: u64 = 3;
const INVALID_CODE: &str = "SKILLS_INVALID_GLOBAL_LOCK";

#[allow(deprecated)]
fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(std::env::home_dir)
        .unwrap_or_default()
}

pub fn get_skill_lock_path() -> PathBuf {
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
        if !state_home.is_empty() {
            return PathBuf::from(state_home).join("skills").join(LOCK_FILE);
        }
    }
    home_dir().join(AGENTS_DIR).join(LOCK_FILE)
}

pub fn read_skill_lock() -> Result<SkillLockFile> {
    let lock_path = get_skill_lock_path();
    let mut lock = match read_lock_json(&lock_path, INVALID_CODE)? {
        None => SkillLockFile {
            version: CURRENT_VERSION,
            skills: HashMap::new(),
            dismissed: Some(DismissedPrompts::default()),
            last_selected_agents: None,
            last_selected_scope: None,
        },
        Some(value) => serde_json::from_value(value).map_err(|error| {
            invalid_lock_diagnostic(INVALID_CODE, &lock_path, &error.to_string())
        })?,
    };
    if lock.version >= CURRENT_VERSION {
        return Ok(lock);
    }
    // Entries from older locks have no `skillFolderHash` (serde default "");
    // unknown legacy fields such as `contentHash` are dropped on read.
    lock.version = CURRENT_VERSION;
    Ok(lock)
}

fn update_skill_lock<T>(change: impl FnOnce(&mut SkillLockFile) -> T) -> Result<T> {
    let lock_path = get_skill_lock_path();
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
    }
    crate::lock::file::with_file_lock(&lock_path, || {
        let mut lock = read_skill_lock()?;
        let result = change(&mut lock);
        write_serializable_lock(&lock_path, &lock)?;
        Ok(result)
    })
}

fn update_preferences(change: impl FnOnce(&mut SkillLockFile)) -> Result<()> {
    match update_skill_lock(change) {
        Ok(()) => Ok(()),
        Err(error) if error.code == INVALID_CODE => {
            crate::diagnostics::warn(&error);
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub fn get_github_token() -> Option<String> {
    std::env::var_os("GITHUB_TOKEN")
        .filter(|value| !value.is_empty())
        .map(|value| value.to_string_lossy().into_owned())
        .or_else(|| {
            std::env::var_os("GH_TOKEN")
                .filter(|value| !value.is_empty())
                .map(|value| value.to_string_lossy().into_owned())
        })
}

fn valid_token(token: &str) -> Option<String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || (c as u32) <= 0x1f || (c as u32) == 0x7f)
    {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn get_gitea_token() -> Option<String> {
    std::env::var("GITEA_TOKEN")
        .ok()
        .and_then(|v| valid_token(&v))
}

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn gitea_authorization_header(token: Option<&str>) -> Option<String> {
    let token = valid_token(token?)?;
    Some(format!(
        "Basic {}",
        base64_encode(format!("{}:", token).as_bytes())
    ))
}

pub fn fetch_skill_folder_hash(owner_repo: &str, skill_path: &str) -> Result<Option<String>> {
    let tree = crate::sources::blob::fetch_repo_tree(owner_repo, None)?;
    Ok(crate::sources::blob::get_skill_folder_hash_from_tree(
        &tree, skill_path,
    ))
}

fn iso_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let millis = now.subsec_millis();
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (hour, minute, second) = (day_secs / 3600, (day_secs % 3600) / 60, day_secs % 60);
    // Civil-from-days algorithm (Howard Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year, month, day, hour, minute, second, millis
    )
}

pub fn add_skill_to_lock(skill_name: &str, entry: &SkillLockEntry) -> Result<()> {
    add_skills_to_lock(&[(skill_name.to_string(), entry.clone())])
}

pub fn add_skills_to_lock(entries: &[(String, SkillLockEntry)]) -> Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    update_skill_lock(|lock| {
        let now = iso_now();
        for (name, entry) in entries {
            let existing = lock.skills.get(name);
            let installed_at = match existing {
                Some(existing) => existing.installed_at.clone(),
                None => {
                    if entry.installed_at.is_empty() {
                        now.clone()
                    } else {
                        entry.installed_at.clone()
                    }
                }
            };
            let mut new_entry = entry.clone();
            new_entry.installed_at = installed_at;
            new_entry.updated_at = now.clone();
            lock.skills.insert(name.clone(), new_entry);
        }
    })
}

pub fn remove_skill_from_lock(skill_name: &str) -> Result<()> {
    update_skill_lock(|lock| {
        lock.skills.remove(skill_name);
    })
}

pub fn get_skill_from_lock(skill_name: &str) -> Result<Option<SkillLockEntry>> {
    let lock = read_skill_lock()?;
    Ok(lock.skills.get(skill_name).cloned())
}

pub fn is_prompt_dismissed(prompt_key: &str) -> Result<bool> {
    let lock = read_skill_lock()?;
    Ok(matches!(
        (prompt_key, lock.dismissed.as_ref()),
        ("findSkillsPrompt", Some(dismissed)) if dismissed.find_skills_prompt == Some(true)
    ))
}

pub fn dismiss_prompt(prompt_key: &str) -> Result<()> {
    update_preferences(|lock| {
        let mut dismissed = lock.dismissed.clone().unwrap_or_default();
        if prompt_key == "findSkillsPrompt" {
            dismissed.find_skills_prompt = Some(true);
        }
        lock.dismissed = Some(dismissed);
    })
}

pub fn get_last_selected_agents() -> Result<Option<Vec<String>>> {
    let lock = read_skill_lock()?;
    Ok(lock.last_selected_agents)
}

pub fn save_selected_agents(agents: &[String]) -> Result<()> {
    update_preferences(|lock| {
        lock.last_selected_agents = Some(agents.to_vec());
    })
}

pub fn get_last_selected_scope() -> Result<Option<String>> {
    let lock = read_skill_lock()?;
    Ok(match lock.last_selected_scope.as_deref() {
        Some(s @ ("project" | "global")) => Some(s.to_string()),
        _ => None,
    })
}

pub fn save_selected_scope(scope: &str) -> Result<()> {
    update_preferences(|lock| {
        lock.last_selected_scope = Some(scope.to_string());
    })
}
