//! Terminal and `--json` output of `update` and `check`.

use super::options::UpdateCheckOptions;
use crate::diagnostics::{warn, Diagnostic};
use crate::lock::global::SkillLockEntry;
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::update_source::{
    build_reinstall_commands, format_source_input, ReinstallSkill,
};
use crate::ui::color::{CLEAR_LINE, DIM, RESET, TEXT};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// `update --json` reserves stdout for the final JSON array: while this is
/// set, `println!` imported from here writes to stderr (upstream swaps
/// `process.stdout.write` for the duration of the run).
pub(super) static JSON_STDOUT_REDIRECTED: AtomicBool = AtomicBool::new(false);

macro_rules! println {
    () => {
        if $crate::commands::update::report::JSON_STDOUT_REDIRECTED
            .load(std::sync::atomic::Ordering::SeqCst) {
            eprintln!()
        } else {
            std::println!()
        }
    };
    ($($arg:tt)*) => {
        if $crate::commands::update::report::JSON_STDOUT_REDIRECTED
            .load(std::sync::atomic::Ordering::SeqCst) {
            eprintln!($($arg)*)
        } else {
            std::println!($($arg)*)
        }
    };
}
pub(super) use println;

/// One reported skill in `update --json` / `check --json`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReportedSkill {
    pub name: String,
    pub status: String,
    pub detail: Option<String>,
    pub source: Option<String>,
    pub latest_hash: Option<String>,
    pub compare_url: Option<String>,
}

/// Per-skill outcome collector for `update --json` / `check --json`; selected
/// skills never reported are up to date. A failure stays failed even if a later
/// step reports the skill again.
#[derive(Debug, Default)]
pub struct ReportCollector {
    pub(super) entries: Mutex<Vec<ReportedSkill>>,
}

impl ReportCollector {
    pub fn report(&self, item: ReportedSkill) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match guard.iter_mut().find(|existing| existing.name == item.name) {
            Some(existing) if existing.status == "failed" => {}
            Some(existing) => *existing = item,
            None => guard.push(item),
        }
    }

    pub fn entries_in_order(&self) -> Vec<ReportedSkill> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

pub(super) fn report_outcome(
    reporter: Option<&Arc<ReportCollector>>,
    name: &str,
    status: &str,
    detail: Option<&str>,
    source: Option<&str>,
) {
    if let Some(reporter) = reporter {
        reporter.report(ReportedSkill {
            name: name.to_string(),
            status: status.to_string(),
            detail: detail.map(str::to_string),
            source: source.map(str::to_string),
            ..Default::default()
        });
    }
}

pub(super) fn report_from_options(
    options: &UpdateCheckOptions,
    name: &str,
    status: &str,
    detail: Option<&str>,
) {
    report_outcome(options.report_result.as_ref(), name, status, detail, None);
}

/// Why `check` lists a skill, with the details `check --json` prints.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct OutdatedInfo {
    pub(super) missing: bool,
    pub(super) latest_hash: Option<String>,
    pub(super) compare_url: Option<String>,
}

/// `source`, or `None` when it is a URL that could carry credentials.
pub(super) fn sanitize_json_source(source: &str) -> Option<&str> {
    let cleaned: String = source
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let is_url = cleaned.split_once(':').filter(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    let Some((scheme, rest)) = is_url else {
        return Some(source);
    };
    // URL parsers accept any number of slashes (either way) for web schemes.
    let is_web = matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ws" | "wss" | "ftp"
    );
    let authority_start = if is_web {
        Some(rest.trim_start_matches(['/', '\\']))
    } else {
        rest.strip_prefix("//")
    };
    let has_user = authority_start.is_some_and(|after| {
        let end = after
            .find(|c| matches!(c, '/' | '?' | '#') || (is_web && c == '\\'))
            .unwrap_or(after.len());
        after[..end]
            .rsplit_once('@')
            .is_some_and(|(user, _)| !user.is_empty() && user != ":")
    });
    let (before_hash, hash) = rest.split_once('#').unwrap_or((rest, ""));
    let has_search = before_hash
        .split_once('?')
        .is_some_and(|(_, search)| !search.is_empty());
    (!has_user && !has_search && hash.is_empty()).then_some(source)
}

