use skills::lock::global::{
    add_skill_to_lock, dismiss_prompt, get_gitea_token, get_github_token, get_last_selected_scope,
    gitea_authorization_header, read_skill_lock, save_selected_agents, save_selected_scope,
    DismissedPrompts, SkillLockEntry,
};
use std::fs;
use std::path::{Path, MAIN_SEPARATOR};
use std::sync::{Mutex, OnceLock};

static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[expect(
    unsafe_code,
    reason = "tests mutate process env, serialized via ENV_LOCK in this file"
)]
fn set_env(key: &str, value: Option<&str>) {
    // Environment mutation is serialized across these tests.
    unsafe {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }
}

fn entry() -> SkillLockEntry {
    SkillLockEntry {
        source: "x/gamma".into(),
        source_type: "github".into(),
        source_url: String::new(),
        skill_folder_hash: String::new(),
        ..Default::default()
    }
}

fn with_state_home<T>(f: impl FnOnce(&Path) -> T) -> T {
    let _guard = ENV_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // Restores env on drop, including panic unwind (review-001 #4 residual).
    struct RestoreEnv;
    impl Drop for RestoreEnv {
        fn drop(&mut self) {
            set_env("XDG_STATE_HOME", None);
            set_env("GITHUB_TOKEN", None);
            set_env("GH_TOKEN", None);
            set_env("GITEA_TOKEN", None);
        }
    }
    let _restore = RestoreEnv;
    let temp = tempfile::tempdir().unwrap();
    set_env("XDG_STATE_HOME", Some(temp.path().to_str().unwrap()));
    f(temp.path())
}

#[test]
fn prefers_explicit_github_token() {
    with_state_home(|_| {
        set_env("GITHUB_TOKEN", Some("github-token"));
        set_env("GH_TOKEN", Some("gh-token"));
        assert_eq!(get_github_token().as_deref(), Some("github-token"));
    });
}

#[test]
fn uses_explicit_gh_token() {
    with_state_home(|_| {
        set_env("GITHUB_TOKEN", None);
        set_env("GH_TOKEN", Some("gh-token"));
        assert_eq!(get_github_token().as_deref(), Some("gh-token"));
    });
}

#[test]
fn does_not_extract_credentials_from_external_tools() {
    with_state_home(|_| {
        set_env("GITHUB_TOKEN", None);
        set_env("GH_TOKEN", None);
        assert_eq!(get_github_token(), None);
    });
}

#[test]
fn trims_gitea_token_and_builds_authorization_header() {
    with_state_home(|_| {
        set_env("GITEA_TOKEN", Some("  gitea-token  "));
        assert_eq!(get_gitea_token().as_deref(), Some("gitea-token"));
        assert_eq!(
            gitea_authorization_header(get_gitea_token().as_deref()).as_deref(),
            Some("Basic Z2l0ZWEtdG9rZW46")
        );
        assert_eq!(
            gitea_authorization_header(Some("gitea-token")).as_deref(),
            Some("Basic Z2l0ZWEtdG9rZW46")
        );
    });
}

#[test]
fn rejects_gitea_tokens_with_whitespace_or_controls() {
    with_state_home(|_| {
        set_env("GITEA_TOKEN", Some("bad token"));
        assert_eq!(get_gitea_token(), None);
        assert_eq!(
            gitea_authorization_header(get_gitea_token().as_deref()),
            None
        );
        assert_eq!(gitea_authorization_header(Some("bad token")), None);
    });
}

#[test]
fn returns_none_when_gitea_token_is_unset() {
    with_state_home(|_| {
        set_env("GITEA_TOKEN", Some(""));
        assert_eq!(get_gitea_token(), None);
        set_env("GITEA_TOKEN", None);
        assert_eq!(get_gitea_token(), None);
    });
}

#[test]
fn reads_missing_lock_as_empty() {
    with_state_home(|_| {
        assert_eq!(
            read_skill_lock().unwrap(),
            skills::lock::global::SkillLockFile {
                version: 3,
                dismissed: Some(DismissedPrompts::default()),
                ..Default::default()
            }
        )
    });
}

