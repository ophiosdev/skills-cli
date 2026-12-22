use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitConfigParameter {
    pub key: String,
    pub value: Option<String>,
}
pub const NO_REPO_EXECUTABLES: &[&str] = &["core.hooksPath=/dev/null", "core.fsmonitor=false"];

const CALLER_CONFIG_VARS: &[&str] = &["GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT"];
// Path-bearing Git variables are resolved relative to the caller's cwd before
// switching cwd into a cloned repository, so a relative value (such as
// `GIT_EXEC_PATH=.githooks`) can never resolve inside an untrusted clone.
const CALLER_PATH_VARS: &[&str] = &[
    "GIT_EXEC_PATH",
    "GIT_TEMPLATE_DIR",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
];
const FALLBACK_REPO_LOCAL_VARS: &[&str] = &[
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

// Path-bearing Git config keys carried via GIT_CONFIG_COUNT / GIT_CONFIG_PARAMETERS.
// Resolving relative values against the caller's cwd prevents a cloned repo from
// supplying e.g. `.template/config` during submodule checkout.
fn is_caller_path_config_key(key: &str) -> bool {
    let lower = key.to_lowercase();
    lower == "init.templatedir"
        || lower == "include.path"
        || (lower.starts_with("includeif.")
            && lower.ends_with(".path")
            && lower.chars().count() > "includeif..path".len())
}

fn is_absolute_path(value: &str) -> bool {
    if value.starts_with('/') {
        return true;
    }
    if cfg!(windows) {
        let bytes = value.as_bytes();
        return bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'/' || bytes[2] == b'\\');
    }
    false
}

/// Upstream `resolve(value)`: absolutize against the process cwd and normalize
/// `.` / `..` segments lexically.
fn resolve_against_cwd(value: &str) -> String {
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "/".to_string());
    resolve_lexical(&cwd, value)
}

fn resolve_lexical(base: &str, value: &str) -> String {
    use std::path::{Component, Path, MAIN_SEPARATOR};
    let mut prefix = String::new();
    let mut rooted = false;
    let mut stack: Vec<String> = Vec::new();
    let mut paths: Vec<&str> = Vec::new();
    if !is_absolute_path(value) {
        paths.push(base);
    }
    paths.push(value);
    for path in paths {
        for part in Path::new(path).components() {
            match part {
                Component::Prefix(prefix_part) => {
                    prefix = prefix_part.as_os_str().to_string_lossy().into_owned();
                    rooted = false;
                    stack.clear();
                }
                Component::RootDir => {
                    rooted = true;
                    stack.clear();
                }
                Component::CurDir => {}
                Component::ParentDir => {
                    stack.pop();
                }
                Component::Normal(os) => stack.push(os.to_string_lossy().into_owned()),
            }
        }
    }
    let mut out = prefix;
    if rooted {
        out.push(MAIN_SEPARATOR);
    }
    out.push_str(&stack.join(std::path::MAIN_SEPARATOR_STR));
    if out.is_empty() {
        ".".to_string()
    } else {
        out
    }
}

fn resolve_caller_config_path(value: &str) -> String {
    if value.is_empty() || value.starts_with('~') || is_absolute_path(value) {
        return value.to_owned();
    }
    resolve_against_cwd(value)
}

fn is_git_space(ch: char) -> bool {
    ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r'
}

/// Decode one single-quoted token according to Git's `sq_dequote_step` rules:
/// backslashes inside single quotes are literal, and `'\''` / `'\!'` re-enter
/// single quotes after emitting `'` or `!`.
fn read_single_quoted_token(
    raw: &[char],
    start: usize,
    allow_trailing_equals: bool,
) -> Option<(String, usize)> {
    if raw.get(start) != Some(&'\'') {
        return None;
    }
    let mut pos = start + 1;
    let mut value = String::new();
    while pos < raw.len() {
        let ch = raw[pos];
        pos += 1;
        if ch != '\'' {
            value.push(ch);
            continue;
        }
        let after = raw.get(pos).copied();
        if after.is_none()
            || after.is_some_and(is_git_space)
            || (allow_trailing_equals && after == Some('='))
        {
            return Some((value, pos));
        }
        if after == Some('\\')
            && (raw.get(pos + 1) == Some(&'\'') || raw.get(pos + 1) == Some(&'!'))
            && raw.get(pos + 2) == Some(&'\'')
        {
            value.push(raw[pos + 1]);
            pos += 3;
            continue;
        }
        return None;
    }
    None
}

/// Parse `GIT_CONFIG_PARAMETERS` using Git's `parse_config_env_list` grammar,
/// supporting both modern split-quoted entries (`'key'='value'`, `'key'=`) and
/// legacy single-token entries (`'key=value'`, `'key'`). Returns `None` if the
/// string is malformed so callers can fail closed.
pub fn parse_git_config_parameters(raw: &str) -> Option<Vec<GitConfigParameter>> {
    let chars: Vec<char> = raw.chars().collect();
    let mut entries: Vec<GitConfigParameter> = Vec::new();
    let mut pos = 0usize;

    while pos < chars.len() {
        let (first_value, next) = read_single_quoted_token(&chars, pos, true)?;
        pos = next;

        if chars.get(pos) == Some(&'=') {
            if first_value.is_empty() {
                return None;
            }
            pos += 1;
            if pos == chars.len() || is_git_space(chars[pos]) {
                entries.push(GitConfigParameter {
                    key: first_value,
                    value: None,
                });
            } else {
                let (second_value, next) = read_single_quoted_token(&chars, pos, false)?;
                pos = next;
                entries.push(GitConfigParameter {
                    key: first_value,
                    value: Some(second_value),
                });
            }
        } else {
            match first_value.find('=') {
                None => {
                    if first_value.is_empty() {
                        return None;
                    }
                    entries.push(GitConfigParameter {
                        key: first_value,
                        value: None,
                    });
                }
                Some(0) => return None,
                Some(eq) => entries.push(GitConfigParameter {
                    key: first_value[..eq].to_owned(),
                    value: Some(first_value[eq + 1..].to_owned()),
                }),
            }
        }

        while pos < chars.len() && is_git_space(chars[pos]) {
            pos += 1;
        }
    }

    Some(entries)
}

