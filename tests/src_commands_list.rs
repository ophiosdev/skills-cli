//! Adapted to central stub: ListOptions.global is Option<bool>.
mod common;
use skills::commands::list::{parse_list_options, ListOptions};
use skills::skills::hash::compute_skill_folder_hash;
use std::collections::HashMap;
use std::path::{Path, MAIN_SEPARATOR};

use common::*;

/// upstream `createTestSkill(dir, name, description)`: `.agents/skills/<name>/SKILL.md`.
fn skill(dir: &Path, name: &str, description: &str) {
    make_skill(
        &dir.join(".agents").join("skills").join(name),
        name,
        description,
    );
}

/// upstream lock-status `beforeEach` fixture (list.test).
fn lock_status_fixture(dir: &Path) {
    skill(dir, "tracked-skill", "Installed and locked");
    skill(dir, "handmade-skill", "Installed, not locked");
    skill(dir, "edited-skill", "Installed, changed since locked");
    let tracked_hash =
        compute_skill_folder_hash(&dir.join(".agents").join("skills").join("tracked-skill"))
            .unwrap();
    let entry = |hash: &str| {
        serde_json::json!({
            "source": "owner/repo",
            "sourceType": "github",
            "computedHash": hash,
        })
    };
    let lock = serde_json::json!({
        "version": 2,
        "skills": {
            "tracked-skill": entry(&tracked_hash),
            "edited-skill": entry("h"),
            "gone-skill": entry("h"),
        },
    });
    write_file(
        &dir.join("skills-lock.json"),
        &serde_json::to_string(&lock).unwrap(),
    );
}

