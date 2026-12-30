mod common;
use common::*;
use serde_json::{json, Value};
use skills::config::cli::load_cli_config;
use skills::config::cli::LoadCliConfigOptions;
use skills::config::editor::{init_config_file, set_config_value, unset_config_value, ConfigScope};
use skills::config::loader::{
    get_effective_config_value, load_config_layers, InternalLoadConfigOptions, LoadedConfigInternal,
};
use skills::config::paths::{get_global_config_path, get_local_config_path, CONFIG_SCHEMA_URL};
use skills::config::schema::is_audit_excluded;
use skills::sources::wellknown::{get_well_known_max_index_bytes, set_well_known_max_index_bytes};
use std::collections::HashMap;
use std::path::{PathBuf, MAIN_SEPARATOR};

struct Fixture {
    _root: tempfile::TempDir,
    cwd: PathBuf,
    xdg_config_home: PathBuf,
    env: HashMap<String, String>,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let cwd = root.path().join("project");
    let home = root.path().join("home");
    let xdg_config_home = home.join(".config");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let env = HashMap::from([
        ("HOME".to_string(), home.to_string_lossy().into_owned()),
        (
            "USERPROFILE".to_string(),
            home.to_string_lossy().into_owned(),
        ),
        (
            "XDG_CONFIG_HOME".to_string(),
            xdg_config_home.to_string_lossy().into_owned(),
        ),
    ]);
    Fixture {
        _root: root,
        cwd,
        xdg_config_home,
        env,
    }
}

fn load_with(
    f: &Fixture,
    env: &HashMap<String, String>,
) -> Result<LoadedConfigInternal, skills::diagnostics::Diagnostic> {
    load_config_layers(&InternalLoadConfigOptions {
        cwd: Some(f.cwd.clone()),
        process_env: Some(env.clone()),
        layer: None,
    })
}

fn load(f: &Fixture) -> LoadedConfigInternal {
    load_with(f, &f.env).unwrap()
}

fn config_json(loaded: &LoadedConfigInternal) -> Value {
    serde_json::to_value(&loaded.config).unwrap()
}

fn has_code(loaded: &LoadedConfigInternal, code: &str) -> bool {
    loaded.warnings.iter().any(|w| w.code == code)
}

fn count_code(loaded: &LoadedConfigInternal, code: &str) -> usize {
    loaded.warnings.iter().filter(|w| w.code == code).count()
}

fn env_with(f: &Fixture, pairs: &[(&str, &str)]) -> HashMap<String, String> {
    let mut env = f.env.clone();
    for (k, v) in pairs {
        env.insert(k.to_string(), v.to_string());
    }
    env
}

#[test]
fn uses_xdg_or_home_fallback_for_global_path_and_local_path() {
    let f = fixture();
    let home = f._root.path().join("home");
    let env = HashMap::from([
        (
            "XDG_CONFIG_HOME".to_string(),
            f.xdg_config_home.to_string_lossy().into_owned(),
        ),
        ("HOME".to_string(), home.to_string_lossy().into_owned()),
    ]);
    assert_eq!(
        get_global_config_path(Some(&env)),
        f.xdg_config_home.join("skills").join("config.yaml")
    );
    let env_no_xdg = HashMap::from([("HOME".to_string(), home.to_string_lossy().into_owned())]);
    assert_eq!(
        get_global_config_path(Some(&env_no_xdg)),
        home.join(".config").join("skills").join("config.yaml")
    );
    assert_eq!(
        get_local_config_path(Some(&f.cwd)),
        f.cwd.join("skills.config.yaml")
    );
}

#[test]
fn accepts_yml_alias_on_read_and_warns_when_both_exist() {
    let f = fixture();
    write_file(&f.cwd.join("skills.config.yml"), "mode: copy\n");
    let from_yml = load(&f);
    assert_eq!(config_json(&from_yml), json!({"mode": "copy"}));
    assert_eq!(from_yml.warnings.len(), 0);

    write_file(&f.cwd.join("skills.config.yaml"), "mode: symlink\n");
    let from_both = load(&f);
    assert_eq!(config_json(&from_both), json!({"mode": "symlink"}));
    assert!(has_code(&from_both, "SKILLS_CONFIG_DUPLICATE_FILE"));
}

