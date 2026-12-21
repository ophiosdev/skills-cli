use crate::agents::definitions::get_agent;
use crate::agents::installer::{copy_directory, sanitize_name};
use crate::commands::args::{
    bool_spec, parse_cli_args, spec, value_bool, value_list, value_string, ParseCliArgsOptions,
};
use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::Result;
use crate::skills::discovery::{
    discover_skills, filter_skills, find_skill_md_file, get_skill_display_name,
    DiscoverSkillsOptions,
};
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::blob::{try_blob_install, TryBlobInstallOptions};
use crate::sources::parser::{get_owner_repo, parse_source, ParseSourceOptions};
use crate::types::{AgentType, ParsedSource, Skill, SourceKind};
use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UseOptions {
    pub skill: Option<String>,
    pub agent: Option<Vec<String>>,
    pub full_depth: bool,
    pub bypass_audit: bool,
    pub audit: bool,
    pub no_config: bool,
    pub help: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseUseOptionsResult {
    pub source: Vec<String>,
    pub options: UseOptions,
    pub errors: Vec<Diag>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UseSkill {
    pub name: String,
    pub skill_md: String,
    pub support_dir: Option<PathBuf>,
    pub has_supporting_files: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaterializedUseSkill {
    pub temp_root: PathBuf,
    pub skill_dir: PathBuf,
    pub skill_md: String,
    pub has_supporting_files: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuildUsePromptInput {
    pub skill_md: String,
    pub support_dir: Option<PathBuf>,
    pub has_supporting_files: bool,
}
pub fn parse_use_options(args: &[String]) -> Result<ParseUseOptionsResult> {
    let specs = vec![
        bool_spec("help", Some("h")),
        bool_spec("full-depth", None),
        bool_spec("no-full-depth", None),
        bool_spec("bypass-audit", None),
        bool_spec("audit", None),
        bool_spec("no-config", None),
        spec("skill", "string", Some("s"), Some("a skill name"), true),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
    ];
    let parsed = parse_cli_args(args, &specs, &ParseCliArgsOptions::default());
    let values = &parsed.values;
    let mut errors = parsed.errors;
    let agent = value_list(values, "agent");
    if let Some(agents) = &agent {
        if !agents.is_empty() {
            if agents.iter().any(|a| a == "*") {
                errors.push(Diag::new(
                    "SKILLS_USE_AGENT_WILDCARD",
                    "skills use --agent does not support '*'; specify exactly one agent.",
                ));
            }
            if agents.len() > 1 {
                errors.push(Diag::new(
                    "SKILLS_USE_MULTIPLE_AGENTS",
                    "skills use --agent accepts exactly one agent.",
                ));
            }
            let invalid: Vec<&str> = agents
                .iter()
                .map(String::as_str)
                .filter(|a| *a != "*" && AgentType::from_str_id(a).is_none())
                .collect();
            if !invalid.is_empty() {
                errors.push(Diag::new(
                    "SKILLS_INVALID_AGENTS",
                    format!("Invalid agents: {}", invalid.join(", ")),
                ));
            }
        }
    }
    Ok(ParseUseOptionsResult {
        source: parsed.positionals,
        options: UseOptions {
            skill: value_string(values, "skill"),
            agent,
            full_depth: value_bool(values, "full-depth"),
            bypass_audit: value_bool(values, "bypass-audit"),
            audit: value_bool(values, "audit"),
            no_config: value_bool(values, "no-config"),
            help: value_bool(values, "help"),
        },
        errors,
    })
}
pub fn build_use_prompt(input: &BuildUsePromptInput) -> String {
    let mut sections = vec![
        "You are being given a Skill to execute for the user's next request.".to_string(),
        "Use the following SKILL.md as your instructions:".to_string(),
        format!("<SKILL.md>\n{}\n</SKILL.md>", input.skill_md),
    ];
    if input.has_supporting_files {
        if let Some(dir) = &input.support_dir {
            sections.push(format!(
                "Supporting files for this skill were downloaded to:\n{}\n\nWhen the SKILL.md references relative paths, read them from that directory.",
                dir.display()
            ));
        }
    }
    sections.join("\n\n") + "\n"
}
const BLOB_ALLOWED_OWNERS: &[&str] = &["vercel", "vercel-labs", "heygen-com", "remotion-dev"];

fn diag(code: &str, message: String) -> Diag {
    Diag::new(code, message)
}

fn io_diag(e: &std::io::Error) -> Diag {
    diag("SKILLS_IO_ERROR", e.to_string())
}

fn display_name(agent: AgentType) -> String {
    get_agent(agent)
        .map(|c| c.display_name)
        .unwrap_or_else(|| agent.as_str().to_string())
}

fn unsupported_agent_diag(agent: AgentType) -> Diag {
    diag(
        "SKILLS_USE_AGENT_UNSUPPORTED",
        format!("Running {} is not supported yet.", display_name(agent)),
    )
}

fn get_use_help() -> String {
    let supported = crate::agents::definitions::get_use_supported_agents()
        .iter()
        .map(|a| display_name(*a))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Usage: skills use <source>[@<skill>] [options]\n\nGenerate a prompt for using one skill without installing it.\n\nOptions:\n  -s, --skill <skill>   Select the skill to use\n  -a, --agent <agent>   Start one supported agent interactively ({supported})\n  --full-depth          Search nested directories like skills add --full-depth\n  --bypass-audit        Skip skills.sh security audit checks\n  -h, --help            Show this help message\n\nExamples:\n  skills use vercel-labs/agent-skills@web-design-guidelines | claude\n  skills use vercel-labs/agent-skills --skill web-design-guidelines --agent claude-code\n  skills use vercel-labs/agent-skills@web-design-guidelines --agent codex"
    )
}

fn normalize_path_lexical(base: &Path, target: &Path) -> PathBuf {
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::RootDir => out.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
            Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    out
}

fn is_path_safe(base: &Path, target: &Path) -> bool {
    let nb = normalize_path_lexical(Path::new("."), base);
    let nt = normalize_path_lexical(Path::new("."), target);
    nt == nb || nt.starts_with(&nb)
}

fn mkdtemp_prefix(prefix: &str) -> Result<PathBuf> {
    let base = std::env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.as_secs() % 100000) * 1_000_000_000 + d.subsec_nanos() as u64)
        .unwrap_or(0);
    for i in 0..1000u32 {
        let candidate = base.join(format!("{}{}-{}-{}", prefix, std::process::id(), nanos, i));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io_diag(&e)),
        }
    }
    Err(io_diag(&std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create temp directory",
    )))
}

