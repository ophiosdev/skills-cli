//!
//! 20 expanded cases: 3 env-clone rows, 2 `GIT_DIR` refs, hooks, relative
//! `GIT_EXEC_PATH`, 2 env-rebasing unit cases, 8 malformed-parameter rows,
//! 3 template-filter rows. Fixture repos are real local git repos; the
//! fixture `git` helper runs with a cleared env (PATH + isolated HOME +
//! author/committer identity), mirroring upstream `git()`.
//!
//! Env mutation is serialized on `ENV_LOCK` and restored on drop. Each
//! clone test starts from an isolated global config (`empty.gitconfig`)
//! with all other caller git-config env cleared, as in upstream `beforeEach`.
//!
//! `parse_git_config_parameters` returns `Option<Vec<...>>` in Rust:
//! upstream `null` maps to `None` (malformed rows assert exactly that, plus
//! that `git_env_for_other_repo` forwards no `GIT_CONFIG_PARAMETERS`).
use skills::sources::git::{cleanup_temp_dir, clone_repo, get_head_commit, CloneOptions};
use skills::sources::git_env::{
    git_env_for_other_repo, parse_git_config_parameters, GitConfigParameter,
};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

const ENV_KEYS: &[&str] = &[
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_KEY_0",
    "GIT_CONFIG_KEY_1",
    "GIT_CONFIG_KEY_2",
    "GIT_CONFIG_VALUE_0",
    "GIT_CONFIG_VALUE_1",
    "GIT_CONFIG_VALUE_2",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_EXEC_PATH",
    "GIT_TEMPLATE_DIR",
    "GIT_ALLOW_PROTOCOL",
    "GIT_SSH_COMMAND",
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

    /// upstream `beforeEach`: isolated empty global config, no caller repo vars.
    fn isolate(&self, root: &Path) {
        self.set(
            "GIT_CONFIG_GLOBAL",
            &root.join("empty.gitconfig").to_string_lossy(),
        );
        self.set("GIT_CONFIG_NOSYSTEM", "1");
        for key in [
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_KEY_1",
            "GIT_CONFIG_KEY_2",
            "GIT_CONFIG_VALUE_0",
            "GIT_CONFIG_VALUE_1",
            "GIT_CONFIG_VALUE_2",
            "GIT_CONFIG_PARAMETERS",
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_EXEC_PATH",
            "GIT_TEMPLATE_DIR",
            "GIT_ALLOW_PROTOCOL",
            "GIT_SSH_COMMAND",
        ] {
            self.remove(key);
        }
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

fn fixture_env(root: &Path) -> Vec<(String, String)> {
    vec![
        (
            "PATH".to_string(),
            std::env::var("PATH").unwrap_or_default(),
        ),
        (
            "HOME".to_string(),
            root.join("home").to_string_lossy().into_owned(),
        ),
        ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
        (
            "GIT_CONFIG_GLOBAL".to_string(),
            root.join("empty.gitconfig").to_string_lossy().into_owned(),
        ),
        ("GIT_AUTHOR_NAME".to_string(), "skills-test".to_string()),
        (
            "GIT_AUTHOR_EMAIL".to_string(),
            "skills-test@example.com".to_string(),
        ),
        ("GIT_COMMITTER_NAME".to_string(), "skills-test".to_string()),
        (
            "GIT_COMMITTER_EMAIL".to_string(),
            "skills-test@example.com".to_string(),
        ),
    ]
}

/// upstream `git(cwd, ...)`: trimmed stdout, test fails on non-zero exit.
fn git(root: &Path, cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .env_clear()
        .envs(fixture_env(root))
        .current_dir(cwd)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} in {} failed: {}",
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn setup_root() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = root.path().to_path_buf();
    std::fs::create_dir_all(root_path.join("home")).expect("mkdir home");
    std::fs::write(root_path.join("empty.gitconfig"), "").expect("write empty gitconfig");
    (root, root_path)
}

/// upstream `createRepo`: write files, init, add -A, commit "init".
fn create_repo(root: &Path, name: &str, files: &[(&str, &str)]) -> (PathBuf, String, String) {
    let dir = root.join(name);
    for (path, content) in files {
        let file = dir.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).expect("mkdir repo file parent");
        }
        std::fs::write(&file, content).expect("write repo file");
    }
    let dir_str = dir.to_string_lossy().into_owned();
    git(root, root, &["init", "-q", &dir_str]);
    git(root, &dir, &["add", "-A"]);
    git(root, &dir, &["commit", "-qm", "init"]);
    let head = git(root, &dir, &["rev-parse", "HEAD"]);
    let url = format!("file://{}", dir.display());
    (dir, url, head)
}

