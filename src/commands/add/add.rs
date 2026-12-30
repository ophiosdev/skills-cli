use crate::commands::add::output::{
    apply_results_gitignore, finish_add_install, format_confirm_proceed_message,
    log_auto_selected_skills, render_install_summary, result_rows, show_skill_list,
    start_update_notice, SummaryItem,
};
use crate::commands::add::strict_install;
use crate::commands::add::well_known::{handle_well_known_skills, WellKnownOutcome};
use crate::diagnostics::{format_error, Diagnostic, Result};
use crate::skills::discovery::{
    filter_skills_for_add, get_skill_display_name, should_install_internal_skills,
};
use crate::skills::pipeline::{
    self, blob_fallback_json, clear_placement_side_channels, locked_subagents,
    rename_multiple_error, rename_skill, set_create_missing_roots, set_skip_pairs,
    source_skill_name, take_exit_code, DownloadRoot, InstalledSkill, ResolveSkillsOptions,
};
use crate::skills::targets::{
    self, choose_target_agents, clack_intro, clack_outro, confirm_proceed_with, diagnostic_detail,
    error_outro, finalize_target_agents, is_agent_allowed_id, log_info, log_message, log_step,
    log_warn, out_line, parse_agents_config, print_diagnostic, print_security_note,
    prompt_multiselect, resolve_install_mode, set_json_mode, spinner_clear, spinner_start,
    spinner_stop, validate_requested_agents, ChooseTargetAgentsOptions, PromptItem,
};
use crate::types::{AgentType, Skill, SkillsConfig, SourceKind};
use crate::utils::args::{
    parse_cli_args, value_bool, value_last, value_list, value_opt_bool, ParseCliArgsOptions,
};
use std::collections::HashSet;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AddOptions {
    pub global: Option<bool>,
    pub agent: Option<Vec<String>>,
    pub yes: Option<bool>,
    pub skill: Option<Vec<String>>,
    pub exclude: Vec<String>,
    pub metadata: Option<String>,
    pub list: Option<bool>,
    pub all: Option<bool>,
    pub full_depth: Option<bool>,
    pub include_internal: Option<bool>,
    pub lockfile: Option<bool>,
    pub copy: Option<bool>,
    pub symlink: Option<bool>,
    pub subagent: Option<Vec<String>>,
    pub json: Option<bool>,
    pub rename: Option<String>,
    /// Internal override for callers passing implicit `yes: true` (find prompt).
    pub explicit_yes: Option<bool>,
    pub quiet: Option<bool>,
    pub bypass_audit: Option<bool>,
    pub audit: Option<bool>,
    pub gitignore: Option<bool>,
    pub no_config: Option<bool>,
    /// Resolved config from YAML files (loaded by run_add when absent).
    pub config: Option<SkillsConfig>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseAddOptionsResult {
    pub source: Vec<String>,
    pub options: AddOptions,
    pub errors: Vec<crate::diagnostics::Diagnostic>,
}

fn diag(code: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message.into())
}

fn missing_argument_diag() -> Diagnostic {
    diag(
        "SKILLS_MISSING_ARGUMENT",
        "Missing required argument: source",
    )
}

fn parse_notion_skill_url_local(source: &str) -> Option<String> {
    let parts = pipeline::parse_url_parts(source)?;
    if parts.scheme != "https" && parts.scheme != "http" {
        return None;
    }
    let host = parts.hostname.to_lowercase();
    let notion_host = host == "notion.so"
        || host == "notion.com"
        || host.ends_with(".notion.so")
        || host.ends_with(".notion.com");
    if !notion_host {
        return None;
    }
    let last = parts.pathname.split('/').rev().find(|s| !s.is_empty())?;
    let decoded = urldecode_segment(last);
    let hex: String = decoded
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect();
    // Find a 32-hex run (with optional dashes) at the end.
    let cleaned: String = hex.chars().filter(|c| *c != '-').collect();
    if cleaned.len() < 32 {
        return None;
    }
    let tail = &cleaned[cleaned.len() - 32..];
    if !tail.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!(
        "{}-{}-{}-{}-{}",
        &tail[0..8],
        &tail[8..12],
        &tail[12..16],
        &tail[16..20],
        &tail[20..32]
    ))
}

fn urldecode_segment(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn ntn_on_path() -> bool {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join("ntn");
        if candidate.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if std::fs::metadata(&candidate)
                    .map(|m| m.permissions().mode() & 0o111 != 0)
                    .unwrap_or(false)
                {
                    return true;
                }
            }
            #[cfg(not(unix))]
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Default)]
struct SkillSelection {
    available: Vec<Skill>,
    selected: Vec<Skill>,
    skipped: Vec<(String, bool)>, // (selector, excluded)
}

fn select_add_skills(
    discovered: &[Skill],
    requested: &[String],
    exclusions: &[String],
    slug_literal: bool,
) -> SkillSelection {
    let excluded_flags: Vec<bool> =
        pipeline::excluded_skill_flags(discovered, exclusions, slug_literal);
    let available: Vec<Skill> = discovered
        .iter()
        .zip(excluded_flags.iter())
        .filter(|(_, ex)| !**ex)
        .map(|(s, _)| s.clone())
        .collect();
    let mut skipped: Vec<(String, bool)> = Vec::new();
    let selected: Vec<Skill> = if requested.is_empty() {
        available.clone()
    } else {
        let mut included: Vec<Skill> = Vec::new();
        for name in requested {
            let matches = filter_skills_for_add(discovered, std::slice::from_ref(name));
            let had_matches = !matches.is_empty();
            let kept: Vec<Skill> = matches
                .into_iter()
                .filter(|skill| {
                    !discovered
                        .iter()
                        .zip(excluded_flags.iter())
                        .any(|(s, ex)| *ex && s.name == skill.name && s.path == skill.path)
                })
                .collect();
            for skill in &kept {
                if !included
                    .iter()
                    .any(|s| s.name == skill.name && s.path == skill.path)
                {
                    included.push(skill.clone());
                }
            }
            if kept.is_empty() {
                skipped.push((name.clone(), had_matches));
            }
        }
        available
            .iter()
            .filter(|skill| {
                included
                    .iter()
                    .any(|s| s.name == skill.name && s.path == skill.path)
            })
            .cloned()
            .collect()
    };
    SkillSelection {
        available,
        selected,
        skipped,
    }
}

enum FlowError {
    Diag(Diagnostic),
    Outro(Diagnostic),
}

impl From<Diagnostic> for FlowError {
    fn from(d: Diagnostic) -> Self {
        FlowError::Diag(d)
    }
}

struct AddRunner {
    options: AddOptions,
    config: SkillsConfig,
    json_mode: bool,
    json_results: Vec<serde_json::Value>,
    json_emitted: bool,
    temp_dir: Option<PathBuf>,
    shown_tip: bool,
    is_agent: bool,
}