#[test]
fn migrates_v2_lock_and_keeps_entries() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".skill-lock.json"), r#"{"version":2,"skills":{"alpha":{"source":"x/alpha","sourceType":"github","sourceUrl":"","contentHash":"content-sha","installedAt":"","updatedAt":""}},"dismissed":{"findSkillsPrompt":true},"lastSelectedAgents":["cursor"]}"#).unwrap();
        let lock = read_skill_lock().unwrap();
        assert_eq!(lock.version, 3);
        let alpha = &lock.skills["alpha"];
        assert_eq!(alpha.source, "x/alpha");
        assert_eq!(alpha.source_type, "github");
        assert_eq!(alpha.source_url, "");
        assert_eq!(alpha.skill_folder_hash, "");
        assert_eq!(alpha.installed_at, "");
        assert_eq!(alpha.updated_at, "");
        assert_eq!(lock.dismissed.unwrap().find_skills_prompt, Some(true));
        assert_eq!(lock.last_selected_agents, Some(vec!["cursor".into()]));
        let json = serde_json::to_value(alpha).unwrap();
        assert!(json.get("contentHash").is_none());
    });
}

#[test]
fn migrates_v1_lock_and_keeps_entries() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".skill-lock.json"), r#"{"version":1,"skills":{"alpha":{"source":"x/alpha","sourceType":"github","sourceUrl":"","skillPath":"skills/alpha/SKILL.md","installedAt":"","updatedAt":""}}}"#).unwrap();
        let lock = read_skill_lock().unwrap();
        assert_eq!(lock.version, 3);
        let alpha = &lock.skills["alpha"];
        assert_eq!(alpha.source, "x/alpha");
        assert_eq!(alpha.source_type, "github");
        assert_eq!(alpha.source_url, "");
        assert_eq!(alpha.skill_path.as_deref(), Some("skills/alpha/SKILL.md"));
        assert_eq!(alpha.skill_folder_hash, "");
        assert_eq!(alpha.installed_at, "");
        assert_eq!(alpha.updated_at, "");
    });
}

#[test]
fn keeps_migrated_entries_when_adding_new_skill() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".skill-lock.json"), r#"{"version":2,"skills":{"alpha":{"source":"x/alpha","sourceType":"github","sourceUrl":"","contentHash":"content-sha","installedAt":"","updatedAt":""}}}"#).unwrap();
        add_skill_to_lock("gamma", &entry()).unwrap();
        let mut names: Vec<_> = read_skill_lock().unwrap().skills.into_keys().collect();
        names.sort();
        assert_eq!(names, ["alpha", "gamma"]);
    });
}

#[test]
fn refuses_to_rewrite_invalid_lock_contents() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        for content in [
            r#"{"version":3,"skills":{"alpha":{"source":"x/alpha"},"beta":{"source":"x/be"#,
            "",
            "null",
            "[]",
            r#"{"version":"3","skills":{}}"#,
            r#"{"version":3}"#,
        ] {
            let path = dir.join(".skill-lock.json");
            fs::write(&path, content).unwrap();
            let error = add_skill_to_lock("gamma", &entry()).unwrap_err();
            assert_eq!(error.code, "SKILLS_INVALID_GLOBAL_LOCK");
            assert_eq!(fs::read_to_string(path).unwrap(), content);
        }
    });
}

#[test]
fn propagates_lock_read_errors_other_than_missing_file() {
    with_state_home(|home| {
        fs::create_dir_all(home.join(format!("skills{MAIN_SEPARATOR}.skill-lock.json"))).unwrap();
        assert!(read_skill_lock().is_err());
    });
}

// upstream also asserts console.warn was called twice; the Rust stub offers no
// warning capture seam, so only the no-rewrite outcome is asserted here.
#[test]
fn skips_preference_writes_for_invalid_lock() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        let contents = r#"{"version":3,"skills":{"alpha": "#;
        fs::write(dir.join(".skill-lock.json"), contents).unwrap();
        save_selected_agents(&["cursor".into()]).unwrap();
        dismiss_prompt("findSkillsPrompt").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(".skill-lock.json")).unwrap(),
            contents
        );
    });
}

#[test]
fn rejects_array_skills_global_lock_without_dropping_entries() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        let content = r#"{"version":3,"skills":[]}"#;
        fs::write(dir.join(".skill-lock.json"), content).unwrap();
        let err = add_skill_to_lock("gamma", &entry()).unwrap_err();
        assert_eq!(err.code, "SKILLS_INVALID_GLOBAL_LOCK", "{err:?}");
        assert_eq!(
            fs::read_to_string(dir.join(".skill-lock.json")).unwrap(),
            content
        );
    });
}

