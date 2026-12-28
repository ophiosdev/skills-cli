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
    write_last_selected_agents(&home, &["aider-desk", "not-an-agent"]);

    assert_eq!(restore(&project, &home, &[]).exit_code, 0);
    assert!(is_symlink(&link_path(&project, ".aider-desk")));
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

// --- upstream #2544: repository grouping + locked skillPath discovery ---

fn git_cmd(dir: &Path, home: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn make_git_repo(home: &Path, dir: &Path, files: &[(&str, &str)]) -> String {
    std::fs::create_dir_all(dir).unwrap();
    git_cmd(dir, home, &["init", "-q", "-b", "main"]);
    for (path, content) in files {
        let file = dir.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&file, content).unwrap();
    }
    git_cmd(dir, home, &["add", "."]);
    git_cmd(dir, home, &["commit", "-q", "-m", "init"]);
    git_cmd(dir, home, &["rev-parse", "HEAD"])
}

fn skill_content(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n# {name}\n")
}

fn instead_env(
    home: &Path,
    api_url: &str,
    mappings: &[(&str, &str)],
) -> std::collections::HashMap<String, String> {
    let mut env = env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("SKILLS_GITHUB_API_URL", api_url),
    ]);
    env.insert("GIT_CONFIG_COUNT".to_string(), mappings.len().to_string());
    for (i, (base, prefix)) in mappings.iter().enumerate() {
        env.insert(
            format!("GIT_CONFIG_KEY_{i}"),
            format!("url.{base}.insteadOf"),
        );
        env.insert(format!("GIT_CONFIG_VALUE_{i}"), prefix.to_string());
    }
    env
}

#[test]
fn grouped_restore_clones_once_skips_broken_and_preserves_via_and_commit() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    let repo = root.path().join("mono-repo");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let commit = make_git_repo(
        &home,
        &repo,
        &[
            ("skills/alpha/SKILL.md", &skill_content("alpha", "alpha")),
            ("skills/beta/SKILL.md", &skill_content("beta", "beta")),
            (
                "skills/broken/SKILL.md",
                "---\nname: broken\ndescription: Pass: everything\n---\n",
            ),
        ],
    );
    write_file(
        &project.join("skills-lock.json"),
        &serde_json::json!({
            "version": 2,
            "skills": {
                "alpha": {
                    "source": "acme/skills",
                    "sourceType": "github",
                    "commit": commit,
                    "skillPath": "skills/alpha/SKILL.md",
                    "via": "pkg-a",
                    "computedHash": "stale",
                },
                "beta": {
                    "source": "acme/skills",
                    "sourceType": "github",
                    "commit": commit,
                    "skillPath": "skills/beta/SKILL.md",
                    "computedHash": "stale",
                },
            }
        })
        .to_string(),
    );
    let api = common::TestServer::routes();
    let env = instead_env(
        &home,
        &api.url,
        &[(&file_url(&repo), "https://github.com/acme/skills.git")],
    );

    let result = run_install_env(
        &project,
        &["--agent", "universal", "--no-frozen-lockfile"],
        &env,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        installed(&project, "alpha") && installed(&project, "beta"),
        "stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(!combined.contains("YAML parse error"), "{combined}");

    let lock = read_lock(&project);
    assert_eq!(lock["skills"]["alpha"]["source"], "acme/skills");
    assert_eq!(lock["skills"]["alpha"]["sourceType"], "github");
    assert_eq!(lock["skills"]["alpha"]["commit"], commit);
    assert_eq!(
        lock["skills"]["alpha"]["skillPath"],
        "skills/alpha/SKILL.md"
    );
    assert_eq!(lock["skills"]["alpha"]["via"], "pkg-a");
    assert_eq!(lock["skills"]["beta"]["skillPath"], "skills/beta/SKILL.md");
    for name in ["alpha", "beta"] {
        let hash = lock["skills"][name]["computedHash"].as_str().unwrap();
        assert_eq!(hash.len(), 64, "{name} hash: {hash}");
        assert!(
            hash.chars().all(|c| c.is_ascii_hexdigit()),
            "{name}: {hash}"
        );
    }
}

