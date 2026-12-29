mod common;
use common::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{PathBuf, MAIN_SEPARATOR};
use std::process::Command;

/// Minimal HTTP/1.1 server on a thread, mirroring the upstream `createServer` fixture.
use common::{Resp, TestServer};

fn alpha_content(version: &str) -> String {
    format!("---\nname: alpha\ndescription: alpha\n---\n{version}\n")
}

fn wk_server(skill: &str, description: &str) -> TestServer {
    let server = TestServer::routes();
    server.set_resp(
        "/.well-known/agent-skills/index.json",
        Resp::json(
            200,
            serde_json::json!({"skills": [{"name": skill, "description": description, "files": ["SKILL.md"]}]}),
        ),
    );
    server.set_text(
        &format!("/.well-known/agent-skills/{skill}/SKILL.md"),
        200,
        &alpha_content("v1"),
    );
    server
}

// #1718: update refreshes a skill where it is installed and adds no agent links.
struct Fx {
    _root: tempfile::TempDir,
    root_path: PathBuf,
    project: PathBuf,
    repo: PathBuf,
    repo_url: String,
}

impl Fx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();
        let project = root_path.join("project");
        let repo = root_path.join("repo");
        let fx = Self {
            repo_url: file_url(&repo),
            _root: root,
            root_path,
            project,
            repo,
        };
        fs::create_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha"))).unwrap();
        let out = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&fx.repo)
            .output()
            .unwrap();
        assert!(out.status.success());
        fx.publish("v1");
        fs::create_dir_all(fx.project.join(".claude")).unwrap();
        fx
    }

    fn publish(&self, body: &str) {
        write_file(
            &self.repo.join(format!(
                "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            )),
            &format!("---\nname: alpha\ndescription: alpha\n---\n{body}\n"),
        );
        for args in [&["add", "."][..], &["commit", "-q", "-m", body][..]] {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&self.repo)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    fn add(&self, flags: &[&str]) -> CliResult {
        let mut args = vec![
            "add",
            &self.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "universal",
            "-y",
        ];
        args.extend_from_slice(flags);
        run_cli(&args, Some(&self.project), None, None, None)
    }

    /// Install, let a new agent appear in the project, then update to v2.
    fn update_after_new_agent(&self) {
        fs::create_dir_all(self.project.join(".continue")).unwrap();
        self.publish("v2");
        assert_eq!(
            run_cli(&["update", "-y"], Some(&self.project), None, None, None).exit_code,
            0
        );
    }

    fn assert_absent(&self, rel: &str) {
        assert!(!self.project.join(rel).exists());
    }

    fn assert_symlink(&self, rel: &str, expected: bool) {
        assert_eq!(
            fs::symlink_metadata(self.project.join(rel))
                .unwrap()
                .file_type()
                .is_symlink(),
            expected
        );
    }

    fn assert_skill_contains(&self, rel: &str, needle: &str) {
        assert!(self.skill_md(rel).contains(needle));
    }

    fn skill_md(&self, dir: &str) -> String {
        fs::read_to_string(self.project.join(dir).join("SKILL.md")).unwrap()
    }

    #[cfg(unix)]
    fn link_outside_skills_dir(&self, agent_dir: &str, with_skill_md: bool) -> (PathBuf, PathBuf) {
        let outside = self.root_path.join("outside");
        let external_skill = outside.join("alpha");
        write_file(&external_skill.join("sentinel.txt"), "keep me\n");
        if with_skill_md {
            write_file(
                &external_skill.join("SKILL.md"),
                "---\nname: alpha\ndescription: external\n---\nexternal sentinel\n",
            );
        }
        fs::create_dir_all(self.project.join(agent_dir)).unwrap();
        symlink(&outside, self.project.join(agent_dir).join("skills")).unwrap();
        (outside, external_skill)
    }
}

#[test]
fn refreshes_the_shared_copy_without_linking_newly_detected_agents() {
    let fx = Fx::new();
    assert_eq!(fx.add(&[]).exit_code, 0);
    fx.update_after_new_agent();
    fx.assert_absent(&format!(
        ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_symlink(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        true,
    );
    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
}

#[test]
fn refreshes_only_the_agent_folders_that_hold_a_copy() {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--copy"]).exit_code, 0);
    fx.update_after_new_agent();
    fx.assert_absent(&format!(
        ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_symlink(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        false,
    );
    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    fx.assert_skill_contains(
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
}

#[test]
fn refreshes_a_copied_agent_skill_after_install_copy_without_recording_the_mode() {
    let fx = Fx::new();
    fs::create_dir_all(fx.project.join(".continue")).unwrap();
    let cli = |args: &[&str]| run_cli(args, Some(&fx.project), None, None, None);
    let rel = |agent: &str| format!("{agent}{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha");
    assert_ok(&cli(&[
        "add",
        &fx.repo_url,
        "--skill",
        "alpha",
        "-a",
        "claude-code",
        "continue",
        "universal",
        "-y",
    ]));
    fx.assert_symlink(&rel(".claude"), true);
    fx.assert_symlink(&rel(".continue"), true);
    let lock_path = fx.project.join("skills-lock.json");
    let before = read_text(&lock_path);
    assert!(!before.contains("installMode"));
    assert_ok(&cli(&["install", "--copy", "-a", "claude-code"]));
    fx.assert_symlink(&rel(".claude"), false);
    assert_eq!(read_text(&lock_path), before);
    fx.assert_skill_contains(&rel(".claude"), "v1");
    fx.assert_skill_contains(&rel(".agents"), "v1");

    fs::create_dir_all(fx.project.join(".adal")).unwrap();
    fx.publish("v2");
    assert_ok(&cli(&["update", "-y"]));

    for agent in [".agents", ".claude", ".continue"] {
        fx.assert_skill_contains(&rel(agent), "v2");
    }
    fx.assert_symlink(&rel(".continue"), true);
    fx.assert_symlink(&rel(".claude"), false);
    fx.assert_absent(&rel(".adal"));
    assert!(!read_text(&lock_path).contains("installMode"));
}

#[test]
fn finds_a_renamed_skill_under_its_installed_name() {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--rename", "beta"]).exit_code, 0);
    fx.update_after_new_agent();
    fx.assert_absent(&format!(
        ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"
    ));
    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"),
        "v2",
    );
}

#[test]
fn refreshes_a_default_copy_single_agent_install_without_adding_newly_detected_agents() {
    let fx = Fx::new();
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    fx.update_after_new_agent();
    fx.assert_absent(&format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_absent(&format!(
        ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_symlink(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        false,
    );
    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
}

#[test]
fn refreshes_a_subagent_only_eve_copy_install_without_adding_other_agents() {
    let fx = Fx::new();
    fs::create_dir_all(fx.project.join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
    )))
    .unwrap();
    write_file(
        &fx.project.join("package.json"),
        &serde_json::json!({"dependencies": {"eve": "1"}}).to_string(),
    );
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "eve",
            "--subagent",
            "research",
            "--copy",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    fx.update_after_new_agent();
    fx.assert_absent(&format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_absent(&format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_absent(&format!(
        ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_absent(&format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"));
    fx.assert_skill_contains(&format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"), "v2");
}

#[test]
fn refreshes_a_root_only_eve_install_alongside_universal_without_adding_other_agents() {
    let fx = Fx::new();
    fs::create_dir_all(fx.project.join("agent")).unwrap();
    write_file(
        &fx.project.join("package.json"),
        &serde_json::json!({"dependencies": {"eve": "1"}}).to_string(),
    );
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "eve",
            "universal",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    fx.update_after_new_agent();
    fx.assert_absent(&format!(
        ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_skill_contains(
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    fx.assert_skill_contains(
        &format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
}

#[test]
fn refreshes_independent_copies_for_well_known_copy_installs() {
    let fx = Fx::new();
    let server = wk_server("alpha", "alpha");
    let installed = run_cli_async(
        &[
            "add",
            &server.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "universal",
            "--copy",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
    );
    assert_eq!(
        installed.exit_code, 0,
        "{}{}",
        installed.stdout, installed.stderr
    );

    fs::create_dir_all(fx.project.join(".continue")).unwrap();
    server.set_text(
        "/.well-known/agent-skills/alpha/SKILL.md",
        200,
        &alpha_content("v2"),
    );
    let updated = run_cli_async(&["update", "-p", "-y"], Some(&fx.project), None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    fx.assert_absent(&format!(
        ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fx.assert_symlink(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        false,
    );
    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    fx.assert_skill_contains(
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
}

#[cfg(unix)]
fn ignores_a_symlinked_undetected_agent_parent(with_skill_md: bool) {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--copy"]).exit_code, 0);
    let (_outside, external_skill) = fx.link_outside_skills_dir(".aider-desk", with_skill_md);

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    fx.assert_skill_contains(
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    if with_skill_md {
        assert!(fs::read_to_string(external_skill.join("SKILL.md"))
            .unwrap()
            .contains("external sentinel"));
    } else {
        assert!(!external_skill.join("SKILL.md").exists());
    }
}

#[cfg(unix)]
#[test]
fn ignores_a_symlinked_undetected_agent_parent_pointing_outside_with_skill_md() {
    ignores_a_symlinked_undetected_agent_parent(true);
}

#[cfg(unix)]
#[test]
fn ignores_a_symlinked_undetected_agent_parent_pointing_outside_without_skill_md() {
    ignores_a_symlinked_undetected_agent_parent(false);
}

#[cfg(unix)]
#[test]
fn does_not_select_an_escaped_symlinked_agent_copy_even_when_no_other_copy_exists() {
    let fx = Fx::new();
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "--copy",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    let _ = fs::remove_dir_all(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )));
    let (_outside, external_skill) = fx.link_outside_skills_dir(".aider-desk", true);

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    assert!(fs::read_to_string(external_skill.join("SKILL.md"))
        .unwrap()
        .contains("external sentinel"));
}

#[test]
fn does_not_overwrite_arbitrary_non_skill_files_or_directories_in_undetected_agent_paths() {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--copy"]).exit_code, 0);

    let non_skill_dir = fx.project.join(format!(
        ".aider-desk{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    write_file(&non_skill_dir.join("notes.txt"), "not a skill\n");

    let regular_file = fx
        .project
        .join(format!(".goose{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"));
    write_file(&regular_file, "plain file\n");

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    assert_eq!(
        fs::read_to_string(non_skill_dir.join("notes.txt")).unwrap(),
        "not a skill\n"
    );
    assert!(!non_skill_dir.join("SKILL.md").exists());
    assert!(fs::symlink_metadata(&regular_file).unwrap().is_file());
    assert_eq!(fs::read_to_string(&regular_file).unwrap(), "plain file\n");
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_symlinked_eve_skills_parent_outside_the_project() {
    let fx = Fx::new();
    assert_eq!(fx.add(&[]).exit_code, 0);
    let (outside, external_skill) = fx.link_outside_skills_dir("agent", true);
    write_file(&outside.join("alpha.md"), "external eve flat\n");

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    fx.assert_skill_contains(
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    assert!(fs::read_to_string(external_skill.join("SKILL.md"))
        .unwrap()
        .contains("external sentinel"));
    assert_eq!(
        fs::read_to_string(outside.join("alpha.md")).unwrap(),
        "external eve flat\n"
    );
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_symlinked_canonical_skills_parent_outside_the_project() {
    let fx = Fx::new();
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    let (_outside, external_skill) = fx.link_outside_skills_dir(".agents", true);

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    fx.assert_skill_contains(
        &format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"),
        "v2",
    );
    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    assert!(fs::read_to_string(external_skill.join("SKILL.md"))
        .unwrap()
        .contains("external sentinel"));
}

#[test]
fn update_respects_configured_agent_limits_when_restoring_a_missing_skill() {
    for (rule, flags) in [
        ("exclude: [claude-code]", Vec::<&str>::new()),
        ("include: [codex]", vec!["--copy"]),
    ] {
        let fx = Fx::new();
        write_file(
            &fx.project.join("skills.config.yaml"),
            &format!("agents:\n  {rule}\n"),
        );
        let mut add_args: Vec<&str> =
            vec!["add", &fx.repo_url, "--skill", "alpha", "-a", "codex", "-y"];
        add_args.extend_from_slice(&flags);
        let added = run_cli(&add_args, Some(&fx.project), None, None, None);
        assert_eq!(
            added.exit_code, 0,
            "{rule}: {} {}",
            added.stdout, added.stderr
        );

        fs::remove_dir_all(fx.project.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        )))
        .unwrap();

        let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
        assert_eq!(
            updated.exit_code, 0,
            "{rule}: {} {}",
            updated.stdout, updated.stderr
        );
        let restored = fx.project.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ));
        assert!(
            fs::read_to_string(&restored).unwrap().contains("v1"),
            "{rule}"
        );
        let lock: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(fx.project.join("skills-lock.json")).unwrap())
                .unwrap();
        assert!(lock["skills"].get("alpha").is_some(), "{rule}: {lock}");
        assert!(
            fs::symlink_metadata(fx.project.join(format!(
                ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
            )))
            .is_err(),
            "{rule}"
        );
    }
}