/// The failure detail for a source; JSON output never quotes one that could
/// carry credentials.
pub(super) fn source_failure_detail<'a>(
    options: &UpdateCheckOptions,
    source: &str,
    detail: &'a str,
) -> &'a str {
    if options.json && sanitize_json_source(source).is_none() {
        "Failed to check skill source"
    } else {
        detail
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkippedSkill {
    pub name: String,
    pub reason: String,
    #[serde(rename = "sourceUrl")]
    pub source_url: String,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(rename = "skillName", default, skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
    #[serde(
        rename = "installMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub install_mode: Option<String>,
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

pub(super) fn log_dim(message: &str) {
    println!("{DIM}{message}{RESET}");
}

pub(super) fn log_text(message: &str) {
    println!("{TEXT}{message}{RESET}");
}

pub(super) fn print_fetching(source_count: usize) {
    if source_count == 0 {
        return;
    }
    log_dim(&format!(
        "Fetching {source_count} source{}…",
        if source_count == 1 { "" } else { "s" }
    ));
}

pub(super) fn print_checking_source(source: &str) {
    println!("{CLEAR_LINE}{DIM}Checking skills from source: {source}{RESET}");
    let _ = std::io::stdout().flush();
}

pub(crate) fn warn_skill_skipped(name: &str, reason: &str) {
    warn(&Diagnostic::new(
        "SKILLS_SKILL_SKIPPED",
        format!("⚠ Skipped {} — {}", sanitize_metadata(name), reason),
    ));
}

pub fn get_skip_reason(entry: &SkillLockEntry) -> Option<String> {
    if entry.source_type == "local" {
        return Some("Local path".to_string());
    }
    if entry.source_type == "git" {
        return Some("Git URL".to_string());
    }
    if entry.source_type == "well-known" {
        return Some("Well-known skill".to_string());
    }
    // Checked first: a migrated pre-v3 entry has no hash but is not a private repo.
    if entry.skill_path.as_deref().is_none_or(|s| s.is_empty()) {
        return Some("No skill path recorded".to_string());
    }
    if entry.skill_folder_hash.is_empty() {
        return Some("Private or deleted repo".to_string());
    }
    Some("No version tracking".to_string())
}

pub fn get_install_source(skill: &SkippedSkill) -> String {
    let url = if skill.source_type == "well-known" {
        match skill.source_url.split_once("/.well-known/") {
            Some((head, _)) => head.to_string(),
            None => skill.source_url.clone(),
        }
    } else {
        skill.source_url.clone()
    };
    format_source_input(&url, skill.r#ref.as_deref())
}

pub fn print_skipped_skills(skipped: &[SkippedSkill], is_global: bool) {
    if skipped.is_empty() {
        return;
    }
    println!();
    log_dim(&format!(
        "{} skill(s) cannot be checked automatically:",
        skipped.len()
    ));
    let mut groups: Vec<(String, Vec<&SkippedSkill>)> = Vec::new();
    for skill in skipped {
        let key = get_install_source(skill);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(skill),
            None => groups.push((key, vec![skill])),
        }
    }
    for (source, skills) in &groups {
        let names = skills
            .iter()
            .map(|skill| sanitize_metadata(&skill.name))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "  {TEXT}•{RESET} {names} {DIM}({}){RESET}",
            skills
                .first()
                .map(|s| s.reason.as_str())
                .unwrap_or_default()
        );
        let reinstall: Vec<ReinstallSkill> = skills
            .iter()
            .map(|skill| ReinstallSkill {
                name: skill.name.clone(),
                skill_name: skill.skill_name.clone(),
                install_mode: skill.install_mode.clone(),
            })
            .collect();
        let hints = build_reinstall_commands(source, &reinstall, is_global, cfg!(windows));
        for command in &hints.commands {
            println!("    {DIM}To update: {TEXT}{command}{RESET}");
        }
        if !hints.omitted.is_empty() {
            let target = if hints.commands.is_empty() {
                String::new()
            } else {
                let names: Vec<String> = hints
                    .omitted
                    .iter()
                    .map(|skill| sanitize_metadata(&skill.name))
                    .collect();
                format!(" {}", names.join(", "))
            };
            println!("    {DIM}To update: reinstall{target} manually; the source or skill name cannot be safely represented as a command.{RESET}");
        }
    }
}

pub(super) struct JsonOutputGuard {
    pub(super) prev_json_mode: bool,
}

impl JsonOutputGuard {
    pub(super) fn new() -> Self {
        JSON_STDOUT_REDIRECTED.store(true, Ordering::SeqCst);
        let prev_json_mode = crate::skills::targets::is_json_mode();
        crate::skills::targets::set_json_mode(true);
        Self { prev_json_mode }
    }
}

impl Drop for JsonOutputGuard {
    fn drop(&mut self) {
        JSON_STDOUT_REDIRECTED.store(false, Ordering::SeqCst);
        crate::skills::targets::set_json_mode(self.prev_json_mode);
    }
}
