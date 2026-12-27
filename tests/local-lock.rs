mod common;
use common::*;
use skills::lock::local::{
    add_skill_to_local_lock, compute_skill_file_hash, compute_skill_folder_hash,
    get_local_lock_path, read_local_lock, remove_skill_from_local_lock, write_local_lock,
    LocalSkillLockEntry, LocalSkillLockFile,
};
use std::fs;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};

fn entry(source: &str, source_type: &str, hash: &str) -> LocalSkillLockEntry {
    LocalSkillLockEntry {
        source: source.into(),
        source_type: source_type.into(),
        computed_hash: hash.into(),
        ..Default::default()
    }
}

fn ordered_keys(value: &serde_json::Value) -> Vec<String> {
    value.as_object().unwrap().keys().cloned().collect()
}

#[test]
fn returns_lock_path_in_given_directory() {
    assert_eq!(
        get_local_lock_path(Some(Path::new(&format!(
            "{MAIN_SEPARATOR}some{MAIN_SEPARATOR}project"
        )))),
        PathBuf::from(format!(
            "{MAIN_SEPARATOR}some{MAIN_SEPARATOR}project{MAIN_SEPARATOR}skills-lock.json"
        ))
    );
}

#[test]
fn uses_current_directory_when_lock_directory_missing() {
    assert_eq!(
        get_local_lock_path(None),
        std::env::current_dir().unwrap().join("skills-lock.json")
    );
}

#[test]
fn returns_empty_lock_when_file_missing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        read_local_lock(Some(dir.path()), false).unwrap(),
        LocalSkillLockFile {
            version: 2,
            ..Default::default()
        }
    );
}

#[test]
fn rejects_lock_with_invalid_skill_entry_shapes() {
    for (label, content) in [
        ("array skills", r#"{"version":2,"skills":[]}"#),
        ("null entry", r#"{"version":2,"skills":{"alpha":null}}"#),
        ("array entry", r#"{"version":1,"skills":{"alpha":[]}}"#),
        ("string entry", r#"{"version":2,"skills":{"alpha":"text"}}"#),
        ("boolean entry", r#"{"version":2,"skills":{"alpha":false}}"#),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("skills-lock.json"), content).unwrap();
        let err = read_local_lock(Some(dir.path()), false).unwrap_err();
        assert_eq!(err.code, "SKILLS_INVALID_LOCAL_LOCK", "{label}: {err:?}");
    }
}

#[test]
fn reads_valid_lock_file_and_entry() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("skills-lock.json"),
        r#"{"version":2,"skills":{"my-skill":{"source":"vercel-labs/skills","sourceType":"github","computedHash":"abc123"}}}"#,
    )
    .unwrap();
    let lock = read_local_lock(Some(dir.path()), false).unwrap();
    assert_eq!(lock.version, 2);
    assert_eq!(
        lock.skills["my-skill"],
        entry("vercel-labs/skills", "github", "abc123")
    );
}

#[test]
fn resolves_relative_local_sources_from_lock_directory() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("skills-lock.json"),
        r#"{"version":2,"skills":{"my-skill":{"source":"./skills","sourceType":"local","computedHash":"abc123"}}}"#,
    )
    .unwrap();
    assert_eq!(
        read_local_lock(Some(dir.path()), false).unwrap().skills["my-skill"].source,
        dir.path().join("skills").to_string_lossy().into_owned()
    );
}

#[test]
fn rejects_merge_conflict_json_with_diagnostic_and_path() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("skills-lock.json"),
        "{\n  \"version\": 2,\n  \"skills\": {\n<<<<<<< HEAD\n    \"skill-a\": { \"source\": \"org/repo-a\", \"sourceType\": \"github\", \"computedHash\": \"aaa\" }\n=======\n    \"skill-b\": { \"source\": \"org/repo-b\", \"sourceType\": \"github\", \"computedHash\": \"bbb\" }\n>>>>>>> feature-branch\n  }\n}",
    )
    .unwrap();
    let error = read_local_lock(Some(dir.path()), false).unwrap_err();
    assert_eq!(error.code, "SKILLS_INVALID_LOCAL_LOCK");
    assert!(error
        .message
        .contains(&dir.path().join("skills-lock.json").display().to_string()));
}

