//!
//! Seam contract (step-2 `sync` must honour): when `SKILLS_SYNC_PAUSE_DIR`
//! is set, sync — after its initial lock read and before its final lock
//! write — creates `<dir>/ready` and waits until `<dir>/go` exists
//! (poll/timeout inside the implementation).
//!
//! This test spawns the CLI directly, waits for `ready`, injects the
//! `other` entry into `skills-lock.json` exactly as the upstream mock's
//! `addSkillToLocalLock('other', ...)` did, and only then creates `go`.
//! Injection therefore lands strictly between sync's first lock read and
//! its final lock write: a sync that overwrites the lock from its
//! initial-read snapshot loses `other` and fails here. The previous
//! injector-thread/padding-file timing could land after sync's final
//! write, so a lock-dropping sync passed.
//!
//! Until step 2 honours the seam the CLI exits before creating `ready`;
//! the poll loop below treats that early exit as a failure carrying the
//! child's output, so the test is red but never passes vacuously.
mod common;

use common::*;
use std::fs;
use std::path::MAIN_SEPARATOR;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const LOCK: &str = r#"{"version":2,"skills":{"gone":{"source":"old-lib","sourceType":"node_modules","computedHash":"x"}}}"#;

#[test]
fn keeps_lock_entries_added_by_another_process_while_sync_prunes() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    write_file(&project.join("package.json"), r#"{"name":"test-project"}"#);

    let gone_dir = project.join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gone"));
    write_file(
        &gone_dir.join("SKILL.md"),
        "---\nname: gone\ndescription: Removed dependency\n---\n",
    );

    let lock_path = project.join("skills-lock.json");
    write_file(&lock_path, LOCK);

    let pause_dir = root.path().join("pause");
    fs::create_dir_all(&pause_dir).unwrap();
    let ready_path = pause_dir.join("ready");
    let go_path = pause_dir.join("go");

    let _home = tempfile::tempdir().unwrap();
    let mut env = create_cli_test_environment(None);
    env.extend(create_test_home_environment(_home.path()));
    env.insert(
        "SKILLS_SYNC_PAUSE_DIR".to_string(),
        pause_dir.to_string_lossy().into_owned(),
    );

    let mut child = Command::new(cli_bin())
        .args([
            "sync",
            "-y",
            "--agent",
            "claude-code",
            "--no-frozen-lockfile",
        ])
        .env_clear()
        .envs(&env)
        .current_dir(&project)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn skills cli");

    // Wait for the seam handoff. An early exit (step-2 stub, or a sync
    // that ignores SKILLS_SYNC_PAUSE_DIR) fails here instead of letting
    // the injection below run after sync has already finished.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if ready_path.exists() {
            break;
        }
        if let Some(status) = child.try_wait().expect("try_wait skills cli") {
            let output = child.wait_with_output().expect("wait skills cli");
            panic!(
                "sync exited ({status}) before creating {}: \
                 SKILLS_SYNC_PAUSE_DIR seam not honoured\nstdout={}\nstderr={}",
                ready_path.display(),
                strip_ansi(&String::from_utf8_lossy(&output.stdout)),
                strip_ansi(&String::from_utf8_lossy(&output.stderr)),
            );
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let output = child.wait_with_output().expect("wait skills cli");
            panic!(
                "timed out waiting for {}: SKILLS_SYNC_PAUSE_DIR seam not honoured\n\
                 stdout={}\nstderr={}",
                ready_path.display(),
                strip_ansi(&String::from_utf8_lossy(&output.stdout)),
                strip_ansi(&String::from_utf8_lossy(&output.stderr)),
            );
        }
        thread::sleep(Duration::from_millis(10));
    }

    // Sync is paused between its initial lock read and its final lock
    // write. Inject `other` into the current lock file, preserving every
    // other entry, then release sync by creating `go`.
    let current = fs::read_to_string(&lock_path).unwrap();
    let mut lock: serde_json::Value = serde_json::from_str(&current).unwrap();
    lock["skills"]["other"] = serde_json::json!({
        "source": "org/other",
        "sourceType": "github",
        "computedHash": "hash-other"
    });
    write_file(&lock_path, &lock.to_string());
    write_file(&go_path, "");

    let output = child.wait_with_output().expect("wait skills cli");
    let stdout = strip_ansi(&String::from_utf8_lossy(&output.stdout));
    let stderr = strip_ansi(&String::from_utf8_lossy(&output.stderr));
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={stdout}\nstderr={stderr}"
    );

    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert!(
        lock["skills"].get("gone").is_none(),
        "stale gone entry must be pruned: {lock}"
    );
    assert_eq!(
        lock["skills"]["other"],
        serde_json::json!({
            "source": "org/other",
            "sourceType": "github",
            "computedHash": "hash-other"
        }),
        "entry added by another process must survive pruning: {lock}"
    );
    assert!(
        !gone_dir.join("SKILL.md").exists(),
        "stale gone skill must be pruned from the project"
    );
}