#[test]
fn merges_global_local_and_curated_env_with_per_subkey_merging() {
    let f = fixture();
    std::fs::create_dir_all(f.xdg_config_home.join("skills")).unwrap();
    write_file(
        &f.xdg_config_home.join(format!("skills{MAIN_SEPARATOR}config.yaml")),
        "scope: global\nmode: symlink\ngitignore: true\naudit:\n  enabled: true\n  exclude:\n    - global-org/skills\nagents:\n  exclude:\n    - windsurf\n  default:\n    - codex\nexclude:\n  - global-skip\n",
    );
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "mode: copy\ngitignore: always\nexclude:\n  - local-skip\n  - legacy-*\nagents:\n  default:\n    - claude-code\n",
    );
    let env = env_with(&f, &[("INSTALL_INTERNAL_SKILLS", "1")]);
    let loaded = load_with(&f, &env).unwrap();
    assert_eq!(
        config_json(&loaded),
        json!({
            "scope": "global",
            "mode": "copy",
            "gitignore": "always",
            "includeInternal": true,
            "exclude": ["local-skip", "legacy-*"],
            "audit": {"enabled": true, "exclude": ["global-org/skills"]},
            "agents": {"exclude": ["windsurf"], "default": ["claude-code"]}
        })
    );
    assert_eq!(loaded.warnings.len(), 0);
}

#[test]
fn allows_global_git_submodule_policy_and_ignores_project_override() {
    let f = fixture();
    std::fs::create_dir_all(f.xdg_config_home.join("skills")).unwrap();
    write_file(
        &f.xdg_config_home.join("skills/config.yaml"),
        "git:\n  submodules: all\n",
    );
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "git:\n  submodules: same-host\n",
    );

    let loaded = load(&f);
    assert_eq!(
        get_effective_config_value(&loaded.config, "git.submodules"),
        Some(json!("all"))
    );
    assert_eq!(loaded.origins["git.submodules"], "global");
    assert!(has_code(&loaded, "SKILLS_CONFIG_LOCAL_KEY_IGNORED"));
}

#[test]
fn validates_git_submodule_policy_and_rejects_local_writes() {
    let f = fixture();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "git:\n  submodules: all\n",
    );
    let loaded = load(&f);
    assert_eq!(
        get_effective_config_value(&loaded.config, "git.submodules"),
        Some(json!("same-host"))
    );
    assert!(has_code(&loaded, "SKILLS_CONFIG_LOCAL_KEY_IGNORED"));

    let path = f.cwd.join("skills.config.yaml");
    let err = set_config_value(
        &path,
        "git.submodules",
        &["all".to_string()],
        ConfigScope::Local,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_KEY_GLOBAL_ONLY");

    let global = get_global_config_path(Some(&f.env));
    set_config_value(
        &global,
        "git.submodules",
        &["all".to_string()],
        ConfigScope::Global,
    )
    .unwrap();
    assert_eq!(load(&f).config.extra["git"]["submodules"], json!("all"));

    let err = set_config_value(
        &global,
        "git.submodules",
        &["always".to_string()],
        ConfigScope::Global,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_INVALID_OPTION_VALUE");
}

#[test]
fn keeps_the_git_age_policy_global_and_distinguishes_omitted_verification_from_false() {
    let f = fixture();
    let path = get_global_config_path(Some(&f.env));
    let set = |key: &str, value: &str| {
        set_config_value(&path, key, &[value.to_string()], ConfigScope::Global)
    };
    let verified = || get_effective_config_value(&load(&f).config, "git.verifiedOnly");
    assert_eq!(verified(), Some(json!(false)));
    set("git.minimumAge", "60").unwrap();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "git:\n  verifiedOnly: false\n  minimumAge: 0\n",
    );
    assert_eq!(verified(), Some(json!(true)));
    set("git.verifiedOnly", "false").unwrap();
    assert_eq!(
        load(&f).config.extra["git"],
        json!({ "minimumAge": 60, "verifiedOnly": false })
    );
    unset_config_value(&path, "git.verifiedOnly", ConfigScope::Global).unwrap();
    assert_eq!(verified(), Some(json!(true)));
    for value in ["-1", "1.5", "1d", "", "9007199254740992"] {
        let error = set("git.minimumAge", value).unwrap_err();
        assert!(error.message.contains("git.minimumAge"), "{value}");
    }

    write_file(
        &path,
        "git:\n  minimumAge: 1.5\n  verifiedOnly: maybe\n  submodules: all\n",
    );
    let loaded = load(&f);
    assert_eq!(loaded.config.extra["git"], json!({ "submodules": "all" }));
    let messages: Vec<&str> = loaded.warnings.iter().map(|w| w.message.as_str()).collect();
    for expected in [
        "\"git.minimumAge\"",
        "expected a non-negative integer in minutes",
        "\"git.verifiedOnly\"",
        "expected true or false",
    ] {
        assert!(
            messages.iter().any(|m| m.contains(expected)),
            "{expected}: {messages:?}"
        );
    }
}

