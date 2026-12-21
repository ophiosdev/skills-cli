//! Ported from referenences/vendor/skills/tests/git-transport-allowlist.test
//!
//! Env mutation is serialized on `ENV_LOCK` and restored on drop (upstream saves
//! and restores `GIT_ALLOW_PROTOCOL`, `GIT_CONFIG_GLOBAL`,
//! `GIT_CONFIG_NOSYSTEM`; the fixture also clears caller git-config env so
//! ambient values cannot leak an opt-in into the clone).
//!
//! upstream observes the submodule warning by spying on `console.warn`. There is
//! no console seam for an in-process Rust call, so the warning literal is
//! asserted through the CLI (`skills add` stderr+stdout) against the same
//! parent fixture; the in-process clone asserts the same outcomes the spy
//! accompanied (SKILL.md present, `vendor/secret.txt` absent).
mod common;
use common::{env_of, run_cli};
use skills::sources::git::{cleanup_temp_dir, clone_repo, CloneOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

const ENV_KEYS: &[&str] = &[
    "GIT_ALLOW_PROTOCOL",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_PARAMETERS",
];

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl EnvGuard {
    fn new() -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let saved = ENV_KEYS
            .iter()
            .map(|key| (*key, std::env::var_os(key)))
            .collect();
        Self { _lock: lock, saved }
    }

    fn set(&self, key: &str, value: &str) {
        std::env::set_var(key, value);
    }

    fn remove(&self, key: &str) {
        std::env::remove_var(key);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, old) in &self.saved {
            match old {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

fn run_git(args: &[&str], env: &HashMap<String, String>) -> String {
    let output = Command::new("git")
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn fixture_env(root: &Path) -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert(
        "PATH".to_string(),
        std::env::var("PATH").unwrap_or_default(),
    );
    env.insert(
        "HOME".to_string(),
        root.join("home").to_string_lossy().into_owned(),
    );
    env.insert(
        "GIT_CONFIG_GLOBAL".to_string(),
        root.join("empty.gitconfig").to_string_lossy().into_owned(),
    );
    env.insert("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string());
    env.insert("GIT_AUTHOR_NAME".to_string(), "skills-test".to_string());
    env.insert(
        "GIT_AUTHOR_EMAIL".to_string(),
        "skills-test@example.com".to_string(),
    );
    env.insert("GIT_COMMITTER_NAME".to_string(), "skills-test".to_string());
    env.insert(
        "GIT_COMMITTER_EMAIL".to_string(),
        "skills-test@example.com".to_string(),
    );
    env
}

fn git_in(dir: &Path, args: &[&str], env: &HashMap<String, String>) {
    let output = Command::new("git")
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn overrides_inherited_allowances_for_command_capable_transports() {
    let env = EnvGuard::new();
    let root = tempfile::tempdir().expect("temp root");
    let root_path: PathBuf = root.path().to_path_buf();
    let global_config = root_path.join("global.gitconfig");

    std::fs::write(
        &global_config,
        "[protocol \"skills-test\"]\n  allow = always\n[protocol \"fd\"]\n  allow = always\n",
    )
    .expect("write global config");

    env.set("GIT_CONFIG_GLOBAL", &global_config.to_string_lossy());
    env.set("GIT_CONFIG_NOSYSTEM", "1");
    env.remove("GIT_CONFIG_COUNT");
    env.remove("GIT_CONFIG_PARAMETERS");

    // Pre-assert the global config really carries the allowances, so the
    // rejections below can only come from cloneRepo's own allowlist.
    let mut config_env = HashMap::new();
    config_env.insert(
        "PATH".to_string(),
        std::env::var("PATH").unwrap_or_default(),
    );
    config_env.insert(
        "GIT_CONFIG_GLOBAL".to_string(),
        global_config.to_string_lossy().into_owned(),
    );
    config_env.insert("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string());
    let configured_allowance = run_git(
        &["config", "--global", "--get", "protocol.skills-test.allow"],
        &config_env,
    );
    assert_eq!(configured_allowance.trim(), "always");

    // Make sure user's env doesn't bypass our allow list.
    env.set("GIT_ALLOW_PROTOCOL", "skills-test:ext:fd");

    let err = clone_repo("skills-test::fixture", None, &CloneOptions::default())
        .expect_err("skills-test transport must be rejected");
    assert_eq!(err.code, "SKILLS_GIT_CLONE_FAILED");
    assert!(
        err.message
            .starts_with("Failed to clone skills-test::fixture: "),
        "{err:?}"
    );
    assert!(
        err.message.contains("transport 'skills-test' not allowed"),
        "{err:?}"
    );

    let err = clone_repo(
        "ext::git-remote-skills-test",
        None,
        &CloneOptions::default(),
    )
    .expect_err("ext transport must be rejected");
    assert_eq!(err.code, "SKILLS_UNSUPPORTED_GIT_TRANSPORT");
    assert_eq!(err.message, "Unsupported Git transport: ext");

    let err = clone_repo("fd::3", None, &CloneOptions::default())
        .expect_err("fd transport must be rejected");
    assert_eq!(err.code, "SKILLS_GIT_CLONE_FAILED");
    assert!(
        err.message.starts_with("Failed to clone fd::3: "),
        "{err:?}"
    );
    assert!(
        err.message.contains("transport 'fd' not allowed"),
        "{err:?}"
    );
}

#[test]
fn does_not_clone_file_submodules_declared_by_a_cloned_repository() {
    let env = EnvGuard::new();
    let root = tempfile::tempdir().expect("temp root");
    let root_path: PathBuf = root.path().to_path_buf();
    std::fs::create_dir_all(root_path.join("home")).expect("mkdir home");
    let git_env = fixture_env(&root_path);
    // Test fixtures need the file transport to build the parent repository.
    let mut fixture_only_env = git_env.clone();
    fixture_only_env.insert("GIT_ALLOW_PROTOCOL".to_string(), "file".to_string());
    std::fs::write(root_path.join("empty.gitconfig"), "").expect("write empty global config");

    let child = root_path.join("child");
    let parent = root_path.join("parent");
    for dir in [&child, &parent] {
        std::fs::create_dir_all(dir).expect("mkdir fixture repo");
        git_in(dir, &["init", "-q"], &git_env);
    }
    std::fs::write(child.join("secret.txt"), "local data").expect("write child secret");
    git_in(&child, &["add", "."], &git_env);
    git_in(&child, &["commit", "-q", "-m", "child"], &git_env);

    std::fs::write(
        parent.join("SKILL.md"),
        "---\nname: parent\ndescription: parent\n---\n",
    )
    .expect("write parent SKILL.md");
    git_in(&parent, &["add", "."], &git_env);
    git_in(&parent, &["commit", "-q", "-m", "parent"], &git_env);
    let child_url = format!("file://{}", child.display());
    git_in(
        &parent,
        &["submodule", "add", "-q", &child_url, "vendor"],
        &fixture_only_env,
    );
    git_in(&parent, &["commit", "-q", "-m", "add submodule"], &git_env);

    env.remove("GIT_ALLOW_PROTOCOL");
    env.remove("GIT_CONFIG_COUNT");
    env.remove("GIT_CONFIG_PARAMETERS");
    env.set(
        "GIT_CONFIG_GLOBAL",
        &root_path.join("empty.gitconfig").to_string_lossy(),
    );
    env.set("GIT_CONFIG_NOSYSTEM", "1");

    let parent_url = format!("file://{}", parent.display());

    // The top-level file:// clone succeeds, but its file: submodule is skipped.
    let clone_dir = clone_repo(&parent_url, None, &CloneOptions::default())
        .expect("top-level file:// clone must succeed");
    let skill_md =
        std::fs::read_to_string(clone_dir.join("SKILL.md")).expect("read cloned SKILL.md");
    assert!(skill_md.contains("name: parent"), "{skill_md:?}");
    assert!(!clone_dir.join("vendor").join("secret.txt").exists());
    cleanup_temp_dir(&clone_dir).expect("cleanup clone dir");

    // upstream spies on console.warn here; the CLI run against the same fixture
    // surfaces the warning on stderr instead.
    let project = root_path.join("project");
    std::fs::create_dir_all(&project).expect("mkdir project");
    let empty_config = root_path
        .join("empty.gitconfig")
        .to_string_lossy()
        .into_owned();
    let result = run_cli(
        &[
            "add",
            &parent_url,
            "--skill",
            "parent",
            "-a",
            "opencode",
            "-y",
        ],
        Some(&project),
        Some(&env_of(&[
            ("GIT_CONFIG_GLOBAL", empty_config.as_str()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ])),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        (result.stdout.clone() + &result.stderr).contains(
            "Warning: failed to initialize Git submodules; installed skills may be incomplete."
        ),
        "stdout={} stderr={}",
        result.stdout,
        result.stderr
    );
}
