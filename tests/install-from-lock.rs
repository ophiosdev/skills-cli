mod common;
use common::*;
use skills::lock::local::{compute_legacy_skill_folder_hash, compute_skill_folder_hash};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

fn write_skill(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    write_file(
        &dir.join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {name}\n---\n# {name}\n"),
    );
}

/// entries: (skill name, source, computedHash)
fn write_lock(dir: &Path, entries: &[(&str, &str, &str)]) {
    let inner: Vec<String> = entries
        .iter()
        .map(|(name, source, hash)| {
            format!("{name:?}:{{\"source\":{source:?},\"sourceType\":\"local\",\"computedHash\":{hash:?}}}")
        })
        .collect();
    write_file(
        &dir.join("skills-lock.json"),
        &format!("{{\"version\":2,\"skills\":{{{}}}}}", inner.join(",")),
    );
}

fn write_v1_lock(dir: &Path, computed_hash: &str) {
    write_file(
        &dir.join("skills-lock.json"),
        &format!(
            "{{\"version\":1,\"skills\":{{\"alpha\":{{\"source\":\"./src-a\",\"sourceType\":\"local\",\"computedHash\":{computed_hash:?}}}}}}}"
        ),
    );
}

fn read_lock_raw(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("skills-lock.json")).unwrap()
}

fn read_lock(dir: &Path) -> serde_json::Value {
    serde_json::from_str(&read_lock_raw(dir)).unwrap()
}

/// Lock pointing at `./src-a/alpha` with its real content hash.
fn write_matching_lock(dir: &Path) -> String {
    write_skill(&dir.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    let hash = compute_skill_folder_hash(&dir.join(format!("src-a{MAIN_SEPARATOR}alpha"))).unwrap();
    write_lock(dir, &[("alpha", "./src-a", &hash)]);
    read_lock_raw(dir)
}

fn installed(dir: &Path, name: &str) -> bool {
    dir.join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(name)
        .join("SKILL.md")
        .exists()
}

fn installed_content(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(
        dir.join(format!(".agents{MAIN_SEPARATOR}skills"))
            .join(name)
            .join("SKILL.md"),
    )
    .unwrap()
}

fn run_install(dir: &Path, extra: &[&str]) -> CliResult {
    let mut args: Vec<&str> = vec!["install"];
    args.extend_from_slice(extra);
    run_cli(&args, Some(dir), None, None, None)
}

fn run_install_env(
    dir: &Path,
    extra: &[&str],
    env: &std::collections::HashMap<String, String>,
) -> CliResult {
    let mut args: Vec<&str> = vec!["install"];
    args.extend_from_slice(extra);
    run_cli(&args, Some(dir), Some(env), None, None)
}

fn setup_matching_installed(dir: &Path) {
    write_matching_lock(dir);
    assert_eq!(run_install(dir, &[]).exit_code, 0);
}

#[test]
fn upgrades_a_v1_lock_in_place_keeping_installed_skills_that_match_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_skill(
        &d.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )),
        "alpha",
    );
    let legacy = compute_legacy_skill_folder_hash(&d.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap();
    write_v1_lock(d, &legacy);

    let result = run_install(d, &[]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "1 skill already installed");
    let lock = read_lock(d);
    assert_eq!(lock["version"], 2);
    assert_eq!(
        lock["skills"]["alpha"]["computedHash"].as_str().unwrap(),
        compute_skill_folder_hash(&d.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )))
        .unwrap()
    );
}

#[test]
fn restores_an_installed_skill_that_no_longer_matches_its_v1_hash() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_file(
        &d.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "edited",
    );
    write_v1_lock(d, "v1");

    let result = run_install(d, &[]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(installed_content(d, "alpha").contains("name: alpha"));
}

#[test]
fn restores_every_source_in_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_skill(&d.join(format!("src-b{MAIN_SEPARATOR}beta")), "beta");
    write_lock(d, &[("alpha", "./src-a", "x"), ("beta", "./src-b", "x")]);

    let result = run_install(d, &[]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(installed(d, "alpha"));
    assert!(installed(d, "beta"));
    let lock = read_lock(d);
    assert!(is_hex64(
        lock["skills"]["alpha"]["computedHash"].as_str().unwrap()
    ));
}