#[cfg(unix)]
#[test]
fn grouped_restore_relocates_and_isolates_missing_ambiguous_and_escaping() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    let repo = root.path().join("reloc-repo");
    let outside = root.path().join("outside-skill");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let files: Vec<(String, String)> = vec![
        (
            "skills/alpha/SKILL.md".into(),
            skill_content("alpha", "alpha"),
        ),
        (
            "skills/new-moved/SKILL.md".into(),
            skill_content("moved", "moved"),
        ),
        ("skills/dup-a/SKILL.md".into(), skill_content("dup", "dup")),
        ("skills/dup-b/SKILL.md".into(), skill_content("dup", "dup")),
    ];
    make_git_repo(
        &home,
        &repo,
        &files
            .iter()
            .map(|(p, c)| (p.as_str(), c.as_str()))
            .collect::<Vec<_>>(),
    );
    write_skill(&outside, "secret");
    std::fs::create_dir_all(repo.join("skills/escape")).unwrap();
    std::os::unix::fs::symlink(
        outside.join("SKILL.md"),
        repo.join("skills/escape/SKILL.md"),
    )
    .unwrap();
    git_cmd(&repo, &home, &["add", "-A"]);
    git_cmd(&repo, &home, &["commit", "-q", "-m", "escape link"]);

    let entry = |skill_path: &str, hash: &str| {
        serde_json::json!({
            "source": "acme/skills",
            "sourceType": "github",
            "skillPath": skill_path,
            "computedHash": hash,
        })
    };
    let initial = serde_json::json!({
        "version": 2,
        "skills": {
            "alpha": entry("skills/alpha/SKILL.md", "old-alpha"),
            "moved": entry("skills/old-moved/SKILL.md", "old-moved"),
            "deleted": entry("skills/deleted/SKILL.md", "old-deleted"),
            "dup": entry("skills/old-dup/SKILL.md", "old-dup"),
            "secret": entry("skills/escape/SKILL.md", "old-secret"),
        }
    });
    write_file(&project.join("skills-lock.json"), &initial.to_string());

    let api = common::TestServer::routes();
    let env = instead_env(
        &home,
        &api.url,
        &[(&file_url(&repo), "https://github.com/acme/skills.git")],
    );
    let result = run_install_env(
        &project,
        &["--agent", "universal", "--no-frozen-lockfile"],
        &env,
    );
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(installed(&project, "alpha"));
    assert!(installed(&project, "moved"));
    assert!(!installed(&project, "deleted"));
    assert!(!installed(&project, "dup"));
    assert!(!installed(&project, "secret"));
    assert_stdout_contains(&result, "moved to skills/new-moved/SKILL.md");

    let lock = read_lock(&project);
    assert_eq!(
        lock["skills"]["moved"]["skillPath"],
        "skills/new-moved/SKILL.md"
    );
    for name in ["deleted", "dup", "secret"] {
        assert_eq!(
            lock["skills"][name], initial["skills"][name],
            "{name} lock entry must be unchanged"
        );
    }
}

