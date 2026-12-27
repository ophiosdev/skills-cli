//! Port of `src/commands/migrate`: copy legacy agent skills into
//! `.agents/skills` and unlink redundant canonical symlinks in legacy dirs.
//! Legacy directories are never deleted; copies are non-destructive.

use crate::agents::definitions::{
    default_home_dir, get_migratable_legacy_skills_dirs, resolve_path,
};
use crate::agents::installer::{find_category_dir_skills, get_canonical_skills_dir, is_path_safe};
use crate::commands::args::{bool_spec, value_bool, verify_cli_args, ParseCliArgsOptions};
use crate::diagnostics::{format_error, Result};
use crate::lock::global::read_skill_lock;
use crate::lock::local::read_local_lock;
use crate::skills::discovery::find_skill_md_file;
use crate::skills::sanitize::{sanitize_metadata, sanitize_name};
use crate::types::SkillsConfig;
use crate::ui::color::{color_enabled, BOLD, CYAN, DIM, RESET, YELLOW};
use crate::ui::format::shorten_path;
use crate::ui::prompts::{clack_cancel, prompt_confirm};
use crate::utils::ci::is_ci;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MigrateOptions {
    pub global: bool,
    pub dry_run: bool,
    pub yes: bool,
    pub all: bool,
    pub json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateActionKind {
    Copy,
    UnlinkSymlink,
}

impl MigrateActionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MigrateActionKind::Copy => "copy",
            MigrateActionKind::UnlinkSymlink => "unlink-symlink",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateSkipReason {
    ExternalSymlink,
    CategoryDir,
    Untracked,
    Duplicate,
    Conflict,
    UnsafeDestination,
}

impl MigrateSkipReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            MigrateSkipReason::ExternalSymlink => "external-symlink",
            MigrateSkipReason::CategoryDir => "category-dir",
            MigrateSkipReason::Untracked => "untracked",
            MigrateSkipReason::Duplicate => "duplicate",
            MigrateSkipReason::Conflict => "conflict",
            MigrateSkipReason::UnsafeDestination => "unsafe-destination",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceIdentity {
    pub dev: u64,
    pub ino: u64,
}

fn source_identity(md: &std::fs::Metadata) -> SourceIdentity {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        SourceIdentity {
            dev: md.dev(),
            ino: md.ino(),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        SourceIdentity { dev: 0, ino: 0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MigrateAction {
    pub kind: MigrateActionKind,
    pub skill: String,
    pub from: PathBuf,
    pub to: PathBuf,
    pub source_identity: Option<SourceIdentity>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MigrateSkipped {
    pub reason: MigrateSkipReason,
    pub skill: String,
    pub from: PathBuf,
    pub to: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MigrateFailure {
    pub action: MigrateAction,
    pub error: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MigrationPlan {
    pub scope: &'static str,
    pub boundary_root: PathBuf,
    pub canonical_dir: PathBuf,
    pub actions: Vec<MigrateAction>,
    pub skipped: Vec<MigrateSkipped>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MigrationResult {
    pub applied: Vec<MigrateAction>,
    pub skipped: Vec<MigrateSkipped>,
    pub failed: Vec<MigrateFailure>,
}

#[derive(Debug, Default)]
pub struct PlanLegacyMigrationOptions {
    pub global: bool,
    pub cwd: Option<PathBuf>,
    pub all: bool,
    pub skill_names: Option<Vec<String>>,
    pub locked_names: Option<HashSet<String>>,
    pub symlinks_only: bool,
}

pub(crate) fn migrate_specs() -> Vec<crate::commands::args::OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("dry-run", None),
        bool_spec("yes", Some("y")),
        bool_spec("all", None),
        bool_spec("json", None),
    ]
}

pub fn parse_migrate_options(args: &[String]) -> Result<MigrateOptions> {
    let specs = migrate_specs();
    let parsed = verify_cli_args(args, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;
    Ok(MigrateOptions {
        global: value_bool(values, "global"),
        dry_run: value_bool(values, "dry-run"),
        yes: value_bool(values, "yes"),
        all: value_bool(values, "all"),
        json: value_bool(values, "json"),
    })
}

fn read_locked_skill_names(
    is_global: bool,
    cwd: &Path,
    warn_on_invalid: bool,
) -> Result<HashSet<String>> {
    let result = if is_global {
        read_skill_lock().map(|lock| lock.skills.keys().cloned().collect())
    } else {
        read_local_lock(Some(cwd), false).map(|lock| lock.skills.keys().cloned().collect())
    };
    match result {
        Ok(names) => Ok(names),
        Err(error) => {
            if error.code != "SKILLS_INVALID_LOCAL_LOCK"
                && error.code != "SKILLS_INVALID_GLOBAL_LOCK"
            {
                return Err(error);
            }
            if warn_on_invalid {
                eprintln!("{}", yellow(&format!("Warning: {}", format_error(&error))));
            }
            Ok(HashSet::new())
        }
    }
}

fn expand_folder_names(names: &HashSet<String>) -> HashSet<String> {
    let mut expanded = HashSet::new();
    for name in names {
        expanded.insert(name.clone());
        expanded.insert(sanitize_name(name));
    }
    expanded
}

pub enum DestinationValidation {
    Ok {
        real_boundary: PathBuf,
        real_canonical_dir: Option<PathBuf>,
    },
    Err(String),
}

pub enum AncestorValidation {
    Ok {
        real_boundary: PathBuf,
        real_target: PathBuf,
    },
    Err(String),
}

fn rel_segments(base: &Path, target: &Path) -> Vec<String> {
    match target.strip_prefix(base) {
        Ok(rel) => rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Every existing segment from `boundary_root` to `canonical_dir` must be a real
/// non-symlink directory resolving inside the boundary.
pub fn validate_canonical_destination(
    canonical_dir: &Path,
    boundary_root: &Path,
) -> DestinationValidation {
    let resolved_boundary = resolve_path(boundary_root);
    let resolved_canonical = resolve_path(canonical_dir);

    if !is_path_safe(&resolved_boundary, &resolved_canonical) {
        return DestinationValidation::Err(
            "canonical destination is outside the boundary root".to_string(),
        );
    }
    let Ok(real_boundary) = std::fs::canonicalize(&resolved_boundary) else {
        return DestinationValidation::Err("boundary root does not exist".to_string());
    };

    let mut current = resolved_boundary.clone();
    let mut nearest_existing = resolved_boundary.clone();
    for segment in rel_segments(&resolved_boundary, &resolved_canonical) {
        current = current.join(&segment);
        let Ok(stat) = std::fs::symlink_metadata(&current) else {
            break;
        };
        if stat.file_type().is_symlink() || !stat.is_dir() {
            return DestinationValidation::Err(format!(
                "canonical path segment is a symlink or non-directory: {}",
                current.display()
            ));
        }
        nearest_existing = current.clone();
    }

    let Ok(real_ancestor) = std::fs::canonicalize(&nearest_existing) else {
        return DestinationValidation::Err(
            "canonical destination resolves outside the boundary root".to_string(),
        );
    };
    if !is_path_safe(&real_boundary, &real_ancestor) {
        return DestinationValidation::Err(
            "canonical destination resolves outside the boundary root".to_string(),
        );
    }
    DestinationValidation::Ok {
        real_boundary,
        real_canonical_dir: (nearest_existing == resolved_canonical).then_some(real_ancestor),
    }
}

/// Every directory segment from `boundary_root` down to `target_dir` must be a
/// real non-symlink directory resolving inside the boundary (when required).
pub fn validate_no_symlink_ancestors(
    target_dir: &Path,
    boundary_root: &Path,
    require_inside_boundary: bool,
) -> AncestorValidation {
    let resolved_boundary = resolve_path(boundary_root);
    let resolved_target = resolve_path(target_dir);

    let Ok(real_boundary) = std::fs::canonicalize(&resolved_boundary) else {
        return AncestorValidation::Err("boundary root does not exist".to_string());
    };

    if !is_path_safe(&resolved_boundary, &resolved_target) {
        if require_inside_boundary {
            return AncestorValidation::Err(format!(
                "source path is outside boundary root: {}",
                resolved_target.display()
            ));
        }
        // Global env-configured dirs may sit outside homedir; still require the
        // target and its parent to be real non-symlink directories.
        for candidate in [
            resolved_target.parent().map(|p| p.to_path_buf()),
            Some(resolved_target.clone()),
        ]
        .into_iter()
        .flatten()
        {
            match std::fs::symlink_metadata(&candidate) {
                Ok(stat) if !stat.file_type().is_symlink() && stat.is_dir() => {}
                _ => {
                    return AncestorValidation::Err(format!(
                        "source ancestor is a symlink or non-directory: {}",
                        candidate.display()
                    ))
                }
            }
        }
        return match std::fs::canonicalize(&resolved_target) {
            Ok(real_target) => AncestorValidation::Ok {
                real_boundary,
                real_target,
            },
            Err(_) => AncestorValidation::Err(format!(
                "source directory does not exist: {}",
                resolved_target.display()
            )),
        };
    }

    let mut current = resolved_boundary.clone();
    for segment in rel_segments(&resolved_boundary, &resolved_target) {
        current = current.join(&segment);
        match std::fs::symlink_metadata(&current) {
            Ok(stat) if !stat.file_type().is_symlink() && stat.is_dir() => {}
            _ => {
                return AncestorValidation::Err(format!(
                    "source ancestor is a symlink or non-directory: {}",
                    current.display()
                ))
            }
        }
    }

    let Ok(real_target) = std::fs::canonicalize(&resolved_target) else {
        return AncestorValidation::Err(format!(
            "source path resolves outside boundary root: {}",
            resolved_target.display()
        ));
    };
    if !is_path_safe(&real_boundary, &real_target) {
        return AncestorValidation::Err(format!(
            "source path resolves outside boundary root: {}",
            resolved_target.display()
        ));
    }
    if require_inside_boundary && real_target == real_boundary {
        return AncestorValidation::Err(
            "source directory cannot be the boundary root itself".to_string(),
        );
    }
    AncestorValidation::Ok {
        real_boundary,
        real_target,
    }
}

/// Strict byte-for-byte recursive equality (zero exclusions). False on any
/// mismatch, special file, or I/O error.
pub fn directories_match_exact(dir_a: &Path, dir_b: &Path) -> bool {
    let (Ok(stat_a), Ok(stat_b)) = (
        std::fs::symlink_metadata(dir_a),
        std::fs::symlink_metadata(dir_b),
    ) else {
        return false;
    };
    if stat_a.file_type().is_symlink()
        || stat_b.file_type().is_symlink()
        || !stat_a.is_dir()
        || !stat_b.is_dir()
    {
        return false;
    }
    let read_sorted = |dir: &Path| -> Option<Vec<(String, PathBuf)>> {
        let mut entries: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Some(entries)
    };
    let (Some(entries_a), Some(entries_b)) = (read_sorted(dir_a), read_sorted(dir_b)) else {
        return false;
    };
    if entries_a.len() != entries_b.len() {
        return false;
    }
    for ((name_a, path_a), (name_b, path_b)) in entries_a.iter().zip(&entries_b) {
        if name_a != name_b {
            return false;
        }
        let (Ok(child_a), Ok(child_b)) = (
            std::fs::symlink_metadata(path_a),
            std::fs::symlink_metadata(path_b),
        ) else {
            return false;
        };
        if child_a.file_type().is_symlink() || child_b.file_type().is_symlink() {
            if child_a.file_type().is_symlink() != child_b.file_type().is_symlink() {
                return false;
            }
            let (Ok(target_a), Ok(target_b)) =
                (std::fs::read_link(path_a), std::fs::read_link(path_b))
            else {
                return false;
            };
            if target_a != target_b {
                return false;
            }
            continue;
        }
        if child_a.is_dir() || child_b.is_dir() {
            if !(child_a.is_dir() && child_b.is_dir()) || !directories_match_exact(path_a, path_b) {
                return false;
            }
            continue;
        }
        if child_a.is_file() && child_b.is_file() {
            if child_a.len() != child_b.len() {
                return false;
            }
            let (Ok(bytes_a), Ok(bytes_b)) = (std::fs::read(path_a), std::fs::read(path_b)) else {
                return false;
            };
            if bytes_a != bytes_b {
                return false;
            }
            continue;
        }
        return false;
    }
    true
}

/// Build a safe, non-destructive migration plan. Never mutates the filesystem.
pub fn plan_legacy_migration(options: &PlanLegacyMigrationOptions) -> Result<MigrationPlan> {
    let cwd = options
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let is_global = options.global;
    let boundary_root = if is_global {
        default_home_dir()
    } else {
        cwd.clone()
    };
    let canonical_dir = get_canonical_skills_dir(is_global, Some(&cwd));
    let scope = if is_global { "global" } else { "project" };

    let mut actions: Vec<MigrateAction> = Vec::new();
    let mut skipped: Vec<MigrateSkipped> = Vec::new();

    let (real_boundary, real_canonical_dir) =
        match validate_canonical_destination(&canonical_dir, &boundary_root) {
            DestinationValidation::Ok {
                real_boundary,
                real_canonical_dir,
            } => (Some(real_boundary), real_canonical_dir),
            DestinationValidation::Err(_) => {
                skipped.push(MigrateSkipped {
                    reason: MigrateSkipReason::UnsafeDestination,
                    skill: String::new(),
                    from: canonical_dir.clone(),
                    to: None,
                });
                return Ok(MigrationPlan {
                    scope,
                    boundary_root,
                    canonical_dir,
                    actions,
                    skipped,
                });
            }
        };

    let locked_folder_names: HashSet<String> = if options.symlinks_only {
        HashSet::new()
    } else {
        let names = match &options.locked_names {
            Some(names) => names.clone(),
            None => read_locked_skill_names(is_global, &cwd, false)?,
        };
        expand_folder_names(&names)
    };
    let target_folder_names: Option<HashSet<String>> = options
        .skill_names
        .as_ref()
        .map(|names| expand_folder_names(&names.iter().cloned().collect()));

    let mut planned_copies: HashMap<String, PathBuf> = HashMap::new();
    let legacy_dirs = get_migratable_legacy_skills_dirs(is_global, Some(&cwd));

    for legacy_dir in &legacy_dirs {
        let (ancestor_real_boundary, ancestor_real_target) =
            match validate_no_symlink_ancestors(legacy_dir, &boundary_root, !is_global) {
                AncestorValidation::Ok {
                    real_boundary,
                    real_target,
                } => (real_boundary, real_target),
                AncestorValidation::Err(_) => continue,
            };
        let _ = ancestor_real_boundary;
        if let Some(real_canonical) = &real_canonical_dir {
            if &ancestor_real_target == real_canonical {
                continue;
            }
        }

        let mut entries: Vec<(String, PathBuf)> = match std::fs::read_dir(legacy_dir) {
            Ok(rd) => rd
                .flatten()
                .map(|entry| {
                    (
                        entry.file_name().to_string_lossy().into_owned(),
                        entry.path(),
                    )
                })
                .collect(),
            Err(_) => continue,
        };
        entries.sort_by(|a, b| a.0.cmp(&b.0));

        for (name, entry_path) in entries {
            if let Some(targets) = &target_folder_names {
                if !targets.contains(&name) {
                    continue;
                }
            }
            if !is_path_safe(legacy_dir, &entry_path) {
                continue;
            }
            let Ok(entry_stat) = std::fs::symlink_metadata(&entry_path) else {
                continue;
            };
            let identity = source_identity(&entry_stat);
            let canonical_target = canonical_dir.join(&name);

            if entry_stat.file_type().is_symlink() {
                let real_canonical_target = std::fs::canonicalize(&canonical_target).ok();
                let real_entry_target = std::fs::canonicalize(&entry_path).ok();
                if real_canonical_target.is_some() && real_entry_target == real_canonical_target {
                    actions.push(MigrateAction {
                        kind: MigrateActionKind::UnlinkSymlink,
                        skill: name,
                        from: entry_path,
                        to: canonical_target,
                        source_identity: Some(identity),
                    });
                } else {
                    skipped.push(MigrateSkipped {
                        reason: MigrateSkipReason::ExternalSymlink,
                        skill: name,
                        from: entry_path,
                        to: None,
                    });
                }
                continue;
            }

            if options.symlinks_only {
                continue;
            }
            if !entry_stat.is_dir() {
                continue;
            }
            let Ok(real_entry_path) = std::fs::canonicalize(&entry_path) else {
                continue;
            };
            if !is_global {
                if let Some(real_cwd) = &real_boundary {
                    if !is_path_safe(real_cwd, &real_entry_path) {
                        continue;
                    }
                }
            }

            if !find_category_dir_skills(&entry_path).is_empty() {
                skipped.push(MigrateSkipped {
                    reason: MigrateSkipReason::CategoryDir,
                    skill: name,
                    from: entry_path,
                    to: None,
                });
                continue;
            }

            let Some(skill_md_path) = find_skill_md_file(&entry_path) else {
                continue;
            };
            let Ok(skill_md_stat) = std::fs::symlink_metadata(&skill_md_path) else {
                continue;
            };
            if !skill_md_stat.is_file() || skill_md_stat.file_type().is_symlink() {
                continue;
            }
            let Ok(real_skill_md) = std::fs::canonicalize(&skill_md_path) else {
                continue;
            };
            if !is_path_safe(&real_entry_path, &real_skill_md) {
                continue;
            }

            if !locked_folder_names.contains(&name) && !options.all {
                skipped.push(MigrateSkipped {
                    reason: MigrateSkipReason::Untracked,
                    skill: name,
                    from: entry_path,
                    to: None,
                });
                continue;
            }

            match std::fs::symlink_metadata(&canonical_target) {
                Err(_) => {
                    if let Some(first_source) = planned_copies.get(&name) {
                        skipped.push(MigrateSkipped {
                            reason: if directories_match_exact(&entry_path, first_source) {
                                MigrateSkipReason::Duplicate
                            } else {
                                MigrateSkipReason::Conflict
                            },
                            skill: name,
                            from: entry_path,
                            to: Some(canonical_target),
                        });
                    } else {
                        planned_copies.insert(name.clone(), entry_path.clone());
                        actions.push(MigrateAction {
                            kind: MigrateActionKind::Copy,
                            skill: name,
                            from: entry_path,
                            to: canonical_target,
                            source_identity: Some(identity),
                        });
                    }
                }
                Ok(canonical_stat) => {
                    let reason =
                        if canonical_stat.is_dir() && !canonical_stat.file_type().is_symlink() {
                            if directories_match_exact(&entry_path, &canonical_target) {
                                MigrateSkipReason::Duplicate
                            } else {
                                MigrateSkipReason::Conflict
                            }
                        } else {
                            MigrateSkipReason::Conflict
                        };
                    skipped.push(MigrateSkipped {
                        reason,
                        skill: name,
                        from: entry_path,
                        to: Some(canonical_target),
                    });
                }
            }
        }
    }

    Ok(MigrationPlan {
        scope,
        boundary_root,
        canonical_dir,
        actions,
        skipped,
    })
}

fn symlink_verbatim(target: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, dst)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{symlink_dir, symlink_file};
        let resolved = if target.is_absolute() {
            target.to_path_buf()
        } else {
            dst.parent()
                .map(|p| p.join(target))
                .unwrap_or_else(|| target.to_path_buf())
        };
        if std::fs::metadata(&resolved)
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            symlink_dir(target, dst)
        } else {
            symlink_file(target, dst)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, dst);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "symlinks unsupported on this platform",
        ))
    }
}

fn copy_dir_verbatim(src: &Path, dst: &Path) -> std::result::Result<(), String> {
    std::fs::create_dir(dst).map_err(|e| e.to_string())?;
    let rd = std::fs::read_dir(src).map_err(|e| e.to_string())?;
    for entry in rd {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let md = std::fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
        if md.file_type().is_symlink() {
            let target = std::fs::read_link(&from).map_err(|e| e.to_string())?;
            symlink_verbatim(&target, &to).map_err(|e| e.to_string())?;
        } else if md.is_dir() {
            copy_dir_verbatim(&from, &to)?;
        } else if md.is_file() {
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
        } else {
            return Err(format!("unsupported special file: {}", from.display()));
        }
    }
    Ok(())
}

pub fn execute_migration_plan(plan: &MigrationPlan) -> MigrationResult {
    let mut result = MigrationResult {
        applied: Vec::new(),
        skipped: plan.skipped.clone(),
        failed: Vec::new(),
    };
    let require_inside_boundary = plan.scope == "project";

    if let DestinationValidation::Err(reason) =
        validate_canonical_destination(&plan.canonical_dir, &plan.boundary_root)
    {
        for action in &plan.actions {
            result.failed.push(MigrateFailure {
                action: action.clone(),
                error: reason.clone(),
            });
        }
        return result;
    }

    let mut canonical_dir_ready = false;
    for action in &plan.actions {
        let outcome: std::result::Result<(), String> = (|| {
            let recheck_dest =
                match validate_canonical_destination(&plan.canonical_dir, &plan.boundary_root) {
                    DestinationValidation::Ok {
                        real_boundary,
                        real_canonical_dir,
                    } => (real_boundary, real_canonical_dir),
                    DestinationValidation::Err(reason) => return Err(reason),
                };
            let source_parent = action
                .from
                .parent()
                .ok_or_else(|| "migration source has no parent directory".to_string())?
                .to_path_buf();
            let (source_real_boundary, source_real_target) = match validate_no_symlink_ancestors(
                &source_parent,
                &plan.boundary_root,
                require_inside_boundary,
            ) {
                AncestorValidation::Ok {
                    real_boundary,
                    real_target,
                } => (real_boundary, real_target),
                AncestorValidation::Err(reason) => return Err(reason),
            };
            if let Some(real_canonical) = &recheck_dest.1 {
                if &source_real_target == real_canonical {
                    return Err(
                        "migration source parent resolves to the canonical directory".to_string(),
                    );
                }
            }

            let source_stat = std::fs::symlink_metadata(&action.from).map_err(|e| e.to_string())?;
            if let Some(identity) = action.source_identity {
                let current = source_identity(&source_stat);
                if current.dev != identity.dev || current.ino != identity.ino {
                    return Err("migration source identity changed after planning".to_string());
                }
            }

            match action.kind {
                MigrateActionKind::Copy => {
                    if source_stat.file_type().is_symlink() || !source_stat.is_dir() {
                        return Err("migration source is no longer a real directory".to_string());
                    }
                    let real_from =
                        std::fs::canonicalize(&action.from).map_err(|e| e.to_string())?;
                    if require_inside_boundary && !is_path_safe(&source_real_boundary, &real_from) {
                        return Err(
                            "migration source resolves outside the boundary root".to_string()
                        );
                    }
                    if let Some(real_canonical) = &recheck_dest.1 {
                        if &real_from == real_canonical {
                            return Err(
                                "migration source resolves to the canonical directory".to_string()
                            );
                        }
                    }
                    if !is_path_safe(&plan.canonical_dir, &action.to)
                        || action.to == plan.canonical_dir
                    {
                        return Err(
                            "canonical target escapes canonical skills directory".to_string()
                        );
                    }
                    if !canonical_dir_ready {
                        std::fs::create_dir_all(&plan.canonical_dir).map_err(|e| e.to_string())?;
                        canonical_dir_ready = true;
                    }
                    let dest_parent = action
                        .to
                        .parent()
                        .ok_or_else(|| "canonical target has no parent".to_string())?;
                    let real_dest_parent =
                        std::fs::canonicalize(dest_parent).map_err(|e| e.to_string())?;
                    if !is_path_safe(&recheck_dest.0, &real_dest_parent) {
                        return Err(
                            "canonical destination parent resolves outside the boundary root"
                                .to_string(),
                        );
                    }
                    if std::fs::symlink_metadata(&action.to).is_ok() {
                        return Err("canonical target already exists".to_string());
                    }
                    copy_dir_verbatim(&action.from, &action.to)?;
                }
                MigrateActionKind::UnlinkSymlink => {
                    if !source_stat.file_type().is_symlink() {
                        return Err("migration symlink source is no longer a symlink".to_string());
                    }
                    if !is_path_safe(&plan.canonical_dir, &action.to)
                        || action.to == plan.canonical_dir
                    {
                        return Err(
                            "canonical target escapes canonical skills directory".to_string()
                        );
                    }
                    let invalid = "symlink no longer points to the canonical skill".to_string();
                    let Ok(real_canonical_dir) = std::fs::canonicalize(&plan.canonical_dir) else {
                        return Err(invalid);
                    };
                    let Ok(real_canonical_target) = std::fs::canonicalize(&action.to) else {
                        return Err(invalid);
                    };
                    let Ok(real_entry_target) = std::fs::canonicalize(&action.from) else {
                        return Err(invalid);
                    };
                    if !is_path_safe(&real_canonical_dir, &real_canonical_target)
                        || real_entry_target != real_canonical_target
                    {
                        return Err(invalid);
                    }
                    std::fs::remove_file(&action.from).map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        })();

        match outcome {
            Ok(()) => result.applied.push(action.clone()),
            Err(error) => result.failed.push(MigrateFailure {
                action: action.clone(),
                error,
            }),
        }
    }
    result
}

/// Unlink redundant canonical symlinks in legacy dirs for specific skill names.
pub fn cleanup_legacy_skill_dirs(
    skill_names: &[String],
    global: bool,
    cwd: Option<&Path>,
) -> Result<MigrationResult> {
    if skill_names.is_empty() {
        return Ok(MigrationResult::default());
    }
    let plan = plan_legacy_migration(&PlanLegacyMigrationOptions {
        global,
        cwd: cwd.map(|p| p.to_path_buf()),
        skill_names: Some(skill_names.to_vec()),
        symlinks_only: true,
        ..Default::default()
    })?;
    if plan.actions.is_empty() {
        return Ok(MigrationResult {
            applied: Vec::new(),
            skipped: plan.skipped,
            failed: Vec::new(),
        });
    }
    Ok(execute_migration_plan(&plan))
}

fn dim(value: &str) -> String {
    if color_enabled() {
        format!("{DIM}{value}{RESET}")
    } else {
        value.to_string()
    }
}

fn cyan(value: &str) -> String {
    if color_enabled() {
        format!("{CYAN}{value}{RESET}")
    } else {
        value.to_string()
    }
}

fn yellow(value: &str) -> String {
    if color_enabled() {
        format!("{YELLOW}{value}{RESET}")
    } else {
        value.to_string()
    }
}

fn format_action_line(action: &MigrateAction, cwd: &Path) -> String {
    let from = sanitize_metadata(&shorten_path(&action.from, cwd));
    let to = sanitize_metadata(&shorten_path(&action.to, cwd));
    match action.kind {
        MigrateActionKind::Copy => {
            format!("  {}   {} {} {}", cyan("copy"), from, dim("→"), to)
        }
        MigrateActionKind::UnlinkSymlink => {
            format!(
                "  {} {} {}",
                dim("unlink"),
                from,
                dim("(redundant canonical symlink)")
            )
        }
    }
}

fn json_action(action: &MigrateAction) -> serde_json::Value {
    serde_json::json!({
        "kind": action.kind.as_str(),
        "skill": action.skill,
        "from": action.from.to_string_lossy(),
        "to": action.to.to_string_lossy(),
    })
}

fn json_skipped(skipped: &MigrateSkipped) -> serde_json::Value {
    let mut object = serde_json::json!({
        "reason": skipped.reason.as_str(),
        "skill": skipped.skill,
        "from": skipped.from.to_string_lossy(),
    });
    if let Some(to) = &skipped.to {
        object["to"] = serde_json::Value::String(to.to_string_lossy().into_owned());
    }
    object
}

pub fn run_migrate(args: &[String], config: Option<&SkillsConfig>) -> Result<i32> {
    let options = parse_migrate_options(args)?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let config_global = config
        .and_then(|c| c.extra.get("scope"))
        .and_then(|v| v.as_str())
        .map(|s| s == "global")
        .unwrap_or(false);
    let is_global = options.global || config_global;

    let locked_names = read_locked_skill_names(is_global, &cwd, !options.json)?;
    let plan = plan_legacy_migration(&PlanLegacyMigrationOptions {
        global: is_global,
        cwd: Some(cwd.clone()),
        all: options.all,
        locked_names: Some(locked_names),
        ..Default::default()
    })?;

    if options.json {
        let result = if options.dry_run {
            MigrationResult {
                applied: Vec::new(),
                skipped: plan.skipped.clone(),
                failed: Vec::new(),
            }
        } else {
            execute_migration_plan(&plan)
        };
        let payload = serde_json::json!({
            "scope": plan.scope,
            "dryRun": options.dry_run,
            "canonicalDir": plan.canonical_dir.to_string_lossy(),
            "actions": plan.actions.iter().map(json_action).collect::<Vec<_>>(),
            "applied": result.applied.iter().map(json_action).collect::<Vec<_>>(),
            "skipped": result.skipped.iter().map(json_skipped).collect::<Vec<_>>(),
            "failed": result.failed.iter().map(|f| serde_json::json!({
                "action": json_action(&f.action),
                "error": f.error,
            })).collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    let by_reason = |reason: MigrateSkipReason| -> Vec<&MigrateSkipped> {
        plan.skipped.iter().filter(|s| s.reason == reason).collect()
    };
    let unsafe_dest = by_reason(MigrateSkipReason::UnsafeDestination);
    let duplicates = by_reason(MigrateSkipReason::Duplicate);
    let conflicts = by_reason(MigrateSkipReason::Conflict);
    let untracked = by_reason(MigrateSkipReason::Untracked);
    let external_symlinks = by_reason(MigrateSkipReason::ExternalSymlink);
    let category_dirs = by_reason(MigrateSkipReason::CategoryDir);

    let scope_label = if is_global { "global" } else { "project" };
    let target_label = shorten_path(&plan.canonical_dir, &cwd);

    if !unsafe_dest.is_empty() {
        eprintln!(
            "{}",
            yellow(&format!(
                "Skipped migration: {} contains a symlink or resolves outside the {} directory.",
                sanitize_metadata(&target_label),
                scope_label
            ))
        );
        return Ok(1);
    }

    let print_duplicates = |duplicates: &[&MigrateSkipped]| {
        if !duplicates.is_empty() {
            println!();
            println!(
                "{}",
                dim(&format!(
                    "{} legacy copy(ies) already match {} (left in place; safe to remove manually):",
                    duplicates.len(),
                    target_label
                ))
            );
            for item in duplicates {
                println!(
                    "  {} {}",
                    dim("•"),
                    sanitize_metadata(&shorten_path(&item.from, &cwd))
                );
            }
        }
    };
    let print_conflicts = |conflicts: &[&MigrateSkipped], detail: String| {
        if !conflicts.is_empty() {
            println!();
            println!(
                "{}",
                yellow(&format!(
                    "Skipped {} conflict(s) ({}):",
                    conflicts.len(),
                    detail
                ))
            );
            for item in conflicts {
                println!(
                    "  {} {}",
                    dim("•"),
                    sanitize_metadata(&shorten_path(&item.from, &cwd))
                );
            }
        }
    };

    if plan.actions.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "No {scope_label} legacy skills to migrate into {target_label}."
            ))
        );
        print_duplicates(&duplicates);
        print_conflicts(
            &conflicts,
            format!("different content already exists in {target_label}"),
        );
        if !untracked.is_empty() {
            println!();
            println!(
                "{}",
                dim(&format!(
                    "{} untracked legacy skill(s) left untouched. Pass --all to include them.",
                    untracked.len()
                ))
            );
        }
        return Ok(0);
    }

    println!();
    if color_enabled() {
        println!(
            "{BOLD}Planned {scope_label} migration to {CYAN}{target_label}{RESET}{BOLD}:{RESET}"
        );
    } else {
        println!("Planned {scope_label} migration to {target_label}:");
    }
    println!();
    for action in &plan.actions {
        println!("{}", format_action_line(action, &cwd));
    }
    print_duplicates(&duplicates);
    print_conflicts(&conflicts, "canonical differs".to_string());
    if !external_symlinks.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "Skipped {} symlink(s) not pointing to {}.",
                external_symlinks.len(),
                target_label
            ))
        );
    }
    if !category_dirs.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "Skipped {} category directory(ies) containing nested skills.",
                category_dirs.len()
            ))
        );
    }
    if !untracked.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "Skipped {} untracked skill(s) (pass --all to include them).",
                untracked.len()
            ))
        );
    }

    println!();
    if options.dry_run {
        println!("{}", dim("Dry run complete. No files were changed."));
        return Ok(0);
    }

    if !options.yes && !is_ci() {
        let confirmed = prompt_confirm(
            &format!("Apply {} migration action(s)?", plan.actions.len()),
            true,
        );
        if confirmed != Some(true) {
            clack_cancel("Migration cancelled");
            return Ok(0);
        }
    }

    let result = execute_migration_plan(&plan);
    if !result.applied.is_empty() {
        println!(
            "{} Migrated {} legacy skill entry(ies) into {}",
            crate::ui::color::PC.green("✓"),
            result.applied.len(),
            target_label
        );
        if result
            .applied
            .iter()
            .any(|a| a.kind == MigrateActionKind::Copy)
        {
            println!(
                "{}",
                dim("Original legacy folders were kept in place and can be removed manually once verified.")
            );
        }
    }
    if !result.failed.is_empty() {
        for failure in &result.failed {
            eprintln!(
                "  {} Failed {}: {}",
                yellow("✗"),
                sanitize_metadata(&shorten_path(&failure.action.from, &cwd)),
                sanitize_metadata(&failure.error)
            );
        }
        return Ok(1);
    }
    Ok(0)
}
