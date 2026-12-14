//! Ported from referenences/vendor/skills/tests/astrbot-agent.test.ts
use skills::agents::definitions::{is_astrbot_installed, is_astrbot_project_installed};
use std::path::Path;
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Uniform isolation for every case: fresh empty temp cwd + temp HOME,
/// `ASTRBOT_ROOT` removed unless `astrbot_root` is Some, all under
/// `ENV_LOCK` with HOME/ASTRBOT_ROOT restored afterwards. No case falls
/// through to a real home directory.
fn isolated<T>(astrbot_root: Option<&str>, run: impl FnOnce(&Path, &Path) -> T) -> T {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved_home = std::env::var_os("HOME");
    let saved_root = std::env::var_os("ASTRBOT_ROOT");

    let cwd = tempfile::tempdir().expect("temp cwd");
    let home = tempfile::tempdir().expect("temp home");
    std::env::set_var("HOME", home.path());
    match astrbot_root {
        Some(root) => std::env::set_var("ASTRBOT_ROOT", root),
        None => std::env::remove_var("ASTRBOT_ROOT"),
    }

    let result = run(cwd.path(), home.path());

    match saved_home {
        Some(value) => std::env::set_var("HOME", value),
        None => std::env::remove_var("HOME"),
    }
    match saved_root {
        Some(value) => std::env::set_var("ASTRBOT_ROOT", value),
        None => std::env::remove_var("ASTRBOT_ROOT"),
    }
    result
}

#[test]
fn does_not_treat_bare_project_data_directory_as_astrbot() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("data")).unwrap();
        std::fs::write(cwd.join("data/.gitkeep"), "").unwrap();
        assert!(!is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn does_not_treat_data_skills_alone_as_astrbot() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("data/skills")).unwrap();
        assert!(!is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn detects_astrbot_from_astrbot_root() {
    isolated(Some("/opt/astrbot"), |cwd, _home| {
        assert!(is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn ignores_whitespace_only_astrbot_root() {
    isolated(Some("   "), |cwd, _home| {
        assert!(!is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn detects_astrbot_from_home_marker() {
    isolated(None, |cwd, home| {
        std::fs::create_dir_all(home.join(".astrbot")).unwrap();
        assert!(is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn detects_astrbot_from_cwd_astrbot() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("astrbot")).unwrap();
        assert!(is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn detects_astrbot_from_data_plugins() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("data/plugins")).unwrap();
        assert!(is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn does_not_treat_bare_data_as_project_marker() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("data")).unwrap();
        assert!(!is_astrbot_project_installed(Some(cwd)));
    });
}

#[test]
fn does_not_treat_astrbot_root_as_project_marker() {
    isolated(Some("/opt/astrbot"), |cwd, _home| {
        assert!(!is_astrbot_project_installed(Some(cwd)));
    });
}

#[test]
fn does_not_treat_home_marker_as_project_marker() {
    isolated(None, |cwd, home| {
        std::fs::create_dir_all(home.join(".astrbot")).unwrap();
        assert!(!is_astrbot_project_installed(Some(cwd)));
    });
}

#[test]
fn detects_cwd_astrbot_as_project_marker() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("astrbot")).unwrap();
        assert!(is_astrbot_project_installed(Some(cwd)));
    });
}

#[test]
fn detects_data_plugins_as_project_marker() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("data/plugins")).unwrap();
        assert!(is_astrbot_project_installed(Some(cwd)));
    });
}