#[test]
fn rejects_invalid_lock_structure_without_skills_key() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("skills-lock.json"), "{\"version\": 2}").unwrap();
    assert_eq!(
        read_local_lock(Some(dir.path()), false).unwrap_err().code,
        "SKILLS_INVALID_LOCAL_LOCK"
    );
}

#[test]
fn rejects_unknown_lock_version() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("skills-lock.json"),
        "{\"version\": 99, \"skills\": {}}",
    )
    .unwrap();
    assert!(read_local_lock(Some(dir.path()), false)
        .unwrap_err()
        .message
        .contains("unsupported lock version 99"));
}

#[test]
fn writes_sorted_json_with_trailing_newline() {
    let dir = tempfile::tempdir().unwrap();
    let lock = LocalSkillLockFile {
        version: 2,
        skills: [
            ("zebra-skill".into(), entry("org/z", "github", "zzz")),
            ("alpha-skill".into(), entry("org/a", "github", "aaa")),
            ("middle-skill".into(), entry("org/m", "github", "mmm")),
        ]
        .into(),
    };
    write_local_lock(&lock, Some(dir.path())).unwrap();
    let raw = fs::read_to_string(dir.path().join("skills-lock.json")).unwrap();
    assert!(raw.ends_with('\n'));
    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
    // `Value` sorts object keys on parse (BTreeMap), so a parsed-key check
    // (`ordered_keys(&parsed["skills"])`) proves nothing about the writer.
    // Compare the raw file text against the sorted 2-space pretty rendering
    // + trailing newline instead: this pins skill order
    // (["alpha-skill", "middle-skill", "zebra-skill"]) and every object's
    // key order in the bytes actually written.
    let expected = serde_json::to_string_pretty(&parsed).unwrap() + "\n";
    assert_eq!(raw, expected);
    // upstream asserts in-object key order too; keep the direct raw-bytes check
    // for alpha-skill's fields as well.
    let alpha = &raw[raw.find("alpha-skill").unwrap()..];
    let computed = alpha.find("\"computedHash\"").unwrap();
    let source = alpha.find("\"source\":").unwrap();
    let source_type = alpha.find("\"sourceType\"").unwrap();
    assert!(computed < source && source < source_type, "{alpha}");
}

#[cfg(unix)]
#[test]
fn writes_through_symlinked_lock_instead_of_replacing_link() {
    let dir = tempfile::tempdir().unwrap();
    let shared = dir.path().join("shared");
    let project = dir.path().join("project");
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir_all(&project).unwrap();
    let target = shared.join("skills-lock.json");
    fs::write(&target, r#"{"version":2,"skills":{}}"#).unwrap();
    std::os::unix::fs::symlink(&target, project.join("skills-lock.json")).unwrap();

    add_skill_to_local_lock("demo", &entry("org/demo", "github", "abc"), Some(&project)).unwrap();
    assert!(fs::symlink_metadata(project.join("skills-lock.json"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(target).unwrap()).unwrap()
            ["skills"]
            .get("demo")
            .is_some()
    );
    assert_eq!(fs::read_dir(shared).unwrap().count(), 1);
    assert_eq!(fs::read_dir(project).unwrap().count(), 1);
}

#[cfg(not(unix))]
#[test]
fn writes_through_symlinked_lock_instead_of_replacing_link() {
    // upstream: it.skipIf(process.platform === 'win32')
}

#[test]
fn adds_skill_to_empty_lock() {
    let dir = tempfile::tempdir().unwrap();
    add_skill_to_local_lock(
        "new-skill",
        &entry("org/repo", "github", "hash123"),
        Some(dir.path()),
    )
    .unwrap();
    assert_eq!(
        read_local_lock(Some(dir.path()), false).unwrap().skills["new-skill"],
        entry("org/repo", "github", "hash123")
    );
}

#[test]
fn stores_absolute_local_source_relative_to_lock_file() {
    let dir = tempfile::tempdir().unwrap();
    let e = entry(
        &dir.path().join("skills").to_string_lossy(),
        "local",
        "hash123",
    );
    add_skill_to_local_lock("local-skill", &e, Some(dir.path())).unwrap();
    let raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("skills-lock.json")).unwrap())
            .unwrap();
    assert_eq!(raw["skills"]["local-skill"]["source"], "./skills");
}

