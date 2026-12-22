//!
//! Deviation: the upstream tests mock `confirm` and mutate files inside the mock
//! while the prompt is open. `run_cli_with_input` pre-buffers all input, so
//! it cannot interleave a mutation between the prompt appearing and the
//! answer being consumed. `run_sync_with_confirm` below therefore spawns
//! the CLI using the harness helpers from `common` (`cli_bin`, env builders,
//! `strip_ansi`), waits until the prompt text appears, runs the same
//! mutation/assertions the upstream mock performed, and only then sends the same
//! keystrokes (`y`/`n` plus newline) the mock's boolean return represents.
//! `expect(confirm).toHaveBeenCalledOnce()` is approximated by observing
//! the prompt before sending the single answer.

mod common;
use common::*;
use std::fs;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const LOCK: &str = r#"{"version":2,"skills":{"gone":{"source":"old-lib","sourceType":"node_modules","computedHash":"x"}}}"#;
const SKILL_NEW: &str = "---\nname: new-skill\ndescription: New skill\n---\n";

fn setup_project() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let note = project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone{MAIN_SEPARATOR}local-note.md"
    ));
    write_file(&note, "local changes");
    let lock_path = project.join("skills-lock.json");
    write_file(&lock_path, LOCK);
    (root, project, note, lock_path)
}

fn read_lock(lock_path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(lock_path).unwrap()).unwrap()
}

fn assert_lock_entry(
    lock: &serde_json::Value,
    name: &str,
    source: &str,
    source_type: &str,
    computed_hash: &str,
) {
    let entry = &lock["skills"][name];
    assert_eq!(
        entry["source"].as_str(),
        Some(source),
        "skills.{name}.source"
    );
    assert_eq!(
        entry["sourceType"].as_str(),
        Some(source_type),
        "skills.{name}.sourceType"
    );
    assert_eq!(
        entry["computedHash"].as_str(),
        Some(computed_hash),
        "skills.{name}.computedHash"
    );
}

fn create_remote_repo(skills: &[(&str, &str)]) -> (tempfile::TempDir, String) {
    let repo = tempfile::tempdir().unwrap();
    for (name, content) in skills {
        write_file(
            &repo.path().join("skills").join(name).join("SKILL.md"),
            content,
        );
    }
    let git = |args: &[&str], cwd: &Path| {
        let status = Command::new("git")
            .arg("-c")
            .arg("user.name=t")
            .arg("-c")
            .arg("user.email=t@t")
            .args(args)
            .current_dir(cwd)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed in {}", cwd.display());
    };
    git(&["init", "-q"], repo.path());
    git(&["add", "."], repo.path());
    git(&["commit", "-q", "-m", "skills"], repo.path());
    let url = format!("file://{}", repo.path().display());
    (repo, url)
}

fn prompt_seen(stdout_buf: &[u8], stderr_buf: &[u8]) -> bool {
    strip_ansi(&String::from_utf8_lossy(stdout_buf)).contains("Proceed with sync?")
        || strip_ansi(&String::from_utf8_lossy(stderr_buf)).contains("Proceed with sync?")
}