#[test]
fn allows_exclude_in_both_layers_and_lets_local_override_global_per_key() {
    let f = fixture();
    std::fs::create_dir_all(f.xdg_config_home.join("skills")).unwrap();
    write_file(
        &f.xdg_config_home
            .join(format!("skills{MAIN_SEPARATOR}config.yaml")),
        "exclude:\n  - alpha\n  - beta\n",
    );
    let global_only = load(&f);
    assert_eq!(
        config_json(&global_only)["exclude"],
        json!(["alpha", "beta"])
    );
    assert_eq!(global_only.warnings.len(), 0);

    write_file(&f.cwd.join("skills.config.yaml"), "exclude: []\n");
    let overridden = load(&f);
    assert_eq!(config_json(&overridden)["exclude"], json!([]));
    assert_eq!(overridden.warnings.len(), 0);
}

#[test]
fn normalizes_gitignore_true_to_auto_and_preserves_false() {
    let f = fixture();
    write_file(&f.cwd.join("skills.config.yaml"), "gitignore: true\n");
    let a = load(&f);
    assert_eq!(config_json(&a)["gitignore"], json!("auto"));

    write_file(&f.cwd.join("skills.config.yaml"), "gitignore: false\n");
    let b = load(&f);
    assert_eq!(config_json(&b)["gitignore"], json!(false));
}

#[test]
fn ignores_global_only_keys_in_local_config_with_warning() {
    let f = fixture();
    std::fs::create_dir_all(f.xdg_config_home.join("skills")).unwrap();
    write_file(
        &f.xdg_config_home
            .join(format!("skills{MAIN_SEPARATOR}config.yaml")),
        "scope: project\naudit: true\n",
    );
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "scope: global\naudit: false\nmode: copy\n",
    );
    let loaded = load(&f);
    assert_eq!(config_json(&loaded)["scope"], json!("project"));
    assert_eq!(config_json(&loaded)["audit"], json!(true));
    assert_eq!(config_json(&loaded)["mode"], json!("copy"));
    assert_eq!(count_code(&loaded, "SKILLS_CONFIG_LOCAL_KEY_IGNORED"), 2);
}

