mod common;
use common::*;

#[test]
fn help_shows_usage_commands_and_options() {
    let output = run_cli_output(&["--help"], None);
    for expected in [
        "Usage: skills <command> [options]",
        "Manage Skills:",
        "init [name]",
        "add <package>",
        "use <package>@<skill>",
        "update",
        "Add Options:",
        "Use Options:",
        "-g, --global",
        "-a, --agent",
        "-s, --skill",
        "-l, --list",
        "-y, --yes",
        "--all",
    ] {
        assert!(output.contains(expected), "missing {expected}");
    }
    assert!(!output.contains("OpenClaw community skills"));
}

#[test]
fn short_help_alias_matches_long_help() {
    assert_eq!(
        run_cli_output(&["-h"], None),
        run_cli_output(&["--help"], None)
    );
}

#[test]
fn version_is_semver() {
    let version = run_cli_output(&["--version"], None);
    let v = version.trim();
    assert_eq!(v.split('.').count(), 3, "{v}");
    assert!(
        v.split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())),
        "{v}"
    );
}

#[test]
fn version_matches_package_version() {
    // The snapshot clone is local-only (see PROCESS.md): only compare when present.
    let Ok(raw) = std::fs::read_to_string("referenences/vendor/skills/package.json") else {
        return;
    };
    let version = run_cli_output(&["--version"], None);
    let package: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(version.trim(), package["version"].as_str().unwrap());
}

#[test]
fn no_arguments_shows_banner_examples() {
    let result = run_cli(&[], None, None, None, None);
    let output = strip_logo(&result.stdout);
    for text in [
        "The open agent skills ecosystem",
        "skills add",
        "skills use",
        "skills update",
        "skills init",
        "skills.sh",
    ] {
        assert!(output.contains(text), "missing {text}");
    }
}

#[test]
fn unknown_command_reports_diagnostic() {
    let result = run_cli(&["unknown-command"], None, None, None, None);
    assert_eq!(result.exit_code, 1);
    let output = if result.stderr.is_empty() {
        run_cli_output(&["unknown-command"], None)
    } else {
        result.stderr.clone()
    };
    assert!(output.contains("[SKILLS_UNKNOWN_COMMAND] Unknown command: unknown-command\n╰▶ fix: Run skills --help for usage."), "{output}");
}

#[test]
fn unknown_command_exits_1() {
    assert_eq!(
        run_cli(&["unknown-command"], None, None, None, None).exit_code,
        1
    );
}

#[test]
fn top_level_help_exits_0() {
    assert_eq!(run_cli(&["--help"], None, None, None, None).exit_code, 0);
}

#[test]
fn top_level_version_exits_0() {
    assert_eq!(run_cli(&["--version"], None, None, None, None).exit_code, 0);
}

#[test]
fn subcommand_help_short_circuits_handlers() {
    for command in [
        "add",
        "update",
        "check",
        "list",
        "init",
        "find",
        "install",
        "experimental_install",
        "sync",
        "experimental_sync",
    ] {
        for flag in ["--help", "-h"] {
            let result = run_cli(&[command, flag], None, None, None, None);
            assert_eq!(result.exit_code, 0, "{command} {flag}");
            assert!(
                result.stdout.contains("Usage: skills <command> [options]"),
                "{command} {flag}"
            );
        }
    }
}

#[test]
fn remove_help_uses_remove_screen() {
    let result = run_cli(&["remove", "--help"], None, None, None, None);
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("skills remove"));
}

#[test]
fn update_help_does_not_run_update_flow() {
    let result = run_cli(&["update", "--help"], None, None, None, None);
    assert_eq!(result.exit_code, 0);
    assert!(!result.stdout.contains("Checking for skill updates"));
    assert!(!result.stderr.contains("Checking for skill updates"));
}

#[test]
fn all_commands_reject_unknown_options() {
    let cases: &[(&[&str], &str)] = &[
        (
            &["add", "owner/repo", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["a", "owner/repo", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["install", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["i", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["install", "owner/repo", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["install", "owner/repo", "--force"],
            "Unknown option: --force",
        ),
        (
            &["experimental_install", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["config", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["find", "react", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["init", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["list", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["ls", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["remove", "my-skill", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["rm", "my-skill", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["sync", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["experimental_sync", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["update", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["check", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
        (
            &["use", "owner/repo@skill", "--not-a-real-flag"],
            "Unknown option: --not-a-real-flag",
        ),
    ];
    for (argv, expected) in cases {
        let result = run_cli(argv, None, None, None, None);
        assert_eq!(result.exit_code, 1, "{argv:?}");
        assert!(
            result.stderr.contains(expected),
            "{argv:?}: {}",
            result.stderr
        );
    }
}

#[test]
fn init_unknown_option_does_not_create_files() {
    let temp = tempfile::tempdir().unwrap();
    let result = run_cli(&["init", "--dry-run"], Some(temp.path()), None, None, None);
    assert_eq!(result.exit_code, 1);
    assert!(result.stderr.contains("Unknown option: --dry-run"));
    assert!(!temp.path().join("SKILL.md").exists());
    assert!(!temp.path().join("--dry-run").exists());
}

#[test]
fn add_json_unknown_option_keeps_stdout_valid_json() {
    let result = run_cli(
        &["add", "owner/repo", "--json", "--dry-run"],
        None,
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 1);
    assert!(result.stderr.contains("Unknown option: --dry-run"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(result.stdout.trim()).unwrap(),
        serde_json::json!([])
    );
}

#[test]
fn list_command_does_not_show_logo() {
    assert!(!has_logo(&run_cli_output(&["list"], None)));
}

#[test]
fn check_command_does_not_show_logo() {
    assert!(!has_logo(&run_cli_output(&["check"], None)));
}

#[test]
fn update_command_does_not_show_logo() {
    assert!(!has_logo(&run_cli_output(&["update"], None)));
}
