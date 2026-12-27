mod common;
use common::*;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.email=a@b.c", "-c", "user.name=t"])
        .args(args)
        .current_dir(repo)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn write_upstream(repo: &Path, name: &str, body: &str) {
    write_file(
        &repo.join("skills").join(name).join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: the {name} skill\nlicense: MIT\n---\n{body}\n"),
    );
}

fn commit(repo: &Path) {
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", "skills"]);
}

struct Fixture {
    _root: tempfile::TempDir,
    repo: PathBuf,
    project: PathBuf,
    home: PathBuf,
    repo_url: String,
}

fn setup() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let project = root.path().join("project");
    let home = root.path().join("home");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(project.join(".claude")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    // Keep fixture checkouts independent of Git's native line-ending defaults.
    write_file(&repo.join(".gitattributes"), "*.md text eol=lf\n");
    write_upstream(&repo, "alpha", "# alpha v1");
    write_upstream(&repo, "gamma", "# gamma");
    git(&repo, &["init", "-q"]);
    commit(&repo);
    let repo_url = format!("file://{}", repo.display());
    Fixture {
        _root: root,
        repo,
        project,
        home,
        repo_url,
    }
}

fn cli(f: &Fixture, args: &[&str]) -> CliResult {
    run_cli(
        args,
        Some(&f.project),
        Some(&env_of(&[("HOME", f.home.to_str().unwrap())])),
        None,
        None,
    )
}

fn read_text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn read_lock(f: &Fixture) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(f.project.join("skills-lock.json")).unwrap())
        .unwrap()
}

fn claude_skill(f: &Fixture, name: &str) -> PathBuf {
    f.project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(name)
        .join("SKILL.md")
}

fn add_renamed(f: &Fixture, extra: &[&str]) -> CliResult {
    let mut args: Vec<&str> = vec![
        "add",
        f.repo_url.as_str(),
        "--skill",
        "alpha",
        "--rename",
        "beta",
        "-a",
        "claude-code",
        "-y",
    ];
    args.extend_from_slice(extra);
    cli(f, &args)
}

// Restore re-fetches git sources by URL + subpath, which file:// repos do not
// support, so restore tests install from the local path instead.
fn add_local_renamed(f: &Fixture) -> CliResult {
    cli(
        f,
        &[
            "add",
            f.repo.to_str().unwrap(),
            "--skill",
            "alpha",
            "--rename",
            "beta",
            "-a",
            "claude-code",
            "-y",
        ],
    )
}