fn parse(args: &[&str]) -> Result<ListOptions, skills::diagnostics::Diagnostic> {
    parse_list_options(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
}
#[test]
fn parses_empty_args() {
    let o = parse(&[]).unwrap();
    assert_eq!(o, ListOptions::default());
    assert_eq!(o.global, None);
    assert_eq!(o.agent, None);
    assert!(!o.json && !o.no_config);
}
#[test]
fn parses_short_global() {
    assert_eq!(parse(&["-g"]).unwrap().global, Some(true));
}
#[test]
fn parses_long_global() {
    assert_eq!(parse(&["--global"]).unwrap().global, Some(true));
}
#[test]
fn parses_single_short_agent() {
    assert_eq!(
        parse(&["-a", "claude-code"]).unwrap().agent.unwrap(),
        ["claude-code"]
    );
}
#[test]
fn parses_single_long_agent() {
    assert_eq!(
        parse(&["--agent", "cursor"]).unwrap().agent.unwrap(),
        ["cursor"]
    );
}
#[test]
fn parses_multiple_agents() {
    assert_eq!(
        parse(&["-a", "claude-code", "cursor", "codex"])
            .unwrap()
            .agent
            .unwrap(),
        ["claude-code", "cursor", "codex"]
    );
}
#[test]
fn parses_combined_flags() {
    let o = parse(&["-g", "-a", "claude-code", "cursor"]).unwrap();
    assert_eq!(o.global, Some(true));
    assert_eq!(o.agent.unwrap(), ["claude-code", "cursor"]);
}
#[test]
fn parses_json_flag() {
    let o = parse(&["--json"]).unwrap();
    assert!(o.json);
    assert_eq!(o.global, None);
}
#[test]
fn parses_json_and_global() {
    let o = parse(&["-g", "--json"]).unwrap();
    assert_eq!(o.global, Some(true));
    assert!(o.json);
}
#[test]
fn stops_agent_collection_at_next_flag() {
    let o = parse(&["-a", "claude-code", "-g"]).unwrap();
    assert_eq!(o.agent.unwrap(), ["claude-code"]);
    assert_eq!(o.global, Some(true));
}
#[test]
fn rejects_unknown_flag() {
    assert_eq!(
        parse(&["--all"]).unwrap_err().message,
        "Unknown option: --all"
    );
}

#[test]
fn project_lock_status_json_contains_expected_fields() {
    let dir = tempfile::tempdir().unwrap();
    lock_status_fixture(dir.path());
    let r = run_cli(&["list", "--json"], Some(dir.path()), None, None, None);
    assert_ok(&r);
    let skills: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    let by_name: HashMap<String, String> = skills
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["name"].as_str().unwrap().to_string(),
                s["status"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        by_name,
        HashMap::from([
            ("tracked-skill".into(), "tracked".into()),
            ("handmade-skill".into(), "untracked".into()),
            ("edited-skill".into(), "modified".into()),
            ("gone-skill".into(), "missing".into())
        ])
    );
}
#[test]
fn human_lock_status_labels_untracked_and_missing() {
    let dir = tempfile::tempdir().unwrap();
    lock_status_fixture(dir.path());
    let r = run_cli(&["list"], Some(dir.path()), None, None, None);
    assert!(r.stdout.contains("Source: untracked"));
    assert!(
        r.stdout.contains("edited-skill")
            && r.stdout[r.stdout.find("edited-skill").unwrap()..].contains("modified")
    );
    assert!(r.stdout.contains("Missing"));
    assert!(r.stdout.contains("gone-skill"));
}
#[test]
fn agent_filter_omits_missing_lock_skills() {
    let dir = tempfile::tempdir().unwrap();
    lock_status_fixture(dir.path());
    let r = run_cli(
        &["list", "-a", "claude-code"],
        Some(dir.path()),
        None,
        None,
        None,
    );
    assert!(!r.stdout.contains("gone-skill"));
    // #3082: the canonical .agents/skills copy is not read by claude-code, so
    // the shared scope is skipped entirely under an agent filter.
    assert!(!r.stdout.contains("tracked-skill"));
}
#[test]
fn untrusted_source_metadata_stays_on_one_line() {
    let dir = tempfile::tempdir().unwrap();
    skill(dir.path(), "tracked-skill", "A tracked project skill");
    write_file(&dir.path().join("skills-lock.json"), "{\"version\":2,\"skills\":{\"tracked-skill\":{\"source\":\"owner/\\nFORGED\",\"sourceType\":\"github\",\"computedHash\":\"project-hash\"}}}");
    let r = run_cli(&["list"], Some(dir.path()), None, None, None);
    assert!(r.stdout.contains("Source: owner/ FORGED"));
    assert!(!r.stdout.contains("\nFORGED"));
}
#[test]
fn human_output_lists_multiple_project_skills() {
    let dir = tempfile::tempdir().unwrap();
    skill(dir.path(), "skill-one", "First skill");
    skill(dir.path(), "skill-two", "Second skill");
    let r = run_cli(&["list"], Some(dir.path()), None, None, None);
    assert!(r.stdout.contains("skill-one") && r.stdout.contains("skill-two"));
    assert!(r.stdout.contains("Project Skills"));
    assert_ok(&r);
}
#[test]
fn global_only_filter_uses_isolated_home() {
    let dir = tempfile::tempdir().unwrap();
    skill(dir.path(), "project-skill", "A project skill");
    let home = dir.path().join("home");
    skill(&home, "global-skill", "A global skill");
    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let r = run_cli(&["list", "-g"], Some(dir.path()), Some(&env), None, None);
    assert_ok(&r);
    assert!(!r.stdout.contains("project-skill"));
    assert!(r.stdout.contains("global-skill"));
    assert!(r.stdout.contains("Global Skills"));
}
#[test]
fn global_provenance_supports_lock_key_different_from_folder() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    skill(&home, "ce-review", "A tracked global plugin skill");
    write_file(
        &home.join(format!(
            ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
        )),
        r#"{"version":3,"skills":{"ce:review":{"source":"everyinc/compound-engineering-plugin","sourceUrl":"https://github.com/everyinc/compound-engineering-plugin","sourceType":"github","skillFolderHash":"global-hash","installedAt":"2026-07-01T00:00:00.000Z","updatedAt":"2026-07-01T00:00:00.000Z"}}}"#,
    );
    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let r = run_cli(
        &["list", "-g", "--json"],
        Some(dir.path()),
        Some(&env),
        None,
        None,
    );
    assert_ok(&r);
    let skills: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(skills.as_array().unwrap().len(), 1);
    assert_eq!(skills[0]["name"], "ce-review");
    assert_eq!(skills[0]["source"], "everyinc/compound-engineering-plugin");
    assert_eq!(
        skills[0]["sourceUrl"],
        "https://github.com/everyinc/compound-engineering-plugin"
    );
    assert_eq!(skills[0]["sourceType"], "github");
}
#[test]
fn global_plugin_name_constructor_is_grouped() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    skill(&home, "beta", "A skill from a reserved plugin name");
    write_file(
        &home.join(format!(
            ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
        )),
        r#"{"version":3,"skills":{"beta":{"source":"owner/repo","sourceUrl":"https://github.com/owner/repo","sourceType":"github","skillFolderHash":"hash","pluginName":"constructor","installedAt":"2026-07-01T00:00:00.000Z","updatedAt":"2026-07-01T00:00:00.000Z"}}}"#,
    );
    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let r = run_cli(&["list", "-g"], Some(dir.path()), Some(&env), None, None);
    assert_ok(&r);
    assert!(r.stdout.contains("Constructor"));
    assert!(r.stdout.contains("beta"));
}
#[test]
fn invalid_agent_filter_reports_name_and_fails() {
    let dir = tempfile::tempdir().unwrap();
    let r = run_cli(
        &["list", "-a", "invalid-agent"],
        Some(dir.path()),
        None,
        None,
        None,
    );
    let out = r.stdout.clone() + &r.stderr;
    assert!(
        r.stdout.contains("Invalid agents") || r.stderr.contains("Invalid agents"),
        "{out}"
    );
    assert!(out.contains("invalid-agent"), "{out}");
    assert_eq!(r.exit_code, 1);
}
#[test]
fn valid_agent_filter_lists_skill() {
    let dir = tempfile::tempdir().unwrap();
    // #3082: a canonical-only copy is skipped under a claude-code filter; the
    // skill must live in claude-code's own directory to be listed.
    make_skill(
        &dir.path().join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}test-skill"
        )),
        "test-skill",
        "A test skill",
    );
    let r = run_cli(
        &["list", "-a", "claude-code"],
        Some(dir.path()),
        None,
        None,
        None,
    );
    assert!(r.stdout.contains("test-skill"));
    assert_ok(&r);
}
#[test]
fn ignores_directories_without_skill_md() {
    let dir = tempfile::tempdir().unwrap();
    skill(dir.path(), "valid-skill", "Valid skill");
    write_file(
        &dir.path().join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}invalid-skill{MAIN_SEPARATOR}README.md"
        )),
        "# Not a skill",
    );
    let r = run_cli(&["list"], Some(dir.path()), None, None, None);
    assert!(r.stdout.contains("valid-skill"));
    assert!(!r.stdout.contains("invalid-skill"));
    assert_ok(&r);
}
#[test]
fn ignores_skill_file_with_missing_frontmatter() {
    let dir = tempfile::tempdir().unwrap();
    skill(dir.path(), "valid-skill", "Valid skill");
    write_file(
        &dir.path().join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}invalid-skill{MAIN_SEPARATOR}SKILL.md"
        )),
        "# Invalid\nNo frontmatter here",
    );
    let r = run_cli(&["list"], Some(dir.path()), None, None, None);
    assert!(r.stdout.contains("valid-skill"));
    assert!(!r.stdout.contains("invalid-skill"));
    assert_ok(&r);
}
#[test]
fn human_output_shows_project_skill_path() {
    let dir = tempfile::tempdir().unwrap();
    skill(dir.path(), "test-skill", "A test skill");
    let r = run_cli(&["list"], Some(dir.path()), None, None, None);
    assert!(
        r.stdout
            .contains(&format!("Project Skills  .agents{MAIN_SEPARATOR}skills\n")),
        "{}",
        r.stdout
    );
}
#[test]
fn does_not_shorten_project_path_sharing_home_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(dir.path()).unwrap();
    let home = real.join("hb");
    let project = real.join("hbx");
    std::fs::create_dir_all(&home).unwrap();
    skill(&project, "demo", "A demo skill");
    let env = env_of(&[("HOME", home.to_str().unwrap())]);
    let r = run_cli(&["list"], Some(&project), Some(&env), None, None);
    assert_ok(&r);
    assert!(!r.stdout.contains("~x"));
    let expected = format!(".agents{MAIN_SEPARATOR}skills");
    assert!(
        r.stdout
            .split_whitespace()
            .any(|path| Path::new(path) == Path::new(&expected)),
        "{}",
        r.stdout
    );
}
#[test]
fn help_includes_list_command_and_description() {
    let r = run_cli(&["--help"], None, None, None, None);
    assert!(r.stdout.contains("list, ls"));
    assert!(r.stdout.contains("List installed skills"));
}
#[test]
fn help_includes_list_options() {
    let r = run_cli(&["--help"], None, None, None, None);
    assert!(r.stdout.contains("List Options:"));
    assert!(r.stdout.contains("-g, --global"));
    assert!(r.stdout.contains("-a, --agent"));
}
#[test]
fn help_includes_list_examples() {
    let r = run_cli(&["--help"], None, None, None, None);
    for text in ["skills list", "skills ls -g", "skills ls -a claude-code"] {
        assert!(r.stdout.contains(text), "missing {text}");
    }
}
#[test]
fn banner_includes_list_command_and_description() {
    let r = run_cli(&[], None, None, None, None);
    assert!(r.stdout.contains("skills list"));
    assert!(r.stdout.contains("List installed skills"));
}