fn contains_supporting_files(root: &Path, current: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(current) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir && !entry.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
            if contains_supporting_files(root, &path) {
                return true;
            }
        } else {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let rel_posix = rel.to_string_lossy().replace('\\', "/").to_lowercase();
            if rel_posix != "skill.md" {
                return true;
            }
        }
    }
    false
}

pub fn materialize_use_skill(skill: &UseSkill) -> Result<MaterializedUseSkill> {
    let temp_root = mkdtemp_prefix("skills-use-")?;
    let directory_name = if skill.name.is_empty() {
        "skill".to_string()
    } else {
        skill.name.clone()
    };
    let skill_dir = temp_root.join(sanitize_name(&directory_name));
    if !is_path_safe(&temp_root, &skill_dir) {
        let _ = std::fs::remove_dir_all(&temp_root);
        return Err(diag(
            "SKILLS_UNSAFE_SKILL_NAME",
            "Invalid skill name: potential path traversal detected".to_string(),
        ));
    }
    std::fs::create_dir_all(&skill_dir).map_err(|e| io_diag(&e))?;

    if let Some(src) = &skill.support_dir {
        copy_directory(src, &skill_dir, None)?;
    }
    if !skill.skill_md.is_empty() {
        std::fs::write(skill_dir.join("SKILL.md"), &skill.skill_md).map_err(|e| io_diag(&e))?;
    }

    let skill_md = if !skill.skill_md.is_empty() {
        skill.skill_md.clone()
    } else {
        match find_skill_md_file(&skill_dir) {
            Some(file) => std::fs::read_to_string(&file).map_err(|e| io_diag(&e))?,
            None => String::new(),
        }
    };
    let has_supporting_files = contains_supporting_files(&skill_dir, &skill_dir);
    Ok(MaterializedUseSkill {
        temp_root,
        skill_dir,
        skill_md,
        has_supporting_files,
    })
}

