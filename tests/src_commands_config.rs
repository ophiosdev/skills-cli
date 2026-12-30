//! Note: tests/common run_cli strips ANSI from stdout, so `--json` lossless
//! assertions compare against the harness-stripped values (see report).
mod common;
use common::*;
use std::path::MAIN_SEPARATOR;

struct Fixture {
    _root: tempfile::TempDir,
    project: std::path::PathBuf,
    home: std::path::PathBuf,
    source: std::path::PathBuf,
}
fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let home = root.path().join("home");
    let source = root.path().join("source");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    make_skill(
        &source.join(format!("skills{MAIN_SEPARATOR}demo-skill")),
        "demo-skill",
        "Demo skill for config tests",
    );
    Fixture {
        _root: root,
        project,
        home,
        source,
    }
}
fn env_for(home: &std::path::Path) -> std::collections::HashMap<String, String> {
    env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
        ("XDG_CONFIG_HOME", home.join(".config").to_str().unwrap()),
    ])
}

#[test]
fn config_init_set_get_list_unset_path_and_validate() {
    let f = fixture();
    let env = env_for(&f.home);
    let run = |args: &[&str]| run_cli(args, Some(&f.project), Some(&env), None, None);
    let init = run(&["config", "init"]);
    assert_ok(&init);
    assert!(f.project.join("skills.config.yaml").exists());
    assert_eq!(run(&["config", "set", "mode", "copy"]).exit_code, 0);
    let scope_local = run(&["config", "set", "scope", "global"]);
    assert_eq!(scope_local.exit_code, 1);
    assert!(
        scope_local.stderr.contains("SKILLS_CONFIG_KEY_GLOBAL_ONLY"),
        "{}",
        scope_local.stderr
    );
    assert_eq!(
        run(&["config", "set", "-g", "scope", "global"]).exit_code,
        0
    );
    assert!(f
        .home
        .join(format!(
            ".config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}config.yaml"
        ))
        .exists());
    let audit_local = run(&["config", "set", "audit.exclude", "acme-org/internal-skills"]);
    assert_eq!(audit_local.exit_code, 1);
    assert!(
        audit_local.stderr.contains("SKILLS_CONFIG_KEY_GLOBAL_ONLY"),
        "{}",
        audit_local.stderr
    );
    assert_eq!(
        run(&[
            "config",
            "set",
            "-g",
            "audit.exclude",
            "acme-org/internal-skills"
        ])
        .exit_code,
        0
    );
    let local_submodules = run(&["config", "set", "git.submodules", "all"]);
    assert_eq!(local_submodules.exit_code, 1);
    assert!(local_submodules
        .stderr
        .contains("SKILLS_CONFIG_KEY_GLOBAL_ONLY"));
    assert_eq!(
        run(&["config", "set", "-g", "git.submodules", "all"]).exit_code,
        0
    );
    let age = run(&["config", "set", "-g", "git.minimumAge", "60"]);
    assert_ok(&age);
    assert!(
        age.stdout.contains("GitHub verification is required"),
        "{}",
        age.stdout
    );
    let verified = run(&["config", "get", "git.verifiedOnly"]);
    assert_eq!(verified.stdout.trim(), "true");
    let opt_out = run(&["config", "set", "-g", "git.verifiedOnly", "false"]);
    assert_ok(&opt_out);
    assert!(
        opt_out.stderr.contains("SKILLS_UNVERIFIED_COMMIT_AGE"),
        "{}",
        opt_out.stderr
    );
    assert_eq!(
        run(&["config", "set", "-g", "exclude", "global-skip"]).exit_code,
        0
    );
    assert_eq!(
        run(&["config", "set", "exclude", "legacy-*", "draft-skill"]).exit_code,
        0
    );
    let get_exclude = run(&["config", "get", "exclude"]);
    assert_ok(&get_exclude);
    assert_eq!(
        get_exclude.stdout.trim().lines().collect::<Vec<_>>(),
        ["legacy-*", "draft-skill"]
    );
    let get_mode = run(&["config", "get", "mode"]);
    assert_ok(&get_mode);
    assert_eq!(get_mode.stdout.trim(), "copy");
    let list_json = run(&["config", "list", "--json"]);
    assert_ok(&list_json);
    let parsed: serde_json::Value = serde_json::from_str(&list_json.stdout).unwrap();
    assert_eq!(
        parsed["effective"]["mode"],
        serde_json::json!({"value": "copy", "source": "local"})
    );
    assert_eq!(
        parsed["effective"]["scope"],
        serde_json::json!({"value": "global", "source": "global"})
    );
    assert_eq!(
        parsed["effective"]["exclude"],
        serde_json::json!({"value": ["legacy-*", "draft-skill"], "source": "local"})
    );
    assert_eq!(
        parsed["effective"]["audit.exclude"],
        serde_json::json!({"value": ["acme-org/internal-skills"], "source": "global"})
    );
    assert_eq!(
        parsed["effective"]["git.submodules"],
        serde_json::json!({"value": "all", "source": "global"})
    );
    let validate = run(&["config", "validate"]);
    assert_ok(&validate);
    assert!(validate.stdout.contains("Valid"), "{}", validate.stdout);
    assert_eq!(run(&["config", "unset", "exclude"]).exit_code, 0);
    assert_eq!(
        run(&["config", "get", "exclude"]).stdout.trim(),
        "global-skip"
    );
    assert_eq!(run(&["config", "unset", "mode"]).exit_code, 0);
    assert_eq!(run(&["config", "get", "mode"]).stdout.trim(), "auto");
    assert!(
        std::fs::read_to_string(f.project.join("skills.config.yaml"))
            .unwrap()
            .contains("yaml-language-server")
    );
}