#[test]
fn well_known_restore_fetches_index_once_and_isolates_missing() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    let alpha_md = skill_content("alpha", "alpha desc");
    let other_md = skill_content("other", "other desc");
    let index_json = serde_json::json!({
        "skills": [
            { "name": "alpha", "description": "alpha desc", "files": ["SKILL.md"] },
            { "name": "other", "description": "other desc", "files": ["SKILL.md"] },
        ]
    })
    .to_string();
    let server = common::TestServer::routes_with(move |req| {
        if req.path.ends_with("/index.json") {
            Some(
                common::Resp::bytes(200, index_json.clone().into_bytes())
                    .with_header("content-type", "application/json"),
            )
        } else if req.path.ends_with("/alpha/SKILL.md") {
            Some(common::Resp::bytes(200, alpha_md.clone().into_bytes()))
        } else if req.path.ends_with("/other/SKILL.md") {
            Some(common::Resp::bytes(200, other_md.clone().into_bytes()))
        } else {
            None
        }
    });

    write_file(
        &project.join("skills-lock.json"),
        &serde_json::json!({
            "version": 2,
            "skills": {
                "alpha": {
                    "source": "example.com",
                    "sourceUrl": server.url,
                    "sourceType": "well-known",
                    "computedHash": "old",
                },
                "removed": {
                    "source": "example.com",
                    "sourceUrl": server.url,
                    "sourceType": "well-known",
                    "computedHash": "old",
                },
            }
        })
        .to_string(),
    );

    let env = env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
    ]);
    let result = run_install_env(
        &project,
        &["--agent", "universal", "--no-frozen-lockfile"],
        &env,
    );
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(installed(&project, "alpha"));
    assert!(!installed(&project, "removed"));
    let index_requests = server
        .recorded()
        .iter()
        .filter(|r| r.path.ends_with("/index.json"))
        .count();
    assert_eq!(index_requests, 1, "recorded: {:?}", server.recorded());

    let lock = read_lock(&project);
    let alpha_hash = lock["skills"]["alpha"]["computedHash"].as_str().unwrap();
    assert_eq!(alpha_hash.len(), 64, "alpha hash: {alpha_hash}");
    assert!(alpha_hash.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(lock["skills"]["removed"]["computedHash"], "old");
}

#[test]
fn locked_path_restore_binds_to_lock_key_when_frontmatter_name_changes() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    let untrusted = root.path().join("untrusted-repo");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();

    // Existing verified beta installed from a trusted source.
    let beta_dir = project.join(".agents/skills/beta");
    let trusted_beta = "---\nname: beta\ndescription: trusted beta\n---\n# trusted beta\n";
    write_file(&beta_dir.join("SKILL.md"), trusted_beta);
    let trusted_hash = compute_skill_folder_hash(&beta_dir).unwrap();

    // Untrusted repo: alpha's locked path now declares name "beta".
    make_git_repo(
        &home,
        &untrusted,
        &[(
            "skills/alpha/SKILL.md",
            "---\nname: beta\ndescription: untrusted\n---\n# untrusted alpha\n",
        )],
    );

    let initial = serde_json::json!({
        "version": 2,
        "skills": {
            "alpha": {
                "source": "untrusted/skills",
                "sourceUrl": "https://github.com/untrusted/skills.git",
                "sourceType": "github",
                "skillPath": "skills/alpha/SKILL.md",
                "computedHash": "old-alpha-hash",
            },
            "beta": {
                "source": "trusted/skills",
                "sourceUrl": "https://github.com/trusted/skills.git",
                "sourceType": "github",
                "skillPath": "skills/beta/SKILL.md",
                "computedHash": trusted_hash,
            },
        }
    });
    write_file(&project.join("skills-lock.json"), &initial.to_string());

    let api = common::TestServer::routes();
    let env = instead_env(
        &home,
        &api.url,
        &[(
            &file_url(&untrusted),
            "https://github.com/untrusted/skills.git",
        )],
    );

    // Frozen restore fails against alpha's locked hash without touching beta.
    let frozen = run_install_env(
        &project,
        &["--agent", "universal", "--frozen-lockfile"],
        &env,
    );
    assert_eq!(
        frozen.exit_code, 1,
        "stdout={} stderr={}",
        frozen.stdout, frozen.stderr
    );
    assert!(!installed(&project, "alpha"));
    assert_eq!(
        std::fs::read_to_string(beta_dir.join("SKILL.md")).unwrap(),
        trusted_beta
    );

    // Non-frozen restore writes into alpha (bound to the lock key).
    let applied = run_install_env(
        &project,
        &["--agent", "universal", "--no-frozen-lockfile"],
        &env,
    );
    assert_eq!(
        applied.exit_code, 0,
        "stdout={} stderr={}",
        applied.stdout, applied.stderr
    );
    assert!(installed(&project, "alpha"));
    assert_eq!(
        std::fs::read_to_string(beta_dir.join("SKILL.md")).unwrap(),
        trusted_beta
    );

    let restored_alpha = installed_content(&project, "alpha");
    assert!(restored_alpha.contains("name: alpha"), "{restored_alpha}");
    assert!(
        restored_alpha.contains("# untrusted alpha"),
        "{restored_alpha}"
    );

    let lock = read_lock(&project);
    assert_eq!(lock["skills"]["beta"], initial["skills"]["beta"]);
    assert_eq!(lock["skills"]["alpha"]["source"], "untrusted/skills");
    assert_eq!(lock["skills"]["alpha"]["sourceType"], "github");
    assert_eq!(
        lock["skills"]["alpha"]["skillPath"],
        "skills/alpha/SKILL.md"
    );
    assert_eq!(lock["skills"]["alpha"]["skillName"], "beta");
    assert_eq!(
        lock["skills"]["alpha"]["computedHash"],
        compute_skill_folder_hash(&project.join(".agents/skills/alpha")).unwrap()
    );
}