pub fn launch_agent_interactively(agent: AgentType, prompt: &str) -> Result<i32> {
    let command = get_agent(agent)
        .and_then(|c| c.use_command)
        .ok_or_else(|| unsupported_agent_diag(agent))?;
    let mut child = std::process::Command::new(&command)
        .arg(prompt)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                diag(
                    "SKILLS_USE_AGENT_COMMAND_NOT_FOUND",
                    format!(
                        "Could not launch {}: command not found: {}",
                        display_name(agent),
                        command
                    ),
                )
            } else {
                io_diag(&e)
            }
        })?;
    let status = child.wait().map_err(|e| io_diag(&e))?;
    Ok(status.code().unwrap_or(1))
}

// ---------------------------------------------------------------------------
// Skill resolution
// ---------------------------------------------------------------------------

fn pick_disk_skill(skills: Vec<Skill>, selector: &Option<String>, _source: &str) -> Result<Skill> {
    if skills.is_empty() {
        return Err(diag(
            "SKILLS_NO_VALID_SKILLS",
            "No valid skills found. Skills require a SKILL.md with name and description."
                .to_string(),
        ));
    }
    match selector {
        None => {
            if skills.len() == 1 {
                Ok(skills
                    .into_iter()
                    .next()
                    .expect("skills checked non-empty above"))
            } else {
                let names: Vec<String> = skills.iter().map(get_skill_display_name).collect();
                Err(diag(
                    "SKILLS_MULTIPLE_SKILLS_IN_SOURCE",
                    format!(
                        "This source contains multiple skills. Specify exactly one skill:\n{}",
                        names
                            .iter()
                            .map(|n| format!("  - {n}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ),
                ))
            }
        }
        Some(query) => {
            let matched = filter_skills(&skills, std::slice::from_ref(query));
            if matched.is_empty() {
                let names: Vec<String> = skills.iter().map(get_skill_display_name).collect();
                return Err(diag(
                    "SKILLS_USE_NO_MATCHING_SKILL",
                    format!(
                        "No matching skill found for: {}\nAvailable skills:\n{}",
                        query,
                        names
                            .iter()
                            .map(|n| format!("  - {n}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ),
                ));
            }
            if matched.len() > 1 {
                return Err(diag(
                    "SKILLS_AMBIGUOUS_SKILL_SELECTOR",
                    format!("Skill selector \"{query}\" matched multiple skills."),
                ));
            }
            Ok(matched
                .into_iter()
                .next()
                .expect("matched checked to have exactly one skill"))
        }
    }
}

fn disk_to_use_skill(skill: &Skill) -> UseSkill {
    UseSkill {
        name: skill.name.clone(),
        skill_md: skill.raw_content.clone().unwrap_or_default(),
        support_dir: Some(PathBuf::from(&skill.path)),
        has_supporting_files: false,
    }
}

fn stage_files(files: &[(String, String)], executables: &HashSet<String>) -> Result<PathBuf> {
    let staging = mkdtemp_prefix("skills-use-stage-")?;
    for (rel, contents) in files {
        let full = staging.join(rel);
        if !is_path_safe(&staging, &full) {
            continue;
        }
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io_diag(&e))?;
        }
        std::fs::write(&full, contents).map_err(|e| io_diag(&e))?;
        #[cfg(unix)]
        if executables.contains(rel) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o755));
        }
        #[cfg(not(unix))]
        let _ = executables;
    }
    Ok(staging)
}

fn prompt_confirm_use(message: &str) -> Option<bool> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    print!("{} ", message);
    let _ = std::io::stdout().flush();
    loop {
        let byte = crate::ui::prompts::prompt_read_byte()?;
        match byte {
            0x03 => return None,
            b'y' | b'Y' => return Some(true),
            b'n' | b'N' => return Some(false),
            b'\r' | b'\n' => return Some(false),
            _ => continue,
        }
    }
}