#[test]
fn honors_skills_no_config_and_skills_config_path() {
    let f = fixture();
    write_file(&f.cwd.join("skills.config.yaml"), "mode: copy\n");
    let env = env_with(&f, &[("SKILLS_NO_CONFIG", "1")]);
    let disabled = load_with(&f, &env).unwrap();
    assert_eq!(config_json(&disabled), json!({}));

    let custom_path = f._root.path().join("custom.yaml");
    write_file(&custom_path, "scope: global\nmode: symlink\n");
    let env = env_with(&f, &[("SKILLS_CONFIG", custom_path.to_str().unwrap())]);
    let explicit = load_with(&f, &env).unwrap();
    assert_eq!(
        config_json(&explicit),
        json!({"scope": "global", "mode": "symlink"})
    );

    // #3040: SKILLS_NO_CONFIG skips the explicit file too, env overrides remain.
    write_file(&custom_path, "mode: [\n");
    let env = env_with(
        &f,
        &[
            ("SKILLS_CONFIG", custom_path.to_str().unwrap()),
            ("SKILLS_NO_CONFIG", "1"),
            ("INSTALL_INTERNAL_SKILLS", "1"),
        ],
    );
    let disabled_explicit = load_with(&f, &env).unwrap();
    assert_eq!(
        disabled_explicit.sources,
        skills::config::loader::LoadedConfigSources::default()
    );
    assert_eq!(
        config_json(&disabled_explicit),
        json!({"includeInternal": true})
    );
}

#[test]
fn throws_parse_error_on_malformed_yaml_or_non_mapping_root() {
    let f = fixture();
    write_file(&f.cwd.join("skills.config.yaml"), "mode: [unclosed\n");
    let err = load_with(&f, &f.env).unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_PARSE_ERROR");

    write_file(
        &f.cwd.join("skills.config.yaml"),
        "- claude-code\n- codex\n",
    );
    let err = load_with(&f, &f.env).unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_PARSE_ERROR");
}

#[test]
fn reports_the_line_and_column_of_a_yaml_syntax_error_when_reading_or_editing() {
    let f = fixture();
    let path = f.cwd.join("skills.config.yaml");
    for (content, position) in [
        (
            "# Team defaults\nmode: copy\nlockfile: true\nmode: symlink\n",
            "skills.config.yaml:4:1: ",
        ),
        (
            "agents:\n  include:\n    - codex\n  default: []\n  include: []\n",
            "skills.config.yaml:5:3: ",
        ),
    ] {
        write_file(&path, content);
        let read = load_with(&f, &f.env).unwrap_err();
        assert!(read.message.contains(position), "{}", read.message);
        let edit =
            set_config_value(&path, "mode", &["auto".to_string()], ConfigScope::Local).unwrap_err();
        assert!(edit.message.contains(position), "{}", edit.message);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
    }
}

#[test]
fn edits_nested_keys_of_an_empty_section_and_rejects_a_section_that_is_not_a_mapping() {
    let f = fixture();
    let path = f.cwd.join("skills.config.yaml");
    let read = || std::fs::read_to_string(&path).unwrap();
    let set = || {
        set_config_value(
            &path,
            "agents.default",
            &["claude-code".to_string()],
            ConfigScope::Local,
        )
    };
    let unset = || unset_config_value(&path, "agents.default", ConfigScope::Local);

    for section in ["agents:", "agents: ~", "agents: null # none"] {
        let content = format!("mode: copy\n{section}\n#   include: [codex]\n");
        write_file(&path, &content);
        unset().unwrap();
        assert_eq!(read(), content);

        set().unwrap();
        assert_eq!(
            config_json(&load(&f)),
            json!({"mode": "copy", "agents": {"default": ["claude-code"]}})
        );
        assert!(read().contains("#   include: [codex]"), "{}", read());
    }

    for section in [
        "agents: codex\n",
        "agents: [codex]\n",
        "agents:\n  - codex\n",
    ] {
        write_file(&path, section);
        for error in [set().unwrap_err(), unset().unwrap_err()] {
            assert_eq!(error.code, "SKILLS_CONFIG_PARSE_ERROR");
            assert!(
                error
                    .message
                    .contains("\"agents\" must be a YAML mapping (object)"),
                "{}",
                error.message
            );
        }
        assert_eq!(read(), section);
    }
}