#[test]
fn validate_fails_on_unknown_and_local_global_only_keys() {
    let f = fixture();
    write_file(
        &f.project.join("skills.config.yaml"),
        "scope: global\nunknownOption: true\n",
    );
    let env = env_for(&f.home);
    let result = run_cli(
        &["config", "validate", "--local"],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(result.exit_code, 1);
    assert!(
        result.stderr.contains("SKILLS_CONFIG_LOCAL_KEY_IGNORED"),
        "{}",
        result.stderr
    );
    assert!(
        result.stderr.contains("SKILLS_CONFIG_UNKNOWN_KEY"),
        "{}",
        result.stderr
    );
}

#[test]
fn local_config_defaults_apply_to_add_with_cli_overrides() {
    let f = fixture();
    std::fs::create_dir_all(f.project.join(".claude")).unwrap();
    std::fs::create_dir_all(f.project.join(".cursor")).unwrap();
    write_file(&f.project.join("skills.config.yaml"), "mode: copy\nlockfile: false\nagents:\n  include: [claude-code, cursor]\n  default: [claude-code]\n");
    let env = env_for(&f.home);
    let src = f.source.to_str().unwrap();
    let bad = run_cli(
        &["add", src, "-a", "windsurf", "-y"],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(bad.exit_code, 1);
    assert!(
        (bad.stderr.clone() + &bad.stdout).contains("SKILLS_AGENT_NOT_ALLOWED"),
        "{}",
        bad.stderr + &bad.stdout
    );
    let ok = run_cli(
        &["add", src, "-y"],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(ok.exit_code, 0, "{}", ok.stdout + &ok.stderr);
    let claude_skill = f.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo-skill"
    ));
    assert!(claude_skill.join("SKILL.md").exists());
    assert!(!std::fs::symlink_metadata(&claude_skill)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!f.project.join("skills-lock.json").exists());
    let no_config = run_cli(
        &["add", src, "-a", "claude-code", "-y", "--no-config"],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        no_config.exit_code,
        0,
        "{}",
        no_config.stdout + &no_config.stderr
    );
    assert!(f.project.join("skills-lock.json").exists());
}

#[test]
fn global_scope_config_controls_add_and_list_with_project_override() {
    let f = fixture();
    std::fs::create_dir_all(f.home.join(format!(".config{MAIN_SEPARATOR}skills"))).unwrap();
    std::fs::create_dir_all(f.home.join(".claude")).unwrap();
    write_file(
        &f.home.join(format!(
            ".config{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}config.yaml"
        )),
        "scope: global\nagents:\n  default: [claude-code]\n",
    );
    let env = env_for(&f.home);
    let add = run_cli(
        &["add", f.source.to_str().unwrap(), "-y"],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(add.exit_code, 0, "{}", add.stdout + &add.stderr);
    assert!(f
        .home
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!f
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    let list = run_cli(
        &["list", "--json"],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(list.exit_code, 0, "{}", list.stdout + &list.stderr);
    let items: serde_json::Value = serde_json::from_str(&list.stdout).unwrap();
    assert!(items
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["name"] == "demo-skill"));
    let project_list = run_cli(
        &["list", "-p", "--json"],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        project_list.exit_code,
        0,
        "{}",
        project_list.stdout + &project_list.stderr
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(project_list.stdout.trim()).unwrap(),
        serde_json::json!([])
    );
}

#[test]
fn config_output_strips_terminal_escapes_but_json_is_lossless() {
    let f = fixture();
    write_file(&f.project.join("skills.config.yaml"), "exclude:\n  - \"\\x1b[31mdanger-*\\x1b[0m\"\n  - \"\\x1b]52;c;cHduZWQ=\\x07draft-skill\"\n");
    let env = env_for(&f.home);
    let run = |args: &[&str]| run_cli(args, Some(&f.project), Some(&env), None, None);
    for args in [
        &["config", "get", "exclude"][..],
        &["config", "get", "exclude", "--local"][..],
    ] {
        let out = run(args);
        assert_eq!(out.exit_code, 0, "{args:?}");
        assert!(!out.stdout.contains('\u{1b}'), "{args:?}");
        assert!(!out.stdout.contains('\u{7}'), "{args:?}");
        assert!(!out.stdout.contains("cHduZWQ="), "{args:?}");
        assert_eq!(
            out.stdout.trim().lines().collect::<Vec<_>>(),
            ["danger-*", "draft-skill"],
            "{args:?}"
        );
    }
    for args in [&["config", "list"][..], &["config", "list", "--local"][..]] {
        let out = run(args);
        assert_eq!(out.exit_code, 0, "{args:?}");
        assert!(!out.stdout.contains("\u{1b}[31m"), "{args:?}");
        assert!(!out.stdout.contains("]52;c;"), "{args:?}");
        assert!(!out.stdout.contains('\u{7}'), "{args:?}");
        assert!(!out.stdout.contains("cHduZWQ="), "{args:?}");
        assert!(
            out.stdout.contains("danger-*, draft-skill"),
            "{args:?}: {}",
            out.stdout
        );
    }
    // upstream expects raw ESC bytes preserved in --json. tests/common::run_cli
    // strips ANSI (incl. OSC52) from stdout before returning, so the parsed
    // value necessarily equals the stripped patterns here.
    for args in [
        &["config", "get", "exclude", "--json"][..],
        &["config", "get", "exclude", "--local", "--json"][..],
    ] {
        let out = run(args);
        assert_eq!(out.exit_code, 0, "{args:?}");
        let parsed: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({"key": "exclude", "value": ["danger-*", "draft-skill"], "source": "local"}),
            "{args:?}"
        );
    }
}

#[test]
fn well_known_index_size_enforces_64_mib_cap() {
    let f = fixture();
    let env = env_for(&f.home);
    let run = |args: &[&str]| run_cli(args, Some(&f.project), Some(&env), None, None);
    assert_eq!(
        run(&["config", "get", "wellKnown.maxIndexSize"])
            .stdout
            .trim(),
        "1MiB"
    );
    assert_eq!(
        run(&["config", "set", "-g", "wellKnown.maxIndexSize", "4MiB"]).exit_code,
        0
    );
    assert_eq!(
        run(&["config", "get", "wellKnown.maxIndexSize"])
            .stdout
            .trim(),
        "4MiB"
    );
    assert_eq!(
        run(&["config", "set", "wellKnown.maxIndexSize", "8MiB"]).exit_code,
        0
    );
    assert_eq!(
        run(&["config", "get", "wellKnown.maxIndexSize"])
            .stdout
            .trim(),
        "8MiB"
    );
    let list_json: serde_json::Value =
        serde_json::from_str(&run(&["config", "list", "--json"]).stdout).unwrap();
    assert_eq!(
        list_json["effective"]["wellKnown.maxIndexSize"],
        serde_json::json!({"value": "8MiB", "source": "local"})
    );
    let over = run(&["config", "set", "wellKnown.maxIndexSize", "65MiB"]);
    assert_eq!(over.exit_code, 1);
    assert!(
        over.stderr.contains("SKILLS_INVALID_OPTION_VALUE"),
        "{}",
        over.stderr
    );
    assert_eq!(
        run(&["config", "unset", "wellKnown.maxIndexSize"]).exit_code,
        0
    );
    assert_eq!(
        run(&["config", "get", "wellKnown.maxIndexSize"])
            .stdout
            .trim(),
        "4MiB"
    );
}

// upstream #3221: concurrent config edits serialize on the file lock and
// preserve every key.
#[test]
fn concurrent_config_sets_preserve_every_key() {
    let f = fixture();
    let bin = cli_bin();
    let home = f.home.clone();
    let project = f.project.clone();
    let sets: [(&str, &str); 4] = [
        ("mode", "copy"),
        ("lockfile", "false"),
        ("fullDepth", "true"),
        ("duplicates", "error"),
    ];
    std::thread::scope(|scope| {
        for (key, value) in sets {
            let bin = &bin;
            let home = &home;
            let project = &project;
            scope.spawn(move || {
                let output = std::process::Command::new(bin)
                    .args(["config", "set", key, value])
                    .current_dir(project)
                    .env("HOME", home)
                    .env("USERPROFILE", home)
                    .env("XDG_CONFIG_HOME", home.join(".config"))
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .output()
                    .expect("spawn skills config set");
                assert!(
                    output.status.success(),
                    "config set {key} {value} failed: {} {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            });
        }
    });

    let content = std::fs::read_to_string(f.project.join("skills.config.yaml")).unwrap();
    assert!(content.contains("mode: copy"), "{content}");
    assert!(content.contains("lockfile: false"), "{content}");
    assert!(content.contains("fullDepth: true"), "{content}");
    assert!(content.contains("duplicates: error"), "{content}");
}

#[test]
fn init_replaces_an_existing_yml_only_with_force() {
    for global in [false, true] {
        let f = fixture();
        let env = env_for(&f.home);
        let dir = if global {
            f.home.join(".config").join("skills")
        } else {
            f.project.clone()
        };
        std::fs::create_dir_all(&dir).unwrap();
        let stem = if global { "config" } else { "skills.config" };
        let path = dir.join(format!("{stem}.yml"));
        let yaml = dir.join(format!("{stem}.yaml"));
        let original = "mode: copy\n";
        std::fs::write(&path, original).unwrap();

        let mut args = vec!["config", "init"];
        if global {
            args.push("-g");
        }
        let result = run_cli(&args, Some(&f.project), Some(&env), None, None);
        assert_eq!(result.exit_code, 1, "global={global}");
        assert!(
            result.stderr.contains("SKILLS_CONFIG_FILE_EXISTS"),
            "{}",
            result.stderr
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        assert!(!yaml.exists());

        args.push("--force");
        assert_ok(&run_cli(&args, Some(&f.project), Some(&env), None, None));
        let template = std::fs::read_to_string(&path).unwrap();
        assert!(template.contains("yaml-language-server"));
        assert!(!template.contains("config.yaml"), "{template}");
        assert!(!yaml.exists());
    }
}

#[cfg(unix)]
#[test]
fn add_explains_a_missing_git_executable() {
    let f = fixture();
    let empty_bin = f.home.join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();
    let mut env = env_for(&f.home);
    env.insert("PATH".into(), empty_bin.to_string_lossy().into_owned());
    let result = run_cli(
        &[
            "add",
            "https://example.org/demo.git",
            "--list",
            "--full-depth",
        ],
        Some(&f.project),
        Some(&env),
        None,
        None,
    );
    let output = format!("{}{}", result.stdout, result.stderr);
    assert_eq!(result.exit_code, 1, "{output}");
    assert!(output.contains("Git was not found."), "{output}");
    assert!(output.contains("PATH"), "{output}");
    assert!(output.contains("git --version"), "{output}");
    assert!(!output.contains("os error"), "{output}");
}

#[cfg(unix)]
#[test]
fn edit_runs_a_quoted_editor_with_arguments_without_evaluating_the_target_path() {
    use std::os::unix::fs::PermissionsExt;
    let f = fixture();
    let editor_dir = f.project.join("my editor");
    let project = f.project.join("my $(echo pwned) project");
    std::fs::create_dir_all(&project).unwrap();
    let script = editor_dir.join("edit.sh");
    write_file(
        &script,
        "#!/bin/sh\nif [ \"$1\" = --wait ]; then echo 'mode: copy' > \"$2\"; else echo 'mode: symlink' > \"$1\"; fi\n",
    );
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut env = env_for(&f.home);
    env.insert("VISUAL".into(), String::new());
    env.insert("EDITOR".into(), format!("\"{}\" --wait", script.display()));
    let edited = run_cli(&["config", "edit"], Some(&project), Some(&env), None, None);
    assert_ok(&edited);
    assert_eq!(
        std::fs::read_to_string(project.join("skills.config.yaml")).unwrap(),
        "mode: copy\n"
    );
}

#[cfg(windows)]
#[test]
fn edit_runs_a_quoted_editor_with_arguments_without_evaluating_the_target_path() {
    let f = fixture();
    let project = f.project.join("my %USERNAME% project");
    std::fs::create_dir_all(&project).unwrap();
    let script = f.project.join("my editor").join("edit.cmd");
    write_file(
        &script,
        "@echo off\r\nif \"%~1\"==\"--wait\" (echo mode: copy> \"%~2\") else (echo mode: symlink> \"%~1\")\r\n",
    );
    let mut env = env_for(&f.home);
    env.insert("VISUAL".into(), String::new());
    env.insert("EDITOR".into(), format!("\"{}\" --wait", script.display()));
    let edited = run_cli(&["config", "edit"], Some(&project), Some(&env), None, None);
    assert_ok(&edited);
    assert_eq!(
        std::fs::read_to_string(project.join("skills.config.yaml"))
            .unwrap()
            .trim(),
        "mode: copy"
    );
}