fn check_audit(
    parsed: &ParsedSource,
    selected: &Skill,
    options: &UseOptions,
    use_agent: Option<AgentType>,
) -> Result<bool> {
    if options.bypass_audit {
        return Ok(true);
    }
    let flagged_list =
        crate::security::audit::find_flagged_audits(&[(parsed.clone(), vec![selected.clone()])])?;
    let Some(flagged) = flagged_list.iter().find(|f| {
        f.skill
            .as_ref()
            .map(|s| s.name == selected.name && s.path == selected.path)
            .unwrap_or(true)
    }) else {
        return Ok(true);
    };
    crate::security::audit::report_flagged_audit(flagged);
    let should_prompt = use_agent.is_some() && std::io::stdin().is_terminal();
    if !should_prompt {
        return Ok(true);
    }
    let Some(agent) = use_agent else {
        return Ok(true);
    };
    let skill_name = flagged
        .skill
        .as_ref()
        .map(|s| sanitize_metadata(&get_skill_display_name(s)))
        .unwrap_or_else(|| flagged.slug.clone());
    let message = format!("Use {} with {} anyway?", skill_name, display_name(agent));
    match prompt_confirm_use(&message) {
        Some(true) => Ok(true),
        _ => {
            eprintln!("Skipped {}", skill_name);
            Ok(false)
        }
    }
}

struct ResolvedUse {
    skill: UseSkill,
    cleanup_dirs: Vec<PathBuf>,
    staged_dirs: Vec<PathBuf>,
}