#[test]
fn keeps_hidden_local_sources_recognizable_as_local_paths() {
    let dir = tempfile::tempdir().unwrap();
    let e = entry(
        &dir.path().join(".skills").to_string_lossy(),
        "local",
        "hash123",
    );
    add_skill_to_local_lock("hidden-skill", &e, Some(dir.path())).unwrap();
    let raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("skills-lock.json")).unwrap())
            .unwrap();
    assert_eq!(raw["skills"]["hidden-skill"]["source"], "./.skills");
}

#[test]
fn updates_existing_skill_hash() {
    let dir = tempfile::tempdir().unwrap();
    add_skill_to_local_lock(
        "my-skill",
        &entry("org/repo", "github", "old-hash"),
        Some(dir.path()),
    )
    .unwrap();
    add_skill_to_local_lock(
        "my-skill",
        &entry("org/repo", "github", "new-hash"),
        Some(dir.path()),
    )
    .unwrap();
    assert_eq!(
        read_local_lock(Some(dir.path()), false).unwrap().skills["my-skill"].computed_hash,
        "new-hash"
    );
}

#[test]
fn preserves_other_skills_when_adding() {
    let dir = tempfile::tempdir().unwrap();
    add_skill_to_local_lock(
        "skill-a",
        &entry("org/a", "github", "aaa"),
        Some(dir.path()),
    )
    .unwrap();
    add_skill_to_local_lock(
        "skill-b",
        &entry("org/b", "github", "bbb"),
        Some(dir.path()),
    )
    .unwrap();
    let lock = read_local_lock(Some(dir.path()), false).unwrap();
    assert_eq!(lock.skills.len(), 2);
    assert_eq!(lock.skills["skill-a"].computed_hash, "aaa");
    assert_eq!(lock.skills["skill-b"].computed_hash, "bbb");
}

#[test]
fn retains_entries_when_adds_run_concurrently() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["alpha", "bravo", "charlie", "delta"];
    std::thread::scope(|scope| {
        for name in names {
            let path = dir.path().to_path_buf();
            scope.spawn(move || {
                add_skill_to_local_lock(
                    name,
                    &entry(&format!("org/{name}"), "github", &format!("hash-{name}")),
                    Some(&path),
                )
                .unwrap()
            });
        }
    });
    let lock = read_local_lock(Some(dir.path()), false).unwrap();
    assert_eq!(
        lock.skills
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        names.map(str::to_owned).into()
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

fn local_skill_sources(root: &Path, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| {
            let source = root.join(name);
            make_skill(&source, name, "Local test skill");
            source
        })
        .collect()
}

fn lock_skill_keys(project: &Path) -> Vec<String> {
    let raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(project.join("skills-lock.json")).unwrap())
            .unwrap();
    ordered_keys(&raw["skills"])
}

