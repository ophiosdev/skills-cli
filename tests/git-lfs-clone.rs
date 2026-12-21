//! Ported from referenences/vendor/skills/tests/git-lfs-clone.test
//!
//! Faithful upstream arrangement: a source repo tracking `*.bin` with the LFS
//! filter, a global config whose LFS filter executable deliberately does
//! not exist, and caller env (`GIT_CONFIG_COUNT` credential.helper,
//! `EDITOR=false`, `PAGER=cat`) that cloneRepo must tolerate. The clone
//! succeeds because cloneRepo overrides `filter.lfs.*` (and sets
//! `GIT_LFS_SKIP_SMUDGE=1`), so the missing executable is never invoked
//! and `asset.bin` lands byte-identical to `HEAD:asset.bin`.
//!
//! Note: this box actually has `git-lfs` installed (`/usr/bin/git-lfs`,
//! contrary to the task brief) — the arrangement still exercises the
//! missing-executable global config exactly as written, and cloneRepo's
//! `filter.lfs.*` overrides (+ `GIT_LFS_SKIP_SMUDGE=1`) mean the real
//! git-lfs is never invoked either; the assertion is on cloned content.
//!
//! Env mutation is serialized on `ENV_LOCK` and restored on drop (upstream
//! saves/restores the same keys in `afterEach`).
use skills::sources::git::{cleanup_temp_dir, clone_repo, CloneOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

const ENV_KEYS: &[&str] = &[
    "EDITOR",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_KEY_0",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_VALUE_0",
    "PAGER",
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

fn fixture_env(home: &Path) -> Vec<(String, String)> {
    vec![
        (
            "PATH".to_string(),
            std::env::var("PATH").unwrap_or_default(),
        ),
        ("HOME".to_string(), home.to_string_lossy().into_owned()),
        ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
    ]
}

/// upstream `runGit`: spawn git, fail the test on a non-zero exit.
fn run_git(args: &[&str], cwd: Option<&Path>, home: &Path) {
    let output = Command::new("git")
        .args(args)
        .env_clear()
        .envs(fixture_env(home))
        .current_dir(cwd.unwrap_or(home))
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_git_output(args: &[&str], cwd: &Path, home: &Path) -> String {
    let output = Command::new("git")
        .args(args)
        .env_clear()
        .envs(fixture_env(home))
        .current_dir(cwd)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn clones_successfully_when_configured_lfs_filter_executable_is_unavailable() {
    let env = EnvGuard::new();
    let root = tempfile::tempdir().expect("temp root");
    let root_path: PathBuf = root.path().to_path_buf();
    let home = root_path.join("home");
    std::fs::create_dir_all(&home).expect("mkdir home");
    let source = root_path.join("source");
    let global_config = root_path.join("global.gitconfig");

    let source_str = source.to_string_lossy().into_owned();
    run_git(&["init", &source_str], None, &home);
    run_git(
        &["config", "user.email", "skills-test@example.com"],
        Some(&source),
        &home,
    );
    run_git(
        &["config", "user.name", "Skills Test"],
        Some(&source),
        &home,
    );
    std::fs::write(source.join(".gitattributes"), "*.bin filter=lfs\n")
        .expect("write .gitattributes");
    std::fs::write(source.join("asset.bin"), "not-an-lfs-pointer\n").expect("write asset.bin");
    run_git(&["add", "."], Some(&source), &home);
    run_git(&["commit", "-m", "fixture"], Some(&source), &home);
    let expected_contents = run_git_output(&["show", "HEAD:asset.bin"], &source, &home);

    // Without cloneRepo's command-level overrides, this filter makes checkout
    // fail because the configured executable deliberately does not exist.
    std::fs::write(
        &global_config,
        "[filter \"lfs\"]\n  required = true\n  smudge = skills-test-missing-lfs smudge -- %f\n  clean = skills-test-missing-lfs clean -- %f\n  process = skills-test-missing-lfs filter-process\n",
    )
    .expect("write global config");
    // Preserve callers that inject Git configuration through the environment,
    // including credential helpers commonly supplied by surrounding tooling.
    env.set("GIT_CONFIG_COUNT", "1");
    env.set("GIT_CONFIG_KEY_0", "credential.helper");
    env.set("GIT_CONFIG_VALUE_0", "");
    env.set("GIT_CONFIG_NOSYSTEM", "1");
    env.set("GIT_CONFIG_GLOBAL", &global_config.to_string_lossy());
    // Harmless for clone, but inherited env must reach git unchanged.
    env.set("EDITOR", "false");
    env.set("PAGER", "cat");

    let clone_dir = clone_repo(&source.to_string_lossy(), None, &CloneOptions::default())
        .expect("cloneRepo with missing LFS filter executable");

    let actual_contents =
        std::fs::read_to_string(clone_dir.join("asset.bin")).expect("read cloned asset.bin");
    assert_eq!(
        actual_contents.replace("\r\n", "\n"),
        expected_contents.replace("\r\n", "\n")
    );
    assert_eq!(
        actual_contents.replace("\r\n", "\n"),
        "not-an-lfs-pointer\n"
    );
    cleanup_temp_dir(&clone_dir).expect("cleanup clone dir");
}