#[allow(unused_assignments)]
fn resolve_use_skill(
    source: &str,
    options: &UseOptions,
    include_internal: bool,
    full_depth: bool,
) -> Result<Option<ResolvedUse>> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let parsed = parse_source(
        source,
        &ParseSourceOptions {
            github_host: None,
            cwd: Some(cwd.to_string_lossy().into_owned()),
        },
    )?;

    if let (Some(from_source), Some(from_option)) = (&parsed.skill_filter, &options.skill) {
        if from_source.to_lowercase() != from_option.to_lowercase() {
            return Err(diag(
                "SKILLS_CONFLICTING_SKILL_SELECTORS",
                format!(
                    "Conflicting skill selectors: source selects \"{from_source}\" but --skill selects \"{from_option}\". Provide one selector."
                ),
            ));
        }
    }
    let selector: Option<String> = options
        .skill
        .clone()
        .or_else(|| parsed.skill_filter.clone());
    let include_internal = include_internal || selector.is_some();
    let discover_opts = DiscoverSkillsOptions {
        include_internal,
        full_depth,
        ..Default::default()
    };
    let use_agent = options
        .agent
        .as_ref()
        .and_then(|a| a.first())
        .and_then(|a| AgentType::from_str_id(a));

    let mut cleanup_dirs: Vec<PathBuf> = Vec::new();
    let mut staged_dirs: Vec<PathBuf> = Vec::new();

    if parsed.kind == SourceKind::WellKnown {
        let provider = crate::sources::wellknown::WELL_KNOWN_PROVIDER;
        let base_url = parsed.url.clone();
        let entries_result = provider.fetch_index(&base_url);
        // Ported servers use a loopback host, so the provider's
        // skills.sh-only pack-page 429 path never fires; probe the scoped
        // index URLs so a rate-limited index still surfaces instead of
        // falling back to downloading the page.
        let probe_rate_limited = |base_url: &str| -> Option<Diag> {
            let trimmed = base_url.trim_end_matches('/');
            for wkpath in [".well-known/agent-skills", ".well-known/skills"] {
                let index_url = format!("{trimmed}/{wkpath}/index.json");
                if let Ok(resp) = crate::utils::http::get(&index_url) {
                    if resp.status == 429 {
                        return Some(diag(
                            "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED",
                            format!(
                                "Well-known skills index at {index_url} was rate limited (HTTP 429)."
                            ),
                        ));
                    }
                }
            }
            None
        };
        let entries = match entries_result {
            Ok(entries) if !entries.is_empty() => Some(entries),
            Ok(_) => {
                if let Some(rate_limited) = probe_rate_limited(&base_url) {
                    return Err(rate_limited);
                }
                None
            }
            Err(e) if e.code == "SKILLS_WELLKNOWN_INDEX_NOT_FOUND" => {
                if let Some(rate_limited) = probe_rate_limited(&base_url) {
                    return Err(rate_limited);
                }
                None
            }
            Err(e) => return Err(e),
        };
        if let Some(entries) = entries {
            // Pick by index name / install name (same field in this port).
            let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
            let chosen_entry = match &selector {
                None => {
                    if entries.len() == 1 {
                        entries[0].clone()
                    } else {
                        return Err(diag(
                            "SKILLS_MULTIPLE_SKILLS_IN_SOURCE",
                            format!(
                                "This source contains multiple skills. Specify exactly one skill:\n{}",
                                names
                                    .iter()
                                    .map(|n| format!("  - {n}"))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            ),
                        ));
                    }
                }
                Some(query) => {
                    let lower = query.to_lowercase();
                    let matched: Vec<_> = entries
                        .iter()
                        .filter(|e| e.name.to_lowercase() == lower)
                        .collect();
                    if matched.is_empty() {
                        return Err(diag(
                            "SKILLS_USE_NO_MATCHING_SKILL",
                            format!(
                                "No matching skill found for: {}\nAvailable skills:\n{}",
                                query,
                                names
                                    .iter()
                                    .map(|n| format!("  - {n}"))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            ),
                        ));
                    }
                    if matched.len() > 1 {
                        return Err(diag(
                            "SKILLS_AMBIGUOUS_SKILL_SELECTOR",
                            format!("Skill selector \"{query}\" matched multiple skills."),
                        ));
                    }
                    matched[0].clone()
                }
            };
            let raw_entry = crate::sources::wellknown::WellKnownSkillEntry {
                name: chosen_entry.name.clone(),
                description: chosen_entry.description.clone(),
                ..Default::default()
            };
            let loaded = provider.fetch_skill_by_entry(&base_url, &raw_entry)?;
            let files: Vec<(String, String)> = loaded
                .files
                .iter()
                .map(|(p, c)| (p.clone(), c.content.clone()))
                .collect();
            let executables: HashSet<String> = loaded
                .files
                .iter()
                .filter(|(_, c)| c.executable)
                .map(|(p, _)| p.clone())
                .chain(loaded.executables.iter().cloned())
                .collect();
            let raw_content = loaded
                .files
                .iter()
                .find(|(p, _)| p.to_lowercase() == "skill.md")
                .map(|(_, c)| c.content.clone())
                .unwrap_or_default();
            let staging = stage_files(&files, &executables)?;
            staged_dirs.push(staging.clone());
            let dir_name = if loaded.name.is_empty() {
                chosen_entry.name.clone()
            } else {
                loaded.name.clone()
            };
            return Ok(Some(ResolvedUse {
                skill: UseSkill {
                    name: dir_name,
                    skill_md: raw_content,
                    support_dir: Some(staging),
                    has_supporting_files: false,
                },
                cleanup_dirs,
                staged_dirs,
            }));
        }
        // Discovery missed: fall back to downloading the URL as an archive.
        let downloaded = crate::sources::download::download_source(
            &parsed.url,
            &crate::sources::download::DownloadSourceOptions::default(),
        )?;
        cleanup_dirs.push(downloaded.temp_dir.clone());
        let skills = discover_skills(&downloaded.root_dir, None, &discover_opts)?;
        let selected = pick_disk_skill(skills, &selector, source)?;
        return Ok(Some(ResolvedUse {
            skill: disk_to_use_skill(&selected),
            cleanup_dirs,
            staged_dirs,
        }));
    }

    type BlobFiles = (Vec<(String, String)>, HashSet<String>, String, String);
    let mut selected_skill: Option<Skill> = None;
    let mut blob_files: Option<BlobFiles> = None;

    if parsed.kind == SourceKind::Download {
        let downloaded = crate::sources::download::download_source(
            &parsed.url,
            &crate::sources::download::DownloadSourceOptions::default(),
        )?;
        cleanup_dirs.push(downloaded.temp_dir.clone());
        let skills = discover_skills(&downloaded.root_dir, None, &discover_opts)?;
        selected_skill = Some(pick_disk_skill(skills, &selector, source)?);
    } else if parsed.kind == SourceKind::Local {
        let local_path = parsed.local_path.clone().ok_or_else(|| {
            diag(
                "SKILLS_LOCAL_PATH_NOT_FOUND",
                "Local path does not exist: ".to_string(),
            )
        })?;
        if !Path::new(&local_path).exists() {
            return Err(diag(
                "SKILLS_LOCAL_PATH_NOT_FOUND",
                format!("Local path does not exist: {local_path}"),
            ));
        }
        let skills = discover_skills(
            Path::new(&local_path),
            parsed.subpath.as_deref(),
            &discover_opts,
        )?;
        selected_skill = Some(pick_disk_skill(skills, &selector, source)?);
    } else {
        let owner_repo = if parsed.kind == SourceKind::Github && !full_depth {
            get_owner_repo(&parsed)
        } else {
            None
        };
        let owner = owner_repo
            .as_deref()
            .and_then(|r| r.split('/').next())
            .map(|o| o.to_lowercase());
        let mut blob_result = None;
        if let (Some(repo), Some(owner)) = (&owner_repo, &owner) {
            if BLOB_ALLOWED_OWNERS.contains(&owner.as_str()) {
                blob_result = try_blob_install(
                    repo,
                    &TryBlobInstallOptions {
                        subpath: parsed.subpath.clone(),
                        skill_filter: selector.clone(),
                        r#ref: parsed.r#ref.clone(),
                        include_internal,
                    },
                )?;
            }
        }
        if let Some(result) = blob_result {
            let blob_skills = result.skills;
            if blob_skills.is_empty() {
                return Err(diag(
                    "SKILLS_NO_VALID_SKILLS",
                    "No valid skills found. Skills require a SKILL.md with name and description."
                        .to_string(),
                ));
            }
            let chosen_index = match &selector {
                None => {
                    if blob_skills.len() == 1 {
                        0
                    } else {
                        let names: Vec<String> =
                            blob_skills.iter().map(|s| s.name.clone()).collect();
                        return Err(diag(
                            "SKILLS_MULTIPLE_SKILLS_IN_SOURCE",
                            format!(
                                "This source contains multiple skills. Specify exactly one skill:\n{}",
                                names
                                    .iter()
                                    .map(|n| format!("  - {n}"))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            ),
                        ));
                    }
                }
                Some(query) => {
                    let lower = query.to_lowercase();
                    let matched: Vec<usize> = blob_skills
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| {
                            s.name.to_lowercase() == lower
                                || sanitize_name(&s.name) == sanitize_name(query)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if matched.is_empty() {
                        let names: Vec<String> =
                            blob_skills.iter().map(|s| s.name.clone()).collect();
                        return Err(diag(
                            "SKILLS_USE_NO_MATCHING_SKILL",
                            format!(
                                "No matching skill found for: {}\nAvailable skills:\n{}",
                                query,
                                names
                                    .iter()
                                    .map(|n| format!("  - {n}"))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            ),
                        ));
                    }
                    if matched.len() > 1 {
                        return Err(diag(
                            "SKILLS_AMBIGUOUS_SKILL_SELECTOR",
                            format!("Skill selector \"{query}\" matched multiple skills."),
                        ));
                    }
                    matched[0]
                }
            };
            let blob_skill = &blob_skills[chosen_index];
            selected_skill = Some(Skill {
                name: blob_skill.name.clone(),
                description: blob_skill.description.clone(),
                path: blob_skill.repo_path.clone(),
                raw_content: Some(blob_skill.raw_content.clone()),
                plugin_name: None,
                metadata: blob_skill.metadata.clone(),
                renamed_from: None,
                skill_md_file: None,
            });
            let files: Vec<(String, String)> = blob_skill
                .files
                .iter()
                .map(|f| (f.path.clone(), f.contents.clone()))
                .collect();
            let raw_content = if !blob_skill.raw_content.is_empty() {
                blob_skill.raw_content.clone()
            } else {
                blob_skill
                    .files
                    .iter()
                    .find(|f| f.path.to_lowercase() == "skill.md")
                    .map(|f| f.contents.clone())
                    .unwrap_or_default()
            };
            blob_files = Some((
                files,
                blob_skill.executables.clone(),
                raw_content,
                blob_skill.name.clone(),
            ));
        } else {
            let cloned = crate::sources::git::clone_repo(
                &parsed.url,
                parsed.r#ref.as_deref(),
                &crate::sources::git::CloneOptions::default(),
            )?;
            cleanup_dirs.push(cloned.clone());
            let skills = discover_skills(&cloned, parsed.subpath.as_deref(), &discover_opts)?;
            selected_skill = Some(pick_disk_skill(skills, &selector, source)?);
        }
    }

    let selected = selected_skill.expect("selected skill");
    if !check_audit(&parsed, &selected, options, use_agent)? {
        return Ok(None);
    }

    if let Some((files, executables, raw_content, name)) = blob_files {
        let staging = stage_files(&files, &executables)?;
        staged_dirs.push(staging.clone());
        return Ok(Some(ResolvedUse {
            skill: UseSkill {
                name,
                skill_md: raw_content,
                support_dir: Some(staging),
                has_supporting_files: false,
            },
            cleanup_dirs,
            staged_dirs,
        }));
    }

    Ok(Some(ResolvedUse {
        skill: disk_to_use_skill(&selected),
        cleanup_dirs,
        staged_dirs,
    }))
}