// upstream `retains all entries across concurrent installSkills calls`, as CLI:
// four threads each spawn `skills add <local source> -a codex --copy -y`.
#[test]
fn retains_all_entries_across_concurrent_cli_adds_in_threads() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    fs::create_dir_all(&project).unwrap();
    let names = ["alpha", "bravo", "charlie", "delta"];
    let sources = local_skill_sources(dir.path(), &names);

    let results: Vec<CliResult> = std::thread::scope(|scope| {
        let handles: Vec<_> = sources
            .iter()
            .map(|source| {
                let source = source.to_string_lossy().into_owned();
                let project = project.clone();
                scope.spawn(move || {
                    run_cli(
                        &["add", &source, "-a", "codex", "--copy", "-y"],
                        Some(&project),
                        None,
                        None,
                        None,
                    )
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for result in &results {
        assert_eq!(result.exit_code, 0, "{}{}", result.stdout, result.stderr);
    }
    assert_eq!(lock_skill_keys(&project), names);
}

// upstream `retains all entries across concurrent OS processes`, as CLI:
// four `skills` child processes spawned up front, then waited on.
#[test]
fn retains_all_entries_across_concurrent_cli_processes() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    let home = dir.path().join("home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&home).unwrap();
    let names = ["alpha", "bravo", "charlie", "delta"];
    let sources = local_skill_sources(dir.path(), &names);

    let mut env = create_cli_test_environment(None);
    env.extend(create_test_home_environment(&home));

    let mut children = Vec::new();
    for source in &sources {
        children.push(
            Command::new(cli_bin())
                .args([
                    "add",
                    &source.to_string_lossy(),
                    "-a",
                    "codex",
                    "--copy",
                    "-y",
                ])
                .env_clear()
                .envs(&env)
                .current_dir(&project)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn skills cli"),
        );
    }
    for child in children {
        let output = child.wait_with_output().expect("wait skills cli");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    // CLI installs also write agent skill dirs into the project, unlike the
    // upstream direct-lock case, so only the lock keys are asserted here.
    assert_eq!(lock_skill_keys(&project), names);
}

#[test]
fn removes_stale_lock_after_crashed_process() {
    let dir = tempfile::tempdir().unwrap();
    let lock = dir.path().join("skills-lock.json.lock");
    fs::write(&lock, "").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    let file = fs::OpenOptions::new().write(true).open(&lock).unwrap();
    file.set_times(
        std::fs::FileTimes::new()
            .set_accessed(old)
            .set_modified(old),
    )
    .unwrap();
    let started = std::time::Instant::now();
    add_skill_to_local_lock(
        "alpha",
        &entry("org/alpha", "github", "hash-alpha"),
        Some(dir.path()),
    )
    .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(
        read_local_lock(Some(dir.path()), false).unwrap().skills["alpha"].source,
        "org/alpha"
    );
    assert_eq!(
        fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        ["skills-lock.json"]
    );
}

#[test]
fn stores_optional_ref_when_present() {
    let dir = tempfile::tempdir().unwrap();
    let mut branch = entry("org/repo", "github", "hash123");
    branch.r#ref = Some("feature/install".into());
    add_skill_to_local_lock("branch-skill", &branch, Some(dir.path())).unwrap();
    let lock = read_local_lock(Some(dir.path()), false).unwrap();
    assert_eq!(lock.skills["branch-skill"], branch);
}

#[test]
fn stores_optional_source_url_for_normalized_remote_source() {
    let dir = tempfile::tempdir().unwrap();
    let mut remote = entry("acme/skills", "git", "hash123");
    remote.source_url = Some("https://gitlab.example.com/acme/skills.git".into());
    add_skill_to_local_lock("gitlab-skill", &remote, Some(dir.path())).unwrap();
    let lock = read_local_lock(Some(dir.path()), false).unwrap();
    assert_eq!(lock.skills["gitlab-skill"], remote);
}

#[test]
fn preserves_prototype_named_skill_when_rewriting_lock() {
    let dir = tempfile::tempdir().unwrap();
    let e = entry("org/repo", "github", "hash123");
    add_skill_to_local_lock("__proto__", &e, Some(dir.path())).unwrap();
    add_skill_to_local_lock("ordinary-skill", &e, Some(dir.path())).unwrap();
    let lock = read_local_lock(Some(dir.path()), false).unwrap();
    assert_eq!(
        lock.skills
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        ["__proto__".into(), "ordinary-skill".into()].into()
    );
    assert_eq!(lock.skills["__proto__"], e);
    assert!(remove_skill_from_local_lock("__proto__", Some(dir.path())).unwrap());
    assert_eq!(
        read_local_lock(Some(dir.path()), false)
            .unwrap()
            .skills
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        ["ordinary-skill"]
    );
}

#[test]
fn does_not_remove_inherited_names_from_empty_lock() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!remove_skill_from_local_lock("constructor", Some(dir.path())).unwrap());
    assert!(!remove_skill_from_local_lock("__proto__", Some(dir.path())).unwrap());
    assert_eq!(
        read_local_lock(Some(dir.path()), false).unwrap(),
        LocalSkillLockFile {
            version: 2,
            ..Default::default()
        }
    );
}

#[test]
fn removes_existing_skill() {
    let dir = tempfile::tempdir().unwrap();
    add_skill_to_local_lock(
        "my-skill",
        &entry("org/repo", "github", "hash"),
        Some(dir.path()),
    )
    .unwrap();
    assert!(remove_skill_from_local_lock("my-skill", Some(dir.path())).unwrap());
    assert!(!read_local_lock(Some(dir.path()), false)
        .unwrap()
        .skills
        .contains_key("my-skill"));
}

#[test]
fn returns_false_when_removing_missing_skill() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!remove_skill_from_local_lock("no-such-skill", Some(dir.path())).unwrap());
}

#[test]
fn computes_deterministic_sha256_folder_hash() {
    let dir = tempfile::tempdir().unwrap();
    let skill = dir.path().join("my-skill");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: test\ndescription: test\n---\n# Test\n",
    )
    .unwrap();
    let first = compute_skill_folder_hash(&skill).unwrap();
    let second = compute_skill_folder_hash(&skill).unwrap();
    assert_eq!(first, second);
    assert!(
        first.len() == 64
            && first
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
}

#[test]
fn folder_hash_changes_when_file_content_changes() {
    let dir = tempfile::tempdir().unwrap();
    let skill = dir.path().join("my-skill");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "version 1").unwrap();
    let before = compute_skill_folder_hash(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "version 2").unwrap();
    assert_ne!(before, compute_skill_folder_hash(&skill).unwrap());
}

#[test]
fn folder_hash_changes_when_file_is_added() {
    let dir = tempfile::tempdir().unwrap();
    let skill = dir.path().join("my-skill");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "content").unwrap();
    let before = compute_skill_folder_hash(&skill).unwrap();
    fs::write(skill.join("extra.txt"), "extra file").unwrap();
    assert_ne!(before, compute_skill_folder_hash(&skill).unwrap());
}