#[test]
fn rejects_null_global_lock_entry_with_sanitized_name() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(".skill-lock.json"),
            serde_json::json!({"version": 2, "skills": {"alpha\nnext line\u{1b}[31m": null}})
                .to_string(),
        )
        .unwrap();
        let err = read_skill_lock().unwrap_err();
        assert_eq!(err.code, "SKILLS_INVALID_GLOBAL_LOCK", "{err:?}");
        assert!(
            err.message
                .contains("skill entry \"alpha next line\" is not an object"),
            "{}",
            err.message
        );
        assert!(!err.message.contains('\u{1b}'), "{}", err.message);
    });
}

#[test]
fn replaces_lock_without_temp_files() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        let existing = entry();
        fs::write(
            dir.join(".skill-lock.json"),
            serde_json::json!({"version":3,"skills":{"alpha":existing}}).to_string(),
        )
        .unwrap();
        add_skill_to_lock("gamma", &entry()).unwrap();
        let lock = read_skill_lock().unwrap();
        assert!(lock.skills.contains_key("alpha"));
        assert!(lock.skills.contains_key("gamma"));
        assert_eq!(
            fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            [".skill-lock.json"]
        );
    });
}

#[test]
fn writes_all_lock_keys_sorted() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        let serialized =
            serde_json::json!({"version":3,"skills":{"zeta":entry(),"beta":entry()}}).to_string();
        fs::write(dir.join(".skill-lock.json"), serialized).unwrap();
        add_skill_to_lock("alpha", &entry()).unwrap();
        save_selected_agents(&["cursor".into(), "claude-code".into()]).unwrap();
        let text = fs::read_to_string(dir.join(".skill-lock.json")).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        // `Value` sorts object keys on parse (BTreeMap), so parsed-key checks
        // prove nothing about the writer. Compare the raw file text against
        // the sorted 2-space pretty rendering + trailing newline instead:
        // this pins top-level keys, skill names, and per-entry keys in the
        // bytes actually written (expected top-level:
        // ["lastSelectedAgents", "skills", "version"], skills:
        // ["alpha", "beta", "zeta"], each entry's keys sorted).
        let expected = serde_json::to_string_pretty(&value).unwrap() + "\n";
        assert_eq!(text, expected);
        // Array order is not sorted by the writer, so pin it explicitly
        // (raw equality above cannot: `expected` is built from the parsed
        // value, which keeps whatever array order the writer emitted).
        assert_eq!(
            value["lastSelectedAgents"],
            serde_json::json!(["cursor", "claude-code"])
        );
    });
}

#[test]
fn remembers_the_last_selected_install_scope() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(get_last_selected_scope().unwrap(), None);
        save_selected_scope("global").unwrap();
        assert_eq!(
            get_last_selected_scope().unwrap().as_deref(),
            Some("global")
        );
        save_selected_scope("project").unwrap();
        assert_eq!(
            get_last_selected_scope().unwrap().as_deref(),
            Some("project")
        );
    });
}

#[test]
fn ignores_an_invalid_remembered_install_scope() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(".skill-lock.json"),
            serde_json::json!({"version": 3, "skills": {}, "lastSelectedScope": "sideways"})
                .to_string(),
        )
        .unwrap();
        assert_eq!(get_last_selected_scope().unwrap(), None);
    });
}

#[test]
fn retains_every_entry_when_added_concurrently() {
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        std::thread::scope(|scope| {
            for i in 0..8 {
                scope.spawn(move || add_skill_to_lock(&format!("skill-{i}"), &entry()).unwrap());
            }
        });
        let mut names: Vec<_> = read_skill_lock().unwrap().skills.into_keys().collect();
        names.sort();
        assert_eq!(
            names,
            (0..8).map(|i| format!("skill-{i}")).collect::<Vec<_>>()
        );
        assert_eq!(
            fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            [".skill-lock.json"]
        );
    });
}

#[test]
fn writes_through_symlinked_lock() {
    #[cfg(unix)]
    with_state_home(|home| {
        let dir = home.join("skills");
        fs::create_dir_all(&dir).unwrap();
        let target = home.join("dotfiles-lock.json");
        fs::write(&target, r#"{"version":3,"skills":{}}"#).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(".skill-lock.json")).unwrap();
        add_skill_to_lock("gamma", &entry()).unwrap();
        assert!(fs::symlink_metadata(dir.join(".skill-lock.json"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(
            serde_json::from_str::<serde_json::Value>(&fs::read_to_string(target).unwrap())
                .unwrap()["skills"]
                .get("gamma")
                .is_some()
        );
    });
    // upstream: it.skipIf(process.platform === 'win32')
    #[cfg(not(unix))]
    let _ = ();
}
