//! Audits and reinstalls fetched skills and counts the outcomes.

use super::options::UpdateCheckOptions;
use super::report::{
    log_text, println, report_outcome, OutdatedInfo, ReportCollector, ReportedSkill,
};
use crate::diagnostics::Result;
use crate::security::audit::{find_flagged_audits, FlaggedSkillAudit};
use crate::skills::pipeline::{
    self, as_locked_skill, source_name_of, FetchedInstallOutcome, FetchedSource, InstallPlacement,
    ResolvedSkills, TargetInstallResult,
};
use crate::skills::sanitize::sanitize_metadata;
use crate::skills::targets::{target_display_name, InstallTarget};
use crate::sources::parser::{parse_source, ParseSourceOptions};
use crate::types::{ParsedSource, Skill};
use crate::ui::color::{DIM, RESET, TEXT};
use std::collections::HashSet;
use std::io::IsTerminal;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Counts / reporter
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub(super) struct Counts {
    pub(super) success: usize,
    pub(super) fail: usize,
    pub(super) updated_names: HashSet<String>,
    pub(super) json_reporter: Option<Arc<ReportCollector>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct InstallOutcome {
    pub(super) ok: bool,
    pub(super) failed: Vec<String>,
    pub(super) error: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Reporter {
    pub(super) active: bool,
    pub(super) count: usize,
    /// `check --json` collects outdated skills instead of printing them.
    pub(super) json: Option<Arc<ReportCollector>>,
}

impl Reporter {
    pub(super) fn report(&mut self, name: &str, info: OutdatedInfo) {
        if !self.active {
            return;
        }
        self.count += 1;
        if let Some(collector) = &self.json {
            collector.report(ReportedSkill {
                name: name.to_string(),
                status: if info.missing { "missing" } else { "outdated" }.to_string(),
                latest_hash: info.latest_hash,
                compare_url: info.compare_url,
                ..Default::default()
            });
            return;
        }
        log_text(&format!("↑ {} has an update", sanitize_metadata(name)));
        if let Some(url) = info.compare_url {
            println!("  Repository changes: {url}");
        }
    }
}

pub(super) fn report_install(counts: &mut Counts, name: &str, outcome: &InstallOutcome) {
    let safe_name = sanitize_metadata(name);
    for failure in &outcome.failed {
        println!("  {DIM}✗ {failure}{RESET}");
    }
    if outcome.ok && outcome.error.is_none() {
        println!("  {TEXT}✓{RESET} Updated {safe_name}");
        counts.success += 1;
        counts.updated_names.insert(name.to_string());
        report_outcome(counts.json_reporter.as_ref(), name, "updated", None, None);
    } else {
        let detail = match &outcome.error {
            Some(error) => format!(": {error}"),
            None => String::new(),
        };
        println!("  {DIM}✗ Failed to update {safe_name}{detail}{RESET}");
        counts.fail += 1;
        let report_detail = outcome.error.clone().unwrap_or_else(|| {
            if outcome.failed.is_empty() {
                "Installation failed".to_string()
            } else {
                outcome.failed.join("; ")
            }
        });
        report_outcome(
            counts.json_reporter.as_ref(),
            name,
            "failed",
            Some(&report_detail),
            None,
        );
    }
}

pub(super) fn target_outcome(results: &[TargetInstallResult]) -> InstallOutcome {
    InstallOutcome {
        ok: results.iter().any(|r| r.success),
        failed: results
            .iter()
            .filter(|r| !r.success)
            .map(|r| {
                let target = InstallTarget {
                    agent: r.agent,
                    subagent: r.subagent.clone(),
                };
                format!(
                    "{}: {}",
                    target_display_name(&target),
                    r.error
                        .clone()
                        .or_else(|| r.skip_reason.clone())
                        .unwrap_or_default()
                )
            })
            .collect(),
        error: None,
    }
}

pub(super) fn install_fetched_skill(
    source: &FetchedSource,
    name: &str,
    skill_name: Option<&str>,
    placement: &InstallPlacement,
) -> Result<FetchedInstallOutcome> {
    log_text(&format!("Updating {}…", sanitize_metadata(name)));
    let select = |skills: &[Skill], _resolved: &ResolvedSkills| -> Vec<Skill> {
        skills
            .iter()
            .map(|skill| as_locked_skill(skill, name, skill_name))
            .collect()
    };
    pipeline::install_fetched_select(
        source,
        &[source_name_of(name, skill_name).to_string()],
        placement,
        Some(&select),
    )
}

/// Hold back skills the security audits flag: show the findings and, in an
/// interactive run, ask before installing each one. Block critical findings
/// without explicit `--yes`.
pub(super) fn approve_flagged(
    skills: &[Skill],
    flagged: &[FlaggedSkillAudit],
    options: &UpdateCheckOptions,
) -> Result<bool> {
    let explicit_yes = options.yes;
    let prompt = !explicit_yes
        && std::io::stdin().is_terminal()
        && !crate::agents::detect::is_running_in_agent();
    for skill in skills {
        let Some(found) = flagged.iter().find(|f| f.skill.as_ref() == Some(skill)) else {
            continue;
        };
        let allowed = crate::security::audit::confirm_flagged_skill(
            Some(found),
            prompt,
            explicit_yes,
            "Install the update for {} anyway?",
            &|name| {
                println!("  {DIM}Skipped {name}{RESET}");
            },
        )?;
        if !allowed {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn audit_skills(
    sources: &[(ParsedSource, Vec<Skill>)],
    options: &UpdateCheckOptions,
) -> Result<Vec<FlaggedSkillAudit>> {
    if options.bypass_audit || sources.is_empty() {
        return Ok(Vec::new());
    }
    find_flagged_audits(sources)
}

/// Public GitHub lock entries use owner/repo shorthand to preserve the exact
/// skill subpath. Pin that shorthand to github.com so an ambient GH_HOST for a
/// GitHub Enterprise account cannot redirect an existing public installation.
pub(super) fn parse_update_source(install_url: &str, source_type: &str) -> Result<ParsedSource> {
    let parsed = parse_source(
        install_url,
        &ParseSourceOptions {
            github_host: if source_type == "github" {
                Some("github.com".to_string())
            } else {
                None
            },
            cwd: None,
        },
    )?;
    // The source parser does not treat `file://` as a git source, so a `#ref`
    // appended by `build_update_install_source` stays in the URL and the clone
    // would try to open `<repo>#<ref>` as a path. Split it back out.
    if parsed.r#ref.is_none() && parsed.url.starts_with("file://") {
        if let Some((url, fragment)) = parsed.url.split_once('#') {
            let reference = fragment.split('@').next().unwrap_or_default();
            if !reference.is_empty() {
                return Ok(ParsedSource {
                    url: url.to_string(),
                    r#ref: Some(reference.to_string()),
                    ..parsed
                });
            }
        }
    }
    Ok(parsed)
}