#[test]
fn folder_hash_changes_when_file_is_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("skill-v1");
    fs::create_dir_all(&first).unwrap();
    fs::write(first.join("old-name.md"), "content").unwrap();
    let second = dir.path().join("skill-v2");
    fs::create_dir_all(&second).unwrap();
    fs::write(second.join("new-name.md"), "content").unwrap();
    assert_ne!(
        compute_skill_folder_hash(&first).unwrap(),
        compute_skill_folder_hash(&second).unwrap()
    );
}

#[test]
fn hashes_filenames_distinctly_even_when_content_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&second).unwrap();
    fs::write(first.join("SKILL.md"), "same skill").unwrap();
    fs::write(second.join("SKILL.md"), "same skill").unwrap();
    fs::write(first.join("a"), "bc").unwrap();
    fs::write(second.join("ab"), "c").unwrap();
    assert_ne!(
        compute_skill_folder_hash(&first).unwrap(),
        compute_skill_folder_hash(&second).unwrap()
    );
}

#[test]
fn includes_nested_files_in_folder_hash() {
    let dir = tempfile::tempdir().unwrap();
    let skill = dir.path().join("my-skill");
    fs::create_dir_all(skill.join("sub")).unwrap();
    fs::write(skill.join("SKILL.md"), "root").unwrap();
    fs::write(
        skill.join(format!("sub{MAIN_SEPARATOR}helper.md")),
        "nested",
    )
    .unwrap();
    let first = compute_skill_folder_hash(&skill).unwrap();
    fs::write(
        skill.join(format!("sub{MAIN_SEPARATOR}helper.md")),
        "changed",
    )
    .unwrap();
    assert_ne!(first, compute_skill_folder_hash(&skill).unwrap());
}