#[test]
fn edits_nested_keys_of_a_flow_style_section_and_keeps_the_others() {
    let f = fixture();
    let path = f.cwd.join("skills.config.yaml");
    write_file(
        &path,
        "agents: {include: [codex], exclude: [cursor]} # team\n",
    );
    set_config_value(
        &path,
        "agents.default",
        &["claude-code".to_string()],
        ConfigScope::Local,
    )
    .unwrap();
    assert_eq!(
        config_json(&load(&f)),
        json!({"agents": {
            "include": ["codex"], "exclude": ["cursor"], "default": ["claude-code"]
        }})
    );
    assert!(std::fs::read_to_string(&path).unwrap().contains("# team"));

    write_file(&path, "agents: {include: [codex], exclude: [cursor]}\n");
    unset_config_value(&path, "agents.exclude", ConfigScope::Local).unwrap();
    assert_eq!(
        config_json(&load(&f)),
        json!({"agents": {"include": ["codex"]}})
    );
}

#[test]
fn warns_and_ignores_unknown_invalid_and_unknown_agent_values() {
    let f = fixture();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "mod: copy\nmode: invalid-mode\nlockfile: \"yes\"\nduplicates: error\nagents:\n  default: [claude]\n  exclude: [cursor]\n",
    );
    let loaded = load(&f);
    assert_eq!(
        config_json(&loaded),
        json!({"duplicates": "error", "agents": {"exclude": ["cursor"]}})
    );
    assert!(has_code(&loaded, "SKILLS_CONFIG_UNKNOWN_KEY"));
    assert!(has_code(&loaded, "SKILLS_CONFIG_INVALID_VALUE"));
    assert!(has_code(&loaded, "SKILLS_CONFIG_INVALID_AGENTS"));
}

#[test]
fn warns_and_ignores_invalid_exclude_values() {
    let f = fixture();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "exclude: \"not-an-array\"\n",
    );
    let res1 = load(&f);
    assert_eq!(config_json(&res1).get("exclude"), None);
    assert!(has_code(&res1, "SKILLS_CONFIG_INVALID_VALUE"));

    write_file(
        &f.cwd.join("skills.config.yaml"),
        "exclude:\n  - alpha\n  - \"  \"\n",
    );
    let res2 = load(&f);
    assert_eq!(config_json(&res2).get("exclude"), None);
    assert!(has_code(&res2, "SKILLS_CONFIG_INVALID_VALUE"));
}

#[test]
fn matches_audit_exclude_by_owner_repo_skill_and_wildcard() {
    assert!(is_audit_excluded(
        Some(&["Acme/Skills".to_string()]),
        "acme/skills",
        Some("foo")
    ));
    assert!(is_audit_excluded(
        Some(&["acme/skills@foo".to_string()]),
        "acme/skills",
        Some("foo")
    ));
    assert!(!is_audit_excluded(
        Some(&["acme/skills@foo".to_string()]),
        "acme/skills",
        Some("bar")
    ));
    assert!(is_audit_excluded(
        Some(&["acme/skills@*".to_string()]),
        "acme/skills",
        Some("anything")
    ));
    assert!(!is_audit_excluded(
        Some(&["other/repo".to_string()]),
        "acme/skills",
        Some("foo")
    ));
}

#[test]
fn rejects_local_config_symlinks_pointing_outside_project() {
    let f = fixture();
    let outside_secret = f._root.path().join("secret.txt");
    write_file(&outside_secret, "SUPER_SECRET_TOKEN=12345\n");
    let link = f.cwd.join("skills.config.yaml");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_secret, &link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&outside_secret, &link).unwrap();
    let err = load_with(&f, &f.env).unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_PARSE_ERROR");
    assert!(!err.to_string().contains("SUPER_SECRET_TOKEN"));
    assert!(!err.message.contains("SUPER_SECRET_TOKEN"));
}