fn home_env(home: &Path) -> HashMap<String, String> {
    let home = home.to_str().unwrap();
    env_of(&[("HOME", home), ("USERPROFILE", home)])
}

#[test]
fn json_lists_reusable_agent_ids_alongside_display_names() {
    let dir = tempfile::tempdir().unwrap();
    lock_status_fixture(dir.path());
    make_skill(
        &dir.path().join(".claude").join("skills").join("demo"),
        "demo",
        "Demo skill",
    );
    let env = home_env(&dir.path().join("home"));
    let r = run_cli(
        &["list", "--json"],
        Some(dir.path()),
        Some(&env),
        None,
        None,
    );
    assert_ok(&r);
    let rows: Vec<serde_json::Value> = serde_json::from_str(&r.stdout).unwrap();
    let row = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap();
    for name in ["handmade-skill", "gone-skill"] {
        assert_eq!(row(name)["agents"], serde_json::json!([]), "{name}");
        assert_eq!(row(name)["agentIds"], serde_json::json!([]), "{name}");
    }
    assert_eq!(row("gone-skill")["status"], "missing");
    assert_eq!(row("demo")["agents"], serde_json::json!(["Claude Code"]));
    assert_eq!(row("demo")["agentIds"], serde_json::json!(["claude-code"]));
}