#[test]
fn ignores_installer_excluded_files_in_folder_hash() {
    let dir = tempfile::tempdir().unwrap();
    let skill = dir.path().join("my-skill");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "content").unwrap();
    let before = compute_skill_folder_hash(&skill).unwrap();
    fs::create_dir_all(skill.join(".git")).unwrap();
    fs::write(
        skill.join(format!(".git{MAIN_SEPARATOR}HEAD")),
        "ref: refs/heads/main",
    )
    .unwrap();
    fs::create_dir_all(skill.join("__pycache__")).unwrap();
    fs::write(
        skill.join(format!("__pycache__{MAIN_SEPARATOR}x.pyc")),
        "noop",
    )
    .unwrap();
    fs::write(skill.join("metadata.json"), "{}").unwrap();
    assert_eq!(before, compute_skill_folder_hash(&skill).unwrap());
}

#[test]
fn file_hash_ignores_supporting_files_but_keeps_folder_hash_format() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("SKILL.md"), "skill contents").unwrap();
    let file_hash = compute_skill_file_hash(dir.path(), "SKILL.md").unwrap();
    assert_eq!(file_hash, compute_skill_folder_hash(dir.path()).unwrap());
    fs::write(dir.path().join("supporting.md"), "supporting contents").unwrap();
    assert_eq!(
        compute_skill_file_hash(dir.path(), "SKILL.md").unwrap(),
        file_hash
    );
    assert_ne!(compute_skill_folder_hash(dir.path()).unwrap(), file_hash);
}

#[test]
fn independent_lock_additions_produce_valid_merge_friendly_json() {
    let dir = tempfile::tempdir().unwrap();
    add_skill_to_local_lock(
        "skill-a",
        &entry("org/a", "github", "aaa"),
        Some(dir.path()),
    )
    .unwrap();
    let branch_a = fs::read_to_string(dir.path().join("skills-lock.json")).unwrap();
    fs::write(
        dir.path().join("skills-lock.json"),
        "{\"version\":2,\"skills\":{}}",
    )
    .unwrap();
    add_skill_to_local_lock(
        "skill-b",
        &entry("org/b", "github", "bbb"),
        Some(dir.path()),
    )
    .unwrap();
    let branch_b = fs::read_to_string(dir.path().join("skills-lock.json")).unwrap();
    let a: serde_json::Value = serde_json::from_str(&branch_a).unwrap();
    let b: serde_json::Value = serde_json::from_str(&branch_b).unwrap();
    assert!(a["skills"]["skill-a"]["computedHash"].is_string());
    assert!(b["skills"]["skill-b"]["computedHash"].is_string());
    assert!(a["skills"]["skill-a"].get("installedAt").is_none());
}

// upstream #3221: stale-lock recovery serialization + token-checked release.
fn set_mtime_old(path: &Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    // Windows needs write access to set times; directories cannot be
    // opened for writing there, so fall back to read-only and treat
    // directory mtimes as best-effort (non-file lock paths ignore age).
    let result = std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(old))
        .or_else(|_| std::fs::File::open(path).and_then(|f| f.set_modified(old)));
    if path.is_dir() {
        let _ = result;
    } else {
        result.unwrap();
    }
}