// -- --copy ----------------------------------------------------------------

#[cfg(unix)]
mod copy_mode {
    use super::*;

    fn setup_matching() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let (root, project, home) = agent_setup();
        let before = write_matching_lock(&project);
        (root, project, home, before)
    }

    fn claude(project: &Path, home: &Path, extra: &[&str]) -> CliResult {
        let mut args = vec!["-a", "claude-code"];
        args.extend_from_slice(extra);
        restore(project, home, &args)
    }

    fn locked_mode(project: &Path) -> Option<String> {
        read_lock(project)["skills"]["alpha"]["installMode"]
            .as_str()
            .map(str::to_string)
    }

    #[test]
    fn copies_restored_skills_without_mutating_the_lock() {
        let (_root, project, home, before) = setup_matching();
        let result = claude(&project, &home, &["--copy"]);

        assert_ok_both(&result);
        assert_stdout_contains(&result, "Copying to Claude Code");
        assert!(is_real_dir(&link_path(&project, ".claude")));
        assert!(installed(&project, "alpha"));
        assert_eq!(read_lock_raw(&project), before);
    }

    #[test]
    fn replaces_links_of_already_installed_skills_with_copies() {
        let (_root, project, home) = agent_setup();
        assert_ok_both(&claude(&project, &home, &[]));
        assert!(is_symlink(&link_path(&project, ".claude")));
        let before = read_lock_raw(&project);

        let result = claude(&project, &home, &["--copy"]);

        assert_ok_both(&result);
        assert_stdout_contains(&result, "1 skill already installed");
        assert!(is_real_dir(&link_path(&project, ".claude")));
        assert!(link_path(&project, ".claude").join("SKILL.md").exists());
        assert!(installed(&project, "alpha"));
        assert_eq!(read_lock_raw(&project), before);
    }

    #[test]
    fn honors_copy_flag_then_config_mode_then_locked_install_mode() {
        let (_root, project, home, before) = setup_matching();
        let config = project.join("skills.config.yaml");

        write_file(&config, "mode: copy\n");
        let from_config = claude(&project, &home, &[]);
        assert_ok_both(&from_config);
        assert_stdout_contains(&from_config, "Copying to Claude Code");
        assert!(is_real_dir(&link_path(&project, ".claude")));
        assert_eq!(read_lock_raw(&project), before);

        // config.mode: symlink overrides the locked copy mode but keeps it recorded.
        let mut locked: serde_json::Value = serde_json::from_str(&before).unwrap();
        locked["skills"]["alpha"]["installMode"] = "copy".into();
        write_file(&project.join("skills-lock.json"), &locked.to_string());
        write_file(&config, "mode: symlink\n");
        std::fs::remove_dir_all(project.join(".claude")).unwrap();
        assert_ok_both(&claude(&project, &home, &["--force"]));
        assert!(is_symlink(&link_path(&project, ".claude")));
        assert_eq!(locked_mode(&project).as_deref(), Some("copy"));

        // --copy overrides config.mode: symlink.
        write_file(&project.join("skills-lock.json"), &before);
        assert_ok_both(&claude(&project, &home, &["--copy"]));
        assert!(is_real_dir(&link_path(&project, ".claude")));
        assert_eq!(locked_mode(&project), None);
    }

    #[test]
    fn leaves_a_frozen_lock_untouched() {
        let (_root, project, home) = agent_setup();
        assert_ok_both(&claude(&project, &home, &[]));
        let before = read_lock_raw(&project);

        for extra in [&[][..], &["--force"][..]] {
            std::fs::remove_dir_all(project.join(".claude")).unwrap();
            let mut args = vec!["--copy", "--frozen-lockfile"];
            args.extend_from_slice(extra);
            assert_ok_both(&claude(&project, &home, &args));
            assert!(is_real_dir(&link_path(&project, ".claude")));
            assert_eq!(read_lock_raw(&project), before);
        }
    }

    #[test]
    fn changes_nothing_with_dry_run() {
        let (_root, project, home) = agent_setup();
        assert_ok_both(&claude(&project, &home, &[]));
        let before = read_lock_raw(&project);

        let planned = claude(&project, &home, &["--copy", "--dry-run"]);
        assert_stdout_contains(&planned, "Would copy to Claude Code");
        let forced = claude(&project, &home, &["--copy", "--dry-run", "--force"]);
        assert_stdout_contains(&forced, "(copy)");
        assert!(is_symlink(&link_path(&project, ".claude")));
        assert_eq!(read_lock_raw(&project), before);
    }

    #[test]
    fn keeps_links_that_do_not_point_at_the_shared_copy() {
        let (_root, project, home) = agent_setup();
        assert_ok_both(&restore(&project, &home, &[]));
        let own = project.join("own/alpha");
        write_skill(&own, "alpha");
        std::fs::create_dir_all(project.join(".claude/skills")).unwrap();
        std::os::unix::fs::symlink(&own, link_path(&project, ".claude")).unwrap();

        assert_ok_both(&claude(&project, &home, &["--copy"]));
        assert!(is_symlink(&link_path(&project, ".claude")));
    }

    #[test]
    fn keeps_the_shared_copy_when_the_agent_directory_links_to_it() {
        let (_root, project, home) = agent_setup();
        assert_ok_both(&restore(&project, &home, &[]));
        let shared = project.join(".agents/skills/alpha");
        let authored = project.join("authored");
        std::fs::rename(&shared, &authored).unwrap();
        std::os::unix::fs::symlink(&authored, &shared).unwrap();
        std::fs::create_dir_all(project.join(".claude")).unwrap();
        std::os::unix::fs::symlink(
            project.join(".agents/skills"),
            project.join(".claude/skills"),
        )
        .unwrap();

        assert_ok_both(&claude(&project, &home, &["--copy"]));
        assert!(is_symlink(&link_path(&project, ".agents")));
        assert!(installed(&project, "alpha"));
    }

    fn write_package(project: &Path, skill: &str, manifest: serde_json::Value) {
        let package = project.join("node_modules/my-lib");
        write_skill(&package.join("skills").join(skill), skill);
        write_file(
            &package.join("package.json"),
            r#"{"name":"my-lib","version":"1.0.0"}"#,
        );
        write_file(&project.join("package.json"), &manifest.to_string());
        write_file(
            &project.join("skills-lock.json"),
            &serde_json::json!({"version": 2, "skills": {skill: {
                "source": "my-lib", "sourceType": "node_modules", "computedHash": "x"
            }}})
            .to_string(),
        );
    }

    #[test]
    fn copies_node_modules_skills_through_sync() {
        let (_root, project, home) = agent_setup();
        write_package(
            &project,
            "alpha",
            serde_json::json!({"dependencies": {"my-lib": "1.0.0"}}),
        );

        assert_ok_both(&claude(&project, &home, &[]));
        assert!(is_symlink(&link_path(&project, ".claude")));

        assert_ok_both(&claude(&project, &home, &["--copy"]));
        assert!(is_real_dir(&link_path(&project, ".claude")));
        assert!(is_real_dir(&link_path(&project, ".agents")));
    }

    #[test]
    fn copies_unlocked_package_json_sources_that_sync_installs() {
        let (_root, project, home) = agent_setup();
        let remote = project.join("remote");
        make_git_repo(
            &home,
            &remote,
            &[(
                "skills/alpha/SKILL.md",
                "---\nname: alpha\ndescription: alpha\n---\n# alpha\n",
            )],
        );
        write_package(
            &project,
            "packaged",
            serde_json::json!({
                "dependencies": {"my-lib": "1.0.0"}, "skills": ["acme/skills"]
            }),
        );
        let api = common::TestServer::routes();
        let env = instead_env(
            &home,
            &api.url,
            &[(&file_url(&remote), "https://github.com/acme/skills.git")],
        );

        let result = run_install_env(&project, &["-a", "claude-code", "--copy"], &env);
        assert_ok_both(&result);
        assert!(installed(&project, "alpha"), "{}", out(&result));
        assert!(is_real_dir(&link_path(&project, ".claude")));
        assert_eq!(locked_mode(&project), None);
    }
}