#[test]
fn lists_every_detected_agent_sharing_a_skill_directory() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".trae")).unwrap();
    std::fs::create_dir_all(home.join(".trae-cn")).unwrap();
    make_skill(
        &dir.path().join(".trae").join("skills").join("shared-skill"),
        "shared-skill",
        "Shared skill",
    );
    let env = home_env(&home);
    for filter in [&[][..], &["-a", "trae", "trae-cn"][..]] {
        let mut args = vec!["list", "--json"];
        args.extend(filter);
        let r = run_cli(&args, Some(dir.path()), Some(&env), None, None);
        assert_ok(&r);
        let rows: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["name"], "shared-skill");
        assert_eq!(rows[0]["agents"], serde_json::json!(["Trae", "Trae CN"]));
    }
}

#[test]
fn human_output_shows_the_canonical_directory_once() {
    let dir = tempfile::tempdir().unwrap();
    lock_status_fixture(dir.path());
    make_skill(
        &dir.path().join(".claude").join("skills").join("demo"),
        "demo",
        "Demo skill",
    );
    let env = home_env(&dir.path().join("home"));
    let r = run_cli(&["list"], Some(dir.path()), Some(&env), None, None);
    assert_ok(&r);
    let out = &r.stdout;
    assert!(
        out.contains(&format!("Project Skills  .agents{MAIN_SEPARATOR}skills\n")),
        "{out}"
    );
    assert!(out.contains("edited-skill  modified\n"), "{out}");
    assert!(out.contains("tracked-skill\n"), "{out}");
    assert!(
        out.contains(&format!(
            "demo  .claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo\n  Agents: Claude Code  ·  Source: untracked\n"
        )),
        "{out}"
    );
    assert!(out.contains("Missing (not on disk)\n  gone-skill"), "{out}");
}
