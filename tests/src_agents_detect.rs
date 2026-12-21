//! Ported from referenences/vendor/skills/src/agents/detect.test
mod common;
use common::{ambient_agent_env_keys, AMBIENT_AGENT_ENV_VARS};
use skills::agents::detect::{detect_agent, get_agent_type, is_running_in_agent};
use skills::types::AgentType;
use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Clear every ambient agent var (common::AMBIENT_AGENT_ENV_VARS plus any
/// present var matching the OPENCODE/CLAUDE/CODEX/CURSOR/COPILOT prefixes),
/// apply `vars` (None = removed), run detection, then restore all saved
/// values. Mirrors upstream `ambientAgentEnvKeys()` + `vi.stubEnv(name, undefined)`.
fn with_cleared_env(vars: &[(&str, Option<&str>)]) -> (Option<AgentType>, bool) {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let present: HashMap<String, String> = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    let mut keys: Vec<String> = ambient_agent_env_keys(&present);
    for key in AMBIENT_AGENT_ENV_VARS {
        if !keys.iter().any(|k| k.eq_ignore_ascii_case(key)) {
            keys.push((*key).to_string());
        }
    }
    for (key, _) in vars {
        if !keys.iter().any(|k| k.eq_ignore_ascii_case(key)) {
            keys.push((*key).to_string());
        }
    }

    let saved: Vec<(String, Option<OsString>)> = keys
        .iter()
        .map(|key| (key.clone(), std::env::var_os(key)))
        .collect();
    for key in &keys {
        std::env::remove_var(key);
    }
    for (key, value) in vars {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }

    let result = (detect_agent(), is_running_in_agent());

    for (key, value) in saved {
        match value {
            Some(value) => std::env::set_var(&key, value),
            None => std::env::remove_var(&key),
        }
    }
    result
}

#[test]
fn ignores_cursor_trace_id_without_agent_execution_markers() {
    let (detected, running) = with_cleared_env(&[
        ("CURSOR_TRACE_ID", Some("trace-123")),
        ("CURSOR_AGENT", Some("")),
        ("CURSOR_EXTENSION_HOST_ROLE", Some("")),
    ]);
    assert_eq!(detected, None);
    assert!(!running);
}

#[test]
fn detects_cursor_agent_execution() {
    let (detected, running) = with_cleared_env(&[
        ("CURSOR_TRACE_ID", Some("trace-123")),
        ("CURSOR_AGENT", Some("1")),
        ("CURSOR_EXTENSION_HOST_ROLE", None),
    ]);
    assert_eq!(detected, Some(AgentType::Cursor));
    assert!(running);
}

#[test]
fn detects_cursor_agent_exec_role() {
    let (detected, running) = with_cleared_env(&[
        ("CURSOR_TRACE_ID", Some("trace-123")),
        ("CURSOR_AGENT", None),
        ("CURSOR_EXTENSION_HOST_ROLE", Some("agent-exec")),
    ]);
    assert_eq!(detected, Some(AgentType::Cursor));
    assert!(running);
}

#[test]
fn maps_cursor_agent_names_to_cursor_per_ts() {
    // upstream agentNameToType: cursor -> 'cursor', 'cursor-cli' -> 'cursor'.
    assert_eq!(get_agent_type("cursor"), Some(AgentType::Cursor));
    assert_eq!(get_agent_type("cursor-cli"), Some(AgentType::Cursor));
}

#[test]
fn maps_versioned_and_legacy_claude_values() {
    assert_eq!(
        get_agent_type("claude-code_2-1-326_agent"),
        Some(AgentType::ClaudeCode)
    );
    assert_eq!(get_agent_type("claude-code"), Some(AgentType::ClaudeCode));
    assert_eq!(get_agent_type("claude"), Some(AgentType::ClaudeCode));
}

#[test]
fn returns_none_for_unknown_agent_values() {
    assert_eq!(get_agent_type("unknown-agent"), None);
    assert_eq!(get_agent_type("unknown-agent_1-0-0_agent"), None);
}