impl AddRunner {
    fn cleanup_temp(&mut self) {
        if let Some(dir) = self.temp_dir.take() {
            pipeline::cleanup(Some(&dir));
        }
    }

    fn emit_json(&mut self) {
        if !self.json_mode || self.json_emitted {
            return;
        }
        self.json_emitted = true;
        let text =
            serde_json::to_string_pretty(&self.json_results).unwrap_or_else(|_| "[]".to_string());
        println!("{text}");
    }

    fn finish(&mut self, code: i32, error_text: Option<String>) -> i32 {
        if self.json_mode {
            if let Some(text) = &error_text {
                eprintln!("{text}");
                self.json_results.push(serde_json::json!({
                    "status": "failed",
                    "error": text,
                }));
            }
            self.emit_json();
        }
        self.cleanup_temp();
        set_json_mode(false);
        let lock_code = take_exit_code();
        if code == 0 && lock_code != 0 {
            lock_code
        } else {
            code
        }
    }

    fn fail(&mut self, error: &Diagnostic, use_outro: bool) -> i32 {
        if use_outro {
            error_outro(&format_error(error));
        } else {
            print_diagnostic(error);
        }
        self.finish(1, Some(error.message.clone()))
    }

    fn show_tip(&mut self) {
        if !self.shown_tip {
            log_message(&crate::ui::color::PC.dim(
                "Tip: use the --yes (-y) and --global (-g) flags to install without prompts.",
            ));
            self.shown_tip = true;
        }
    }
}

pub fn run_add(args: &[String], options: &AddOptions) -> Result<i32> {
    if options.quiet == Some(true) && !crate::ui::prompts::is_quiet() {
        return crate::ui::prompts::with_quiet_output(|| run_add(args, options));
    }
    if !crate::ui::prompts::is_in_clack_flow() {
        return crate::ui::prompts::with_clack_warnings(|| run_add(args, options));
    }
    let mut runner = AddRunner {
        options: options.clone(),
        config: options.config.clone().unwrap_or_default(),
        json_mode: options.json == Some(true),
        json_results: Vec::new(),
        json_emitted: false,
        temp_dir: None,
        shown_tip: false,
        is_agent: false,
    };
    Ok(run_add_inner(&mut runner, args))
}