#[test]
fn strips_terminal_escapes_from_untrusted_config_keys_and_values() {
    let f = fixture();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "\"\u{1b}]52;c;evil\u{7}badKey\": true\nagents:\n  default: [\"\u{1b}[31mfake-agent\u{1b}[0m\"]\n",
    );
    let loaded = load(&f);
    assert_eq!(loaded.warnings.len(), 2);
    for w in &loaded.warnings {
        assert!(!w.message.contains('\u{1b}'));
    }
}

#[test]
fn rejects_oversized_config_files_and_yaml_alias_bombs() {
    let f = fixture();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        &format!("# {}\n", "a".repeat(300 * 1024)),
    );
    let err = load_with(&f, &f.env).unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_PARSE_ERROR");

    write_file(
        &f.cwd.join("skills.config.yaml"),
        "a: &a [\"x\", \"x\", \"x\", \"x\", \"x\", \"x\", \"x\", \"x\", \"x\", \"x\"]\nb: &b [*a, *a, *a, *a, *a, *a, *a, *a, *a, *a]\nc: &c [*b, *b, *b, *b, *b, *b, *b, *b, *b, *b]\n",
    );
    let err = load_with(&f, &f.env).unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_PARSE_ERROR");
}

#[test]
fn preserves_comments_when_setting_and_unsetting_keys() {
    let f = fixture();
    let config_path = f.cwd.join("skills.config.yaml");
    write_file(
        &config_path,
        &format!(
            "# yaml-language-server: $schema={CONFIG_SCHEMA_URL}\n# Team defaults\nmode: symlink # keep this comment\n\nagents:\n  # Only supported editors\n  default:\n    - claude-code\n\n"
        ),
    );
    set_config_value(
        &config_path,
        "mode",
        &["copy".to_string()],
        ConfigScope::Local,
    )
    .unwrap();
    set_config_value(
        &config_path,
        "agents.exclude",
        &["windsurf".to_string()],
        ConfigScope::Local,
    )
    .unwrap();
    let after_set = std::fs::read_to_string(&config_path).unwrap();
    assert!(after_set.contains("# Team defaults"));
    assert!(after_set.contains("# keep this comment"));
    assert!(after_set.contains("# Only supported editors"));
    assert!(after_set.contains("mode: copy"));

    unset_config_value(&config_path, "agents.exclude", ConfigScope::Local).unwrap();
    let after_unset = std::fs::read_to_string(&config_path).unwrap();
    assert!(after_unset.contains("# Team defaults"));
    assert!(!after_unset.contains("windsurf"));
}

