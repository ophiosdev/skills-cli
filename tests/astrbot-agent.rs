use skills::agents::definitions::{is_astrbot_installed, is_astrbot_project_installed};
use std::path::{Path, MAIN_SEPARATOR};
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Uniform isolation for every case: fresh empty temp cwd + temp HOME/USERPROFILE,
/// `ASTRBOT_ROOT` removed unless `astrbot_root` is Some, all under
/// `ENV_LOCK` with HOME/USERPROFILE/ASTRBOT_ROOT restored afterwards. No case falls
/// through to a real home directory.
fn isolated<T>(astrbot_root: Option<&str>, run: impl FnOnce(&Path, &Path) -> T) -> T {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = ["HOME", "USERPROFILE", "ASTRBOT_ROOT"].map(|key| (key, std::env::var_os(key)));

    let cwd = tempfile::tempdir().expect("temp cwd");
    let home = tempfile::tempdir().expect("temp home");
    for key in ["HOME", "USERPROFILE"] {
        std::env::set_var(key, home.path());
    }
    match astrbot_root {
        Some(root) => std::env::set_var("ASTRBOT_ROOT", root),
        None => std::env::remove_var("ASTRBOT_ROOT"),
    }

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(cwd.path(), home.path())
    }));

    for (key, value) in saved {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    match result {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

#[test]
fn does_not_treat_bare_project_data_directory_as_astrbot() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join("data")).unwrap();
        std::fs::write(cwd.join(format!("data{MAIN_SEPARATOR}.gitkeep")), "").unwrap();
        assert!(!is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn does_not_treat_data_skills_alone_as_astrbot() {
    isolated(None, |cwd, _home| {
        std::fs::create_dir_all(cwd.join(format!("data{MAIN_SEPARATOR}skills"))).unwrap();
        assert!(!is_astrbot_installed(Some(cwd)));
    });
}

#[test]
fn detects_astrbot_from_astrbot_root() {
    isolated(
        Some(&format!("{MAIN_SEPARATOR}opt{MAIN_SEPARATOR}astrbot")),
        |cwd, _home| {
            assert!(is_astrbot_installed(Some(cwd)));
        },
    );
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

#[cfg(windows)]
#[test]
fn prefers_userprofile_over_home_on_windows() {
    isolated(None, |cwd, home| {
        let other_home = tempfile::tempdir().unwrap();
        std::env::set_var("HOME", other_home.path());
        std::fs::create_dir_all(other_home.path().join(".astrbot")).unwrap();
        assert!(!is_astrbot_installed(Some(cwd)));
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
        std::fs::create_dir_all(cwd.join(format!("data{MAIN_SEPARATOR}plugins"))).unwrap();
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
    isolated(
        Some(&format!("{MAIN_SEPARATOR}opt{MAIN_SEPARATOR}astrbot")),
        |cwd, _home| {
            assert!(!is_astrbot_project_installed(Some(cwd)));
        },
    );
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
        std::fs::create_dir_all(cwd.join(format!("data{MAIN_SEPARATOR}plugins"))).unwrap();
        assert!(is_astrbot_project_installed(Some(cwd)));
    });
}