pub fn run_use(source_args: &[String], options: &UseOptions) -> Result<i32> {
    if options.help {
        println!("{}", get_use_help());
        return Ok(0);
    }
    if source_args.is_empty() {
        return Err(diag(
            "SKILLS_MISSING_ARGUMENT",
            "Missing required argument: source".to_string(),
        ));
    }
    if source_args.len() > 1 {
        return Err(diag(
            "SKILLS_MULTIPLE_SOURCES",
            format!(
                "Expected one source, received {}: {}",
                source_args.len(),
                source_args.join(", ")
            ),
        ));
    }

    let use_agent = options
        .agent
        .as_ref()
        .and_then(|a| a.first())
        .and_then(|a| AgentType::from_str_id(a));
    if let Some(agent) = use_agent {
        if get_agent(agent).and_then(|c| c.use_command).is_none() {
            return Err(unsupported_agent_diag(agent));
        }
    }

    // Config defaults (includeInternal / fullDepth) unless disabled.
    let (config_include_internal, config_full_depth) = if options.no_config {
        (false, false)
    } else {
        let loaded = crate::diagnostics::with_warnings(|| {
            crate::config::loader::load_config_layers(
                &crate::config::loader::InternalLoadConfigOptions {
                    cwd: std::env::current_dir().ok(),
                    ..Default::default()
                },
            )
        });
        match loaded {
            Ok(loaded) => {
                let inc =
                    crate::config::loader::get_raw_config_value(&loaded.config, "includeInternal")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                let fd = crate::config::loader::get_raw_config_value(&loaded.config, "fullDepth")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                (inc, fd)
            }
            Err(_) => (false, false),
        }
    };
    let include_internal = options.skill.is_some() || config_include_internal;
    let full_depth = if options.full_depth {
        true
    } else {
        config_full_depth
    };

    let resolved = match resolve_use_skill(&source_args[0], options, include_internal, full_depth) {
        Ok(Some(resolved)) => resolved,
        Ok(None) => return Ok(0),
        Err(e) => return Err(e),
    };

    let materialized = materialize_use_skill(&resolved.skill)?;
    for dir in &resolved.cleanup_dirs {
        let _ = crate::sources::git::cleanup_temp_dir(dir);
    }
    for dir in &resolved.staged_dirs {
        let _ = std::fs::remove_dir_all(dir);
    }

    let prompt = build_use_prompt(&BuildUsePromptInput {
        skill_md: materialized.skill_md.clone(),
        support_dir: Some(materialized.skill_dir.clone()),
        has_supporting_files: materialized.has_supporting_files,
    });

    if let Some(agent) = use_agent {
        return launch_agent_interactively(agent, &prompt);
    }
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    Ok(0)
}

/// upstream `getUseHelp()` (use): usage block printed after missing-argument errors.
pub fn use_help() -> String {
    let supported = crate::agents::definitions::get_use_supported_agents()
        .iter()
        .map(|a| a.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    format!("Usage: skills use <source>[@<skill>] [options]\n\nGenerate a prompt for using one skill without installing it.\n\nOptions:\n  -s, --skill <skill>   Select the skill to use\n  -a, --agent <agent>   Start one supported agent interactively ({supported})\n  --full-depth          Search nested directories like skills add --full-depth\n  --bypass-audit        Skip skills.sh security audit checks\n  -h, --help            Show this help message\n\nExamples:\n  skills use vercel-labs/agent-skills@web-design-guidelines | claude\n  skills use vercel-labs/agent-skills --skill web-design-guidelines --agent claude-code\n  skills use vercel-labs/agent-skills@web-design-guidelines --agent codex")
}
