//! Command options, scope selection and skill filters.

use super::placement::current_cwd;
use super::report::ReportCollector;
use crate::diagnostics::Result;
use crate::skills::sanitize::{lowercase_js, nfc, sanitize_name};
use crate::utils::args::{value_bool, value_string, verify_cli_args, ParseCliArgsOptions};
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Default)]
pub enum UpdateScope {
    #[default]
    All,
    Global,
    Project,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateCheckOptions {
    pub global: bool,
    pub project: bool,
    pub yes: bool,
    pub prune: bool,
    pub discover: bool,
    pub bypass_audit: bool,
    pub audit: bool,
    pub no_config: bool,
    pub json: bool,
    pub source: Option<String>,
    pub skills: Vec<String>,
    pub report_result: Option<Arc<ReportCollector>>,
}

impl PartialEq for UpdateCheckOptions {
    fn eq(&self, other: &Self) -> bool {
        self.global == other.global
            && self.project == other.project
            && self.yes == other.yes
            && self.prune == other.prune
            && self.discover == other.discover
            && self.bypass_audit == other.bypass_audit
            && self.audit == other.audit
            && self.no_config == other.no_config
            && self.json == other.json
            && self.source == other.source
            && self.skills == other.skills
    }
}

pub fn parse_update_options(args: &[String]) -> Result<UpdateCheckOptions> {
    let specs = crate::commands::specs::update_specs();
    let parsed = verify_cli_args(args, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;
    Ok(UpdateCheckOptions {
        global: value_bool(values, "global"),
        project: value_bool(values, "project"),
        yes: value_bool(values, "yes"),
        prune: value_bool(values, "prune"),
        discover: value_bool(values, "discover"),
        bypass_audit: value_bool(values, "bypass-audit"),
        audit: value_bool(values, "audit"),
        no_config: value_bool(values, "no-config"),
        json: value_bool(values, "json"),
        source: value_string(values, "source"),
        skills: parsed.positionals,
        report_result: None,
    })
}

// ---------------------------------------------------------------------------
// Pure helpers (ported literals)
// ---------------------------------------------------------------------------

pub fn has_project_skills(cwd: Option<&Path>) -> bool {
    let dir = cwd.map(|p| p.to_path_buf()).unwrap_or_else(current_cwd);
    if dir.join("skills-lock.json").exists() {
        return true;
    }
    let skills_dir = dir.join(".agents").join("skills");
    let Ok(entries) = std::fs::read_dir(&skills_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir());
        if is_dir && skills_dir.join(entry.file_name()).join("SKILL.md").exists() {
            return true;
        }
    }
    false
}

pub fn resolve_update_scope(options: &UpdateCheckOptions) -> UpdateScope {
    if !options.skills.is_empty() {
        if options.global {
            return UpdateScope::Global;
        }
        if options.project {
            return UpdateScope::Project;
        }
        return UpdateScope::All;
    }
    if options.global && options.project {
        return UpdateScope::All;
    }
    if options.global {
        return UpdateScope::Global;
    }
    if options.project {
        return UpdateScope::Project;
    }
    // upstream: `options.yes || !stdin.isTTY` auto-detects; the TTY prompt branch
    // has no Rust seam in this port, so auto-detect in both cases.
    if has_project_skills(None) {
        UpdateScope::Project
    } else {
        UpdateScope::Global
    }
}

pub fn matches_skill_filter(name: &str, filter: Option<&[String]>) -> bool {
    let Some(filter) = filter.filter(|f| !f.is_empty()) else {
        return true;
    };
    let lower = name.to_lowercase();
    filter.iter().any(|pattern| pattern.to_lowercase() == lower)
}

/// Resolve installed folder names (`web-design`) to lock keys (`Web Design`).
/// Exact names win, and a folder shared by several entries never matches.
pub(super) fn with_locked_skill_names<'a>(
    options: &UpdateCheckOptions,
    locked_names: impl Iterator<Item = &'a String>,
) -> UpdateCheckOptions {
    let names: Vec<&String> = locked_names.collect();
    let mut resolved = options.clone();
    for input in &mut resolved.skills {
        if names
            .iter()
            .any(|name| matches_skill_filter(name, Some(std::slice::from_ref(input))))
        {
            continue;
        }
        let folder = nfc(&lowercase_js(input));
        let mut matches = names.iter().filter(|name| sanitize_name(name) == folder);
        if let (Some(only), None) = (matches.next(), matches.next()) {
            *input = (*only).clone();
        }
    }
    resolved
}