fn run_add_inner(runner: &mut AddRunner, args: &[String]) -> i32 {
    let json_mode = runner.json_mode;
    set_json_mode(json_mode);
    let source = args.first().cloned();

    if source.is_none() {
        if runner.options.quiet == Some(true) {
            let error = missing_argument_diag();
            if !json_mode {
                print_diagnostic(&error);
            }
            return runner.finish(1, Some(format_error(&error)));
        }
        let pc = crate::ui::color::PC;
        out_line("");
        out_line(&format!(
            "{} {}",
            pc.bg_red(&pc.white(&pc.bold(" ERROR "))),
            pc.red("Missing required argument: source")
        ));
        out_line("");
        out_line(&pc.dim("  Usage:"));
        out_line(&format!(
            "    {} {} {}",
            pc.cyan("skills add"),
            pc.yellow("<source>"),
            pc.dim("[options]")
        ));
        out_line("");
        out_line(&pc.dim("  Example:"));
        out_line(&format!(
            "    {} {}",
            pc.cyan("skills add"),
            pc.yellow("vercel-labs/agent-skills")
        ));
        out_line("");
        return runner.finish(1, Some("Missing required argument: source".to_string()));
    }
    let source = source.expect("BUG: missing source returns above");

    // Load config (unless --no-config); cli loads it before runAdd.
    if runner.options.config.is_none() {
        match crate::config::cli::load_cli_config(
            args,
            &crate::config::cli::LoadCliConfigOptions {
                cwd: None,
                no_config: runner.options.no_config == Some(true),
                audit_override: runner.options.audit,
            },
        ) {
            Ok(config) => {
                runner.config = config;
            }
            Err(error) => return runner.fail(&error, false),
        }
    }
    let config = runner.config.clone();
    let cfg_value = |key: &str| crate::config::loader::get_raw_config_value(&config, key);

    // Explicit config defaults where CLI flags were not supplied.
    if runner.options.global.is_none() {
        if let Some(scope) = cfg_value("scope").and_then(|v| v.as_str().map(|s| s.to_string())) {
            runner.options.global = Some(scope == "global");
        }
    }
    if runner.options.full_depth.is_none() {
        if let Some(v) = cfg_value("fullDepth").and_then(|v| v.as_bool()) {
            runner.options.full_depth = Some(v);
        }
    }
    let config_exclude: Vec<String> = cfg_value("exclude")
        .and_then(|v| v.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if !config_exclude.is_empty() || !runner.options.exclude.is_empty() {
        let mut union: Vec<String> = Vec::new();
        for item in config_exclude.iter().chain(runner.options.exclude.iter()) {
            if !union.contains(item) {
                union.push(item.clone());
            }
        }
        runner.options.exclude = union;
    }
    let write_lockfile = runner
        .options
        .lockfile
        .or_else(|| cfg_value("lockfile").and_then(|v| v.as_bool()))
        .unwrap_or(true);
    let agents_config = parse_agents_config(Some(&config));

    // Capture command-line intent before detection/defaults populate agent.
    let mut explicitly_selected: HashSet<AgentType> = HashSet::new();
    {
        let initial: &[String] = if (runner.options.global == Some(true)
            && runner.options.all == Some(true))
            || runner
                .options
                .agent
                .as_ref()
                .is_some_and(|a| a.iter().any(|x| x == "*"))
        {
            &[]
        } else {
            runner.options.agent.as_deref().unwrap_or(&[])
        };
        for id in initial {
            if let Some(agent) = AgentType::from_str_id(id) {
                explicitly_selected.insert(agent);
            }
        }
        if runner
            .options
            .subagent
            .as_ref()
            .is_some_and(|s| !s.is_empty())
        {
            for agent in crate::agents::definitions::get_subagent_agents() {
                explicitly_selected.insert(agent);
            }
        }
    }

    if runner.options.all == Some(true) {
        runner.options.skill = Some(vec!["*".to_string()]);
        runner.options.agent = Some(vec!["*".to_string()]);
        runner.options.yes = Some(true);
    }

    if runner.options.agent.is_none() && !agents_config.default.is_empty() {
        let allowed: Vec<String> = agents_config
            .default
            .iter()
            .filter(|a| is_agent_allowed_id(a, &agents_config))
            .cloned()
            .collect();
        if allowed.is_empty() {
            let error = diag("SKILLS_NO_TARGET_AGENTS", "No allowed agents to target.");
            return runner.fail(&error, false);
        }
        for id in &allowed {
            if let Some(agent) = AgentType::from_str_id(id) {
                explicitly_selected.insert(agent);
            }
        }
        runner.options.agent = Some(allowed);
    }

    // Auto-enable non-interactive mode inside an AI agent.
    let detected_host = crate::agents::detect::detect_agent();
    let is_agent = crate::agents::detect::is_running_in_agent();
    runner.is_agent = is_agent;
    if is_agent {
        runner.options.yes = Some(true);
        let agent_empty = runner
            .options
            .agent
            .as_ref()
            .map(|a| a.is_empty())
            .unwrap_or(true);
        if agent_empty {
            if let Some(host) = detected_host {
                let auto = targets::ensure_universal_agents(&[host]);
                runner.options.agent = Some(
                    auto.iter()
                        .filter(|a| is_agent_allowed_id(a.as_str(), &agents_config))
                        .map(|a| a.as_str().to_string())
                        .collect(),
                );
            }
        }
    }

    if runner.options.quiet == Some(true)
        && (runner.options.json == Some(true) || runner.options.list == Some(true))
    {
        let which = if runner.options.json == Some(true) {
            "--json"
        } else {
            "--list"
        };
        let error = diag(
            "SKILLS_INVALID_OPTION_VALUE",
            format!("--quiet must be used without {which}"),
        );
        if !json_mode {
            print_diagnostic(&error);
        }
        return runner.finish(1, Some(format_error(&error)));
    }

    if json_mode && runner.options.yes != Some(true) {
        return runner.finish(
            1,
            Some("The --json flag requires --yes (or --all) to run non-interactively.".to_string()),
        );
    }
    if json_mode && runner.options.list == Some(true) {
        return runner.finish(
            1,
            Some("The --json flag cannot be combined with --list.".to_string()),
        );
    }

    out_line("");
    if is_agent {
        let name = detected_host
            .map(|a| a.as_str().to_string())
            .unwrap_or_else(|| "agent".to_string());
        log_info(&crate::ui::prompts::agent_detected_note(
            &name,
            "installing",
        ));
    } else {
        clack_intro(
            &crate::ui::color::PC
                .bg_cyan(&crate::ui::color::PC.black(&crate::ui::color::PC.bold(" skills "))),
        );
        if !std::io::stdin().is_terminal() {
            runner.show_tip();
        }
    }

    if let Some(agent_list) = &runner.options.agent {
        if !agent_list.is_empty() && !agent_list.iter().any(|a| a == "*") {
            if let Err(error) = validate_requested_agents(agent_list, Some(&config)) {
                return runner.fail(&error, false);
            }
        }
    }

    match run_add_main(
        runner,
        &source,
        &config,
        write_lockfile,
        &explicitly_selected,
    ) {
        Ok(code) => code,
        Err(FlowError::Diag(error)) => {
            let is_clone =
                crate::diagnostics::GIT_CLONE_DIAGNOSTIC_CODES.contains(&error.code.as_str());
            if is_clone {
                let missing_ref = error.code == "SKILLS_GIT_CLONE_FAILED"
                    && crate::sources::git::is_missing_ref_error(&error.message);
                let missing_ref_hint = if missing_ref
                    && crate::sources::parser::has_github_root_fragment_ref(&source)
                {
                    "The URL fragment was treated as a Git ref. If you copied a README link, remove the #... part."
                } else if missing_ref
                    && crate::sources::parser::may_have_unencoded_ref_slash(
                        &source,
                        &Default::default(),
                    )
                {
                    "Only the first path segment after /tree/ was treated as the Git ref. If the branch or tag name contains slashes, write each one as %2F, for example /tree/feature%2Flogin."
                } else {
                    ""
                };
                targets::log_error(&crate::ui::color::PC.red("Failed to clone repository"));
                let mut detail_lines: Vec<String> = format_error(&error)
                    .lines()
                    .map(|line| crate::ui::color::PC.dim(line))
                    .collect();
                if !missing_ref_hint.is_empty() {
                    detail_lines.push(crate::ui::color::PC.dim(missing_ref_hint));
                }
                diagnostic_detail(&detail_lines.join("\n"));
                runner.show_tip();
                clack_outro(&crate::ui::color::PC.red("Installation failed"));
                runner.finish(
                    1,
                    Some(format!(
                        "Failed to clone repository\n{}{}",
                        error.message,
                        if missing_ref_hint.is_empty() {
                            String::new()
                        } else {
                            format!("\n{missing_ref_hint}")
                        }
                    )),
                )
            } else {
                print_diagnostic(&error);
                runner.show_tip();
                clack_outro(&crate::ui::color::PC.red("Installation failed"));
                runner.finish(1, Some(error.message.clone()))
            }
        }
        Err(FlowError::Outro(error)) => runner.fail(&error, true),
    }
}

fn run_add_main(
    runner: &mut AddRunner,
    source: &str,
    config: &SkillsConfig,
    write_lockfile: bool,
    explicitly_selected: &HashSet<AgentType>,
) -> std::result::Result<i32, FlowError> {
    let json_mode = runner.json_mode;
    let mut effective_source = source.to_string();
    let mut notion_label: Option<String> = None;
    let mut notion_downloads: Vec<DownloadRoot> = Vec::new();

    let notion_page_id = parse_notion_skill_url_local(source);
    let is_notion = source.to_lowercase() == "notion" || notion_page_id.is_some();
    if is_notion {
        if !ntn_on_path() {
            return Err(FlowError::Diag(diag(
                "SKILLS_NOTION_CLI_MISSING",
                "Notion CLI (ntn) is required. Install it from:\nhttps://developers.notion.com/cli/get-started/overview\nThen run `ntn login`.",
            )));
        }
        let prepared_page = notion_page_id;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            if let Some(page_id) = prepared_page {
                crate::sources::notion::prepare_notion_skill_source(&page_id)
                    .map(|p| (p.root_dir, Some(p.temp_dir), p.downloads, None))
            } else {
                crate::sources::notion::prepare_notion_pack_source()
                    .map(|p| (PathBuf::new(), None, p.downloads, Some(p.pack_count)))
            }
        }));
        match outcome {
            Ok(Ok((root_dir, temp_dir, downloads, pack_count))) => {
                if let Some(temp) = temp_dir {
                    runner.temp_dir = Some(temp);
                }
                notion_downloads = downloads
                    .into_iter()
                    .map(|d| DownloadRoot {
                        url: d.url.clone(),
                        root_dir: d.root_dir.clone(),
                    })
                    .collect();
                if let Some(count) = pack_count {
                    notion_label = Some(format!(
                        "{count} selected Notion pack{}",
                        if count == 1 { "" } else { "s" }
                    ));
                } else {
                    notion_label = Some("Notion page".to_string());
                    effective_source = root_dir.to_string_lossy().into_owned();
                }
                if pack_count.is_some() {
                    if let Some(first) = notion_downloads.first() {
                        effective_source = first.root_dir.to_string_lossy().into_owned();
                    }
                }
                runner.options.skill = Some(vec!["*".to_string()]);
            }
            Ok(Err(error)) => return Err(FlowError::Diag(error)),
            Err(_) => {
                return Err(FlowError::Diag(diag(
                    "SKILLS_NOTION_CLI_MISSING",
                    "Notion CLI (ntn) is required. Install it from:\nhttps://developers.notion.com/cli/get-started/overview\nThen run `ntn login`.",
                )))
            }
        }
    }

    spinner_start("Parsing source…");
    let mut parsed =
        crate::sources::parser::parse_add_source(&effective_source).map_err(FlowError::Diag)?;
    let mut direct_download = parsed.kind == SourceKind::Download || notion_label.is_some();

    let base_source = if parsed.kind == SourceKind::Local {
        parsed
            .local_path
            .clone()
            .unwrap_or_else(|| parsed.url.clone())
    } else if matches!(parsed.kind, SourceKind::Download | SourceKind::WellKnown) {
        // Never echo a signed URL's query (may carry credentials) in output.
        match pipeline::parse_url_parts(&parsed.url) {
            Some(parts) => format!("{}{}", parts.origin, parts.pathname),
            None => parsed.url.clone(),
        }
    } else {
        parsed.url.clone()
    };
    let source_label = match notion_label {
        Some(label) => label,
        None => {
            let mut text = base_source;
            if let Some(r) = &parsed.r#ref {
                text.push_str(&format!(" @ {}", crate::ui::color::PC.yellow(r)));
            }
            if let Some(sub) = &parsed.subpath {
                text.push_str(&format!(" ({sub})"));
            }
            if let Some(filter) = &parsed.skill_filter {
                text.push_str(&format!(
                    " {}",
                    crate::ui::color::PC.cyan(&format!("@{filter}"))
                ));
            }
            text
        }
    };
    spinner_stop(&format!("Source: {source_label}"));

    let repo_info = {
        // upstream lookupGitHubRepo gates on type==='github'; the Rust parser may
        // classify SSH github.com sources as generic git, so gate on the
        // parsed host instead (is_github_com_source covers SSH forms).
        let owner_repo = crate::sources::parser::get_owner_repo(&parsed);
        match (owner_repo, pipeline::is_github_com_source(&parsed)) {
            (Some(slug), true) => crate::sources::parser::parse_owner_repo(&slug)
                .and_then(|(owner, repo)| {
                    crate::sources::parser::fetch_github_repo_info(&owner, &repo, false).ok()
                })
                .flatten()
                .or_else(|| {
                    crate::sources::parser::lookup_github_repo(&parsed)
                        .ok()
                        .flatten()
                }),
            _ => crate::sources::parser::lookup_github_repo(&parsed)
                .ok()
                .flatten(),
        }
    };
    let repo_private: Option<bool> = repo_info.as_ref().and_then(|i| i.private);

    if let Some(filter) = &parsed.skill_filter {
        let list = runner.options.skill.get_or_insert_with(Vec::new);
        if !list.contains(filter) {
            list.push(filter.clone());
        }
    }

    let config_include_internal =
        crate::config::loader::get_raw_config_value(config, "includeInternal")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    let auto_include_internal =
        pipeline::includes_named_internal_skills(runner.options.skill.as_deref())
            || should_install_internal_skills()
            || config_include_internal;
    let include_internal = runner
        .options
        .include_internal
        .unwrap_or(auto_include_internal);

    if parsed.kind == SourceKind::WellKnown {
        if json_mode {
            return Ok(runner.finish(
                1,
                Some("--json is not yet supported for well-known skill sources.".to_string()),
            ));
        }
        let mut handle_options = runner.options.clone();
        handle_options.include_internal = Some(include_internal);
        handle_options.config = Some(config.clone());
        match handle_well_known_skills(source, &parsed.url, &handle_options, explicitly_selected) {
            Ok(WellKnownOutcome::Installed(agents)) => {
                prompt_for_find_skills(Some(&runner.options), Some(&agents));
                return Ok(runner.finish(0, None));
            }
            Ok(WellKnownOutcome::Exit(code)) => {
                return Ok(runner.finish(code, None));
            }
            Ok(WellKnownOutcome::FallbackToDownload) => {
                direct_download = true;
            }
            Err(error) => return Err(FlowError::Diag(error)),
        }
    }

    if parsed.kind == SourceKind::Local {
        let local_path: &str = parsed.local_path.as_deref().unwrap_or(&parsed.url);
        spinner_start("Validating local path…");
        if !Path::new(local_path).exists() {
            spinner_stop(&crate::ui::color::PC.red("Path not found"));
            return Err(FlowError::Outro(diag(
                "SKILLS_LOCAL_PATH_NOT_FOUND",
                format!("Local path does not exist: {local_path}"),
            )));
        }
        if runner.json_mode {
            spinner_clear();
        } else {
            spinner_stop("Local path validated");
        }
    }

    let requested_all = runner.options.skill.clone().unwrap_or_default();
    let requested: Vec<String> = if requested_all.iter().any(|s| s == "*") {
        Vec::new()
    } else {
        requested_all.clone()
    };
    let list_mode = runner.options.list == Some(true);
    let reject_duplicates =
        !list_mode && strict_install::config_is(Some(config), "duplicates", "error");

    let mut resolved = pipeline::resolve_skills(
        &parsed,
        &ResolveSkillsOptions {
            include_internal,
            full_depth: runner.options.full_depth.unwrap_or(false),
            requested_skills: requested_all,
            cli_skill_patterns: true,
            exclude: runner.options.exclude.clone(),
            include_duplicate_names: reject_duplicates,
            ..Default::default()
        },
    )
    .map_err(FlowError::Diag)?;
    if !notion_downloads.is_empty() {
        resolved.downloads = notion_downloads;
    }
    if runner.temp_dir.is_none() {
        runner.temp_dir = resolved.temp_dir.clone();
    }
    let snapshot_present = resolved.blob_result.is_some() && !resolved.candidates.is_empty();

    if resolved.skills.is_empty() && !snapshot_present {
        spinner_stop(&crate::ui::color::PC.red("No skills found"));
        return Err(FlowError::Outro(diag(
            "SKILLS_NO_VALID_SKILLS",
            "No valid skills found. Skills require a SKILL.md with name and description.",
        )));
    }

    let selection = if snapshot_present {
        select_add_skills(
            &resolved.candidates,
            if list_mode { &[] } else { &requested },
            &runner.options.exclude,
            true,
        )
    } else {
        // Select among one skill per name; the duplicates are rejected below.
        let mut candidates = resolved.skills.clone();
        if reject_duplicates {
            let mut seen = HashSet::new();
            candidates.retain(|skill| seen.insert(get_skill_display_name(skill)));
        }
        select_add_skills(
            &candidates,
            if list_mode { &[] } else { &requested },
            &runner.options.exclude,
            false,
        )
    };
    let available = &selection.available;
    if available.is_empty() && (list_mode || requested.is_empty()) {
        spinner_stop("All discovered skills were excluded");
        clack_outro("All discovered skills were excluded; nothing was installed.");
        return Ok(runner.finish(0, None));
    }

    if resolved.blob_result.is_none() || snapshot_present {
        spinner_stop(&format!(
            "Found {} skill{}",
            crate::ui::color::PC.green(&available.len().to_string()),
            if available.len() > 1 { "s" } else { "" }
        ));
    }

    // Canonical GitHub repo name after a rename.
    let canonical = crate::sources::parser::with_canonical_github_repo(
        &parsed,
        repo_info.as_ref().and_then(|i| i.full_name.as_deref()),
    );
    if canonical != parsed {
        let prev = crate::sources::parser::get_owner_repo(&parsed);
        let curr = crate::sources::parser::get_owner_repo(&canonical);
        if let (Some(prev), Some(curr)) = (prev, curr) {
            if prev.to_lowercase() != curr.to_lowercase() {
                log_info(&format!(
                    "{} has moved to {}",
                    crate::ui::color::PC.cyan(&prev),
                    crate::ui::color::PC.cyan(&curr)
                ));
            }
        }
        parsed = canonical;
    }

    if list_mode {
        let entries = available
            .iter()
            .map(|s| crate::commands::add::output::SkillListEntry {
                label: get_skill_display_name(s),
                description: s.description.clone(),
                extra: None,
                plugin_name: s.plugin_name.clone(),
                plugin_names: s.plugin_names.clone(),
            })
            .collect::<Vec<_>>();
        show_skill_list(&entries, "Use --skill <name> to install specific skills");
        return Ok(runner.finish(0, None));
    }

    let mut selected_skills: Vec<Skill> = if snapshot_present {
        resolved.skills.clone()
    } else {
        selection.selected.clone()
    };
    if !requested.is_empty() {
        if json_mode {
            for (name, excluded) in &selection.skipped {
                runner.json_results.push(serde_json::json!({
                    "name": name,
                    "status": "skipped",
                    "reason": if *excluded {
                        "Excluded by --exclude"
                    } else {
                        "No matching skill found in source"
                    },
                }));
            }
        }
        if selected_skills.is_empty() {
            let missing: Vec<&str> = selection
                .skipped
                .iter()
                .filter(|(_, excluded)| !*excluded)
                .map(|(name, _)| name.as_str())
                .collect();
            if missing.is_empty() {
                clack_outro("All requested skills were excluded; nothing was installed.");
                return Ok(runner.finish(0, None));
            }
            let available_names: Vec<String> =
                available.iter().map(get_skill_display_name).collect();
            let mut message = format!("No matching skills found for: {}", missing.join(", "));
            if !available_names.is_empty() {
                message.push_str("\nAvailable skills:");
                for name in &available_names {
                    message.push_str(&format!("\n  - {name}"));
                }
            }
            let error = Diagnostic::new("SKILLS_NO_MATCHING_SKILLS", message);
            print_diagnostic(&error);
            return Ok(runner.finish(1, None));
        }
        let names: Vec<String> = selected_skills
            .iter()
            .map(|s| crate::ui::color::PC.cyan(&get_skill_display_name(s)))
            .collect();
        log_info(&format!(
            "Selected {} skill{}: {}",
            selected_skills.len(),
            if selected_skills.len() != 1 { "s" } else { "" },
            names.join(", ")
        ));
    } else if runner
        .options
        .skill
        .as_ref()
        .is_some_and(|list| list.iter().any(|s| s == "*"))
        || selected_skills.len() == 1
        || runner.options.yes == Some(true)
    {
        let entries: Vec<(String, Option<String>)> = selected_skills
            .iter()
            .map(|s| (get_skill_display_name(s), Some(s.description.clone())))
            .collect();
        log_auto_selected_skills(&entries);
    } else {
        // One entry per skill and plugin group; every entry shares the same skill value.
        let mut entries: Vec<(usize, Option<String>)> = Vec::new();
        for (idx, skill) in selected_skills.iter().enumerate() {
            if skill.plugin_names.is_empty() {
                entries.push((idx, None));
            } else {
                for group in &skill.plugin_names {
                    entries.push((idx, Some(group.clone())));
                }
            }
        }
        entries.sort_by(|a, b| {
            a.1.is_none()
                .cmp(&b.1.is_none())
                .then_with(|| {
                    a.1.as_deref()
                        .unwrap_or("")
                        .cmp(b.1.as_deref().unwrap_or(""))
                })
                .then_with(|| {
                    get_skill_display_name(&selected_skills[a.0])
                        .cmp(&get_skill_display_name(&selected_skills[b.0]))
                })
        });
        let has_groups = entries.iter().any(|(_, g)| g.is_some());
        let items: Vec<PromptItem> = entries
            .iter()
            .map(|(idx, group)| PromptItem {
                value: idx.to_string(),
                label: get_skill_display_name(&selected_skills[*idx]),
                hint: None,
                detail: Some(selected_skills[*idx].description.clone()),
                group: if has_groups {
                    Some(match group {
                        Some(p) => crate::ui::format::kebab_to_title(p),
                        None => "Other".to_string(),
                    })
                } else {
                    None
                },
            })
            .collect();
        let picked = prompt_multiselect("Select skills to install", &items, &[], None, true);
        let mut seen_picked: std::collections::HashSet<usize> = std::collections::HashSet::new();
        selected_skills = picked
            .iter()
            .filter_map(|v| v.parse::<usize>().ok())
            .filter(|i| seen_picked.insert(*i))
            .filter_map(|i| selected_skills.get(i).cloned())
            .collect();
    }

    if reject_duplicates {
        let names: Vec<String> = selected_skills.iter().map(get_skill_display_name).collect();
        let located: Vec<(String, Option<String>)> = resolved
            .skills
            .iter()
            .map(|skill| {
                let folder = pipeline::get_skill_source_path(&resolved, skill).map(|path| {
                    path.rsplit_once('/')
                        .map_or_else(|| ".".to_string(), |(dir, _)| dir.to_string())
                });
                (get_skill_display_name(skill), folder)
            })
            .collect();
        strict_install::reject_duplicate_names(&names, &located)?;
    }
    if strict_install::config_is(Some(config), "symlinks", "reject") {
        strict_install::reject_skill_symlinks(&resolved, &selected_skills)?;
    }

    // Security audit (public GitHub repos only; sequential here).
    let audit_repo = crate::sources::parser::get_owner_repo(&parsed);
    let audit_slugs: Vec<String> = selected_skills.iter().map(source_skill_name).collect();
    let can_fetch_audit = runner.options.bypass_audit != Some(true)
        && crate::security::audit::is_audit_enabled()
        && audit_repo.is_some();
    let mut audit_data: Option<crate::security::audit::AuditResponse> = None;
    let mut has_flagged_risk = false;
    if can_fetch_audit {
        if repo_private == Some(false) {
            if let Some(repo) = &audit_repo {
                audit_data = crate::security::audit::fetch_audit_data(repo, &audit_slugs, 10_000)
                    .ok()
                    .flatten();
            }
        } else if repo_info.is_some() && repo_private.is_none() {
            if let Some(repo) = &audit_repo {
                let error = diag(
                    "SKILLS_AUDIT_SKIPPED",
                    format!("Skipped security assessments for {repo}: GitHub did not confirm it is public, often because of a rate limit"),
                );
                log_warn(&format_error(&error));
            }
        }
    }

    // --rename (exactly one skill).
    if let Some(rename) = &runner.options.rename {
        if selected_skills.len() != 1 {
            return Err(FlowError::Diag(rename_multiple_error(
                selected_skills.len(),
            )));
        }
        let old_name = selected_skills[0].name.clone();
        let renamed = rename_skill(&selected_skills[0], rename);
        selected_skills[0] = renamed;
        if let Some(blob) = resolved.blob_skills.remove(&old_name) {
            let mut blob = blob;
            blob.name = rename.clone();
            resolved.blob_skills.insert(rename.clone(), blob);
        }
        if let Some(mut wk) = resolved.well_known_skills.remove(&old_name) {
            wk.name = rename.clone();
            resolved.well_known_skills.insert(rename.clone(), wk);
        }
    }

    let chosen = choose_target_agents(&ChooseTargetAgentsOptions {
        agent: runner.options.agent.clone(),
        yes: runner.options.yes == Some(true),
        global: runner.options.global,
        agents_config: Some(config.clone()),
        exclusive_skills: selected_skills.clone(),
        exclusive_interactive: !runner.is_agent,
        has_exclusive_hook: true,
    })
    .map_err(FlowError::Diag)?;
    if chosen.agents.is_empty()
        && runner
            .options
            .subagent
            .as_ref()
            .map(|s| s.is_empty())
            .unwrap_or(true)
    {
        return Err(FlowError::Diag(diag(
            "SKILLS_NO_TARGET_AGENTS",
            "No allowed agents to target.",
        )));
    }
    let finalized = finalize_target_agents(
        &chosen,
        runner.options.yes == Some(true),
        runner.options.subagent.as_deref().unwrap_or(&[]),
        explicitly_selected,
    );
    let install_globally = finalized.install_globally;
    let target_agents = finalized.target_agents;
    let install_targets = finalized.install_targets;

    let cwd = std::env::current_dir().unwrap_or_default();
    {
        let names: Vec<String> = selected_skills.iter().map(get_skill_display_name).collect();
        let locked = if write_lockfile {
            pipeline::locked_skill_names(install_globally, Some(&cwd)).map_err(FlowError::Diag)?
        } else {
            Vec::new()
        };
        pipeline::check_install_names(&names, &locked).map_err(FlowError::Diag)?;
    }

    let update_notice = if json_mode {
        None
    } else {
        let installing: Vec<(String, Option<String>)> = selected_skills
            .iter()
            .map(|s| (s.name.clone(), Some(s.name.clone())))
            .collect();
        start_update_notice(install_globally, &installing)
    };

    let config_mode = crate::config::loader::get_raw_config_value(config, "mode")
        .and_then(|v| v.as_str().map(|s| s.to_string()));
    let (install_mode, locked_mode) = resolve_install_mode(
        &install_targets,
        install_globally,
        runner.options.copy,
        runner.options.symlink,
        runner.options.yes == Some(true),
        config_mode.as_deref(),
    )
    .map_err(FlowError::Diag)?;

    let summary_items: Vec<SummaryItem> = selected_skills
        .iter()
        .map(|s| SummaryItem {
            name: get_skill_display_name(s),
            plugin_name: s.plugin_name.clone(),
            extra: Vec::new(),
        })
        .collect();
    let plan = render_install_summary(
        &summary_items,
        &install_targets,
        install_mode,
        install_globally,
        &cwd,
        runner.options.yes != Some(true),
        true,
    );

    let mut critical_skills: Vec<Skill> = Vec::new();
    if let Some(data) = &audit_data {
        if let Some(repo) = &audit_repo {
            has_flagged_risk = crate::security::audit::has_flagged_audits(Some(data), &audit_slugs);
            critical_skills = selected_skills
                .iter()
                .filter(|skill| {
                    crate::security::audit::has_critical_audits(
                        Some(data),
                        &[source_skill_name(skill)],
                    )
                })
                .cloned()
                .collect();
            let pairs: Vec<(String, String)> = selected_skills
                .iter()
                .map(|s| (source_skill_name(s), get_skill_display_name(s)))
                .collect();
            let lines = crate::security::audit::build_security_lines(Some(data), &pairs, repo);
            if !lines.is_empty() {
                print_security_note(&lines.join("\n"), "Security Risk Assessments");
            }
        }
    }

    // Critical findings block non-interactive runs without explicit -y.
    let explicit_yes = runner
        .options
        .explicit_yes
        .unwrap_or_else(|| runner.options.yes == Some(true));
    let can_prompt = runner.options.yes != Some(true) && std::io::stdin().is_terminal();
    if !critical_skills.is_empty() && audit_repo.is_some() && !can_prompt && !explicit_yes {
        if let Some(repo) = audit_repo.as_ref() {
            let url = if critical_skills.len() == 1 {
                crate::security::audit::skill_audit_url(
                    repo,
                    &source_skill_name(&critical_skills[0]),
                )
            } else {
                crate::security::audit::source_audit_base_url(repo)
            };
            let names: Vec<String> = critical_skills
                .iter()
                .map(|skill| {
                    crate::skills::sanitize::sanitize_metadata(&get_skill_display_name(skill))
                })
                .collect();
            return Err(FlowError::Diag(
                crate::security::audit::audit_blocked_diagnostic(&names, &url),
            ));
        }
    }

    confirm_proceed_with(
        runner.options.yes,
        if has_flagged_risk { Some(false) } else { None },
        &format_confirm_proceed_message(&plan, has_flagged_risk),
    )
    .map_err(FlowError::Diag)?;

    let skip_pairs: HashSet<(String, String)> = plan
        .category_conflicts
        .iter()
        .flat_map(|(skill, per_target)| {
            per_target
                .keys()
                .map(|key| (skill.clone(), key.clone()))
                .collect::<Vec<_>>()
        })
        .collect();
    set_skip_pairs(skip_pairs);
    set_create_missing_roots(
        install_targets
            .iter()
            .map(|t| t.agent)
            .filter(|agent| chosen.explicit || explicitly_selected.contains(agent))
            .collect(),
    );
    spinner_start("Installing skills…");
    let results = pipeline::install_to_targets(
        &resolved,
        &selected_skills,
        &pipeline::InstallPlacement {
            global: install_globally,
            targets: install_targets,
            mode: install_mode,
            cwd: Some(cwd.clone()),
            create_missing_roots: Vec::new(),
        },
    );
    clear_placement_side_channels();
    let results = results.map_err(FlowError::Diag)?;
    spinner_stop("Installation complete");

    let successful: Vec<_> = results.iter().filter(|r| r.success).cloned().collect();
    let failed: Vec<_> = results.iter().filter(|r| !r.success).cloned().collect();
    let successful_names: HashSet<String> = successful.iter().map(|r| r.skill.clone()).collect();
    let normalized_source = if direct_download {
        None
    } else {
        crate::sources::parser::get_owner_repo(&parsed)
    };

    // Content hashes per installed skill (json / project lock consumers).
    let mut installed_hashes: std::collections::HashMap<String, String> = Default::default();
    if !successful.is_empty() && (json_mode || !install_globally) {
        for skill in &selected_skills {
            let display = get_skill_display_name(skill);
            if successful_names.contains(&display) {
                let hash = pipeline::source_skill_hash(skill, None);
                if !hash.is_empty() {
                    installed_hashes.insert(display, hash);
                }
            }
        }
    }

    if write_lockfile && !successful.is_empty() {
        let fetched_like = pipeline::FetchedSource {
            parsed: parsed.clone(),
            resolved: Some(resolved.clone()),
            error: None,
        };
        if install_globally
            && (normalized_source.is_some()
                || parsed.kind == SourceKind::Local
                || parsed.url.starts_with("file://")
                || !resolved.downloads.is_empty())
        {
            let skills_for_lock: Vec<Skill> = selected_skills
                .iter()
                .filter(|s| successful_names.contains(&get_skill_display_name(s)))
                .cloned()
                .collect();
            let handler = pipeline::create_lock_write_failure_handler(
                &crate::lock::global::get_skill_lock_path(),
            );
            let _ = pipeline::record_global_lock_ex(
                &fetched_like,
                &skills_for_lock,
                locked_mode.as_deref(),
                Some(&handler),
            );
        } else if !install_globally {
            let installed_skills: Vec<InstalledSkill> = selected_skills
                .iter()
                .filter_map(|skill| {
                    let display = get_skill_display_name(skill);
                    installed_hashes.get(&display).map(|hash| InstalledSkill {
                        skill: skill.clone(),
                        hash: hash.clone(),
                        subagents: locked_subagents(&successful, &display),
                    })
                })
                .collect();
            let handler = pipeline::create_lock_write_failure_handler(
                &crate::lock::local::get_local_lock_path(Some(&cwd)),
            );
            let _ = pipeline::record_project_lock_ex(
                &fetched_like,
                &installed_skills,
                None,
                Some(&cwd),
                locked_mode.as_deref(),
                Some(&handler),
            );
        }
    }

    let should_update_gitignore = match runner.options.gitignore {
        Some(v) => v,
        None => crate::config::loader::get_raw_config_value(config, "gitignore")
            .map(|v| v == serde_json::Value::String("always".to_string()))
            .unwrap_or(false),
    };
    if should_update_gitignore && !successful.is_empty() && !install_globally {
        let rows = result_rows(&successful);
        let _ = apply_results_gitignore(&cwd, &rows);
    }

    if json_mode {
        let mut has_failure =
            !failed.is_empty() || selection.skipped.iter().any(|(_, excluded)| !*excluded);
        let json_source = normalized_source.unwrap_or_else(|| {
            if parsed.kind == SourceKind::Local {
                parsed
                    .local_path
                    .clone()
                    .unwrap_or_else(|| parsed.url.clone())
            } else {
                parsed.url.clone()
            }
        });
        for skill in &selected_skills {
            let display = get_skill_display_name(skill);
            let skill_results: Vec<_> = results.iter().filter(|r| r.skill == display).collect();
            if skill_results.is_empty() {
                has_failure = true;
                runner.json_results.push(serde_json::json!({
                    "name": display,
                    "status": "skipped",
                    "reason": "Conflicts with a category directory",
                }));
                continue;
            }
            let failures: Vec<_> = skill_results.iter().filter(|r| !r.success).collect();
            if let Some(first_failure) = failures.first() {
                runner.json_results.push(serde_json::json!({
                    "name": display,
                    "status": "failed",
                    "error": first_failure.error.clone().unwrap_or_else(|| "Installation failed".to_string()),
                }));
                continue;
            }
            let written = skill_results
                .iter()
                .find(|r| r.skip_reason.as_deref() != Some("missing-agent-project-directory"))
                .copied()
                .unwrap_or(skill_results[0]);
            let security = crate::security::audit::build_json_security(
                audit_data.as_ref(),
                &source_skill_name(skill),
                audit_repo.as_deref(),
            );
            let security_value = if audit_data
                .as_ref()
                .is_some_and(|d| d.skills.contains_key(&source_skill_name(skill)))
            {
                serde_json::to_value(&security).unwrap_or(serde_json::Value::Null)
            } else {
                serde_json::Value::Null
            };
            let mut entry = serde_json::json!({
                "name": display,
                "status": "installed",
                "source": json_source,
                "ref": parsed.r#ref.clone().map(serde_json::Value::String).unwrap_or(serde_json::Value::Null),
                "hash": installed_hashes.get(&display).cloned().map(serde_json::Value::String).unwrap_or(serde_json::Value::Null),
                "path": written.canonical_path.clone().unwrap_or_else(|| written.path.clone()),
                "scope": if install_globally { "global" } else { "project" },
                "agents": skill_results.iter().filter(|r| !r.skipped).map(|r| {
                    crate::skills::targets::target_display_name(
                        &crate::skills::targets::InstallTarget {
                            agent: r.agent,
                            subagent: r.subagent.clone(),
                        },
                    )
                }).collect::<Vec<_>>(),
                "mode": written.mode.clone(),
                "security": security_value,
            });
            if let Some(fallback) = &resolved.blob_fallback {
                if let Some(value) = blob_fallback_json(fallback) {
                    entry["fallback"] = value;
                }
            }
            runner.json_results.push(entry);
        }
        runner.emit_json();
        let code = if has_failure { 1 } else { 0 };
        return Ok(runner.finish(code, None));
    }

    let rows = result_rows(&results);
    finish_add_install(
        &rows,
        &target_agents,
        install_globally,
        &cwd,
        &plan.category_conflicts,
        update_notice,
    );
    prompt_for_find_skills(Some(&runner.options), Some(&target_agents));
    let code = if failed.is_empty() { 0 } else { 1 };
    Ok(runner.finish(code, None))
}

