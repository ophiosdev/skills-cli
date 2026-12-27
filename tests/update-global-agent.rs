mod common;
use common::*;
use std::collections::HashMap;
use std::fs;
use std::path::{PathBuf, MAIN_SEPARATOR};
use std::process::Command;

fn skill_content(version: &str) -> String {
    format!("---\nname: scope-skill\ndescription: Update regression\n---\n\n# {version}\n")
}

/// Minimal HTTP/1.1 server on a thread, mirroring the upstream `createServer` fixture.
use common::{Resp, TestServer};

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
        &skill_content("v1"),
    );
    server
}

struct Fx {
    _root: tempfile::TempDir,
    root_path: PathBuf,
    home: PathBuf,
    project: PathBuf,
    external_grok_skill: PathBuf,
    server: TestServer,
}

impl Fx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();
        let home = root_path.join("home");
        let project = root_path.join("project");
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::create_dir_all(&project).unwrap();
        let external_grok_home = root_path.join("external-grok");
        let external_grok_skill =
            external_grok_home.join(format!("skills{MAIN_SEPARATOR}scope-skill"));
        write_file(&external_grok_skill.join("SKILL.md"), "external sentinel\n");
        let server = wk_server("scope-skill", "Update regression");
        Self {
            _root: root,
            root_path,
            home,
            project,
            external_grok_skill,
            server,
        }
    }

    fn env(&self, _grok_home: &std::path::Path, codex_ci: bool) -> HashMap<String, String> {
        // upstream harness: `vi.stubEnv('GROK_HOME', external)` in the test process is
        // dropped by the subprocess env allowlist and then forced to
        // `home/.grok` by createTestHomeEnvironment, so the CLI never sees the
        // external home. Passing it through here made update treat the sentinel
        // dir as an installed Grok copy. Keep the upstream semantics: HOME only.
        let mut env = env_of(&[("HOME", self.home.to_str().unwrap())]);
        if codex_ci {
            env.insert("CODEX_CI".into(), "1".into());
        }
        env
    }
}

fn skipping_notices(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|l| l.contains("Skipping ") && l.contains(": no global skills directory"))
        .map(|l| l.to_string())
        .collect()
}

fn updates_installed_files_without_unsupported_targets(detected: &str) {
    let fx = Fx::new();
    let grok_home = fx.root_path.join("external-grok");
    if detected == "eve and codex" {
        fs::create_dir_all(fx.project.join("agent")).unwrap();
        write_file(
            &fx.project.join("package.json"),
            &serde_json::json!({"dependencies": {"eve": "1"}}).to_string(),
        );
    }
    let env = fx.env(&grok_home, detected == "agent context");
    let add = run_cli_async(
        &[
            "add",
            &fx.server.url,
            "-g",
            "-y",
            "--agent",
            "codex",
            "--copy",
        ],
        Some(&fx.project),
        Some(&env),
        Some(30000),
    );
    assert_eq!(add.exit_code, 0, "{}{}", add.stdout, add.stderr);

    let installed = fx.home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}scope-skill{MAIN_SEPARATOR}SKILL.md"
    ));
    let lock = fx
        .home
        .join(".local")
        .join("state")
        .join("skills")
        .join(".skill-lock.json");
    let lock_value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&lock).unwrap()).unwrap();
    let original_digest = lock_value["skills"]["scope-skill"]["wellKnownDigest"].clone();
    assert!(fs::read_to_string(&installed).unwrap().contains("# v1"));

    let _ = fs::remove_dir_all(fx.home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}scope-skill"
    )));
    fx.server.set_text(
        "/.well-known/agent-skills/scope-skill/SKILL.md",
        200,
        &skill_content("v2"),
    );
    let update = run_cli_async(
        &["update", "-g", "-y"],
        Some(&fx.project),
        Some(&env),
        Some(30000),
    );
    let output = format!("{}{}", update.stdout, update.stderr);

    assert_eq!(update.exit_code, 0, "{output}");
    assert!(output.contains("Updated scope-skill"), "{output}");
    assert!(
        !output.contains("does not support global skill installation"),
        "{output}"
    );
    let notices = skipping_notices(&output);
    if detected == "eve and codex" {
        assert_eq!(notices.len(), 1, "{output}");
        assert!(
            notices[0]
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == "Eve"),
            "{}",
            notices[0]
        );
    } else {
        assert!(!output.contains("no global skills directory"), "{output}");
    }
    assert!(fs::read_to_string(&installed).unwrap().contains("# v2"));
    assert!(!fs::symlink_metadata(&fx.external_grok_skill)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        fs::read_to_string(fx.external_grok_skill.join("SKILL.md")).unwrap(),
        "external sentinel\n"
    );
    let new_digest = serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&lock).unwrap())
        .unwrap()["skills"]["scope-skill"]["wellKnownDigest"]
        .clone();
    assert_ne!(new_digest, original_digest);
}

#[test]
fn updates_installed_files_without_unsupported_targets_when_detecting_codex() {
    updates_installed_files_without_unsupported_targets("codex");
}

#[test]
fn updates_installed_files_without_unsupported_targets_when_detecting_eve_and_codex() {
    updates_installed_files_without_unsupported_targets("eve and codex");
}

#[test]
fn updates_installed_files_without_unsupported_targets_when_detecting_agent_context() {
    updates_installed_files_without_unsupported_targets("agent context");
}

#[test]
fn preserves_project_updates_to_the_eve_root_and_recorded_subagent() {
    let root = tempfile::tempdir().expect("tempdir");
    let root_path = root.path().to_path_buf();
    let repo = root_path.join("repo");
    let project = root_path.join("project");
    let home = root_path.join("home");
    fs::create_dir_all(repo.join(format!("skills{MAIN_SEPARATOR}scope-skill"))).unwrap();
    fs::create_dir_all(project.join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
    )))
    .unwrap();
    fs::create_dir_all(&home).unwrap();
    write_file(
        &project.join("package.json"),
        &serde_json::json!({"dependencies": {"eve": "1"}}).to_string(),
    );
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let publish = |version: &str| {
        write_file(
            &repo.join(format!(
                "skills{MAIN_SEPARATOR}scope-skill{MAIN_SEPARATOR}SKILL.md"
            )),
            &skill_content(version),
        );
        git(&["add", "."]);
        git(&["commit", "-qm", version]);
    };
    git(&["init", "-q"]);
    publish("v1");

    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let source = file_url(&repo);
    let add = run_cli(
        &[
            "add",
            &source,
            "-y",
            "--agent",
            "eve",
            "--subagent",
            "root",
            "research",
        ],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(add.exit_code, 0, "{}{}", add.stdout, add.stderr);
    let root_skill = project.join(format!(
        "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}scope-skill{MAIN_SEPARATOR}SKILL.md"
    ));
    let subagent_skill = project.join(format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}scope-skill{MAIN_SEPARATOR}SKILL.md"));
    assert!(fs::read_to_string(&root_skill).unwrap().contains("# v1"));
    assert!(fs::read_to_string(&subagent_skill)
        .unwrap()
        .contains("# v1"));

    publish("v2");
    let update = run_cli(
        &["update", "-p", "-y"],
        Some(&project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(update.exit_code, 0, "{}{}", update.stdout, update.stderr);
    assert!(fs::read_to_string(&root_skill).unwrap().contains("# v2"));
    assert!(fs::read_to_string(&subagent_skill)
        .unwrap()
        .contains("# v2"));
}
