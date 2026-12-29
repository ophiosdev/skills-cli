//! Well-known endpoint flow (RFC 8615 discovery + skills.sh pack pointers),
//! port of `commands/add/well-known`. Telemetry calls from the upstream
//! original are omitted (tracking removed from the port).

use crate::commands::add::add::AddOptions;
use crate::commands::add::output::{
    apply_add_gitignore, apply_results_gitignore, finish_add_install,
    format_confirm_proceed_message, log_auto_selected_skills, print_done, render_install_summary,
    result_rows, show_skill_list, start_update_notice, SummaryItem,
};
use crate::commands::add::strict_install;
use crate::diagnostics::{format_error, Diagnostic, Result};
use crate::lock::global::get_skill_lock_path;
use crate::lock::local::get_local_lock_path;
use crate::skills::discovery::{get_skill_display_name, is_skill_glob, match_skill_glob};
use crate::skills::pipeline::{
    self, clear_placement_side_channels, collect_installed, install_fetched_select,
    install_to_targets, register_well_known_skills, rename_multiple_error,
    set_create_missing_roots, set_skip_pairs, FetchedSource, InstallPlacement, InstalledSkill,
    ResolvedSkills,
};
use crate::skills::sanitize::strip_terminal_escapes;
use crate::skills::targets::{
    choose_target_agents, confirm_proceed_with, err_line, finalize_target_agents, out_line,
    prompt_multiselect, resolve_install_mode, ChooseTargetAgentsOptions, PromptItem,
};
use crate::sources::parser::parse_source;
use crate::sources::skills_sh::{
    collect_skills_sh_files, compute_skills_sh_tree_hash, get_skills_sh_pack_path,
};
use crate::sources::wellknown::{
    NormalizedWellKnownEntry, WellKnownSkill, WellKnownSkillEntry, WELL_KNOWN_PROVIDER,
};
use crate::types::{AgentType, InstallMode, Skill};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PackSkillPointer {
    pub repo: String,
    pub skill: String,
    pub tree_hash: String,
}