fn sq_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''").replace('!', "'\\!'"))
}

/// Normalize relative paths for path-bearing keys in `GIT_CONFIG_PARAMETERS`.
/// Returns `None` when the value cannot be parsed cleanly under Git's
/// quoting rules so callers drop it rather than forwarding un-rebased paths.
fn normalize_config_parameters(raw: &str) -> Option<String> {
    let entries = parse_git_config_parameters(raw)?;
    let parts: Vec<String> = entries
        .iter()
        .map(|entry| match &entry.value {
            None => format!("{}=", sq_quote(&entry.key)),
            Some(value) => {
                let resolved = if is_caller_path_config_key(&entry.key) {
                    resolve_caller_config_path(value)
                } else {
                    value.clone()
                };
                format!("{}={}", sq_quote(&entry.key), sq_quote(&resolved))
            }
        })
        .collect();
    Some(parts.join(" "))
}

static REPO_LOCAL_VARS_CACHE: OnceLock<Vec<String>> = OnceLock::new();

fn env_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_uppercase()
    } else {
        name.to_owned()
    }
}

fn get_repo_local_vars() -> Vec<String> {
    if let Some(cached) = REPO_LOCAL_VARS_CACHE.get() {
        return cached.clone();
    }
    match Command::new("git")
        .args(["rev-parse", "--local-env-vars"])
        .output()
    {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            let vars: Vec<String> = text
                .split_whitespace()
                .filter(|name| !name.is_empty() && !CALLER_CONFIG_VARS.contains(name))
                .map(str::to_owned)
                .collect();
            let _ = REPO_LOCAL_VARS_CACHE.set(vars.clone());
            vars
        }
        _ => FALLBACK_REPO_LOCAL_VARS
            .iter()
            .map(|s| s.to_string())
            .collect(),
    }
}

/// `parseInt(s, 10)` prefix parsing (upstream): leading whitespace, an
/// optional sign, then at least one ASCII digit; `None` for NaN.
pub(crate) fn parse_int_prefix(raw: &str) -> Option<i64> {
    let trimmed = raw.trim_start_matches(|c: char| c.is_whitespace());
    let (sign, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let digit_len = digits
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .map(char::len_utf8)
        .sum::<usize>();
    if digit_len == 0 {
        return None;
    }
    let mut value: i64 = 0;
    for c in digits[..digit_len].chars() {
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(c as u32 - '0' as u32));
    }
    Some(sign * value)
}

fn env_value<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

pub fn git_env_for_other_repo() -> Vec<(String, String)> {
    let vars: HashSet<String> = get_repo_local_vars().into_iter().collect();
    let mut env: Vec<(String, String)> = Vec::new();
    let mut key_to_env_name: HashMap<String, String> = HashMap::new();

    for (name_os, value_os) in std::env::vars_os() {
        let name = name_os.to_string_lossy().into_owned();
        let value = value_os.to_string_lossy().into_owned();
        let key = env_key(&name);
        if vars.contains(&key) {
            continue;
        }
        key_to_env_name.insert(key.clone(), name.clone());
        if key == "GIT_CONFIG_PARAMETERS" && !value.is_empty() {
            if let Some(normalized) = normalize_config_parameters(&value) {
                env.push((name, normalized));
            }
        } else {
            let resolved = if !value.is_empty()
                && CALLER_PATH_VARS.contains(&key.as_str())
                && !is_absolute_path(&value)
            {
                resolve_against_cwd(&value)
            } else {
                value
            };
            env.push((name, resolved));
        }
    }

    let count_name = key_to_env_name.get("GIT_CONFIG_COUNT");
    let count = count_name.and_then(|n| env_value(&env, n).and_then(parse_int_prefix));
    if let Some(count) = count.filter(|c| *c > 0) {
        // Iterate over a snapshot of the mapping: rebasing a value must not
        // change which key names are considered.
        let mappings: Vec<(String, String)> = key_to_env_name
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (key, k_name) in &mappings {
            let Some(index_str) = key.strip_prefix("GIT_CONFIG_KEY_") else {
                continue;
            };
            let index_ok = !index_str.is_empty()
                && index_str.chars().all(|c| c.is_ascii_digit())
                && (index_str == "0" || !index_str.starts_with('0'));
            if !index_ok {
                continue;
            }
            let Ok(index) = index_str.parse::<i64>() else {
                continue;
            };
            if index >= count {
                continue;
            }
            let Some(v_name) = key_to_env_name.get(&format!("GIT_CONFIG_VALUE_{index_str}")) else {
                continue;
            };
            let (Some(config_key), Some(config_value)) = (
                env_value(&env, k_name).map(str::to_owned),
                env_value(&env, v_name).map(str::to_owned),
            ) else {
                continue;
            };
            if !config_key.is_empty()
                && !config_value.is_empty()
                && is_caller_path_config_key(&config_key)
            {
                let resolved = resolve_caller_config_path(&config_value);
                if let Some(slot) = env.iter_mut().find(|(k, _)| k == v_name) {
                    slot.1 = resolved;
                }
            }
        }
    }

    env
}
