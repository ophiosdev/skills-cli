//! Finds where installed copies of a skill live.

use crate::agents::definitions::{
    get_agent, get_agent_ids, get_own_canonical_agents, get_subagent_agents,
    supports_global_install,
};
use crate::agents::installer::{get_canonical_skills_dir, get_install_path, InstallOptions};
use crate::skills::pipeline::InstallPlacement;
use crate::skills::sanitize::sanitize_name;
use crate::skills::targets::{
    build_install_targets, default_install_mode, non_interactive_target_agents_filtered,
    skip_agents_without_global_dir, InstallTarget,
};
use crate::types::{agent_allowed, AgentType, AgentsCfg, InstallMode};
use crate::utils::paths::{is_within_root, try_realpath_sync};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub(super) const COMMIT_SHA_RE_LEN: usize = 40;

pub(super) fn is_commit_sha_str(value: &str) -> bool {
    value.len() == COMMIT_SHA_RE_LEN && value.chars().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn current_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
}

pub(super) fn is_path_occupied(target: &Path) -> bool {
    match std::fs::symlink_metadata(target) {
        Ok(_) => true,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Resolve the nearest existing parent before writing into a project.
pub(super) fn has_project_parent(target: &Path, project_root: &Path) -> bool {
    let mut parent = target.parent().map(|p| p.to_path_buf());
    loop {
        let Some(current) = parent else {
            return false;
        };
        if let Some(resolved) = try_realpath_sync(&current) {
            return is_within_root(project_root, &resolved);
        }
        // A dangling symlink must not be treated as an absent directory.
        if is_path_occupied(&current) {
            return false;
        }
        match current.parent() {
            Some(up) if up != current => parent = Some(up.to_path_buf()),
            _ => return false,
        }
    }
}

/// Return the resolved path of `target` when it exists and, in project scope,
/// both `target` and its parent stay strictly inside `project_root`.
pub(super) fn resolve_contained_path(
    target: &Path,
    project_root: Option<&Path>,
) -> Option<PathBuf> {
    let real_target = try_realpath_sync(target)?;
    let Some(project_root) = project_root else {
        return Some(real_target);
    };
    let parent = target.parent()?;
    let real_parent = try_realpath_sync(parent)?;
    let is_child = |p: &Path| p != project_root && is_within_root(project_root, p);
    if is_child(&real_parent) && is_child(&real_target) {
        Some(real_target)
    } else {
        None
    }
}

pub(super) fn find_skill_md_file_sync(dir: &Path) -> Option<PathBuf> {
    let exact = dir.join("SKILL.md");
    if exact.exists() {
        return Some(exact);
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.to_lowercase() == "skill.md")
        .collect();
    names.sort();
    names.first().map(|name| dir.join(name))
}

/// The real path of an existing copied skill directory: a non-symlink
/// directory containing a non-symlink `SKILL.md` file, contained inside
/// `project_root` when checking project scope.
pub(super) fn resolve_existing_copy(path: &Path, project_root: Option<&Path>) -> Option<PathBuf> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let real = resolve_contained_path(path, project_root)?;
    let skill_md = find_skill_md_file_sync(&real)?;
    let md_metadata = std::fs::symlink_metadata(&skill_md).ok()?;
    if md_metadata.is_file() {
        Some(real)
    } else {
        None
    }
}

pub(super) fn agent_supports_flat_skill(agent: AgentType) -> bool {
    get_agent(agent)
        .and_then(|c| c.supports_flat_markdown_skill)
        .unwrap_or(false)
}

pub(super) fn agent_owns_canonical(agent: AgentType) -> bool {
    get_agent(agent)
        .and_then(|c| c.owns_canonical_dir)
        .unwrap_or(false)
}

pub(super) fn has_own_canonical_skill(
    name: &str,
    agent: AgentType,
    subagent: Option<&str>,
    project_root: &Path,
) -> bool {
    let options = InstallOptions {
        global: false,
        cwd: None,
        subagent: subagent.map(str::to_string),
        ..Default::default()
    };
    let path = get_install_path(name, agent, &options);
    if resolve_existing_copy(&path, Some(project_root)).is_some() {
        return true;
    }
    if !agent_supports_flat_skill(agent) {
        return false;
    }
    let flat_path = PathBuf::from(format!("{}.md", path.display()));
    std::fs::symlink_metadata(&flat_path).is_ok_and(|m| m.is_file())
        && resolve_contained_path(&flat_path, Some(project_root)).is_some()
}

/// The shared (`.agents`) directory of `name`, regardless of detected agents.
pub(super) fn shared_canonical_path(name: &str, global: bool) -> PathBuf {
    get_canonical_skills_dir(global, None).join(sanitize_name(name))
}

/// Restoring a missing skill can replace both the canonical directory and agent copies.
pub(super) fn has_restore_conflict(name: &str, placement: &InstallPlacement) -> bool {
    let mut paths: HashSet<PathBuf> = HashSet::new();
    for target in &placement.targets {
        paths.insert(get_install_path(
            name,
            target.agent,
            &InstallOptions {
                global: placement.global,
                subagent: target.subagent.clone(),
                ..Default::default()
            },
        ));
        // An agent that owns its canonical directory installs straight into it.
        if placement.mode != InstallMode::Copy && !agent_owns_canonical(target.agent) {
            paths.insert(shared_canonical_path(name, placement.global));
        }
    }
    paths.iter().any(|path| match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    })
}