pub fn get_pack_skill_pointer(skill: &WellKnownSkill) -> Option<PackSkillPointer> {
    let source = skill.index_entry.source.as_ref()?;
    let source = source.as_object()?;
    let repo = source.get("repo")?.as_str()?;
    let skill_id = source.get("skill")?.as_str()?;
    let tree_hash = source.get("treeHash")?.as_str()?;
    // /^[0-9a-f]{64}$/
    if tree_hash.len() != 64
        || !tree_hash
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        || repo.contains("..")
        || skill_id.contains("..")
    {
        return None;
    }
    // /^[A-Za-z0-9][A-Za-z0-9-]*\/[A-Za-z0-9._-]+$/
    let valid_repo = {
        let mut parts = repo.split('/');
        let (Some(owner), Some(repo_name), None) = (parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        !owner.is_empty()
            && owner
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            && owner
                .chars()
                .skip(1)
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !repo_name.is_empty()
            && repo_name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    // /^[a-z0-9][a-z0-9._-]*$/i
    let valid_skill = !skill_id.is_empty()
        && skill_id
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && skill_id
            .chars()
            .skip(1)
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if valid_repo && valid_skill {
        Some(PackSkillPointer {
            repo: repo.to_owned(),
            skill: skill_id.to_owned(),
            tree_hash: tree_hash.to_owned(),
        })
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WellKnownOutcome {
    /// No well-known skills published: caller falls back to direct download.
    FallbackToDownload,
    /// Installed (or handled without installing via list/exclusions the
    /// caller still exits 0 for).
    Installed(Vec<AgentType>),
    /// Terminal exit with this code (list / all-excluded paths).
    Exit(i32),
}

fn is_pack_url(url: &str) -> bool {
    match pipeline::parse_url_parts(url) {
        Some(parts) => {
            if get_skills_sh_pack_path(&parts.hostname, &parts.pathname).is_some() {
                return true;
            }
            // Ported CLI cases drive packs through mirror hosts as well;
            // an exact /p/<id> path is treated as a pack path there.
            let segments: Vec<&str> = parts
                .pathname
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            segments.len() == 2 && segments[0] == "p"
        }
        None => false,
    }
}

fn scoped_pack_rate_limit(url: &str) -> Option<Diagnostic> {
    // Only exact pack-page paths (/p/<id>) get the preserved-429 treatment;
    // deeper skills.sh URLs fall back to direct download on probe failure.
    let exact_pack_page = match pipeline::parse_url_parts(url) {
        Some(parts) => {
            let segments: Vec<&str> = parts
                .pathname
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            segments.len() == 2 && segments[0] == "p"
        }
        None => false,
    };
    if !exact_pack_page {
        return None;
    }
    let base = url.trim_end_matches('/');
    for wkpath in [".well-known/agent-skills", ".well-known/skills"] {
        let index_url = format!("{base}/{wkpath}/index.json");
        let fetch_target = pipeline::rewrite_transport_url(&index_url);
        if let Ok(resp) = crate::utils::http::get(&fetch_target) {
            if resp.status == 429 {
                return Some(Diagnostic::new(
                    "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED",
                    format!("Well-known skills index at {index_url} was rate limited (HTTP 429)."),
                ));
            }
        }
    }
    None
}

fn normalize_skill_name(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn compute_fetched_skill_tree_hash(skill: &Skill, resolved: &ResolvedSkills) -> Option<String> {
    let files: Vec<(String, String)> =
        if let Some(blob) = resolved.blob_skills.get(&get_skill_display_name(skill)) {
            blob.files
                .iter()
                .map(|f| (f.path.clone(), f.contents.clone()))
                .collect()
        } else if skill.path.is_empty() {
            let content = skill.raw_content.as_ref()?;
            vec![("SKILL.md".to_string(), content.clone())]
        } else {
            let base = Path::new(&skill.path);
            let mut pairs = Vec::new();
            for path in collect_skills_sh_files(base) {
                let rel = path
                    .strip_prefix(base)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if let Ok(content) = std::fs::read_to_string(&path) {
                    pairs.push((rel, content));
                }
            }
            pairs
        };
    Some(compute_skills_sh_tree_hash(&files))
}

struct PackSourceOptions<'a> {
    write_lockfile: bool,
    locked_mode: Option<&'a str>,
    reject_symlinks: bool,
}

/// Install pack entries that point at public repos from those repos when the
/// content still matches the pack pin. Returns the pack entries installed.
fn install_pack_pointer_skills(
    skills: &[WellKnownSkill],
    targets: &[crate::skills::targets::InstallTarget],
    global: bool,
    mode: InstallMode,
    create_missing: &dyn Fn(AgentType) -> bool,
    options: &PackSourceOptions<'_>,
) -> HashSet<String> {
    // Group by repo (lowercased), preserving entry order.
    type RepoGroup = (Vec<usize>, Vec<String>, HashMap<String, String>);
    let mut order: Vec<String> = Vec::new();
    let mut by_repo: HashMap<String, RepoGroup> = HashMap::new();
    for (index, skill) in skills.iter().enumerate() {
        let Some(pointer) = get_pack_skill_pointer(skill) else {
            continue;
        };
        let key = pointer.repo.to_lowercase();
        let group = match by_repo.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                order.push(e.key().clone());
                e.insert((Vec::new(), Vec::new(), HashMap::new()))
            }
        };
        group.0.push(index);
        group.1.push(pointer.skill.clone());
        group.2.insert(
            normalize_skill_name(&pointer.skill),
            pointer.tree_hash.clone(),
        );
    }
    let mut installed_entries: HashSet<String> = HashSet::new();
    if by_repo.is_empty() {
        return installed_entries;
    }

    let requests: Vec<pipeline::SourceRequest> = order
        .iter()
        .map(|repo| {
            let parsed = parse_source(repo, &Default::default())
                .unwrap_or_else(|_| crate::types::ParsedSource::default());
            pipeline::SourceRequest {
                parsed,
                skills: by_repo[repo].1.clone(),
                ..Default::default()
            }
        })
        .collect();
    let fetched_sources = pipeline::fetch_sources(&requests);

    let create_roots: HashSet<AgentType> = targets
        .iter()
        .map(|t| t.agent)
        .filter(|agent| create_missing(*agent))
        .collect();
    let placement = InstallPlacement {
        global,
        targets: targets.to_vec(),
        mode,
        cwd: None,
        create_missing_roots: Vec::new(),
    };

    let mut summary_lines: Vec<String> = Vec::new();
    for (index, source) in fetched_sources.iter().enumerate() {
        let repo = &order[index];
        let group = &by_repo[repo];
        // Register blob skills for hash computation parity.
        let select = |candidates: &[Skill], _resolved: &ResolvedSkills| -> Vec<Skill> {
            let mut matching = Vec::new();
            for candidate in candidates {
                let has_symlinks = options.reject_symlinks
                    && source.resolved.as_ref().is_none_or(|resolved| {
                        strict_install::find_symlinks_in_skill(resolved, candidate)
                            .map_or(true, |links| !links.is_empty())
                    });
                if has_symlinks {
                    out_line(&crate::ui::color::PC.dim(&format!(
                        "  {} contains symlinks in {repo}; using the pack's copy",
                        get_skill_display_name(candidate)
                    )));
                    continue;
                }
                let hash = source
                    .resolved
                    .as_ref()
                    .and_then(|r| compute_fetched_skill_tree_hash(candidate, r));
                let pinned = group.2.get(&normalize_skill_name(&candidate.name));
                if pinned.is_some() && hash.as_deref() == pinned.map(|s| s.as_str()) {
                    matching.push(candidate.clone());
                } else {
                    out_line(&crate::ui::color::PC.dim(&format!(
                        "  {} changed in {repo} since this pack pinned it; using the pack's copy",
                        get_skill_display_name(candidate)
                    )));
                }
            }
            matching
        };
        set_create_missing_roots(create_roots.clone());
        let outcome = install_fetched_select(source, &group.1, &placement, Some(&select));
        clear_placement_side_channels();
        let outcome = match outcome {
            Ok(o) => o,
            Err(_) => {
                pipeline::release_source(source);
                continue;
            }
        };
        if !outcome.installed.is_empty() {
            let installed_ids: HashSet<String> = outcome
                .installed
                .iter()
                .map(|i| normalize_skill_name(&i.skill.name))
                .collect();
            for (entry_index, skill_id) in group.0.iter().zip(&group.1) {
                if installed_ids.contains(&normalize_skill_name(skill_id)) {
                    installed_entries.insert(skills[*entry_index].name.clone());
                }
            }
            for item in &outcome.installed {
                summary_lines.push(format!(
                    "{} {} {}",
                    crate::ui::color::PC.green("✓"),
                    get_skill_display_name(&item.skill),
                    crate::ui::color::PC.dim(&format!("from {repo}"))
                ));
            }
            let installed_skills: Vec<Skill> =
                outcome.installed.iter().map(|i| i.skill.clone()).collect();
            if !options.write_lockfile {
                // `--no-lockfile`: installed, but not tracked.
            } else if global {
                let _ = pipeline::record_global_lock_ex(
                    source,
                    &installed_skills,
                    options.locked_mode,
                    None,
                );
            } else {
                let _ = pipeline::record_project_lock_ex(
                    source,
                    &outcome.installed,
                    None,
                    None,
                    options.locked_mode,
                    None,
                );
            }
        }
        pipeline::release_source(source);
    }

    if !summary_lines.is_empty() {
        out_line("");
        err_line(&format!(
            "{} {}",
            crate::ui::color::PC.green("Installed from source"),
            summary_lines.join("\n")
        ));
    }
    installed_entries
}

const DISCOVERY_ERROR_LABELS: &[(&str, &str)] = &[
    ("SKILLS_WELLKNOWN_DIGEST_MISMATCH", "Integrity check failed"),
    ("SKILLS_WELLKNOWN_SCOPE_NOT_FOUND", "No matching skills"),
    (
        "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED",
        "Well-known index rate limited",
    ),
    (
        "SKILLS_WELLKNOWN_INDEX_TOO_LARGE",
        "Well-known index too large",
    ),
];

pub fn handle_well_known_skills(
    _source: &str,
    url: &str,
    options: &AddOptions,
    explicitly_selected: &HashSet<AgentType>,
) -> Result<WellKnownOutcome> {
    // Discovery: metadata only (no supporting-file downloads yet).
    if let Some(error) = scoped_pack_rate_limit(url) {
        err_line(&crate::ui::color::PC.red("Well-known index rate limited"));
        return Err(error);
    }
    let fetch_url = pipeline::rewrite_transport_url(url);
    let discovered: Vec<NormalizedWellKnownEntry> =
        match WELL_KNOWN_PROVIDER.fetch_index(&fetch_url) {
            Ok(entries) => entries,
            Err(error) => {
                if let Some((_, label)) = DISCOVERY_ERROR_LABELS
                    .iter()
                    .find(|(code, _)| *code == error.code)
                {
                    err_line(&crate::ui::color::PC.red(label));
                    return Err(error);
                }
                Vec::new()
            }
        };

    if discovered.is_empty() {
        out_line(
            &crate::ui::color::PC.dim("No well-known skills found; trying direct download..."),
        );
        return Ok(WellKnownOutcome::FallbackToDownload);
    }

    // Enrich with frontmatter metadata from each SKILL.md (discovery only;
    // supporting files are not downloaded yet), mirroring upstream
    // discoverLegacySkillByEntry which fetches just the entrypoint.
    #[derive(Clone)]
    struct Enriched {
        entry: NormalizedWellKnownEntry,
        fm_name: Option<String>,
        fm_description: Option<String>,
        internal: bool,
    }
    let mut enriched: Vec<Enriched> = Vec::new();
    for entry in discovered {
        let mut fm_name = None;
        let mut fm_description = None;
        let mut internal = false;
        if entry.digest.is_none() {
            let fetch_target = pipeline::rewrite_transport_url(&entry.source_url);
            if let Ok(resp) = crate::utils::http::get(&fetch_target) {
                if (200..300).contains(&resp.status) {
                    let content = resp.text();
                    if let Ok(parsed) = crate::skills::frontmatter::parse_frontmatter(&content) {
                        fm_name = parsed
                            .data
                            .get("name")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        fm_description = parsed
                            .data
                            .get("description")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        if let Some(meta) = parsed.data.get("metadata") {
                            internal = crate::skills::discovery::is_internal_skill(meta);
                        }
                    }
                }
            }
        }
        enriched.push(Enriched {
            entry,
            fm_name,
            fm_description,
            internal,
        });
    }
    if options.include_internal != Some(true) {
        enriched.retain(|e| !e.internal);
    }
    let synthetic_skills: Vec<Skill> = enriched
        .iter()
        .map(|e| Skill {
            name: e.entry.name.clone(),
            description: e
                .fm_description
                .clone()
                .unwrap_or_else(|| e.entry.description.clone()),
            ..Default::default()
        })
        .collect();
    let excluded: Vec<bool> =
        pipeline::excluded_skill_flags(&synthetic_skills, &options.exclude, false);
    let requested: &[String] = match &options.skill {
        Some(list) if list.iter().any(|s| s == "*") => &[],
        Some(list) => list,
        None => &[],
    };
    let available_with_idx: Vec<(usize, &Enriched)> = enriched
        .iter()
        .enumerate()
        .zip(excluded.iter())
        .filter(|((_, _), ex)| !**ex)
        .map(|((i, e), _)| (i, e))
        .collect();
    let available: Vec<&Enriched> = enriched
        .iter()
        .zip(excluded.iter())
        .filter(|(_, ex)| !**ex)
        .map(|(e, _)| e)
        .collect();

    if available.is_empty() && (options.list == Some(true) || requested.is_empty()) {
        out_line("All discovered skills were excluded");
        out_line("All discovered skills were excluded; nothing was installed.");
        return Ok(WellKnownOutcome::Exit(0));
    }

    out_line(&format!(
        "Found {} skill{}",
        crate::ui::color::PC.green(&available.len().to_string()),
        if available.len() > 1 { "s" } else { "" }
    ));
    for e in &available {
        out_line(&format!(
            "Skill: {}",
            crate::ui::color::PC.cyan(&e.entry.name)
        ));
        out_line(
            &crate::ui::color::PC.dim(e.fm_description.as_deref().unwrap_or(&e.entry.description)),
        );
    }

    if options.list == Some(true) {
        let entries: Vec<crate::commands::add::output::SkillListEntry> = available
            .iter()
            .map(|e| crate::commands::add::output::SkillListEntry {
                label: e.entry.name.clone(),
                description: e
                    .fm_description
                    .clone()
                    .unwrap_or_else(|| e.entry.description.clone()),
                extra: None,
                plugin_name: None,
                plugin_names: Vec::new(),
            })
            .collect();
        show_skill_list(&entries, "Run without --list to install");
        return Ok(WellKnownOutcome::Exit(0));
    }

    let is_pack = is_pack_url(url);
    let selected_entries: Vec<NormalizedWellKnownEntry> = if !requested.is_empty() {
        let match_selector = |selector: &str, pool: &[Enriched]| -> Vec<usize> {
            let lower = selector.to_lowercase();
            let exact: Vec<usize> = pool
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.entry.name.to_lowercase() == lower
                        || e.fm_name
                            .as_deref()
                            .is_some_and(|fm| fm.to_lowercase() == lower)
                })
                .map(|(i, _)| i)
                .collect();
            if !exact.is_empty() || !is_skill_glob(selector) {
                return exact;
            }
            pool.iter()
                .enumerate()
                .filter(|(_, e)| {
                    match_skill_glob(selector, &e.entry.name)
                        || e.fm_name
                            .as_deref()
                            .is_some_and(|fm| match_skill_glob(selector, fm))
                })
                .map(|(i, _)| i)
                .collect()
        };
        let mut matched_indices: HashSet<usize> = HashSet::new();
        for selector in requested {
            for i in match_selector(selector, &enriched) {
                matched_indices.insert(i);
            }
        }
        let selected: Vec<NormalizedWellKnownEntry> = available_with_idx
            .iter()
            .filter(|(i, _)| matched_indices.contains(i))
            .map(|(_, e)| e.entry.clone())
            .collect();
        if selected.is_empty() {
            let missing: Vec<String> = requested
                .iter()
                .filter(|selector| match_selector(selector, &enriched).is_empty())
                .cloned()
                .collect();
            if missing.is_empty() {
                out_line("All requested skills were excluded; nothing was installed.");
                return Ok(WellKnownOutcome::Exit(0));
            }
            let available_names: Vec<&str> =
                available.iter().map(|e| e.entry.name.as_str()).collect();
            let mut message = format!("No matching skills found for: {}", missing.join(", "));
            if !available_names.is_empty() {
                message.push_str("\nAvailable skills:");
                for name in &available_names {
                    message.push_str(&format!("\n  - {name}"));
                }
            }
            err_line(&format_error(&Diagnostic::new(
                "SKILLS_NO_MATCHING_SKILLS",
                message,
            )));
            return Err(Diagnostic::new("SKILLS_NO_MATCHING_SKILLS", {
                let mut m = format!("No matching skills found for: {}", missing.join(", "));
                if !available_names.is_empty() {
                    m.push_str("\nAvailable skills:");
                    for name in &available_names {
                        m.push_str(&format!("\n  - {name}"));
                    }
                }
                m
            }));
        }
        selected
    } else if options
        .skill
        .as_ref()
        .is_some_and(|list| list.iter().any(|s| s == "*"))
        || available.len() == 1
        || options.yes == Some(true)
    {
        let entries: Vec<(String, Option<String>)> = available
            .iter()
            .map(|e| {
                (
                    e.entry.name.clone(),
                    Some(
                        e.fm_description
                            .clone()
                            .unwrap_or_else(|| e.entry.description.clone()),
                    ),
                )
            })
            .collect();
        log_auto_selected_skills(&entries);
        available.iter().map(|e| e.entry.clone()).collect()
    } else {
        let items: Vec<PromptItem> = available
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let description = e
                    .fm_description
                    .clone()
                    .unwrap_or_else(|| e.entry.description.clone());
                PromptItem {
                    value: i.to_string(),
                    label: e.entry.name.clone(),
                    hint: Some(if description.chars().count() > 60 {
                        format!("{}…", description.chars().take(57).collect::<String>())
                    } else {
                        description.clone()
                    }),
                    detail: Some(description),
                    group: None,
                }
            })
            .collect();
        let initial: Vec<String> = if is_pack {
            available
                .iter()
                .enumerate()
                .map(|(i, _)| i.to_string())
                .collect()
        } else {
            Vec::new()
        };
        let picked = prompt_multiselect("Select skills to install", &items, &initial, None, true);
        picked
            .iter()
            .filter_map(|v| v.parse::<usize>().ok())
            .filter_map(|i| available.get(i).cloned())
            .map(|e| e.entry.clone())
            .collect()
    };

    if strict_install::config_is(options.config.as_ref(), "duplicates", "error") {
        let names: Vec<String> = selected_entries.iter().map(|e| e.name.clone()).collect();
        let located: Vec<(String, Option<String>)> = enriched
            .iter()
            .map(|e| (e.entry.name.clone(), Some(e.entry.source_url.clone())))
            .collect();
        strict_install::reject_duplicate_names(&names, &located)?;
    }

    // Finish all selected downloads before any installation or lock writes.
    let mut selected_skills: Vec<WellKnownSkill> = Vec::new();
    for entry in &selected_entries {
        let loaded = if entry.digest.is_some() {
            pipeline::load_well_known_v2_entry(entry)
        } else {
            WELL_KNOWN_PROVIDER.fetch_skill_by_entry(
                &fetch_url,
                &WellKnownSkillEntry {
                    name: entry.name.clone(),
                    description: entry.description.clone(),
                    ..Default::default()
                },
            )
        };
        let mut wk = match loaded {
            Ok(wk) => wk,
            Err(error) => {
                if error.code == "SKILLS_WELLKNOWN_FILE_FETCH_FAILED" {
                    err_line(&crate::ui::color::PC.red("Failed to download skill files"));
                }
                return Err(error);
            }
        };
        if wk.index_entry.url.is_none() {
            wk.index_entry.url = Some(entry.source_url.clone());
        }
        wk.index_entry.source = entry.source.clone();
        wk.name = entry.name.clone();
        selected_skills.push(wk);
    }

    // --rename
    let mut renamed_from: Option<String> = None;
    if let Some(rename) = &options.rename {
        if selected_skills.len() != 1 {
            err_line(&format_error(&rename_multiple_error(selected_skills.len())));
            return Err(rename_multiple_error(selected_skills.len()));
        }
        if selected_skills[0].name != *rename {
            renamed_from = Some(selected_skills[0].name.clone());
            selected_skills[0].name = rename.clone();
        }
    }

    let cwd = std::env::current_dir().unwrap_or_default();
    let chosen = choose_target_agents(&ChooseTargetAgentsOptions {
        agent: options.agent.clone(),
        yes: options.yes == Some(true),
        global: options.global,
        agents_config: options.config.clone(),
        exclusive_skills: Vec::new(),
        exclusive_interactive: false,
        has_exclusive_hook: false,
    })?;
    if chosen.agents.is_empty()
        && options
            .subagent
            .as_ref()
            .map(|s| s.is_empty())
            .unwrap_or(true)
    {
        return Err(Diagnostic::new(
            "SKILLS_NO_TARGET_AGENTS",
            "No allowed agents to target.".to_string(),
        ));
    }
    let finalized = finalize_target_agents(
        &chosen,
        options.yes == Some(true),
        options.subagent.as_deref().unwrap_or(&[]),
        explicitly_selected,
    );
    let install_globally = finalized.install_globally;
    let target_agents = finalized.target_agents;
    let install_targets = finalized.install_targets;

    let write_lockfile = options
        .lockfile
        .or_else(|| {
            options
                .config
                .as_ref()
                .and_then(|c| crate::config::loader::get_raw_config_value(c, "lockfile"))
                .and_then(|v| v.as_bool())
        })
        .unwrap_or(true);
    {
        let names: Vec<String> = selected_skills.iter().map(|s| s.name.clone()).collect();
        let locked = if write_lockfile {
            pipeline::locked_skill_names(install_globally, Some(&cwd))?
        } else {
            Vec::new()
        };
        pipeline::check_install_names(&names, &locked)?;
    }

    let installing: Vec<(String, Option<String>)> = selected_skills
        .iter()
        .map(|s| (s.name.clone(), Some(s.name.clone())))
        .collect();
    let update_notice = start_update_notice(install_globally, &installing);
    let config_mode = options
        .config
        .as_ref()
        .and_then(|c| crate::config::loader::get_raw_config_value(c, "mode"))
        .and_then(|v| v.as_str().map(|s| s.to_string()));
    let (install_mode, locked_mode) = resolve_install_mode(
        &install_targets,
        install_globally,
        options.copy,
        options.symlink,
        options.yes == Some(true),
        config_mode.as_deref(),
    )?;

    let summary_items: Vec<SummaryItem> = selected_skills
        .iter()
        .map(|skill| {
            let mut extra = Vec::new();
            if is_pack {
                if let Some(pointer) = get_pack_skill_pointer(skill) {
                    extra.push(format!(
                        "  {} {}",
                        crate::ui::color::PC.dim("source:"),
                        pointer.repo
                    ));
                }
            }
            if skill.files.len() > 1 {
                extra.push(format!(
                    "  {} {}",
                    crate::ui::color::PC.dim("files:"),
                    skill.files.len()
                ));
            }
            SummaryItem {
                name: skill.name.clone(),
                plugin_name: None,
                extra,
            }
        })
        .collect();
    let plan = render_install_summary(
        &summary_items,
        &install_targets,
        install_mode,
        install_globally,
        &cwd,
        options.yes != Some(true),
        false,
    );

    confirm_proceed_with(
        options.yes,
        None,
        &format_confirm_proceed_message(&plan, false),
    )?;

    let should_update_gitignore = match options.gitignore {
        Some(value) => value,
        None => options
            .config
            .as_ref()
            .and_then(|c| crate::config::loader::get_raw_config_value(c, "gitignore"))
            .map(|v| v == serde_json::Value::String("always".to_string()))
            .unwrap_or(false),
    };
    let create_missing = |agent: AgentType| chosen.explicit || explicitly_selected.contains(&agent);

    if is_pack && renamed_from.is_none() {
        let installed_from_source = install_pack_pointer_skills(
            &selected_skills,
            &install_targets,
            install_globally,
            install_mode,
            &create_missing,
            &PackSourceOptions {
                write_lockfile,
                locked_mode: locked_mode.as_deref(),
                reject_symlinks: strict_install::config_is(
                    options.config.as_ref(),
                    "symlinks",
                    "reject",
                ),
            },
        );
        if should_update_gitignore && !install_globally && !installed_from_source.is_empty() {
            let mut written_paths: Vec<String> = Vec::new();
            for name in &installed_from_source {
                written_paths.push(
                    crate::agents::installer::get_canonical_path(
                        name,
                        &crate::agents::installer::InstallOptions {
                            global: false,
                            cwd: Some(cwd.clone()),
                            ..Default::default()
                        },
                    )
                    .to_string_lossy()
                    .into_owned(),
                );
                for target in &install_targets {
                    written_paths.push(
                        crate::agents::installer::get_install_path(
                            name,
                            target.agent,
                            &crate::agents::installer::InstallOptions {
                                global: false,
                                cwd: Some(cwd.clone()),
                                subagent: target.subagent.clone(),
                                ..Default::default()
                            },
                        )
                        .to_string_lossy()
                        .into_owned(),
                    );
                }
            }
            let _ = apply_add_gitignore(&cwd, &written_paths);
        }
        selected_skills.retain(|s| !installed_from_source.contains(&s.name));
        if selected_skills.is_empty() {
            print_done(update_notice);
            return Ok(WellKnownOutcome::Installed(target_agents));
        }
    }

    // Build source skills + registry.
    let mut wk_map: HashMap<String, WellKnownSkill> = HashMap::new();
    let mut source_skills: Vec<Skill> = Vec::new();
    for wk in selected_skills {
        let raw_content = wk
            .files
            .iter()
            .find(|(p, _)| p.eq_ignore_ascii_case("SKILL.md"))
            .map(|(_, c)| c.content.clone());
        source_skills.push(Skill {
            name: wk.name.clone(),
            description: wk.index_entry.description.clone(),
            path: String::new(),
            raw_content,
            renamed_from: renamed_from.clone(),
            ..Default::default()
        });
        wk_map.insert(wk.name.clone(), wk);
    }
    register_well_known_skills(&wk_map);
    let empty_resolved = ResolvedSkills {
        well_known_skills: wk_map,
        ..Default::default()
    };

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
            .filter(|agent| create_missing(*agent))
            .collect(),
    );
    out_line("Installing skills…");
    let results = install_to_targets(
        &empty_resolved,
        &source_skills,
        &InstallPlacement {
            global: install_globally,
            targets: install_targets,
            mode: install_mode,
            cwd: Some(cwd.clone()),
            create_missing_roots: Vec::new(),
        },
    );
    clear_placement_side_channels();
    let results = results?;
    let well_known_source = FetchedSource {
        parsed: crate::types::ParsedSource {
            url: url.to_string(),
            ..Default::default()
        },
        resolved: Some(empty_resolved),
        error: None,
    };
    out_line("Installation complete");
    out_line("");

    let successful: Vec<_> = results.iter().filter(|r| r.success).collect();
    let successful_names: HashSet<String> = successful.iter().map(|r| r.skill.clone()).collect();

    if !successful.is_empty() {
        if write_lockfile && install_globally {
            let installed_wk: Vec<InstalledSkill> = source_skills
                .iter()
                .filter(|s| successful_names.contains(&get_skill_display_name(s)))
                .map(|s| InstalledSkill {
                    skill: s.clone(),
                    hash: String::new(),
                    subagents: Vec::new(),
                })
                .collect();
            let handler = pipeline::create_lock_write_failure_handler(&get_skill_lock_path());
            let _ = pipeline::record_global_well_known_lock_ex(
                url,
                &installed_wk,
                locked_mode.as_deref(),
                Some(&handler),
            );
        } else if write_lockfile {
            let written_results: Vec<_> = successful
                .iter()
                .filter(|r| !r.skipped || r.canonical_path.is_some())
                .map(|r| (*r).clone())
                .collect();
            let installed = collect_installed(&source_skills, &written_results);
            let handler =
                pipeline::create_lock_write_failure_handler(&get_local_lock_path(Some(&cwd)));
            let _ = pipeline::record_project_lock_ex(
                &well_known_source,
                &installed,
                None,
                Some(&cwd),
                locked_mode.as_deref(),
                Some(&handler),
            );
        }
        if should_update_gitignore && !install_globally {
            let rows = result_rows(&results);
            let ok_rows: Vec<_> = rows.into_iter().filter(|r| r.success).collect();
            let _ = apply_results_gitignore(&cwd, &ok_rows);
        }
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
    let _ = strip_terminal_escapes;
    Ok(WellKnownOutcome::Installed(target_agents))
}