#[test]
fn installs_the_skill_under_the_new_name_and_records_the_source_name() {
    let f = setup();

    let result = add_renamed(&f, &[]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(!f
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert_eq!(
        read_text(&claude_skill(&f, "beta")),
        "---\nname: beta\ndescription: the alpha skill\nlicense: MIT\n---\n# alpha v1\n"
    );
    let lock = read_lock(&f);
    let keys: Vec<&str> = lock["skills"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["beta"]);
    assert_eq!(lock["skills"]["beta"]["skillName"], "alpha");
    assert_eq!(lock["skills"]["beta"]["skillPath"], "skills/alpha/SKILL.md");
}

#[test]
fn verifies_the_renamed_copy_against_the_lock_hash() {
    let f = setup();
    assert_eq!(
        cli(
            &f,
            &[
                "add",
                f.repo_url.as_str(),
                "--skill",
                "alpha",
                "--rename",
                "beta",
                "-a",
                "codex",
                "-y"
            ]
        )
        .exit_code,
        0
    );

    let listed: serde_json::Value =
        serde_json::from_str(&cli(&f, &["list", "--json"]).stdout).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["name"], "beta");
    assert_eq!(listed[0]["status"], "tracked");

    let check = cli(&f, &["check"]);
    assert_stdout_not_contains(&check, "differ from skills-lock.json");
    assert_eq!(
        check.exit_code, 0,
        "stdout={} stderr={}",
        check.stdout, check.stderr
    );

    let restore = cli(&f, &["experimental_install", "--frozen-lockfile"]);
    assert_eq!(
        restore.exit_code, 0,
        "stdout={} stderr={}",
        restore.stdout, restore.stderr
    );
    assert!(
        format!("{}{}", restore.stdout, restore.stderr).contains("1 skill already installed"),
        "stdout={} stderr={}",
        restore.stdout,
        restore.stderr
    );
}

#[test]
fn rewrites_the_shared_copy_and_links_agents_to_it_in_symlink_mode() {
    let f = setup();

    let result = cli(
        &f,
        &[
            "add",
            f.repo_url.as_str(),
            "--skill",
            "alpha",
            "--rename",
            "beta",
            "-a",
            "claude-code",
            "-a",
            "codex",
            "-y",
        ],
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let canonical = f.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
    ));
    assert!(read_text(&canonical).contains("name: beta\n"));
    let link = std::fs::symlink_metadata(
        f.project
            .join(format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta")),
    )
    .unwrap();
    assert!(link.file_type().is_symlink());
    assert!(read_text(&claude_skill(&f, "beta")).contains("name: beta\n"));
    assert!(read_text(&f.repo.join(format!(
        "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .contains("name: alpha\n"));
}

#[test]
fn keeps_the_new_name_when_the_skill_is_updated() {
    let f = setup();
    assert_eq!(add_renamed(&f, &[]).exit_code, 0);
    write_upstream(&f.repo, "alpha", "# alpha v2");
    commit(&f.repo);

    let check = cli(&f, &["check"]);
    assert_stdout_contains(&check, "beta has an update");

    let result = cli(&f, &["update", "-y"]);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_stdout_contains(&result, "Updated beta");
    let installed = read_text(&claude_skill(&f, "beta"));
    assert!(installed.contains("name: beta\n"));
    assert!(installed.contains("# alpha v2"));
    assert!(!f
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert_eq!(read_lock(&f)["skills"]["beta"]["skillName"], "alpha");
    assert!(cli(&f, &["update", "-y"])
        .stdout
        .contains("All project skills are up to date"));
}

#[test]
fn restores_the_skill_under_the_new_name_from_skills_lock_json() {
    let f = setup();
    assert_eq!(add_local_renamed(&f).exit_code, 0);
    let lock_before = read_lock(&f);
    std::fs::remove_dir_all(f.project.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();

    let result = cli(&f, &["experimental_install", "--agent", "claude-code"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(read_text(&claude_skill(&f, "beta")).contains("name: beta\n"));
    assert!(!f
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert_eq!(read_lock(&f), lock_before);
}

#[test]
fn restores_with_frozen_lockfile() {
    for source in ["alpha", "Beta"] {
        let f = setup();
        write_upstream(&f.repo, source, "# source");
        let added = cli(
            &f,
            &[
                "add",
                f.repo.to_str().unwrap(),
                "--skill",
                source,
                "--rename",
                "beta",
                "-a",
                "claude-code",
                "-y",
            ],
        );
        assert_eq!(
            added.exit_code, 0,
            "{source}: {} {}",
            added.stdout, added.stderr
        );
        std::fs::remove_dir_all(f.project.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();

        let result = cli(
            &f,
            &[
                "experimental_install",
                "--agent",
                "claude-code",
                "--frozen-lockfile",
            ],
        );

        assert_eq!(
            result.exit_code, 0,
            "{source}: stdout={} stderr={}",
            result.stdout, result.stderr
        );
        assert!(
            read_text(&claude_skill(&f, "beta")).contains("name: beta\n"),
            "{source}"
        );
    }
}

#[test]
fn can_install_the_same_skill_both_as_is_and_renamed() {
    let f = setup();
    assert_eq!(add_local_renamed(&f).exit_code, 0);
    assert_eq!(
        cli(
            &f,
            &[
                "add",
                f.repo.to_str().unwrap(),
                "--skill",
                "alpha",
                "-a",
                "claude-code",
                "-y"
            ]
        )
        .exit_code,
        0
    );
    std::fs::remove_dir_all(f.project.join(format!(".claude{MAIN_SEPARATOR}skills"))).unwrap();

    let result = cli(&f, &["experimental_install", "--agent", "claude-code"]);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(read_text(&claude_skill(&f, "beta")).contains("name: beta\n"));
    assert!(read_text(&claude_skill(&f, "alpha")).contains("name: alpha\n"));
}

#[test]
fn shows_the_source_name_in_list() {
    let f = setup();
    assert_eq!(add_renamed(&f, &[]).exit_code, 0);

    assert!(cli(&f, &["list"]).stdout.contains("(renamed from alpha)"));
    let json: serde_json::Value =
        serde_json::from_str(&cli(&f, &["list", "--json"]).stdout).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 1);
    assert_eq!(json[0]["name"], "beta");
    assert_eq!(json[0]["renamedFrom"], "alpha");
}

#[test]
fn removes_the_skill_by_its_new_name() {
    let f = setup();
    assert_eq!(add_renamed(&f, &[]).exit_code, 0);

    assert_eq!(cli(&f, &["remove", "beta", "-y"]).exit_code, 0);

    assert!(!f
        .project
        .join(format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
    assert_eq!(read_lock(&f)["skills"].as_object().unwrap().len(), 0);
}

#[test]
fn refuses_to_rename_more_than_one_skill() {
    let f = setup();

    let result = cli(
        &f,
        &["add", f.repo_url.as_str(), "--all", "--rename", "beta"],
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(format!("{}{}", result.stdout, result.stderr).contains("--rename installs one skill"));
    assert!(!f.project.join("skills-lock.json").exists());
}

#[test]
fn reports_a_rename_failure_after_selecting_with_a_missing_skill() {
    let f = setup();
    write_upstream(&f.repo, "beta", "# beta");

    let result = cli(
        &f,
        &[
            "add",
            f.repo.to_str().unwrap(),
            "--skill",
            "alpha",
            "gamma",
            "missing",
            "--rename",
            "renamed",
            "-a",
            "universal",
            "-y",
            "--json",
        ],
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let payload: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    let arr = payload.as_array().unwrap();
    assert_eq!(arr.len(), 2, "payload={payload}");
    assert_eq!(
        arr[0],
        serde_json::json!({"name":"missing","status":"skipped","reason":"No matching skill found in source"})
    );
    assert_eq!(arr[1]["status"], "failed");
    assert!(
        arr[1]["error"]
            .as_str()
            .unwrap()
            .contains("--rename installs one skill"),
        "payload={payload}"
    );
    assert!(!f.project.join("skills-lock.json").exists());
}

#[test]
fn reports_a_rename_failure_after_selecting_with_an_excluded_and_a_missing_skill() {
    let f = setup();
    write_upstream(&f.repo, "beta", "# beta");

    let result = cli(
        &f,
        &[
            "add",
            f.repo.to_str().unwrap(),
            "--skill",
            "alpha",
            "beta",
            "gamma",
            "missing",
            "--exclude",
            "beta",
            "--rename",
            "renamed",
            "-a",
            "universal",
            "-y",
            "--json",
        ],
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let payload: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    let arr = payload.as_array().unwrap();
    assert_eq!(arr.len(), 3, "payload={payload}");
    assert_eq!(
        arr[0],
        serde_json::json!({"name":"beta","status":"skipped","reason":"Excluded by --exclude"})
    );
    assert_eq!(
        arr[1],
        serde_json::json!({"name":"missing","status":"skipped","reason":"No matching skill found in source"})
    );
    assert_eq!(arr[2]["status"], "failed");
    assert!(
        arr[2]["error"]
            .as_str()
            .unwrap()
            .contains("--rename installs one skill"),
        "payload={payload}"
    );
    assert!(!f.project.join("skills-lock.json").exists());
}

#[test]
fn refuses_a_name_that_is_not_a_safe_folder_name() {
    let f = setup();

    let result = cli(
        &f,
        &[
            "add",
            f.repo_url.as_str(),
            "--skill",
            "alpha",
            "--rename",
            "Bad Name",
            "-y",
        ],
    );

    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("--rename must be a skill name"),
        "combined={combined}"
    );
    assert!(combined.contains("bad-name"), "combined={combined}");
}