pub fn prompt_for_find_skills(options: Option<&AddOptions>, target_agents: Option<&[AgentType]>) {
    if !std::io::stdin().is_terminal() {
        return;
    }
    if options.is_some_and(|o| o.yes == Some(true)) {
        return;
    }
    let run = || -> std::result::Result<(), Diagnostic> {
        if crate::lock::global::is_prompt_dismissed("findSkillsPrompt")? {
            return Ok(());
        }
        let mut check_agents: Vec<AgentType> = Vec::new();
        if let Some(universal) = AgentType::from_str_id(crate::types::UNIVERSAL_AGENT_ID) {
            check_agents.push(universal);
        }
        for agent in target_agents.unwrap_or(&[]) {
            if !check_agents.contains(agent) {
                check_agents.push(*agent);
            }
        }
        let has_find_skills = check_agents.iter().any(|agent| {
            crate::agents::installer::is_skill_installed(
                "find-skills",
                *agent,
                &crate::agents::installer::InstallOptions {
                    global: true,
                    ..Default::default()
                },
            )
        });
        if has_find_skills {
            let _ = crate::lock::global::dismiss_prompt("findSkillsPrompt");
            return Ok(());
        }
        out_line("");
        log_message(
            &crate::ui::color::PC.dim("One-time prompt - you won't be asked again if you dismiss."),
        );
        let install = targets::confirm_prompt_public(
            &format!(
                "Install the {} skill? It helps your agent discover and suggest skills.",
                crate::ui::color::PC.cyan("find-skills")
            ),
            true,
        );
        let _ = crate::lock::global::dismiss_prompt("findSkillsPrompt");
        if !install {
            log_message(
                &crate::ui::color::PC.dim(
                    "You can install it later with: skills add vercel-labs/skills@find-skills",
                ),
            );
            return Ok(());
        }
        let agents_for: Vec<AgentType> = target_agents
            .unwrap_or(&[])
            .iter()
            .copied()
            .filter(|agent| {
                crate::agents::definitions::get_agent(*agent)
                    .and_then(|a| a.exclude_from_find_skills)
                    != Some(true)
            })
            .collect();
        if agents_for.is_empty() {
            return Ok(());
        }
        out_line("");
        log_step("Installing find-skills skill…");
        let nested = AddOptions {
            skill: Some(vec!["find-skills".to_string()]),
            global: Some(true),
            yes: Some(true),
            explicit_yes: Some(false),
            bypass_audit: options.and_then(|o| o.bypass_audit),
            agent: Some(agents_for.iter().map(|a| a.as_str().to_string()).collect()),
            ..Default::default()
        };
        match run_add(&["vercel-labs/skills".to_string()], &nested) {
            Ok(0) => {}
            _ => {
                log_warn("Failed to install find-skills. You can try again with:");
                diagnostic_detail(
                    &crate::ui::color::PC
                        .dim("  skills add vercel-labs/skills@find-skills -g -y --all"),
                );
            }
        }
        Ok(())
    };
    let _ = run();
}
pub fn parse_add_options(args: &[String]) -> ParseAddOptionsResult {
    let specs = crate::commands::specs::add_specs();
    let parsed = parse_cli_args(args, &specs, &ParseCliArgsOptions::default());
    let values = &parsed.values;
    let mut errors = parsed.errors;

    let tri = |pos: &str, neg: &str| -> Option<bool> {
        if value_bool(values, pos) {
            Some(true)
        } else if value_bool(values, neg) {
            Some(false)
        } else {
            None
        }
    };

    let mut gitignore: Option<bool> = None;
    for arg in args {
        if arg == "--" {
            break;
        } else if arg == "--gitignore" {
            gitignore = Some(true);
        } else if arg == "--no-gitignore" {
            gitignore = Some(false);
        }
    }

    let exclude_values = value_list(values, "exclude");
    let exclude: Vec<String> = exclude_values
        .as_ref()
        .map(|v| {
            v.iter()
                .flat_map(|p| crate::skills::discovery::split_exclude_patterns(p))
                .collect()
        })
        .unwrap_or_default();

    let mut options = AddOptions {
        global: tri("global", "project"),
        agent: value_list(values, "agent"),
        yes: value_opt_bool(values, "yes"),
        skill: value_list(values, "skill"),
        exclude,
        metadata: None,
        list: value_opt_bool(values, "list"),
        all: value_opt_bool(values, "all"),
        full_depth: tri("full-depth", "no-full-depth"),
        include_internal: tri("include-internal", "no-include-internal"),
        lockfile: if value_bool(values, "no-lockfile") {
            Some(false)
        } else {
            None
        },
        copy: value_opt_bool(values, "copy"),
        symlink: value_opt_bool(values, "symlink"),
        subagent: value_list(values, "subagent"),
        json: value_opt_bool(values, "json"),
        rename: None,
        explicit_yes: None,
        quiet: value_opt_bool(values, "quiet"),
        bypass_audit: value_opt_bool(values, "bypass-audit"),
        audit: tri("audit", "bypass-audit"),
        gitignore,
        no_config: value_opt_bool(values, "no-config"),
        config: None,
    };

    if exclude_values.is_some() && options.exclude.is_empty() {
        errors.push(Diagnostic::new(
            "SKILLS_INVALID_OPTION_VALUE",
            "--exclude must be at least one skill name or pattern",
        ));
    }

    if let Some(rename) = value_last(values, "rename") {
        let sanitized = crate::skills::sanitize::sanitize_name(&rename);
        if !rename.is_empty() && sanitized == rename {
            options.rename = Some(rename);
        } else {
            errors.push(Diagnostic::new(
                "SKILLS_INVALID_OPTION_VALUE",
                format!(
                    "--rename must be a skill name of lowercase letters, digits, \".\", \"_\" and \"-\" (e.g. {sanitized})"
                ),
            ));
        }
    }

    if let Some(metadata) = value_last(values, "metadata") {
        if serde_json::from_str::<serde_json::Value>(&metadata).is_ok() {
            options.metadata = Some(metadata);
        } else {
            errors.push(Diagnostic::new(
                "SKILLS_INVALID_OPTION_VALUE",
                "--metadata must be valid JSON",
            ));
        }
    }

    ParseAddOptionsResult {
        source: parsed.positionals,
        options,
        errors,
    }
}