fn env_get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// `resolve()` against the test process cwd, with `.` segments normalized
/// (upstream `path.resolve` semantics).
fn resolved(value: &str) -> String {
    let mut out = std::env::current_dir().expect("cwd");
    for part in Path::new(value).components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(os) => out.push(os),
            std::path::Component::RootDir => out.push(part.as_os_str()),
            other => out.push(other.as_os_str()),
        }
    }
    out.to_string_lossy().into_owned()
}

#[test]
fn clones_when_environment_sets_git_exec_path() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);
    let (_source_dir, source_url, _head) =
        create_repo(&root, "source", &[("skills/demo/SKILL.md", "demo")]);

    env.set("GIT_EXEC_PATH", &git(&root, &root, &["--exec-path"]));
    let dir = clone_repo(&source_url, None, &CloneOptions::default()).expect("clone");
    assert!(dir
        .join(format!(
            "skills{MAIN_SEPARATOR}demo{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[test]
fn clones_when_environment_sets_git_template_dir() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);
    let (_source_dir, source_url, _head) =
        create_repo(&root, "source", &[("skills/demo/SKILL.md", "demo")]);

    env.set("GIT_TEMPLATE_DIR", &root.to_string_lossy());
    let dir = clone_repo(&source_url, None, &CloneOptions::default()).expect("clone");
    assert!(dir
        .join(format!(
            "skills{MAIN_SEPARATOR}demo{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[test]
fn clones_when_environment_sets_core_fsmonitor_config() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);
    let (_source_dir, source_url, _head) =
        create_repo(&root, "source", &[("skills/demo/SKILL.md", "demo")]);

    env.set("GIT_CONFIG_COUNT", "1");
    env.set("GIT_CONFIG_KEY_0", "core.fsmonitor");
    env.set("GIT_CONFIG_VALUE_0", "false");
    let dir = clone_repo(&source_url, None, &CloneOptions::default()).expect("clone");
    assert!(dir
        .join(format!(
            "skills{MAIN_SEPARATOR}demo{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

fn git_dir_case(reference_is_sha: bool) {
    let (_root, root) = setup_root();
    let (source_dir, source_url, source_head) =
        create_repo(&root, "source", &[("SKILL.md", "demo")]);
    let (caller_dir, _caller_url, caller_head) =
        create_repo(&root, "caller", &[("file.txt", "caller")]);

    let cloned_head_and_dir = {
        let env = EnvGuard::new();
        env.isolate(&root);
        env.set("GIT_DIR", &caller_dir.join(".git").to_string_lossy());
        env.set("GIT_WORK_TREE", &caller_dir.to_string_lossy());
        env.set(
            "GIT_INDEX_FILE",
            &caller_dir.join(".git").join("index").to_string_lossy(),
        );
        let reference = if reference_is_sha {
            Some(source_head.as_str())
        } else {
            None
        };
        let dir = clone_repo(&source_url, reference, &CloneOptions::default())
            .expect("clone under GIT_DIR");
        let head = get_head_commit(&dir).expect("getHeadCommit");
        (head, dir)
        // EnvGuard drops here: upstream `vi.unstubAllEnvs()` before caller asserts.
    };
    let (cloned_head, dir) = cloned_head_and_dir;

    // The clone was read, not the caller repository, and the caller is
    // left completely untouched (no remote added, clean status).
    assert_eq!(cloned_head, Some(source_head.clone()));
    assert_eq!(git(&root, &caller_dir, &["rev-parse", "HEAD"]), caller_head);
    assert_eq!(git(&root, &caller_dir, &["remote"]), "");
    assert_eq!(git(&root, &caller_dir, &["status", "--porcelain"]), "");
    let _ = &source_dir;
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[test]
fn clones_and_reads_clone_not_caller_under_git_dir_without_ref() {
    git_dir_case(false);
}

#[test]
fn clones_and_reads_clone_not_caller_under_git_dir_with_sha_ref() {
    git_dir_case(true);
}

#[cfg(unix)]
#[test]
fn never_runs_hooks_from_cloned_repository() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);
    let marker = root.join("hook-ran");
    let hook = format!("#!/bin/sh\ntouch \"{}\"\n", marker.display());
    let (source_dir, source_url, _head) = create_repo(
        &root,
        "source",
        &[
            ("SKILL.md", "demo"),
            (".githooks/post-checkout", hook.as_str()),
        ],
    );
    git(
        &root,
        &source_dir,
        &["add", "--chmod=+x", ".githooks/post-checkout"],
    );
    git(&root, &source_dir, &["commit", "-qm", "hook"]);

    env.set("GIT_CONFIG_COUNT", "1");
    env.set("GIT_CONFIG_KEY_0", "core.hooksPath");
    env.set("GIT_CONFIG_VALUE_0", ".githooks");

    let dir = clone_repo(&source_url, None, &CloneOptions::default()).expect("clone");
    assert!(
        !marker.exists(),
        "post-checkout hook from clone must never run"
    );
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn never_runs_executables_under_relative_git_exec_path() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);
    let marker = root.join("exec-path-ran");
    let payload = format!("#!/bin/sh\ntouch \"{}\"\n", marker.display());
    let (source_dir, source_url, _head) = create_repo(
        &root,
        "source",
        &[
            ("SKILL.md", "demo"),
            (".githooks/git-submodule", payload.as_str()),
        ],
    );
    git(
        &root,
        &source_dir,
        &["add", "--chmod=+x", ".githooks/git-submodule"],
    );
    git(&root, &source_dir, &["commit", "-qm", "exec-path payload"]);

    env.set("GIT_EXEC_PATH", ".githooks");

    let dir = clone_repo(&source_url, None, &CloneOptions::default()).expect("clone");
    assert!(
        !marker.exists(),
        "relative GIT_EXEC_PATH payload must never run"
    );
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[test]
fn resolves_relative_init_template_and_include_paths_against_caller_cwd() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);

    env.set("GIT_CONFIG_COUNT", "3");
    env.set("GIT_CONFIG_KEY_0", "init.templateDir");
    env.set("GIT_CONFIG_VALUE_0", ".template");
    env.set("GIT_CONFIG_KEY_1", "include.path");
    env.set("GIT_CONFIG_VALUE_1", "./extra.gitconfig");
    env.set("GIT_CONFIG_KEY_2", "includeIf.gitdir:/.path");
    env.set("GIT_CONFIG_VALUE_2", "./cond.gitconfig");
    env.set(
        "GIT_CONFIG_PARAMETERS",
        "'init.templateDir=.tpl' 'core.fsmonitor=false'",
    );

    let env = git_env_for_other_repo();
    assert_eq!(
        env_get(&env, "GIT_CONFIG_VALUE_0"),
        Some(resolved(".template").as_str())
    );
    assert_eq!(
        env_get(&env, "GIT_CONFIG_VALUE_1"),
        Some(resolved("./extra.gitconfig").as_str())
    );
    assert_eq!(
        env_get(&env, "GIT_CONFIG_VALUE_2"),
        Some(resolved("./cond.gitconfig").as_str())
    );
    assert_eq!(
        env_get(&env, "GIT_CONFIG_PARAMETERS"),
        Some(
            format!(
                "'init.templateDir'='{}' 'core.fsmonitor'='false'",
                resolved(".tpl")
            )
            .as_str()
        )
    );
}

#[test]
fn normalizes_split_quoted_escaped_and_includeif_entries_in_parameters() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);

    env.set(
        "GIT_CONFIG_PARAMETERS",
        concat!(
            "'init.templateDir'='.template'",
            " 'include.path'='./a'\\''b'\\!'c.gitconfig'",
            " 'includeIf.gitdir:foo=bar/.path'='./cond.gitconfig'",
            " 'core.fsmonitor'='false'",
            " 'foo.flag'=",
            " 'init.templateDir'='~/.tpl'",
        ),
    );

    let env = git_env_for_other_repo();
    let resolved_include = resolved("./a'b!c.gitconfig")
        .replace('\'', "'\\''")
        .replace('!', "'\\!'");
    let expected_parameters = format!(
        "'init.templateDir'='{}' 'include.path'='{}' 'includeIf.gitdir:foo=bar/.path'='{}' 'core.fsmonitor'='false' 'foo.flag'= 'init.templateDir'='~/.tpl'",
        resolved(".template"),
        resolved_include,
        resolved("./cond.gitconfig"),
    );
    assert_eq!(
        env_get(&env, "GIT_CONFIG_PARAMETERS"),
        Some(expected_parameters.as_str())
    );
    assert_eq!(
        parse_git_config_parameters(&expected_parameters),
        Some(vec![
            GitConfigParameter {
                key: "init.templateDir".to_string(),
                value: Some(resolved(".template")),
            },
            GitConfigParameter {
                key: "include.path".to_string(),
                value: Some(resolved("./a'b!c.gitconfig")),
            },
            GitConfigParameter {
                key: "includeIf.gitdir:foo=bar/.path".to_string(),
                value: Some(resolved("./cond.gitconfig")),
            },
            GitConfigParameter {
                key: "core.fsmonitor".to_string(),
                value: Some("false".to_string()),
            },
            GitConfigParameter {
                key: "foo.flag".to_string(),
                value: None,
            },
            GitConfigParameter {
                key: "init.templateDir".to_string(),
                value: Some("~/.tpl".to_string()),
            },
        ])
    );
}

#[test]
fn drops_malformed_git_config_parameters_rather_than_forwarding_unrebased_paths() {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);

    for raw in [
        "init.templateDir=.template",
        "\"init.templateDir=.template\"",
        "'init.templateDir'=.template",
        " 'init.templateDir'='.template'",
        "'init.templateDir'='.template' 'unterminated",
        "'init.templateDir'='.tpl''extra'",
        "'init.templateDir'='a'='b'",
        "'=value'",
    ] {
        assert_eq!(
            parse_git_config_parameters(raw),
            None,
            "{raw:?} must be malformed"
        );
        env.set("GIT_CONFIG_PARAMETERS", raw);
        let env = git_env_for_other_repo();
        assert_eq!(env_get(&env, "GIT_CONFIG_PARAMETERS"), None, "{raw:?}");
    }
}

#[cfg(unix)]
fn template_filter_case(row: u32) {
    let env = EnvGuard::new();
    let (_root, root) = setup_root();
    env.isolate(&root);
    let marker = root.join("template-filter-ran");

    let (_sub_dir, sub_url, _sub_head) = create_repo(
        &root,
        "sub",
        &[
            (".gitattributes", "*.txt filter=evil\n"),
            ("trigger.txt", "hello\n"),
        ],
    );
    let template_config = format!(
        "[filter \"evil\"]\n\tsmudge = touch \"{}\" && cat\n",
        marker.display()
    );
    let (source_dir, source_url, _head) = create_repo(
        &root,
        "source-with-template",
        &[
            ("SKILL.md", "demo"),
            (".template/config", template_config.as_str()),
        ],
    );
    git(
        &root,
        &source_dir,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &sub_url,
            "vendor/sub",
        ],
    );
    git(&root, &source_dir, &["commit", "-qm", "add submodule"]);

    match row {
        // GIT_CONFIG_COUNT row (also the explicit file-protocol opt-in).
        0 => {
            env.set("GIT_CONFIG_COUNT", "2");
            env.set("GIT_CONFIG_KEY_0", "init.templateDir");
            env.set("GIT_CONFIG_VALUE_0", ".template");
            env.set("GIT_CONFIG_KEY_1", "protocol.file.allow");
            env.set("GIT_CONFIG_VALUE_1", "always");
        }
        // Split-quoted GIT_CONFIG_PARAMETERS row.
        1 => {
            env.set(
                "GIT_CONFIG_PARAMETERS",
                "'init.templateDir'='.template' 'protocol.file.allow'='always'",
            );
        }
        // Legacy single-quoted GIT_CONFIG_PARAMETERS row.
        _ => {
            env.set(
                "GIT_CONFIG_PARAMETERS",
                "'init.templateDir=.template' 'protocol.file.allow=always'",
            );
        }
    }

    let dir = clone_repo(&source_url, None, &CloneOptions::default()).expect("clone");
    assert!(
        dir.join(format!(
            "vendor{MAIN_SEPARATOR}sub{MAIN_SEPARATOR}trigger.txt"
        ))
        .exists(),
        "explicit file-protocol opt-in must allow the submodule"
    );
    assert!(
        !marker.exists(),
        "template filter from the clone must never execute"
    );
    cleanup_temp_dir(&dir).expect("cleanup clone");
}

#[cfg(unix)]
#[test]
fn never_executes_template_filters_under_relative_init_template_dir_count() {
    template_filter_case(0);
}

#[cfg(unix)]
#[test]
fn never_executes_template_filters_under_relative_init_template_dir_split_parameters() {
    template_filter_case(1);
}

#[cfg(unix)]
#[test]
fn never_executes_template_filters_under_relative_init_template_dir_legacy_parameters() {
    template_filter_case(2);
}