#[test]
fn prints_the_plan_and_writes_nothing_with_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_lock(d, &[("alpha", "./src-a", "x")]);
    let before = read_lock_raw(d);

    let result = run_install(d, &["--dry-run"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(!installed(d, "alpha"));
    assert_eq!(read_lock_raw(d), before);
    assert_stdout_contains(&result, "Would restore 1 skill");
    assert_stdout_contains(&result, "alpha");
}

#[test]
fn keeps_restoring_after_a_source_fails_leaving_its_lock_entry_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-b{MAIN_SEPARATOR}beta")), "beta");
    write_lock(d, &[("alpha", "./missing", "x"), ("beta", "./src-b", "x")]);
    let before_alpha = read_lock(d)["skills"]["alpha"].clone();

    let result = run_install(d, &[]);

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("Failed to restore alpha from") && result.stdout.contains("missing"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("Restored 1 skill; failed to restore 1 skill"),
        "stdout={}",
        result.stdout
    );
    assert!(installed(d, "beta"));
    assert_eq!(read_lock(d)["skills"]["alpha"], before_alpha);
}

#[test]
fn fails_an_entry_whose_skill_is_no_longer_in_its_source() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_lock(d, &[("alpha", "./src-a", "x"), ("renamed", "./src-a", "x")]);
    let before_renamed = read_lock(d)["skills"]["renamed"].clone();

    let result = run_install(d, &[]);

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("renamed not found in") && result.stdout.contains("src-a"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("failed to restore 1 skill from skills-lock.json: renamed"),
        "stdout={}",
        result.stdout
    );
    assert!(installed(d, "alpha"));
    assert_eq!(read_lock(d)["skills"]["renamed"], before_renamed);
}

#[test]
fn already_installed_are_left_as_they_are_when_they_match_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    setup_matching_installed(d);

    let result = run_install(d, &[]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "1 skill already installed");
}

#[test]
fn already_installed_are_restored_when_their_files_differ_from_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    setup_matching_installed(d);
    write_file(
        &d.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "edited",
    );

    let result = run_install(d, &[]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result
            .stdout
            .contains("alpha does not match skills-lock.json"),
        "stdout={}",
        result.stdout
    );
    assert!(installed_content(d, "alpha").contains("name: alpha"));
}

#[test]
fn already_installed_are_only_reported_as_modified_with_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    setup_matching_installed(d);
    write_file(
        &d.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "edited",
    );

    let result = run_install(d, &["--dry-run"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "would restore the locked version");
    assert_eq!(installed_content(d, "alpha"), "edited");
}

#[test]
fn already_installed_are_restored_when_the_folder_has_no_skill_md() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    setup_matching_installed(d);
    std::fs::remove_file(d.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .unwrap();

    assert_eq!(run_install(d, &[]).exit_code, 0);
    assert!(installed_content(d, "alpha").contains("name: alpha"));
}

#[test]
fn already_installed_are_reinstalled_with_force() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    setup_matching_installed(d);

    let result = run_install(d, &["--force"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_not_contains(&result, "already installed");
    assert!(installed_content(d, "alpha").contains("name: alpha"));
}

// -- agent links -----------------------------------------------------------

fn link_path(dir: &Path, agent_dir: &str) -> PathBuf {
    dir.join(agent_dir)
        .join(format!("skills{MAIN_SEPARATOR}alpha"))
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.is_dir() && !m.file_type().is_symlink())
        .unwrap_or(false)
}

fn agent_setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().to_path_buf();
    let home = project.join("home");
    std::fs::create_dir_all(&home).unwrap();
    write_skill(
        &project.join(format!("src-a{MAIN_SEPARATOR}alpha")),
        "alpha",
    );
    write_lock(&project, &[("alpha", "./src-a", "x")]);
    (root, project, home)
}

fn restore(project: &Path, home: &Path, extra: &[&str]) -> CliResult {
    run_install_env(project, extra, &env_of(&[("HOME", home.to_str().unwrap())]))
}

fn write_last_selected_agents(home: &Path, agent_list: &[&str]) {
    let list: Vec<String> = agent_list.iter().map(|a| format!("{a:?}")).collect();
    write_file(
        &home.join(format!(
            ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
        )),
        &format!(
            "{{\"version\":3,\"skills\":{{}},\"lastSelectedAgents\":[{}]}}",
            list.join(",")
        ),
    );
}