#[test]
fn stale_lock_recovery_is_serialized_and_replacement_lock_survives_release() {
    use std::sync::{Arc, Mutex};
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("skills-lock.json");
    let mutex_path = PathBuf::from(format!("{}.lock", target.display()));
    let io_err =
        |e: std::io::Error| skills::diagnostics::Diagnostic::new("SKILLS_IO_ERROR", e.to_string());

    fs::write(&mutex_path, "crashed:0").unwrap();
    set_mtime_old(&mutex_path);

    let active = Arc::new(Mutex::new((0usize, 0usize)));
    let mut handles = Vec::new();
    for _ in 0..6 {
        let target = target.clone();
        let active = active.clone();
        handles.push(std::thread::spawn(move || {
            skills::lock::file::with_file_lock(&target, || {
                {
                    let mut guard = active.lock().unwrap();
                    guard.0 += 1;
                    guard.1 = guard.1.max(guard.0);
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
                active.lock().unwrap().0 -= 1;
                Ok(())
            })
            .unwrap();
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(active.lock().unwrap().1, 1, "at most one holder at a time");
    let leftovers: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");

    // A holder whose lock file was replaced by another token must not delete it on release.
    skills::lock::file::with_file_lock(&target, || {
        fs::write(&mutex_path, "other-holder:token").map_err(io_err)
    })
    .unwrap();
    assert_eq!(
        fs::read_to_string(&mutex_path).unwrap(),
        "other-holder:token"
    );
    fs::remove_file(&mutex_path).unwrap();

    // Stale non-file recover path: acquire+release stay fast and leave it in place.
    let recover_dir = PathBuf::from(format!("{}.recover", mutex_path.display()));
    fs::create_dir_all(&recover_dir).unwrap();
    set_mtime_old(&recover_dir);
    let started = std::time::Instant::now();
    skills::lock::file::with_file_lock(&target, || Ok(())).unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "took {:?}",
        started.elapsed()
    );
    let names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["skills-lock.json.lock.recover".to_string()]);
    fs::remove_dir_all(&recover_dir).unwrap();

    // Stale non-file mutex path: busy error, no hang.
    fs::create_dir_all(&mutex_path).unwrap();
    set_mtime_old(&mutex_path);
    assert!(skills::lock::file::with_file_lock(&target, || Ok(())).is_err());
}

#[test]
fn v1_migration_persist_races_with_concurrent_add() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        &dir.path().join("skills-lock.json"),
        r#"{"version":1,"skills":{"alpha":{"source":"org/alpha","sourceType":"github","computedHash":"old-hash"}}}"#,
    );
    let dir_path = dir.path().to_path_buf();
    let reader = {
        let dir_path = dir_path.clone();
        std::thread::spawn(move || read_local_lock(Some(&dir_path), true).unwrap())
    };
    let writer = std::thread::spawn(move || {
        add_skill_to_local_lock(
            "beta",
            &entry("org/beta", "github", "hash-beta"),
            Some(&dir_path),
        )
        .unwrap();
    });
    reader.join().unwrap();
    writer.join().unwrap();

    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("skills-lock.json")).unwrap())
            .unwrap();
    assert_eq!(lock["version"], 2);
    let mut keys: Vec<&str> = lock["skills"]
        .as_object()
        .unwrap()
        .keys()
        .map(|k| k.as_str())
        .collect();
    keys.sort();
    assert_eq!(keys, vec!["alpha", "beta"]);
}

// upstream #2544: batched addSkillsToLocalLock skip-write when unchanged.
#[test]
fn add_skills_batch_writes_once_and_skips_when_unchanged() {
    use skills::lock::local::add_skills_to_local_lock;
    let dir = tempfile::tempdir().unwrap();
    let local_source = dir.path().join("skills/a");

    let wrote = add_skills_to_local_lock(
        &[
            ("skill-a".to_string(), entry("org/a", "github", "aaa")),
            (
                "local-a".to_string(),
                entry(&local_source.to_string_lossy(), "local", "bbb"),
            ),
            ("__proto__".to_string(), entry("org/p", "github", "ppp")),
        ],
        Some(dir.path()),
    )
    .unwrap();
    assert!(wrote);

    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("skills-lock.json")).unwrap())
            .unwrap();
    assert!(lock["skills"]
        .as_object()
        .unwrap()
        .contains_key("__proto__"));
    assert_eq!(lock["skills"]["__proto__"]["source"], "org/p");

    let before = fs::read_to_string(dir.path().join("skills-lock.json")).unwrap();
    let wrote_again = add_skills_to_local_lock(
        &[
            ("skill-a".to_string(), entry("org/a", "github", "aaa")),
            (
                "local-a".to_string(),
                entry(&local_source.to_string_lossy(), "local", "bbb"),
            ),
        ],
        Some(dir.path()),
    )
    .unwrap();
    assert!(!wrote_again);
    assert_eq!(
        fs::read_to_string(dir.path().join("skills-lock.json")).unwrap(),
        before
    );
}