pub(super) fn has_canonical_install(name: &str, global: bool, project_root: Option<&Path>) -> bool {
    let canonical_path = shared_canonical_path(name, global);
    if !canonical_path.exists() {
        return false;
    }
    let Some(skill_md_path) = find_skill_md_file_sync(&canonical_path) else {
        return false;
    };
    if !skill_md_path.exists() {
        return false;
    }
    if global {
        return true;
    }
    let Some(project_root) = project_root else {
        return false;
    };
    resolve_contained_path(&canonical_path, Some(project_root)).is_some()
        && resolve_contained_path(&skill_md_path, Some(project_root)).is_some()
}

/// Agent folders that hold a real copy of `name` (deduplicated by real path).
pub(super) fn existing_copies(
    name: &str,
    global: bool,
    subagent_targets: Option<&[InstallTarget]>,
    project_root: Option<&Path>,
) -> Vec<InstallTarget> {
    if !global && project_root.is_none() {
        return Vec::new();
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut targets: Vec<InstallTarget> = Vec::new();
    for agent in get_agent_ids() {
        if agent_owns_canonical(agent) {
            continue;
        }
        if global && !supports_global_install(agent) {
            continue;
        }
        let real = resolve_existing_copy(
            &get_install_path(
                name,
                agent,
                &InstallOptions {
                    global,
                    ..Default::default()
                },
            ),
            project_root,
        );
        if let Some(real) = real {
            if seen.insert(real) {
                targets.push(InstallTarget {
                    agent,
                    subagent: None,
                });
            }
        }
    }
    if let Some(project_root) = project_root {
        for agent in get_own_canonical_agents() {
            let matching: Vec<InstallTarget> = subagent_targets
                .unwrap_or(&[])
                .iter()
                .filter(|t| t.agent == agent)
                .cloned()
                .collect();
            if !matching.is_empty() {
                let any_own = matching.iter().any(|t| {
                    has_own_canonical_skill(name, agent, t.subagent.as_deref(), project_root)
                });
                if !targets.is_empty() || any_own {
                    targets.extend(matching);
                }
            } else if has_own_canonical_skill(name, agent, None, project_root) {
                targets.push(InstallTarget {
                    agent,
                    subagent: None,
                });
            }
        }
    }
    targets
}

pub(super) fn install_mode_of_str(value: Option<&str>) -> Option<InstallMode> {
    match value {
        Some("copy") => Some(InstallMode::Copy),
        _ => None,
    }
}

/// Where an updated skill goes, keyed by its installed name (the lock key).
pub(super) struct PlacementResolver {
    pub(super) global: bool,
    pub(super) target_agents: Option<Vec<AgentType>>,
    pub(super) agents_config: Option<AgentsCfg>,
}

impl PlacementResolver {
    pub(super) fn new(global: bool, agents_config: Option<AgentsCfg>) -> Self {
        Self {
            global,
            target_agents: None,
            agents_config,
        }
    }

    pub(super) fn is_allowed(&self, agent: AgentType) -> bool {
        match &self.agents_config {
            Some(cfg) => agent_allowed(&agent, cfg),
            None => true,
        }
    }

    /// Keep in-place refresh targets within configured agent limits, except
    /// agents that cannot create missing roots or that already hold the skill.
    pub(super) fn refresh_targets(
        &self,
        targets: Vec<InstallTarget>,
        name: &str,
        project_root: Option<&Path>,
        has_subagents: bool,
    ) -> Vec<InstallTarget> {
        targets
            .into_iter()
            .filter(|t| {
                let create_missing = has_subagents && get_subagent_agents().contains(&t.agent);
                !create_missing
                    || self.is_allowed(t.agent)
                    || project_root.is_some_and(|root| {
                        has_own_canonical_skill(name, t.agent, t.subagent.as_deref(), root)
                    })
            })
            .collect()
    }

    pub(super) fn resolve(
        &mut self,
        name: Option<&str>,
        subagents: Option<&[String]>,
        install_mode: Option<InstallMode>,
    ) -> InstallPlacement {
        let global = self.global;
        let project_root = if global {
            None
        } else {
            try_realpath_sync(&current_cwd())
        };
        let has_subagents = !global && subagents.is_some_and(|s| !s.is_empty());
        let parsed_subagents: Vec<Option<String>> = if has_subagents {
            subagents
                .expect("subagents checked above")
                .iter()
                .map(|s| if s.is_empty() { None } else { Some(s.clone()) })
                .collect()
        } else {
            vec![None]
        };
        let to_targets = |agents: &[AgentType]| build_install_targets(agents, &parsed_subagents);
        let subagent_roots: Vec<AgentType> = if has_subagents {
            get_subagent_agents()
        } else {
            Vec::new()
        };
        // Refreshing an installed skill in place may also recreate the folder of
        // an agent that owns its canonical dir; a fresh placement may not.
        let refresh_roots: Vec<AgentType> = subagent_roots
            .iter()
            .copied()
            .chain(get_own_canonical_agents())
            .collect();

        let filter_project_targets =
            |targets: Vec<InstallTarget>, mode: InstallMode| -> Vec<InstallTarget> {
                if global {
                    return targets;
                }
                let Some(name) = name else {
                    return targets;
                };
                let Some(project_root) = project_root.as_deref() else {
                    return Vec::new();
                };
                if mode != InstallMode::Copy
                    && !has_project_parent(&shared_canonical_path(name, false), project_root)
                {
                    return Vec::new();
                }
                targets
                    .into_iter()
                    .filter(|t| {
                        has_project_parent(
                            &get_install_path(
                                name,
                                t.agent,
                                &InstallOptions {
                                    global: false,
                                    subagent: t.subagent.clone(),
                                    ..Default::default()
                                },
                            ),
                            project_root,
                        )
                    })
                    .collect()
            };

        if let Some(name) = name {
            if install_mode != Some(InstallMode::Copy)
                && has_canonical_install(name, global, project_root.as_deref())
            {
                let extra_own_agents: Vec<AgentType> = match project_root.as_deref() {
                    Some(root) => get_own_canonical_agents()
                        .into_iter()
                        .filter(|agent| {
                            (has_subagents && get_subagent_agents().contains(agent))
                                || has_own_canonical_skill(name, *agent, None, root)
                        })
                        .collect(),
                    None => Vec::new(),
                };
                let mut agent_list = vec![AgentType::Universal];
                agent_list.extend(extra_own_agents);
                // An `install --copy` override leaves the lock unchanged, but existing
                // copies must still be refreshed alongside the shared directory.
                let canonical = try_realpath_sync(&shared_canonical_path(name, global));
                let copies: Vec<InstallTarget> =
                    existing_copies(name, global, None, project_root.as_deref())
                        .into_iter()
                        .filter(|t| {
                            let path = get_install_path(
                                name,
                                t.agent,
                                &InstallOptions {
                                    global,
                                    ..Default::default()
                                },
                            );
                            !agent_owns_canonical(t.agent) && try_realpath_sync(&path) != canonical
                        })
                        .collect();
                let mode = if copies.is_empty() {
                    InstallMode::Symlink
                } else {
                    InstallMode::Copy
                };
                let mut targets = to_targets(&agent_list);
                targets.extend(copies);
                let targets = self.refresh_targets(
                    filter_project_targets(targets, mode),
                    name,
                    project_root.as_deref(),
                    has_subagents,
                );
                return InstallPlacement {
                    global,
                    targets,
                    mode,
                    cwd: None,
                    create_missing_roots: refresh_roots,
                };
            }
            let subagent_targets = if has_subagents {
                Some(filter_project_targets(
                    to_targets(&get_subagent_agents()),
                    InstallMode::Copy,
                ))
            } else {
                None
            };
            let targets = self.refresh_targets(
                existing_copies(
                    name,
                    global,
                    subagent_targets.as_deref(),
                    project_root.as_deref(),
                ),
                name,
                project_root.as_deref(),
                has_subagents,
            );
            if !targets.is_empty() {
                return InstallPlacement {
                    global,
                    targets,
                    mode: InstallMode::Copy,
                    cwd: None,
                    create_missing_roots: refresh_roots,
                };
            }
        }

        if self.target_agents.is_none() {
            let detected = non_interactive_target_agents_filtered(&current_cwd(), !global, &|a| {
                self.is_allowed(a)
            });
            self.target_agents = Some(skip_agents_without_global_dir(&detected, global, false));
        }
        let mut target_agents = self
            .target_agents
            .clone()
            .expect("target_agents populated above");
        if has_subagents {
            for agent in get_subagent_agents() {
                if self.is_allowed(agent) && !target_agents.contains(&agent) {
                    target_agents.push(agent);
                }
            }
        }
        let raw_targets = to_targets(&target_agents);
        let mode = install_mode.unwrap_or_else(|| default_install_mode(&raw_targets, global));
        let targets = filter_project_targets(raw_targets, mode);
        InstallPlacement {
            global,
            targets,
            mode,
            cwd: None,
            create_missing_roots: subagent_roots,
        }
    }
}