#[test]
fn agent_links_fill_only_agents_skills_when_no_agent_is_selected_or_detected() {
    let (_root, project, home) = agent_setup();

    let result = restore(&project, &home, &[]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(installed(&project, "alpha"));
    assert!(!project.join(".claude").exists());
}

#[test]
fn agent_links_go_to_the_agents_detected_on_the_machine() {
    let (_root, project, home) = agent_setup();
    std::fs::create_dir_all(home.join(".claude")).unwrap();

    assert_eq!(restore(&project, &home, &[]).exit_code, 0);
    assert!(is_symlink(&link_path(&project, ".claude")));
}

#[test]
fn agent_links_prefer_the_agents_last_selected_with_skills_add() {
    let (_root, project, home) = agent_setup();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    write_last_selected_agents(&home, &["windsurf", "not-an-agent"]);

    assert_eq!(restore(&project, &home, &[]).exit_code, 0);
    assert!(is_symlink(&link_path(&project, ".windsurf")));
    assert!(!project.join(".claude").exists());
}

#[test]
fn agent_links_prefer_agent_flag_over_everything_else() {
    let (_root, project, home) = agent_setup();
    write_last_selected_agents(&home, &["windsurf"]);

    assert_eq!(
        restore(&project, &home, &["--agent", "claude-code"]).exit_code,
        0
    );
    assert!(is_symlink(&link_path(&project, ".claude")));
    assert!(!project.join(".windsurf").exists());
    assert!(installed(&project, "alpha"));
}

#[test]
fn agent_links_reject_an_unknown_agent() {
    let (_root, project, home) = agent_setup();

    let result = restore(&project, &home, &["--agent", "not-an-agent"]);

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "Invalid agents: not-an-agent");
    assert!(!installed(&project, "alpha"));
}

#[test]
fn agent_links_are_copies_when_the_lock_entry_was_installed_with_copy() {
    let (_root, project, home) = agent_setup();
    let mut lock = read_lock(&project);
    lock["skills"]["alpha"]["installMode"] = serde_json::Value::String("copy".into());
    write_file(
        &project.join("skills-lock.json"),
        &serde_json::to_string(&lock).unwrap(),
    );

    assert_eq!(
        restore(&project, &home, &["--agent", "claude-code"]).exit_code,
        0
    );
    assert!(is_real_dir(&link_path(&project, ".claude")));
    assert!(is_real_dir(&link_path(&project, ".agents")));
    let after = read_lock(&project);
    assert_eq!(after["skills"]["alpha"]["installMode"], "copy");
}

#[test]
fn agent_links_are_added_to_skills_that_are_already_installed() {
    let (_root, project, home) = agent_setup();
    assert_eq!(restore(&project, &home, &[]).exit_code, 0);

    let result = restore(&project, &home, &["--agent", "claude-code"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "1 skill already installed");
    assert!(is_symlink(&link_path(&project, ".claude")));
}

#[test]
fn agent_links_are_only_planned_with_dry_run() {
    let (_root, project, home) = agent_setup();

    let result = restore(&project, &home, &["--agent", "claude-code", "--dry-run"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "Would link to Claude Code");
    assert!(!project.join(".claude").exists());
}

// -- --frozen-lockfile -----------------------------------------------------

#[test]
fn frozen_restores_skills_that_match_the_lock_without_touching_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let before = write_matching_lock(d);

    let result = run_install(d, &["--frozen-lockfile"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(installed(d, "alpha"));
    assert_eq!(read_lock_raw(d), before);
}

#[test]
fn frozen_fails_without_installing_when_a_skill_differs_from_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_lock(d, &[("alpha", "./src-a", "x")]);
    let before = read_lock_raw(d);

    let result = run_install(d, &["--frozen-lockfile"]);

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "skills-lock.json is not up to date");
    assert_stdout_contains(&result, "alpha has changed");
    assert!(!installed(d, "alpha"));
    assert_eq!(read_lock_raw(d), before);
}

#[test]
fn frozen_fails_for_an_entry_migrated_from_a_v1_lock_without_its_skill_installed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_v1_lock(d, "v1");
    let before = read_lock_raw(d);

    let result = run_install(d, &["--frozen-lockfile"]);

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "alpha has no content hash");
    assert!(!installed(d, "alpha"));
    assert_eq!(read_lock_raw(d), before);
}