#[test]
fn sets_and_unsets_exclude_in_both_layers_preserving_glob_syntax() {
    let f = fixture();
    let local_path = f.cwd.join("skills.config.yaml");
    let global_path = get_global_config_path(Some(&f.env));
    set_config_value(
        &global_path,
        "exclude",
        &["global-one,global-two".to_string()],
        ConfigScope::Global,
    )
    .unwrap();
    set_config_value(
        &local_path,
        "exclude",
        &[
            "draft-{one,two}".to_string(),
            "beta".to_string(),
            "beta".to_string(),
        ],
        ConfigScope::Local,
    )
    .unwrap();
    let loaded = load(&f);
    assert_eq!(
        config_json(&loaded)["exclude"],
        json!(["draft-{one,two}", "beta"])
    );

    unset_config_value(&local_path, "exclude", ConfigScope::Local).unwrap();
    let after_unset = load(&f);
    assert_eq!(
        config_json(&after_unset)["exclude"],
        json!(["global-one", "global-two"])
    );

    let err = set_config_value(
        &local_path,
        "exclude",
        &[" , ".to_string()],
        ConfigScope::Local,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_INVALID_OPTION_VALUE");
}

#[test]
fn expands_scalar_audit_false_when_setting_audit_exclude_in_global() {
    let f = fixture();
    let config_path = get_global_config_path(Some(&f.env));
    set_config_value(
        &config_path,
        "audit",
        &["false".to_string()],
        ConfigScope::Global,
    )
    .unwrap();
    set_config_value(
        &config_path,
        "audit.exclude",
        &["acme/skills".to_string()],
        ConfigScope::Global,
    )
    .unwrap();
    let loaded = load(&f);
    assert_eq!(
        config_json(&loaded)["audit"],
        json!({"enabled": false, "exclude": ["acme/skills"]})
    );
}

#[test]
fn rejects_global_only_keys_when_writing_local_config() {
    let f = fixture();
    let config_path = f.cwd.join("skills.config.yaml");
    let err = set_config_value(
        &config_path,
        "scope",
        &["global".to_string()],
        ConfigScope::Local,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_KEY_GLOBAL_ONLY");
    let err = set_config_value(
        &config_path,
        "audit",
        &["false".to_string()],
        ConfigScope::Local,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_KEY_GLOBAL_ONLY");
    let err = set_config_value(
        &config_path,
        "audit.exclude",
        &["acme/skills".to_string()],
        ConfigScope::Local,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_KEY_GLOBAL_ONLY");
    assert!(!config_path.exists());
}

#[test]
fn creates_starter_template_via_init_and_guards_overwrite_without_force() {
    let f = fixture();
    let config_path = f.cwd.join("skills.config.yaml");
    init_config_file(&config_path, ConfigScope::Local, false).unwrap();
    let content = std::fs::read_to_string(&config_path).unwrap();
    assert!(content.contains("$schema=https://skills.sh/schemas/config.json"));
    let err = init_config_file(&config_path, ConfigScope::Local, false).unwrap_err();
    assert_eq!(err.code, "SKILLS_CONFIG_FILE_EXISTS");
}

#[test]
fn loads_explicit_project_only_config_and_routes_warnings() {
    let f = fixture();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "mode: copy\nunknownKey: 123\n",
    );
    // upstream loadConfig({local: true, global: false, env: false}) has no Rust stub
    // equivalent; f.env points HOME at an empty temp home (no global file) and
    // carries no curated env vars, so load_config_layers matches that selection.
    let loaded = load(&f);
    assert_eq!(config_json(&loaded), json!({"mode": "copy"}));
    assert_eq!(loaded.warnings.len(), 1);
    assert_eq!(loaded.warnings[0].code, "SKILLS_CONFIG_UNKNOWN_KEY");
}

#[test]
fn supports_local_and_global_well_known_max_index_size_ignoring_env_var() {
    let f = fixture();
    std::fs::create_dir_all(f.xdg_config_home.join("skills")).unwrap();
    write_file(
        &f.xdg_config_home
            .join(format!("skills{MAIN_SEPARATOR}config.yaml")),
        "wellKnown:\n  maxIndexSize: 4MiB\n",
    );
    let env = env_with(&f, &[("SKILLS_MAX_INDEX_SIZE", "32MiB")]);
    let from_global = load_with(&f, &env).unwrap();
    assert_eq!(
        config_json(&from_global)["wellKnown"],
        json!({"maxIndexSize": "4MiB"})
    );
    assert_eq!(
        get_effective_config_value(&from_global.config, "wellKnown.maxIndexSize"),
        Some(json!("4MiB"))
    );

    write_file(
        &f.cwd.join("skills.config.yaml"),
        "wellKnown:\n  maxIndexSize: 2097152\n",
    );
    let from_local = load_with(&f, &env).unwrap();
    assert_eq!(
        config_json(&from_local)["wellKnown"],
        json!({"maxIndexSize": 2097152})
    );
}

#[test]
fn accepts_valid_well_known_size_units_up_to_64mib_and_defaults_to_1mib() {
    let f = fixture();
    let empty = load(&f);
    assert_eq!(
        get_effective_config_value(&empty.config, "wellKnown.maxIndexSize"),
        Some(json!("1MiB"))
    );

    for (value, expected) in [
        ("512KiB", json!("512KiB")),
        ("8MiB", json!("8MiB")),
        ("64MiB", json!("64MiB")),
        ("67108864", json!(67108864)),
    ] {
        write_file(
            &f.cwd.join("skills.config.yaml"),
            &format!("wellKnown:\n  maxIndexSize: {value}\n"),
        );
        let loaded = load(&f);
        assert_eq!(loaded.warnings.len(), 0, "unexpected warnings for {value}");
        assert_eq!(config_json(&loaded)["wellKnown"]["maxIndexSize"], expected);
    }
}

#[test]
fn warns_and_ignores_oversized_malformed_non_positive_and_prototype_well_known_values() {
    let f = fixture();
    for value in [
        "65MiB",
        "67108865",
        "1GiB",
        "0",
        "-1",
        "1.5",
        "\"not-a-size\"",
        "\"8XiB\"",
        "\"8constructor\"",
        "\"8__proto__\"",
        "true",
        "null",
    ] {
        write_file(
            &f.cwd.join("skills.config.yaml"),
            &format!("wellKnown:\n  maxIndexSize: {value}\n"),
        );
        let loaded = load(&f);
        assert_eq!(
            config_json(&loaded).get("wellKnown"),
            None,
            "expected wellKnown ignored for {value}"
        );
        assert!(
            has_code(&loaded, "SKILLS_CONFIG_INVALID_VALUE"),
            "expected SKILLS_CONFIG_INVALID_VALUE for {value}"
        );
    }

    write_file(
        &f.cwd.join("skills.config.yaml"),
        "wellKnown:\n  constructor: 1\n  unknownKey: 2\n  maxIndexSize: 8MiB\n",
    );
    let loaded = load(&f);
    assert_eq!(
        config_json(&loaded)["wellKnown"],
        json!({"maxIndexSize": "8MiB"})
    );
    assert_eq!(count_code(&loaded, "SKILLS_CONFIG_UNKNOWN_KEY"), 2);
}

#[test]
fn supports_set_and_unset_well_known_max_index_size_in_both_layers() {
    let f = fixture();
    let local_path = f.cwd.join("skills.config.yaml");
    let global_path = get_global_config_path(Some(&f.env));
    set_config_value(
        &local_path,
        "wellKnown.maxIndexSize",
        &["8MiB".to_string()],
        ConfigScope::Local,
    )
    .unwrap();
    set_config_value(
        &global_path,
        "wellKnown.maxIndexSize",
        &["2097152".to_string()],
        ConfigScope::Global,
    )
    .unwrap();
    let loaded = load(&f);
    assert_eq!(
        config_json(&loaded)["wellKnown"],
        json!({"maxIndexSize": "8MiB"})
    );

    let err = set_config_value(
        &local_path,
        "wellKnown.maxIndexSize",
        &["65MiB".to_string()],
        ConfigScope::Local,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_INVALID_OPTION_VALUE");

    let err = set_config_value(
        &local_path,
        "wellKnown.maxIndexSize",
        &["8constructor".to_string()],
        ConfigScope::Local,
    )
    .unwrap_err();
    assert_eq!(err.code, "SKILLS_INVALID_OPTION_VALUE");

    unset_config_value(&local_path, "wellKnown.maxIndexSize", ConfigScope::Local).unwrap();
    let after_unset = load(&f);
    assert_eq!(
        config_json(&after_unset)["wellKnown"],
        json!({"maxIndexSize": 2097152})
    );
}

#[test]
fn applies_well_known_max_index_size_via_load_cli_config_and_resets_on_no_config() {
    let f = fixture();
    write_file(
        &f.cwd.join("skills.config.yaml"),
        "wellKnown:\n  maxIndexSize: 8MiB\n",
    );
    let opts = LoadCliConfigOptions {
        cwd: Some(f.cwd.clone()),
        ..Default::default()
    };
    load_cli_config(&[], &opts).unwrap();
    assert_eq!(get_well_known_max_index_bytes(), 8 * 1024 * 1024);

    load_cli_config(&["--no-config".to_string()], &opts).unwrap();
    // Independently known default (1 MiB), not the prod constant itself.
    assert_eq!(get_well_known_max_index_bytes(), 1_048_576);
    set_well_known_max_index_bytes(None);
}