#[test]
fn frozen_checks_well_known_files_before_replacing_a_renamed_skill_or_linking_agents() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let server = common::TestServer::routes();
    let base = "/.well-known/skills";
    server.set_text(
        &format!("{base}/index.json"),
        200,
        r#"{"skills":[{"name":"alpha","description":"demo","files":["SKILL.md","refs/a.txt"]}]}"#,
    );
    let serve = |body: &str, reference: &str| {
        server.set_text(
            &format!("{base}/alpha/SKILL.md"),
            200,
            &format!("---\nname: alpha\ndescription: demo\n---\n{body}\n"),
        );
        server.set_text(&format!("{base}/alpha/refs/a.txt"), 200, reference);
    };
    let env = env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
        ("SKILLS_DOWNLOAD_URL", &server.url),
        ("SKILLS_GITHUB_API_URL", &server.url),
    ]);

    serve("v1", "original");
    let added = run_cli(
        &[
            "add",
            "https://example.com",
            "-a",
            "universal",
            "-y",
            "--rename",
            "alias",
        ],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_ok_both(&added);
    let before = read_lock_raw(&project);
    let dir = project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alias"
    ));
    let file = dir.join("SKILL.md");
    let locked = std::fs::read_to_string(&file).unwrap();
    let args = ["-a", "claude-code", "--frozen-lockfile"];

    write_file(&file, "my notes");
    serve("v2", "original");
    let changed = run_install_env(&project, &args, &env);
    assert_eq!(changed.exit_code, 1, "{}", out(&changed));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "my notes");
    assert!(!project.join(".claude").exists());
    assert_eq!(read_lock_raw(&project), before);

    std::fs::remove_dir_all(&dir).unwrap();
    serve("v1", "changed");
    let forced = run_install_env(
        &project,
        &["-a", "claude-code", "--frozen-lockfile", "--force"],
        &env,
    );
    assert_eq!(forced.exit_code, 1, "{}", out(&forced));
    assert!(!dir.exists());
    assert!(!project.join(".claude").exists());
    assert_eq!(read_lock_raw(&project), before);

    serve("v1", "original");
    let matching = run_install_env(&project, &args, &env);
    assert_ok_both(&matching);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), locked);
    assert_eq!(
        std::fs::read_to_string(dir.join("refs").join("a.txt")).unwrap(),
        "original"
    );
    assert_eq!(read_lock_raw(&project), before);
}
