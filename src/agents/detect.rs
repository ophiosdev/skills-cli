//! Runtime host-agent detection, ported from `src/agents/detect` plus the
//! `@vercel/detect-agent` `determineAgent` env table it wraps.
//!
//! No caching: upstream caches per module import (tests reset modules); here every
//! call re-reads the environment so changed env is observed.

use crate::types::AgentType;
use std::path::Path;

/// Upstream truthiness for env vars: present and non-empty (whitespace counts).
fn env_present(name: &str) -> bool {
    std::env::var_os(name)
        .map(|v| !v.is_empty())
        .unwrap_or(false)
}

fn env_equals(name: &str, value: &str) -> bool {
    std::env::var_os(name).map(|v| v == value).unwrap_or(false)
}

fn has_strong_cursor_agent_signal() -> bool {
    std::env::var_os("CURSOR_AGENT")
        .map(|v| !v.to_string_lossy().trim().is_empty())
        .unwrap_or(false)
        || env_equals("CURSOR_EXTENSION_HOST_ROLE", "agent-exec")
}

/// `@vercel/detect-agent` `determineAgent`: returns the agent name when running
/// inside an agent, before the Cursor refinement in `detect`.
fn determine_agent_name() -> Option<String> {
    if env_present("AI_AGENT") {
        let name_os = std::env::var_os("AI_AGENT")?;
        let name = name_os.to_string_lossy().trim().to_string();
        if !name.is_empty() {
            // github-copilot-cli normalizes to github-copilot; others pass through.
            return Some(match name.as_str() {
                "github-copilot-cli" => "github-copilot".to_string(),
                _ => name,
            });
        }
    }
    if env_present("CURSOR_TRACE_ID") {
        return Some("cursor".to_string());
    }
    if env_present("CURSOR_AGENT") || env_equals("CURSOR_EXTENSION_HOST_ROLE", "agent-exec") {
        return Some("cursor-cli".to_string());
    }
    if env_present("GEMINI_CLI") {
        return Some("gemini".to_string());
    }
    if env_present("CODEX_SANDBOX") || env_present("CODEX_CI") || env_present("CODEX_THREAD_ID") {
        return Some("codex".to_string());
    }
    if env_present("ANTIGRAVITY_AGENT") {
        return Some("antigravity".to_string());
    }
    if env_present("AUGMENT_AGENT") {
        return Some("augment-cli".to_string());
    }
    if env_equals("OPENCODE", "1") || env_present("OPENCODE_CLIENT") {
        return Some("opencode".to_string());
    }
    if env_present("CLAUDECODE") || env_present("CLAUDE_CODE") {
        return Some(
            if env_present("CLAUDE_CODE_IS_COWORK") {
                "cowork"
            } else {
                "claude"
            }
            .to_string(),
        );
    }
    if env_present("REPL_ID") {
        return Some("replit".to_string());
    }
    if env_present("COPILOT_MODEL")
        || env_present("COPILOT_ALLOW_ALL")
        || env_present("COPILOT_GITHUB_TOKEN")
    {
        return Some("github-copilot".to_string());
    }
    if Path::new("/opt/.devin").exists() {
        return Some("devin".to_string());
    }
    None
}

/// `refineAgentResult` from `detect`: Cursor's integrated terminal also sets
/// `CURSOR_TRACE_ID`, so require a stronger signal for Cursor names.
fn refined_agent_name() -> Option<String> {
    let name = determine_agent_name()?;
    if name == "cursor" || name == "cursor-cli" {
        if !has_strong_cursor_agent_signal() {
            return None;
        }
        return Some("cursor-cli".to_string());
    }
    Some(name)
}

pub fn detect_agent() -> Option<AgentType> {
    refined_agent_name().and_then(|name| get_agent_type(&name))
}

pub fn is_running_in_agent() -> bool {
    refined_agent_name().is_some()
}

pub fn get_agent_type(agent_name: &str) -> Option<AgentType> {
    fn lookup(name: &str) -> Option<AgentType> {
        Some(match name {
            "cursor" | "cursor-cli" => AgentType::Cursor,
            "claude" | "claude-code" | "cowork" => AgentType::ClaudeCode,
            "devin" => AgentType::Universal,
            "replit" => AgentType::Replit,
            "gemini" => AgentType::GeminiCli,
            "codex" => AgentType::Codex,
            "antigravity" => AgentType::Antigravity,
            "augment-cli" => AgentType::Augment,
            "opencode" => AgentType::Opencode,
            "github-copilot" => AgentType::GithubCopilot,
            _ => return None,
        })
    }
    // Versioned AI_AGENT values (e.g. claude-code_2-1-326_agent): try the part
    // before the first `_` when the full name has no match.
    lookup(agent_name).or_else(|| lookup(agent_name.split('_').next().unwrap_or(agent_name)))
}