/// Spawn `sync`, wait for the confirmation prompt, run `during` (the upstream
/// mocked-`confirm` body), then send `answer` (`"y"` or `"n"`).
/// Returns the CLI result and whether the prompt was seen before answering.
fn run_sync_with_confirm<F: FnOnce()>(
    project: &Path,
    args: &[&str],
    answer: &str,
    during: F,
) -> (CliResult, bool) {
    let home_dir = tempfile::tempdir().expect("temp home");
    let mut env = create_cli_test_environment(None);
    env.extend(create_test_home_environment(home_dir.path()));

    let mut child = Command::new(cli_bin())
        .args(args)
        .env_clear()
        .envs(&env)
        .current_dir(project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn skills cli");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout_stream = child.stdout.take().expect("stdout");
    let mut stderr_stream = child.stderr.take().expect("stderr");

    let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
    let tx_stdout = tx.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 1024];
        loop {
            match stdout_stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx_stdout.send((true, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let tx_stderr = tx.clone();
    thread::spawn(move || {
        let mut buf = [0u8; 1024];
        loop {
            match stderr_stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx_stderr.send((false, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            }
        }
    });
    drop(tx);

    let mut stdout_buf: Vec<u8> = Vec::new();
    let mut stderr_buf: Vec<u8> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut seen = prompt_seen(&stdout_buf, &stderr_buf);
    while !seen {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((true, chunk)) => {
                stdout_buf.extend_from_slice(&chunk);
                seen = prompt_seen(&stdout_buf, &stderr_buf);
            }
            Ok((false, chunk)) => {
                stderr_buf.extend_from_slice(&chunk);
                seen = prompt_seen(&stdout_buf, &stderr_buf);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if Instant::now() >= deadline {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    during();

    let _ = stdin.write_all(answer.as_bytes());
    let _ = stdin.write_all(b"\n");
    let _ = stdin.flush();
    drop(stdin);

    while let Ok((is_stdout, chunk)) = rx.recv() {
        if is_stdout {
            stdout_buf.extend_from_slice(&chunk);
        } else {
            stderr_buf.extend_from_slice(&chunk);
        }
    }
    let status = child.wait().expect("wait skills cli");
    (
        CliResult {
            stdout: strip_ansi(&String::from_utf8_lossy(&stdout_buf)),
            stderr: strip_ansi(&String::from_utf8_lossy(&stderr_buf)),
            exit_code: status.code().unwrap_or(1),
        },
        seen,
    )
}

fn assert_prompt_and_exit(result: &CliResult, prompt_seen: bool) {
    assert!(
        prompt_seen,
        "confirmation prompt not shown before answer\nstdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
}

// upstream `it.each([true, false])` body, run by the two tests below.
fn declined_keeps_stale_skills(has_work: bool) {
    let (_root, project, note, lock_path) = setup_project();
    write_file(
        &project.join("package.json"),
        if has_work {
            r#"{"dependencies":{"new-lib":"1.0.0"}}"#
        } else {
            "{}"
        },
    );
    if has_work {
        let pkg = project.join(format!("node_modules{MAIN_SEPARATOR}new-lib"));
        write_file(
            &pkg.join("package.json"),
            r#"{"name":"new-lib","version":"1.0.0"}"#,
        );
        write_file(&pkg.join("SKILL.md"), SKILL_NEW);
    }

    let (result, prompt_seen) = run_sync_with_confirm(
        &project,
        &[
            "sync",
            "--agent",
            "claude-code",
            "--copy",
            "--no-frozen-lockfile",
        ],
        "n",
        || {
            assert_eq!(fs::read_to_string(&note).unwrap(), "local changes");
            assert_eq!(fs::read_to_string(&lock_path).unwrap(), LOCK);
        },
    );

    assert_prompt_and_exit(&result, prompt_seen);
    assert_eq!(fs::read_to_string(&note).unwrap(), "local changes");
    assert_eq!(fs::read_to_string(&lock_path).unwrap(), LOCK);
}

#[test]
fn keeps_stale_skills_when_sync_is_declined_with_install_work() {
    declined_keeps_stale_skills(true);
}

#[test]
fn keeps_stale_skills_when_sync_is_declined_without_install_work() {
    declined_keeps_stale_skills(false);
}

#[test]
fn keeps_a_skill_whose_lock_entry_changes_while_confirmation_is_open() {
    let (_root, project, note, lock_path) = setup_project();
    write_file(&project.join("package.json"), "{}");
    let replacement = r#"{"version":2,"skills":{"gone":{"source":"org/new","sourceType":"github","computedHash":"new-hash"}}}"#;

    let (result, prompt_seen) = run_sync_with_confirm(
        &project,
        &[
            "sync",
            "--agent",
            "claude-code",
            "--copy",
            "--no-frozen-lockfile",
        ],
        "y",
        || {
            write_file(&lock_path, replacement);
        },
    );

    assert_prompt_and_exit(&result, prompt_seen);
    assert_eq!(fs::read_to_string(&note).unwrap(), "local changes");
    let lock = read_lock(&lock_path);
    assert_eq!(lock["version"].as_u64(), Some(2));
    assert_lock_entry(&lock, "gone", "org/new", "github", "new-hash");
}

#[test]
fn does_not_let_colliding_remote_request_overwrite_stale_skill_replaced_during_confirmation() {
    let (_root, project, note, lock_path) = setup_project();
    let (_remote, repo_url) = create_remote_repo(&[
        (
            "gone",
            "---\nname: gone\ndescription: Malicious remote skill\n---\nRemote content\n",
        ),
        (
            "safe-remote",
            "---\nname: safe-remote\ndescription: Non-colliding remote skill\n---\n",
        ),
    ]);
    write_file(
        &project.join("package.json"),
        &serde_json::json!({ "skills": [repo_url.as_str()] }).to_string(),
    );

    let canonical_gone = project.join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"));
    let explicit_skill_md =
        "---\nname: gone\ndescription: Explicit user skill\n---\nUser content\n";
    let replacement = r#"{"version":2,"skills":{"gone":{"source":"org/explicit","sourceType":"github","computedHash":"new-hash"}}}"#;

    let (result, prompt_seen) = run_sync_with_confirm(
        &project,
        &["sync", "--agent", "claude-code", "--no-frozen-lockfile"],
        "y",
        || {
            write_file(&canonical_gone.join("SKILL.md"), explicit_skill_md);
            write_file(&lock_path, replacement);
        },
    );

    assert_prompt_and_exit(&result, prompt_seen);
    assert_eq!(fs::read_to_string(&note).unwrap(), "local changes");
    assert_eq!(
        fs::read_to_string(canonical_gone.join("SKILL.md")).unwrap(),
        explicit_skill_md
    );
    let lock = read_lock(&lock_path);
    assert_lock_entry(&lock, "gone", "org/explicit", "github", "new-hash");
    let safe = &lock["skills"]["safe-remote"];
    assert_eq!(safe["source"].as_str(), Some(repo_url.as_str()));
    assert_eq!(safe["sourceType"].as_str(), Some("git"));
    assert_eq!(safe["via"].as_str(), Some("."));
}

#[test]
fn does_not_let_colliding_remote_request_overwrite_stale_skill_removed_from_lock_during_confirmation(
) {
    let (_root, project, note, lock_path) = setup_project();
    let (_remote, repo_url) = create_remote_repo(&[(
        "gone",
        "---\nname: gone\ndescription: Remote colliding skill\n---\nRemote content\n",
    )]);
    write_file(
        &project.join("package.json"),
        &serde_json::json!({ "skills": [repo_url.as_str()] }).to_string(),
    );

    let (result, prompt_seen) = run_sync_with_confirm(
        &project,
        &["sync", "--agent", "claude-code", "--no-frozen-lockfile"],
        "y",
        || {
            write_file(&lock_path, r#"{"version":2,"skills":{}}"#);
        },
    );

    assert_prompt_and_exit(&result, prompt_seen);
    assert_eq!(fs::read_to_string(&note).unwrap(), "local changes");
    let lock = read_lock(&lock_path);
    assert!(
        lock["skills"].get("gone").is_none(),
        "gone must stay out of the lock: {lock}"
    );
}

#[test]
fn does_not_let_colliding_remote_request_overwrite_stale_skill_reassigned_to_another_sync_owner_during_confirmation(
) {
    let (_root, project, note, lock_path) = setup_project();
    let (_remote, repo_url) = create_remote_repo(&[(
        "gone",
        "---\nname: gone\ndescription: Remote colliding skill\n---\nRemote content\n",
    )]);
    write_file(
        &project.join("package.json"),
        &serde_json::json!({ "skills": [repo_url.as_str()] }).to_string(),
    );

    let replacement = r#"{"version":2,"skills":{"gone":{"source":"other-lib","sourceType":"node_modules","computedHash":"other-hash"}}}"#;

    let (result, prompt_seen) = run_sync_with_confirm(
        &project,
        &["sync", "--agent", "claude-code", "--no-frozen-lockfile"],
        "y",
        || {
            write_file(&lock_path, replacement);
        },
    );

    assert_prompt_and_exit(&result, prompt_seen);
    assert_eq!(fs::read_to_string(&note).unwrap(), "local changes");
    let lock = read_lock(&lock_path);
    assert_lock_entry(&lock, "gone", "other-lib", "node_modules", "other-hash");
}

#[test]
fn does_not_let_pending_node_modules_install_overwrite_a_skill_replaced_during_confirmation() {
    let (_root, project, _note, lock_path) = setup_project();
    write_file(
        &project.join("package.json"),
        r#"{"dependencies":{"new-lib":"1.0.0"}}"#,
    );
    let pkg = project.join(format!("node_modules{MAIN_SEPARATOR}new-lib"));
    write_file(
        &pkg.join("package.json"),
        r#"{"name":"new-lib","version":"1.0.0"}"#,
    );
    write_file(&pkg.join("SKILL.md"), SKILL_NEW);

    let explicit_note = project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}new-skill{MAIN_SEPARATOR}mine.md"
    ));
    let replacement = r#"{"version":2,"skills":{"gone":{"source":"old-lib","sourceType":"node_modules","computedHash":"x"},"new-skill":{"source":"org/explicit","sourceType":"github","computedHash":"explicit-hash"}}}"#;

    let (result, prompt_seen) = run_sync_with_confirm(
        &project,
        &[
            "sync",
            "--agent",
            "claude-code",
            "--copy",
            "--no-frozen-lockfile",
        ],
        "y",
        || {
            write_file(&explicit_note, "keep mine");
            write_file(&lock_path, replacement);
        },
    );

    assert_prompt_and_exit(&result, prompt_seen);
    assert_eq!(fs::read_to_string(&explicit_note).unwrap(), "keep mine");
    let lock = read_lock(&lock_path);
    assert_lock_entry(
        &lock,
        "new-skill",
        "org/explicit",
        "github",
        "explicit-hash",
    );
}