#[test]
fn frozen_restores_over_an_installed_skill_that_differs_from_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_matching_lock(d);
    assert_eq!(run_install(d, &[]).exit_code, 0);
    let before = read_lock_raw(d);
    write_file(
        &d.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "edited",
    );

    let result = run_install(d, &["--frozen-lockfile"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(installed_content(d, "alpha").contains("name: alpha"));
    assert_eq!(read_lock_raw(d), before);
}

#[test]
fn frozen_fails_when_the_lock_is_absent() {
    let dir = tempfile::tempdir().unwrap();

    let result = run_install(dir.path(), &["--frozen-lockfile"]);

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "skills-lock.json is absent");
}

#[test]
fn frozen_is_the_default_in_ci_and_no_frozen_lockfile_turns_it_off() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write_skill(&d.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_lock(d, &[("alpha", "./src-a", "x")]);
    let ci = env_of(&[("CI", "true")]);

    let frozen = run_install_env(d, &[], &ci);
    assert_eq!(
        frozen.exit_code, 1,
        "stdout={} stderr={}",
        frozen.stdout, frozen.stderr
    );
    assert!(!installed(d, "alpha"));

    let thawed = run_install_env(d, &["--no-frozen-lockfile"], &ci);
    assert_eq!(
        thawed.exit_code, 0,
        "stdout={} stderr={}",
        thawed.stdout, thawed.stderr
    );
    assert!(installed(d, "alpha"));
    let lock = read_lock(d);
    assert!(is_hex64(
        lock["skills"]["alpha"]["computedHash"].as_str().unwrap()
    ));
}

#[test]
fn restores_each_skill_to_its_locked_eve_targets_on_reinstall_and_relink() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    write_skill(&dir.join(format!("src-a{MAIN_SEPARATOR}alpha")), "alpha");
    write_skill(&dir.join(format!("src-a{MAIN_SEPARATOR}beta")), "beta");
    let hash_a =
        compute_skill_folder_hash(&dir.join(format!("src-a{MAIN_SEPARATOR}alpha"))).unwrap();
    let hash_b =
        compute_skill_folder_hash(&dir.join(format!("src-a{MAIN_SEPARATOR}beta"))).unwrap();
    write_file(
        &dir.join("skills-lock.json"),
        &format!(
            "{{\"version\":2,\"skills\":{{\"alpha\":{{\"source\":\"./src-a\",\"sourceType\":\"local\",\"computedHash\":{hash_a:?},\"subagents\":[\"implementer\"]}},\"beta\":{{\"source\":\"./src-a\",\"sourceType\":\"local\",\"computedHash\":{hash_b:?},\"subagents\":[\"\",\"reviewer\"]}}}}}}"
        ),
    );

    let first = run_install(dir, &["--force", "-a", "claude-code"]);
    assert_eq!(first.exit_code, 0, "{} {}", first.stdout, first.stderr);
    assert!(!dir.join("agent").exists());

    for args in [["--force"], ["--frozen-lockfile"]] {
        let _ = std::fs::remove_dir_all(dir.join("agent"));
        let result = run_install(dir, &["-a", "eve", args[0]]);
        assert_eq!(
            result.exit_code, 0,
            "{args:?}: {} {}",
            result.stdout, result.stderr
        );
        let has = |p: &str| dir.join("agent").join(p).join("SKILL.md").exists();
        assert!(!has("skills/alpha"), "{args:?}");
        assert!(has("subagents/implementer/skills/alpha"), "{args:?}");
        assert!(has("skills/beta"), "{args:?}");
        assert!(has("subagents/reviewer/skills/beta"), "{args:?}");
        let lock = read_lock(dir);
        assert_eq!(
            lock["skills"]["alpha"]["subagents"],
            serde_json::json!(["implementer"])
        );
        assert_eq!(
            lock["skills"]["beta"]["subagents"],
            serde_json::json!(["", "reviewer"])
        );
    }
}
