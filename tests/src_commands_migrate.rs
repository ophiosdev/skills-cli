//! Port of upstream `src/commands/migrate.test.ts` (plus the remove-side
//! cleanup case). Plan/execute run in-process via the lib; CLI-level cases
//! spawn the binary.

mod common;

use common::*;
use skills::agents::definitions::get_migratable_legacy_skills_dirs;
use skills::agents::migration::{
    cleanup_legacy_skill_dirs, execute_migration_plan, plan_legacy_migration, MigrateAction,
    MigrateActionKind, MigrateSkipReason, MigrationPlan, PlanLegacyMigrationOptions,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn write_skill(base_dir: &Path, name: &str) -> PathBuf {
    write_skill_body(base_dir, name, &format!("# {name}\n"))
}

fn write_skill_body(base_dir: &Path, name: &str, body: &str) -> PathBuf {
    let dir = base_dir.join(name);
    write_file(
        &dir.join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {name} skill\n---\n\n{body}"),
    );
    dir
}

fn write_local_lock(project: &Path, names: &[&str]) {
    let mut skills = serde_json::Map::new();
    for name in names {
        skills.insert(
            (*name).to_string(),
            serde_json::json!({
                "source": "acme/skills",
                "sourceType": "github",
                "computedHash": "dummy",
            }),
        );
    }
    write_file(
        &project.join("skills-lock.json"),
        &serde_json::json!({ "version": 2, "skills": skills }).to_string(),
    );
}

fn plan_opts(project: &Path, all: bool) -> PlanLegacyMigrationOptions {
    PlanLegacyMigrationOptions {
        global: false,
        cwd: Some(project.to_path_buf()),
        all,
        ..Default::default()
    }
}

fn skipped_has(
    plan: &MigrationPlan,
    reason: MigrateSkipReason,
    skill: &str,
    from: &Path,
    to: Option<&Path>,
) -> bool {
    plan.skipped
        .iter()
        .any(|s| s.reason == reason && s.skill == skill && s.from == from && s.to.as_deref() == to)
}

#[cfg(unix)]
fn dir_symlink(target: &Path, link: &Path) {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(unix)]
#[test]
fn unlinks_redundant_canonical_symlinks_and_skips_external_dangling_and_escaping() {
    use std::os::unix::fs::MetadataExt;
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();

    let canonical = project.join(".agents/skills");
    let canonical_skill = write_skill(&canonical, "alpha");

    let windsurf_skills = project.join(".windsurf/skills");
    std::fs::create_dir_all(&windsurf_skills).unwrap();
    let redundant_link = windsurf_skills.join("alpha");
    dir_symlink(&canonical_skill, &redundant_link);

    let outside_skill = write_skill(&root.path().join("outside"), "ext-skill");
    let external_link = windsurf_skills.join("ext-skill");
    dir_symlink(&outside_skill, &external_link);
    let dangling_link = windsurf_skills.join("dangling-skill");
    dir_symlink(&canonical.join("does-not-exist"), &dangling_link);

    // Symlinked legacy `skills/` dir escaping the project: ignored completely.
    let escaped_legacy = root.path().join("escaped-legacy");
    let escaped_skill = write_skill(&escaped_legacy, "alpha");
    std::fs::create_dir_all(project.join(".roo")).unwrap();
    dir_symlink(&escaped_legacy, &project.join(".roo/skills"));

    // Symlinked parent `.junie` -> outside: ignored completely.
    let escaped_parent = root.path().join("escaped-parent");
    let escaped_parent_skill = write_skill(&escaped_parent.join("skills"), "alpha");
    dir_symlink(&escaped_parent, &project.join(".junie"));

    // Legacy dir pointing directly at `.agents/skills`: never touch canonical.
    std::fs::create_dir_all(project.join(".kiro")).unwrap();
    dir_symlink(&canonical, &project.join(".kiro/skills"));

    let plan = plan_legacy_migration(&plan_opts(&project, true)).unwrap();
    assert_eq!(plan.actions.len(), 1, "{plan:?}");
    let action = &plan.actions[0];
    assert_eq!(action.kind, MigrateActionKind::UnlinkSymlink);
    assert_eq!(action.skill, "alpha");
    assert_eq!(action.from, redundant_link);
    assert_eq!(action.to, canonical_skill);
    let md = std::fs::symlink_metadata(&redundant_link).unwrap();
    assert_eq!(
        action.source_identity,
        Some(skills::agents::migration::SourceIdentity {
            dev: md.dev(),
            ino: md.ino()
        })
    );
    assert!(skipped_has(
        &plan,
        MigrateSkipReason::ExternalSymlink,
        "ext-skill",
        &external_link,
        None
    ));
    assert!(skipped_has(
        &plan,
        MigrateSkipReason::ExternalSymlink,
        "dangling-skill",
        &dangling_link,
        None
    ));

    let result = execute_migration_plan(&plan);
    assert!(result.failed.is_empty(), "{result:?}");
    assert_eq!(result.applied.len(), 1);
    assert!(std::fs::symlink_metadata(&redundant_link).is_err());
    assert!(canonical_skill.join("SKILL.md").exists());
    assert!(std::fs::symlink_metadata(&external_link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(std::fs::symlink_metadata(&dangling_link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(outside_skill.join("SKILL.md").exists());
    assert!(escaped_skill.join("SKILL.md").exists());
    assert!(escaped_parent_skill.join("SKILL.md").exists());
}

#[test]
fn copies_missing_locked_skills_and_skips_duplicates_conflicts_and_category_dirs() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();

    let canonical = project.join(".agents/skills");
    let windsurf = project.join(".windsurf/skills");
    let roo = project.join(".roo/skills");
    let augment = project.join(".augment/skills");

    let copy_src = write_skill_body(&roo, "copy-me", "# v1\n");
    let second_copy = write_skill_body(&windsurf, "copy-me", "# v1\n");

    let same_canonical = write_skill_body(&canonical, "same-skill", "# identical\n");
    let same_legacy = write_skill_body(&windsurf, "same-skill", "# identical\n");

    let diff_canonical = write_skill_body(&canonical, "diff-skill", "# canonical version\n");
    let diff_legacy = write_skill_body(&windsurf, "diff-skill", "# edited legacy version\n");
    let extra_file_legacy = write_skill_body(&augment, "same-skill", "# identical\n");
    write_file(&extra_file_legacy.join(".notes"), "user notes\n");

    let category_dir = project.join(".hermes/skills/research");
    write_skill(&category_dir, "arxiv");

    write_local_lock(
        &project,
        &["copy-me", "same-skill", "diff-skill", "research"],
    );

    let plan = plan_legacy_migration(&plan_opts(&project, false)).unwrap();
    assert_eq!(plan.actions.len(), 1, "{plan:?}");
    let action = &plan.actions[0];
    assert_eq!(action.kind, MigrateActionKind::Copy);
    assert_eq!(action.skill, "copy-me");
    assert_eq!(action.from, copy_src);
    assert_eq!(action.to, canonical.join("copy-me"));

    assert!(skipped_has(
        &plan,
        MigrateSkipReason::Duplicate,
        "copy-me",
        &second_copy,
        Some(&canonical.join("copy-me"))
    ));
    assert!(skipped_has(
        &plan,
        MigrateSkipReason::Duplicate,
        "same-skill",
        &same_legacy,
        Some(&same_canonical)
    ));
    assert!(skipped_has(
        &plan,
        MigrateSkipReason::Conflict,
        "same-skill",
        &extra_file_legacy,
        Some(&same_canonical)
    ));
    assert!(skipped_has(
        &plan,
        MigrateSkipReason::Conflict,
        "diff-skill",
        &diff_legacy,
        Some(&diff_canonical)
    ));
    assert!(skipped_has(
        &plan,
        MigrateSkipReason::CategoryDir,
        "research",
        &category_dir,
        None
    ));

    let result = execute_migration_plan(&plan);
    assert!(result.failed.is_empty(), "{result:?}");
    assert_eq!(result.applied.len(), 1);
    assert!(std::fs::read_to_string(canonical.join("copy-me/SKILL.md"))
        .unwrap()
        .contains("# v1"));
    assert!(copy_src.join("SKILL.md").exists());
    assert!(second_copy.join("SKILL.md").exists());
    assert!(same_legacy.join("SKILL.md").exists());
    assert_eq!(
        std::fs::read_to_string(extra_file_legacy.join(".notes")).unwrap(),
        "user notes\n"
    );
    assert!(std::fs::read_to_string(diff_canonical.join("SKILL.md"))
        .unwrap()
        .contains("canonical version"));
    assert!(std::fs::read_to_string(diff_legacy.join("SKILL.md"))
        .unwrap()
        .contains("edited legacy version"));
    assert!(category_dir.join("arxiv/SKILL.md").exists());
}

#[test]
fn untracked_left_by_default_and_copied_with_all_flag_dry_run_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let legacy = project.join(".augment/skills");
    let untracked = write_skill_body(&legacy, "handwritten", "# mine\n");

    let default_plan = plan_legacy_migration(&plan_opts(&project, false)).unwrap();
    assert!(default_plan.actions.is_empty(), "{default_plan:?}");
    assert_eq!(default_plan.skipped.len(), 1, "{default_plan:?}");
    assert!(skipped_has(
        &default_plan,
        MigrateSkipReason::Untracked,
        "handwritten",
        &untracked,
        None
    ));

    let env = env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
    ]);

    let dry = run_cli(
        &["migrate", "--all", "--dry-run", "--json"],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_ok(&dry);
    let payload: serde_json::Value =
        serde_json::from_str(&dry.stdout).unwrap_or_else(|e| panic!("json: {e}\n{}", dry.stdout));
    assert_eq!(payload["dryRun"], true);
    assert_eq!(payload["actions"].as_array().unwrap().len(), 1);
    assert_eq!(payload["actions"][0]["kind"], "copy");
    assert_eq!(payload["applied"].as_array().unwrap().len(), 0);
    assert!(untracked.join("SKILL.md").exists());
    assert!(!project.join(".agents/skills/handwritten").exists());

    let applied = run_cli(
        &["migrate", "--all", "-y", "--json"],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_ok(&applied);
    let payload: serde_json::Value = serde_json::from_str(&applied.stdout)
        .unwrap_or_else(|e| panic!("json: {e}\n{}", applied.stdout));
    assert_eq!(payload["applied"].as_array().unwrap().len(), 1);
    assert_eq!(payload["applied"][0]["kind"], "copy");
    assert!(untracked.join("SKILL.md").exists());
    assert!(project.join(".agents/skills/handwritten/SKILL.md").exists());
}

#[test]
fn migratable_legacy_dirs_exclude_active_agent_dirs() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&project).unwrap();

    let saved: Vec<(&str, Option<std::ffi::OsString>)> = ["HOME", "USERPROFILE", "XDG_CONFIG_HOME"]
        .iter()
        .map(|k| (*k, std::env::var_os(k)))
        .collect();
    std::env::set_var("HOME", &home);
    std::env::set_var("USERPROFILE", &home);
    std::env::remove_var("XDG_CONFIG_HOME");

    let global = get_migratable_legacy_skills_dirs(true, Some(&project));
    let contains = |dirs: &[PathBuf], p: &Path| dirs.iter().any(|d| d == p);
    // Antigravity IDE still uses ~/.gemini/config/skills: never migrated.
    assert!(!contains(&global, &home.join(".gemini/config/skills")));
    assert!(!contains(&global, &home.join(".claude/skills")));
    assert!(!contains(&global, &home.join(".agents/skills")));
    assert!(!contains(&global, &home.join(".snowflake/cortex/skills")));
    assert!(contains(&global, &home.join(".cursor/skills")));
    assert!(contains(&global, &home.join(".codeium/windsurf/skills")));
    assert!(contains(&global, &home.join(".forge/skills")));
    assert!(contains(&global, &home.join(".factory/skills")));

    let project_dirs = get_migratable_legacy_skills_dirs(false, Some(&project));
    assert!(!contains(&project_dirs, &project.join(".agents/skills")));
    assert!(!contains(&project_dirs, &project.join(".claude/skills")));
    assert!(!contains(&project_dirs, &project.join(".forge/skills")));
    assert!(!contains(&project_dirs, &project.join("skills")));
    assert!(contains(&project_dirs, &project.join(".windsurf/skills")));
    assert!(contains(&project_dirs, &project.join(".augment/skills")));
    assert!(contains(&project_dirs, &project.join(".hermes/skills")));

    for (key, value) in saved {
        match value {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
}

#[cfg(unix)]
#[test]
fn remove_unlinks_redundant_canonical_symlink_and_leaves_legacy_copies() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let canonical = project.join(".agents/skills");
    let canonical_alpha = write_skill_body(&canonical, "alpha", "# v1\n");
    let windsurf_skills = project.join(".windsurf/skills");
    std::fs::create_dir_all(&windsurf_skills).unwrap();
    let legacy_link = windsurf_skills.join("alpha");
    dir_symlink(&canonical_alpha, &legacy_link);
    let legacy_copy = write_skill_body(&project.join(".roo/skills"), "alpha", "# v1\n");
    let unrelated = write_skill_body(&project.join(".roo/skills"), "keep-me", "# custom\n");
    write_local_lock(&project, &["alpha"]);

    let env = env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
    ]);
    let result = run_cli(
        &["remove", "alpha", "-y"],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_ok(&result);
    assert!(!canonical_alpha.exists());
    assert!(std::fs::symlink_metadata(&legacy_link).is_err());
    assert!(legacy_copy.join("SKILL.md").exists());
    assert!(unrelated.join("SKILL.md").exists());

    // Direct helper no-op check.
    let empty = cleanup_legacy_skill_dirs(&[], false, Some(&project)).unwrap();
    assert!(empty.applied.is_empty());
}

#[cfg(unix)]
#[test]
fn blocks_canonical_destination_symlink_attacks() {
    for variant in ["skills-dir", "agents-dir"] {
        let root = tempfile::tempdir().unwrap();
        let sub = root.path().join(format!("proj-{variant}"));
        let outside = root.path().join(format!("outside-{variant}"));
        std::fs::create_dir_all(outside.join(".keep")).unwrap();

        let legacy_skill = write_skill_body(&sub.join(".windsurf/skills"), "evil", "# payload\n");
        write_local_lock(&sub, &["evil"]);

        if variant == "skills-dir" {
            std::fs::create_dir_all(sub.join(".agents")).unwrap();
            dir_symlink(&outside, &sub.join(".agents/skills"));
        } else {
            dir_symlink(&outside, &sub.join(".agents"));
        }

        let plan = plan_legacy_migration(&plan_opts(&sub, true)).unwrap();
        assert!(plan.actions.is_empty(), "{variant}: {plan:?}");
        assert_eq!(plan.skipped.len(), 1, "{variant}: {plan:?}");
        assert!(skipped_has(
            &plan,
            MigrateSkipReason::UnsafeDestination,
            "",
            &sub.join(".agents/skills"),
            None
        ));

        let crafted = execute_migration_plan(&MigrationPlan {
            scope: "project",
            boundary_root: sub.clone(),
            canonical_dir: sub.join(".agents/skills"),
            actions: vec![MigrateAction {
                kind: MigrateActionKind::Copy,
                skill: "evil".to_string(),
                from: legacy_skill.clone(),
                to: sub.join(".agents/skills/evil"),
                source_identity: None,
            }],
            skipped: Vec::new(),
        });
        assert!(crafted.applied.is_empty(), "{variant}: {crafted:?}");
        assert_eq!(crafted.failed.len(), 1, "{variant}: {crafted:?}");
        assert!(!outside.join("evil").exists());
        assert!(!outside.join("skills/evil").exists());
        assert!(legacy_skill.join("SKILL.md").exists());
    }
}

#[cfg(unix)]
#[test]
fn blocks_post_plan_legacy_parent_symlink_swaps() {
    #[derive(Clone, Copy)]
    enum SwapKind {
        Copy,
        Unlink,
    }
    for kind in [SwapKind::Copy, SwapKind::Unlink] {
        let label = match kind {
            SwapKind::Copy => "copy",
            SwapKind::Unlink => "unlink-symlink",
        };
        let root = tempfile::tempdir().unwrap();
        let sub = root.path().join(format!("toctou-{label}"));
        let outside = root.path().join(format!("toctou-outside-{label}"));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let canonical = sub.join(".agents/skills");
        let legacy_parent = sub.join(".windsurf/skills");
        std::fs::create_dir_all(&legacy_parent).unwrap();

        match kind {
            SwapKind::Copy => {
                write_skill_body(&legacy_parent, "victim", "# v1\n");
                write_local_lock(&sub, &["victim"]);
            }
            SwapKind::Unlink => {
                let canonical_skill = write_skill_body(&canonical, "victim", "# v1\n");
                dir_symlink(&canonical_skill, &legacy_parent.join("victim"));
            }
        }

        let plan = plan_legacy_migration(&plan_opts(&sub, false)).unwrap();
        assert_eq!(plan.actions.len(), 1, "{label}: {plan:?}");
        let now_unlink = matches!(kind, SwapKind::Unlink);
        assert_eq!(
            plan.actions[0].kind == MigrateActionKind::UnlinkSymlink,
            now_unlink,
            "{label}: {plan:?}"
        );

        // Attacker swaps `.windsurf/skills` for a symlink to `outside`.
        std::fs::remove_dir_all(&legacy_parent).unwrap();
        let outside_victim_link: Option<PathBuf> = match kind {
            SwapKind::Unlink => {
                let target = write_skill_body(
                    &root.path().join(format!("toctou-target-{label}")),
                    "real",
                    "# keep\n",
                );
                let link = outside.join("victim");
                dir_symlink(&target, &link);
                Some(link)
            }
            SwapKind::Copy => {
                write_skill_body(&outside, "victim", "# precious outside data\n");
                None
            }
        };
        dir_symlink(&outside, &legacy_parent);

        let result = execute_migration_plan(&plan);
        assert!(result.applied.is_empty(), "{label}: {result:?}");
        assert_eq!(result.failed.len(), 1, "{label}: {result:?}");
        match kind {
            SwapKind::Unlink => {
                assert!(
                    std::fs::symlink_metadata(outside_victim_link.as_ref().unwrap())
                        .unwrap()
                        .file_type()
                        .is_symlink()
                );
            }
            SwapKind::Copy => {
                assert!(std::fs::read_to_string(outside.join("victim/SKILL.md"))
                    .unwrap()
                    .contains("precious outside data"));
                assert!(!canonical.join("victim").exists());
            }
        }
    }
}
