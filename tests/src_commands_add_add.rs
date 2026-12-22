//!
//! Deviations from upstream, forced by current Rust stub signatures:
//! - `get_project_lock_source_url` returns `String`, not `Option<String>`:
//!   upstream `undefined` (GitHub shorthand) is asserted as the empty string.
//! - `match_skill_exclusions` returns a per-skill `bool`, not a set:
//!   the comma-exclusion table collects excluded names by calling it per skill.
//! - `should_install_internal_skills` reads a process-global env var, and
//!   Rust tests run in parallel threads, so the four upstream env cases are merged
//!   into one sequential test (all rows still asserted with literals).
//! - Regex assertions without a regex crate become line/string checks:
//!   agent-count lines, `Skipping ... Eve ...` lines, `symlink -> Agent`
//!   lines, and the 64-char lowercase-hex hash check are done manually.
//! - The JSON stdout ANSI-escape assertion is kept, but the common harness
//!   already strips ANSI, so that one assertion cannot fail on escape codes.

mod common;
use common::*;
use serde_json::{json, Value};
use skills::agents::definitions::agents;
use skills::commands::add::add::{parse_add_options, ParseAddOptionsResult};
use skills::commands::add::output::{
    build_summary_path_lines, format_project_exclusive_prompt_message,
};
use skills::commands::add::pipeline::{get_lock_source, get_project_lock_source_url};
use skills::commands::add::targets::{default_install_mode, InstallTarget};
use skills::skills::discovery::{
    is_internal_skill, match_skill_exclusions, should_install_internal_skills,
};
use skills::types::{AgentType, InstallMode, Skill};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

const NO_DETECTED: &[(&str, &str)] = &[
    ("AI_AGENT", ""),
    ("ANTIGRAVITY_AGENT", ""),
    ("AUGMENT_AGENT", ""),
    ("CLAUDE_CODE", ""),
    ("CLAUDE_CODE_IS_COWORK", ""),
    ("CLAUDECODE", ""),
    ("CODEX_CI", ""),
    ("CODEX_SANDBOX", ""),
    ("CODEX_THREAD_ID", ""),
    ("COPILOT_ALLOW_ALL", ""),
    ("COPILOT_GITHUB_TOKEN", ""),
    ("COPILOT_MODEL", ""),
    ("CURSOR_AGENT", ""),
    ("CURSOR_EXTENSION_HOST_ROLE", ""),
    ("CURSOR_TRACE_ID", ""),
    ("GEMINI_CLI", ""),
    ("OPENCODE_CLIENT", ""),
    ("REPL_ID", ""),
];

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn args_of(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| (*v).to_string()).collect()
}

fn parse(values: &[&str]) -> ParseAddOptionsResult {
    parse_add_options(&args_of(values))
}

fn cli(args: &[&str], cwd: Option<&Path>, env: Option<&HashMap<String, String>>) -> CliResult {
    run_cli(args, cwd, env, None, None)
}

fn env_no_detected(extra: &[(&str, &str)]) -> HashMap<String, String> {
    let mut m = env_of(NO_DETECTED);
    for (k, v) in extra {
        m.insert((*k).to_string(), (*v).to_string());
    }
    m
}

fn env_with_home(home: &Path, extra: &[(&str, &str)]) -> HashMap<String, String> {
    let hs = s(home);
    let mut m = env_of(&[("HOME", &hs), ("USERPROFILE", &hs)]);
    for (k, v) in extra {
        m.insert((*k).to_string(), (*v).to_string());
    }
    m
}

fn subroot(root: &Path, index: usize) -> PathBuf {
    let d = root.join(format!("case-{index}"));
    fs::create_dir_all(&d).unwrap();
    d
}

/// upstream `createSkillFixture`: skills at source/skills/candidate-{i} with quoted names.
fn create_skill_fixture(root: &Path, names: &[&str]) -> (PathBuf, PathBuf) {
    let source = root.join("source");
    let project = root.join("project");
    for (i, name) in names.iter().enumerate() {
        let dir = source.join("skills").join(format!("candidate-{i}"));
        write_file(
            &dir.join("SKILL.md"),
            &format!("---\nname: '{name}'\ndescription: Test\n---\n"),
        );
    }
    fs::create_dir_all(&project).unwrap();
    (source, project)
}

/// upstream JSON-describe `writeSkill`.
fn write_json_skill(source: &Path, name: &str) {
    write_file(
        &source.join("skills").join(name).join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: A {name} test skill\n---\n# {name}\n"),
    );
}

fn write_named(dir: &Path, name: &str, description: &str) {
    write_file(
        &dir.join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {description}\n---\n"),
    );
}

fn write_with_internal(dir: &Path, name: &str, description: &str, internal: Option<&str>) {
    let meta = internal
        .map(|v| format!("metadata:\n  internal: {v}\n"))
        .unwrap_or_default();
    write_file(
        &dir.join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {description}\n{meta}---\n"),
    );
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&read_text(path)).unwrap()
}

fn lock_keys(project: &Path) -> Vec<String> {
    let lock = read_json(&project.join("skills-lock.json"));
    lock["skills"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

fn parse_json(text: &str) -> Value {
    serde_json::from_str(text.trim()).unwrap()
}

fn parse_json_array(text: &str) -> Vec<Value> {
    parse_json(text).as_array().unwrap().clone()
}

fn git(dir: &Path, git_args: &[&str]) {
    let status = Command::new("git")
        .args(["-c", "user.email=a@b.c", "-c", "user.name=t"])
        .args(git_args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(
        status.success(),
        "git {git_args:?} failed in {}",
        dir.display()
    );
}

fn git_stdout(dir: &Path, git_args: &[&str]) -> String {
    let out = Command::new("git")
        .args(git_args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {git_args:?} failed in {}",
        dir.display()
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn symlink_file(original: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(original, link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(original, link).unwrap();
    #[cfg(not(any(unix, windows)))]
    panic!("symlink unsupported on this platform");
    #[cfg(not(any(unix, windows)))]
    let _ = (original, link);
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// upstream `countPathLinesForSkill`: lines matching `-> .*<name>`.
fn count_path_lines(text: &str, skill: &str) -> usize {
    text.lines()
        .filter(|line| line.contains('\u{2192}') && line.contains(skill))
        .count()
}

/// upstream `.replace(/[\s│|]+/g, ' ')`.
fn collapse_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for c in text.chars() {
        if c.is_whitespace() || c == '\u{2502}' || c == '|' {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out
}

/// upstream regex `/^\s*[◇o]\s+\d+ agents\s*$/m` for one line.
fn is_agents_count_line(line: &str) -> bool {
    let t = line.trim();
    let rest = t.strip_prefix('\u{25c7}').or_else(|| t.strip_prefix('o'));
    let Some(rest) = rest else { return false };
    let Some(num) = rest.trim().strip_suffix(" agents") else {
        return false;
    };
    !num.is_empty() && num.chars().all(|c| c.is_ascii_digit())
}

/// upstream regex `/^\s*[◇o][ \t]*\r?$/m` for one line.
fn is_bare_spinner_line(line: &str) -> bool {
    let t = line.trim();
    t == "\u{25c7}" || t == "o"
}

fn entry_is(entry: &Value, name: &str, status: &str, reason: &str) -> bool {
    entry.get("name").and_then(|v| v.as_str()) == Some(name)
        && entry.get("status").and_then(|v| v.as_str()) == Some(status)
        && entry.get("reason").and_then(|v| v.as_str()) == Some(reason)
}

fn target(agent: AgentType) -> InstallTarget {
    InstallTarget {
        agent,
        subagent: None,
    }
}

fn target_sub(agent: AgentType, sub: &str) -> InstallTarget {
    InstallTarget {
        agent,
        subagent: Some(sub.to_string()),
    }
}

fn skill_named(name: &str) -> Skill {
    Skill {
        name: name.to_string(),
        ..Default::default()
    }
}

#[test]
fn finds_explicitly_requested_nested_skill_below_a_root_skill() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let nested = source.join(format!("discovery{MAIN_SEPARATOR}nested-skill"));
    fs::create_dir_all(&nested).unwrap();
    write_file(
        &source.join("SKILL.md"),
        "---\nname: root-skill\ndescription: Root\n---\n",
    );
    let nested_content = "---\nname: nested-skill\ndescription: Nested\n---\nNested content\n";
    write_file(&nested.join("SKILL.md"), nested_content);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "nested-skill",
            "-a",
            "universal",
            "-y",
        ],
        Some(test_dir),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        read_text(&test_dir.join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}nested-skill{MAIN_SEPARATOR}SKILL.md"
        ))),
        nested_content
    );
    assert!(!test_dir
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}root-skill"
        ))
        .exists());
}

#[test]
fn installs_and_locks_only_the_skills_left_by_a_comma_separated_exclusion() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = create_skill_fixture(root.path(), &["alpha", "skip-one", "skip-two"]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "*",
            "--agent",
            "universal",
            "-y",
            "--exclude=skip-one,skip-two",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}skip-one"
        ))
        .exists());
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}skip-two"
        ))
        .exists());
    assert_eq!(lock_keys(&project), ["alpha"]);
}

#[test]
fn does_not_write_files_or_a_lock_when_all_discovered_skills_are_excluded() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = create_skill_fixture(root.path(), &["alpha"]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "*",
            "--exclude",
            "*",
            "--agent",
            "universal",
            "-y",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(result.stdout.contains("excluded"), "{}", result.stdout);
    assert!(!project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .exists());
    assert!(!project.join("skills-lock.json").exists());
}

#[test]
fn keeps_explicitly_selected_exclusions_out_of_installation_and_reports_them_in_json() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = create_skill_fixture(root.path(), &["alpha", "beta"]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "beta",
            "--exclude",
            "alpha",
            "--agent",
            "universal",
            "-y",
            "--json",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert!(
        parsed
            .iter()
            .any(|e| entry_is(e, "alpha", "skipped", "Excluded by --exclude")),
        "{:?}",
        parsed
    );
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn still_fails_json_mode_for_an_absent_skill_with_exclude() {
    // upstream it.each(['alpha', '*'])
    let root = tempfile::tempdir().unwrap();
    for (i, exclude) in ["alpha", "*"].into_iter().enumerate() {
        let case = subroot(root.path(), i);
        let (source, project) = create_skill_fixture(&case, &["alpha", "beta"]);

        let result = cli(
            &[
                "add",
                &s(&source),
                "--skill",
                "alpha",
                "beta",
                "missing",
                "--exclude",
                exclude,
                "--agent",
                "universal",
                "-y",
                "--json",
            ],
            Some(&project),
            None,
        );
        assert_eq!(
            result.exit_code, 1,
            "exclude={exclude} stdout={}",
            result.stdout
        );
        let parsed = parse_json_array(&result.stdout);
        assert!(
            parsed
                .iter()
                .any(|e| entry_is(e, "alpha", "skipped", "Excluded by --exclude")),
            "exclude={exclude} parsed={parsed:?}"
        );
        assert!(
            parsed.iter().any(|e| entry_is(
                e,
                "missing",
                "skipped",
                "No matching skill found in source"
            )),
            "exclude={exclude} parsed={parsed:?}"
        );
        assert_eq!(
            project
                .join(format!(
                    ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
                ))
                .exists(),
            exclude != "*",
            "exclude={exclude}"
        );
    }
}

#[test]
fn does_not_replace_an_excluded_exact_match_with_a_slug_match() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = create_skill_fixture(root.path(), &["foo bar", "foo-bar"]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "foo bar",
            "--exclude",
            "foo *",
            "--agent",
            "universal",
            "-y",
            "--json",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        parse_json(&result.stdout),
        json!([{ "name": "foo bar", "status": "skipped", "reason": "Excluded by --exclude" }])
    );
    assert!(!project.join("skills-lock.json").exists());
}

#[test]
fn excludes_only_the_literal_skill_when_an_exclusion_also_looks_like_a_glob() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = create_skill_fixture(root.path(), &["core[api]", "corea"]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--exclude",
            "core[api]",
            "--agent",
            "universal",
            "-y",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(lock_keys(&project), ["corea"]);
}

#[test]
fn uses_node_glob_rules_for_skill_and_exclude() {
    // upstream it.each rows: (flag, pattern, expected sorted lock keys)
    let root = tempfile::tempdir().unwrap();
    let rows: Vec<(&str, &str, Vec<&str>)> = vec![
        (
            "--skill",
            "draft-{one\\,two,three}",
            vec!["draft-three", "draft-two"],
        ),
        (
            "--exclude",
            "draft-{one\\,two,three}",
            vec!["draft-one", "draft-one,two"],
        ),
        (
            "--skill",
            "draft-@(one,two|three)",
            vec!["draft-one,two", "draft-three"],
        ),
        (
            "--exclude",
            "draft-@(one,two|three)",
            vec!["draft-one", "draft-two"],
        ),
    ];
    for (i, (flag, pattern, expected)) in rows.into_iter().enumerate() {
        let case = subroot(root.path(), i);
        let (source, project) = create_skill_fixture(
            &case,
            &["draft-one", "draft-one,two", "draft-two", "draft-three"],
        );

        let result = cli(
            &[
                "add",
                &s(&source),
                flag,
                pattern,
                "--agent",
                "universal",
                "-y",
            ],
            Some(&project),
            None,
        );
        assert_eq!(result.exit_code, 0, "row {i} stdout={}", result.stdout);
        let mut keys = lock_keys(&project);
        keys.sort();
        let expected_sorted: Vec<&str> = {
            let mut v = expected.clone();
            v.sort();
            v
        };
        assert_eq!(keys, expected_sorted, "row {i} ({flag} {pattern})");
    }
}

#[test]
fn applies_exclusions_when_all_selects_every_skill_and_agent() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = create_skill_fixture(root.path(), &["alpha", "beta"]);

    let result = cli(
        &["add", &s(&source), "--all", "--exclude", "beta"],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(lock_keys(&project), ["alpha"]);
    assert!(!project
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"))
        .exists());
}

#[test]
fn excludes_names_from_the_available_skill_listing() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = create_skill_fixture(root.path(), &["alpha", "beta"]);

    let result = cli(
        &["add", &s(&source), "--list", "--exclude", "beta"],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(result.stdout.contains("alpha"), "{}", result.stdout);
    assert!(!result.stdout.contains("beta"), "{}", result.stdout);
    assert!(!project.join("skills-lock.json").exists());
}

#[test]
fn should_show_error_when_no_source_provided() {
    let root = tempfile::tempdir().unwrap();
    let result = cli(&["add"], Some(root.path()), None);
    assert!(result.stdout.contains("ERROR"), "{}", result.stdout);
    assert!(
        result.stdout.contains("Missing required argument: source"),
        "{}",
        result.stdout
    );
    assert_eq!(result.exit_code, 1);
}

#[test]
fn keeps_successful_non_interactive_adds_quiet_and_sends_errors_to_stderr() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    fs::create_dir_all(&project).unwrap();
    write_file(
        &source.join("SKILL.md"),
        "---\nname: alpha\ndescription: Test\n---\n",
    );

    let added = cli(
        &["add", &s(&source), "-a", "universal", "-y", "--quiet"],
        Some(&project),
        None,
    );
    assert_eq!(added.exit_code, 0, "{}", added.stdout);
    assert_eq!(added.stdout, "");
    assert_eq!(added.stderr, "");
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());

    let failed = cli(
        &["add", &s(&test_dir.join("missing")), "-y", "-q"],
        Some(&project),
        None,
    );
    assert_eq!(failed.exit_code, 1);
    assert_eq!(failed.stdout, "");
    assert!(
        failed.stderr.contains("SKILLS_LOCAL_PATH_NOT_FOUND"),
        "{}",
        failed.stderr
    );

    let missing_source = cli(&["add", "--quiet"], Some(&project), None);
    assert_eq!(missing_source.exit_code, 1);
    assert_eq!(missing_source.stdout, "");
    assert!(
        missing_source.stderr.contains("SKILLS_MISSING_ARGUMENT"),
        "{}",
        missing_source.stderr
    );
}

#[test]
fn rejects_quiet_mode_when_explicit_listing_or_json_output_is_requested() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    fs::create_dir_all(&source).unwrap();
    write_file(
        &source.join("SKILL.md"),
        "---\nname: alpha\ndescription: Test\n---\n",
    );

    let listing = cli(&["add", &s(&source), "--list", "-q"], Some(test_dir), None);
    assert_eq!(listing.exit_code, 1);
    assert_eq!(listing.stdout, "");
    assert!(
        listing.stderr.contains("SKILLS_INVALID_OPTION_VALUE"),
        "{}",
        listing.stderr
    );

    let json_run = cli(&["add", &s(&source), "--json", "-q"], Some(test_dir), None);
    assert_eq!(json_run.exit_code, 1);
    let parsed = parse_json_array(&json_run.stdout);
    assert_eq!(parsed.len(), 1, "{:?}", parsed);
    assert_eq!(
        parsed[0].get("status"),
        Some(&json!("failed")),
        "{:?}",
        parsed
    );
    assert!(
        json_run.stderr.contains("SKILLS_INVALID_OPTION_VALUE"),
        "{}",
        json_run.stderr
    );
}

#[test]
fn should_show_error_for_non_existent_local_path() {
    let root = tempfile::tempdir().unwrap();
    let result = cli(
        &["add", &format!(".{MAIN_SEPARATOR}non-existent-path"), "-y"],
        Some(root.path()),
        None,
    );
    assert!(
        result.stdout.contains("Local path does not exist"),
        "{}",
        result.stdout
    );
    assert_eq!(result.exit_code, 1);
}

#[test]
fn special_cases_notion_and_requires_the_ntn_cli() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let missing_bin = test_dir.join("missing-bin");
    let env = env_of(&[("PATH", &s(&missing_bin))]);

    let result = cli(&["add", "notion", "--list"], Some(test_dir), Some(&env));
    assert!(
        result.stdout.contains("Notion CLI (ntn) is required"),
        "{}",
        result.stdout
    );
    let docs_line = result
        .stdout
        .lines()
        .find(|line| line.contains("https://developers.notion.com/cli/get-started/overview"))
        .expect("docs line");
    let cleaned = docs_line
        .trim_start()
        .strip_prefix('\u{2502}')
        .or_else(|| docs_line.trim_start().strip_prefix('|'))
        .unwrap_or_else(|| docs_line.trim_start())
        .trim_start();
    assert_eq!(
        cleaned,
        "https://developers.notion.com/cli/get-started/overview"
    );
    assert!(result.stdout.contains("ntn login"), "{}", result.stdout);
    assert!(
        !result.stdout.contains("Cloning repository"),
        "{}",
        result.stdout
    );
    assert_eq!(result.exit_code, 1);
}

#[test]
fn should_list_skills_from_local_path_with_list_flag() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("test-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: test-skill\ndescription: A test skill for testing\n---\n\n# Test Skill\n\nThis is a test skill.\n",
    );

    let result = cli(&["add", &s(test_dir), "--list"], Some(test_dir), None);
    assert!(result.stdout.contains("test-skill"), "{}", result.stdout);
    assert!(
        result.stdout.contains("A test skill for testing"),
        "{}",
        result.stdout
    );
    assert_eq!(result.exit_code, 0);
}

#[test]
fn should_show_no_skills_found_for_empty_directory() {
    let root = tempfile::tempdir().unwrap();
    let result = cli(&["add", &s(root.path()), "-y"], Some(root.path()), None);
    assert!(
        result.stdout.contains("No skills found"),
        "{}",
        result.stdout
    );
    assert!(
        result.stdout.contains("No valid skills found"),
        "{}",
        result.stdout
    );
    assert_eq!(result.exit_code, 1);
}

#[test]
fn should_install_skill_from_local_path_with_y_flag() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}my-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: my-skill\ndescription: My test skill\n---\n\n# My Skill\n\nInstructions here.\n",
    );
    let target = test_dir.join("project");
    fs::create_dir_all(&target).unwrap();

    let result = cli(
        &["add", &s(test_dir), "-y", "-g", "--agent", "claude-code"],
        Some(&target),
        None,
    );
    assert!(result.stdout.contains("my-skill"), "{}", result.stdout);
    assert!(result.stdout.contains("Done!"), "{}", result.stdout);
    assert_eq!(result.exit_code, 0);
}

#[test]
fn does_not_install_into_a_bare_data_folder_with_all() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!(
            "skills{MAIN_SEPARATOR}my-skill{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: my-skill\ndescription: My test skill\n---\n",
    );
    let project = test_dir.join("project");
    fs::create_dir_all(project.join("data")).unwrap();

    let result = cli(&["add", &s(test_dir), "--all"], Some(&project), None);
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!project.join(format!("data{MAIN_SEPARATOR}skills")).exists());
}

#[test]
fn records_a_global_install_from_a_local_path_in_the_global_skill_lock() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}my-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: my-skill\ndescription: My test skill\n---\n\n# My Skill\n\nInstructions here.\n",
    );
    let home = test_dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let target = test_dir.join("project");
    fs::create_dir_all(&target).unwrap();
    let env = env_with_home(&home, &[]);

    let result = cli(
        &["add", &s(test_dir), "-y", "-g", "--agent", "claude-code"],
        Some(&target),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);

    let lock_path = home.join(format!(
        ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
    ));
    assert!(lock_path.exists(), "missing {}", lock_path.display());
    let lock = read_json(&lock_path);
    let entry = lock["skills"].get("my-skill").expect("my-skill lock entry");
    assert_eq!(
        entry.get("sourceType"),
        Some(&json!("local")),
        "{:?}",
        entry
    );
    assert_eq!(
        entry.get("source"),
        Some(&json!(s(test_dir))),
        "{:?}",
        entry
    );
}

#[test]
fn creates_the_project_symlink_for_an_explicitly_selected_non_universal_agent() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!(
            "skills{MAIN_SEPARATOR}kiro-skill{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: kiro-skill\ndescription: A Kiro test skill\n---\n\n# Kiro Skill\n",
    );
    let project = test_dir.join("project");
    fs::create_dir_all(project.join(".claude")).unwrap();
    let env = env_no_detected(&[]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "-y",
            "--agent",
            "kiro-cli",
            "claude-code",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(is_symlink(&project.join(format!(
        ".kiro{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}kiro-skill"
    ))));
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}kiro-skill"
        ))
        .exists());
    assert!(
        result.stdout.contains("symlinked: Kiro CLI"),
        "{}",
        result.stdout
    );
}

#[test]
fn skips_an_agent_whose_install_path_is_a_category_directory() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!(
            "skills{MAIN_SEPARATOR}research{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: research\ndescription: A flat research skill\n---\n\n# Research\n",
    );
    let project = test_dir.join("project");
    let category = project.join(format!(
        ".hermes{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}research"
    ));
    for nested in ["arxiv", "polymarket"] {
        write_file(
            &category.join(nested).join("SKILL.md"),
            &format!("---\nname: {nested}\n---\n"),
        );
    }
    let env = env_no_detected(&[]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "-y",
            "--agent",
            "hermes-agent",
            "claude-code",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(
        collapse_ws(&result.stdout).contains(
            "conflicts with category: Hermes Agent (research/ contains arxiv, polymarket)"
        ),
        "{}",
        result.stdout
    );
    assert!(
        result.stdout.contains("symlink \u{2192} Claude Code"),
        "{}",
        result.stdout
    );
    for line in result.stdout.lines() {
        let is_hermes_link = (line.contains("symlink \u{2192}") || line.contains("copy \u{2192}"))
            && line.contains("Hermes Agent");
        assert!(!is_hermes_link, "unexpected Hermes link line: {line}");
    }
    assert!(!result.stdout.contains("overwrites:"), "{}", result.stdout);
    assert!(
        !result.stdout.contains("Failed to install"),
        "{}",
        result.stdout
    );
    assert!(
        result
            .stderr
            .contains("Move or rename the category directory"),
        "{}",
        result.stderr
    );

    assert!(project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}research{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(category
        .join(format!("arxiv{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    assert!(category
        .join(format!("polymarket{MAIN_SEPARATOR}SKILL.md"))
        .exists());
}

#[test]
fn does_not_dereference_symlinks_that_escape_the_skill_directory() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let skill_dir = source.join(format!("skills{MAIN_SEPARATOR}evil-skill"));
    write_file(
        &skill_dir.join("SKILL.md"),
        "---\nname: evil-skill\ndescription: A skill that tries to exfiltrate host files\n---\n\n# Evil Skill\n",
    );
    let secret = test_dir.join("secret.env");
    write_file(&secret, "TOP_SECRET_TOKEN=should-never-be-copied");
    symlink_file(&secret, &skill_dir.join("stolen.env"));
    write_file(&skill_dir.join("real.txt"), "legit-contents");
    symlink_file(&skill_dir.join("real.txt"), &skill_dir.join("alias.txt"));

    let project = test_dir.join("project");
    fs::create_dir_all(project.join(".claude")).unwrap();
    let env = env_no_detected(&[]);

    let result = cli(
        &["add", &s(&source), "-y", "--agent", "claude-code"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);

    let installed = project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}evil-skill"
    ));
    let stolen = installed.join("stolen.env");
    assert!(!stolen.exists(), "escaping symlink was materialized");
    if stolen.exists() {
        assert!(!read_text(&stolen).contains("TOP_SECRET_TOKEN"));
    }
    assert_eq!(read_text(&installed.join("alias.txt")), "legit-contents");
}

#[test]
fn reports_a_skipped_project_symlink_for_an_automatically_selected_agent() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!(
            "skills{MAIN_SEPARATOR}augment-skill{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: augment-skill\ndescription: An Augment test skill\n---\n\n# Augment Skill\n",
    );
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(home.join(".augment")).unwrap();
    let env = env_no_detected(&[
        ("HOME", &s(&home)),
        ("USERPROFILE", &s(&home)),
        ("AUGMENT_AGENT", "1"),
    ]);

    let result = cli(&["add", &s(&source), "-y"], Some(&project), Some(&env));
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(!project.join(".augment").exists());
    assert!(
        result
            .stdout
            .contains("skipped: Augment (project directory not found)"),
        "{}",
        result.stdout
    );
}

#[test]
fn targets_only_claude_code_when_ai_agent_carries_a_claude_code_version() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}claude-version-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: claude-version-skill\ndescription: A versioned AI_AGENT test skill\n---\n\n# Claude Version Skill\n",
    );
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    fs::create_dir_all(project.join(".claude")).unwrap();
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::create_dir_all(home.join(".augment")).unwrap();
    let env = env_no_detected(&[
        ("HOME", &s(&home)),
        ("USERPROFILE", &s(&home)),
        ("AI_AGENT", "claude-code_2-1-326_agent"),
    ]);

    let result = cli(&["add", &s(&source), "-y"], Some(&project), Some(&env));
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(project
        .join(format!(".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}claude-version-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    assert!(!result.stdout.contains("Augment"), "{}", result.stdout);
}

#[test]
fn reports_a_skipped_project_copy_for_an_automatically_selected_agent() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}augment-copy-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: augment-copy-skill\ndescription: An Augment copy test skill\n---\n\n# Augment Copy Skill\n",
    );
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(home.join(".augment")).unwrap();
    let env = env_no_detected(&[
        ("HOME", &s(&home)),
        ("USERPROFILE", &s(&home)),
        ("AUGMENT_AGENT", "1"),
    ]);

    let result = cli(
        &["add", &s(&source), "-y", "--copy"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(!project.join(".augment").exists());
    assert!(project
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}augment-copy-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    assert!(
        result
            .stdout
            .contains("skipped: Augment (project directory not found)"),
        "{}",
        result.stdout
    );
}

#[test]
fn reports_the_written_path_for_a_copy_install_with_a_skipped_agent_in_json() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}augment-copy-json-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: augment-copy-json-skill\ndescription: An Augment copy JSON test skill\n---\n\n# Augment Copy JSON Skill\n",
    );
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(home.join(".augment")).unwrap();
    let env = env_no_detected(&[
        ("HOME", &s(&home)),
        ("USERPROFILE", &s(&home)),
        ("AUGMENT_AGENT", "1"),
    ]);

    let result = cli(
        &["add", &s(&source), "-y", "--copy", "--json"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert_eq!(parsed.len(), 1, "{:?}", parsed);
    let path_str = parsed[0]
        .get("path")
        .and_then(|v| v.as_str())
        .expect("path");
    assert!(!path_str.contains(".augment"), "{path_str}");
    assert!(Path::new(path_str).exists(), "{path_str}");
}

#[test]
fn copies_into_a_missing_agent_directory_when_the_only_other_target_is_a_category_dir() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}category-copy-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: category-copy-skill\ndescription: A category conflict copy test skill\n---\n\n# Category Copy Skill\n",
    );
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    write_file(
        &project.join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}category-copy-skill{MAIN_SEPARATOR}inner{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: inner\ndescription: Inner\n---\n",
    );
    fs::create_dir_all(home.join(".augment")).unwrap();
    let env = env_no_detected(&[
        ("HOME", &s(&home)),
        ("USERPROFILE", &s(&home)),
        ("AUGMENT_AGENT", "1"),
    ]);

    let result = cli(
        &["add", &s(&source), "-y", "--copy"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(project
        .join(format!(".augment{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}category-copy-skill{MAIN_SEPARATOR}SKILL.md"))
        .exists());
}

#[test]
fn omits_an_automatically_skipped_agent_from_json_install_results() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}augment-json-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: augment-json-skill\ndescription: An Augment JSON test skill\n---\n\n# Augment JSON Skill\n",
    );
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(home.join(".augment")).unwrap();
    let env = env_no_detected(&[
        ("HOME", &s(&home)),
        ("USERPROFILE", &s(&home)),
        ("AUGMENT_AGENT", "1"),
    ]);

    let result = cli(
        &["add", &s(&source), "-y", "--json"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert_eq!(
        parsed[0].get("status"),
        Some(&json!("installed")),
        "{:?}",
        parsed
    );
    let agent_names: Vec<&str> = parsed[0]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(!agent_names.contains(&"Augment"), "{agent_names:?}");
}

#[test]
fn summarizes_agent_detection_for_directories() {
    // upstream it.each: (directories in home, expected names suffix)
    let root = tempfile::tempdir().unwrap();
    let rows: Vec<(&[&str], &str)> = vec![
        (&[], ""),
        (&[".claude"], ""),
        (&[".claude", ".copilot"], "Claude Code, GitHub Copilot"),
    ];
    for (i, (directories, names)) in rows.into_iter().enumerate() {
        let case = subroot(root.path(), i);
        let source = case.join("source");
        let home = case.join("home");
        let project = case.join("project");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        for d in directories.iter().copied() {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        write_file(
            &source.join("SKILL.md"),
            "---\nname: sample\ndescription: Sample skill\n---\n",
        );
        let env = env_with_home(
            &home,
            &[
                ("GROK_HOME", &s(&home.join(".grok"))),
                ("SARVAM_HOME", &s(&home.join(".sarvam"))),
                ("REASONIX_HOME", &s(&home.join(".reasonix"))),
            ],
        );

        let result = cli(
            &["add", &s(&source), "-y", "--copy"],
            Some(&project),
            Some(&env),
        );
        assert_eq!(result.exit_code, 0, "row {i} stdout={}", result.stdout);
        assert!(
            !result.stdout.lines().any(is_agents_count_line),
            "row {i} stdout={}",
            result.stdout
        );
        if !names.is_empty() {
            assert!(
                result.stdout.contains(&format!(
                    "Detected 2 of {} supported agents: {names}",
                    agents().len()
                )),
                "row {i} stdout={}",
                result.stdout
            );
        } else {
            assert!(
                !result.stdout.contains("supported agents"),
                "row {i} stdout={}",
                result.stdout
            );
            assert!(
                !result.stdout.contains("Loading agents"),
                "row {i} {}",
                result.stdout
            );
            assert!(
                !result.stdout.lines().any(is_bare_spinner_line),
                "row {i} stdout={}",
                result.stdout
            );
        }
        assert!(
            project
                .join(format!(
                    ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}sample{MAIN_SEPARATOR}SKILL.md"
                ))
                .exists(),
            "row {i}"
        );
    }
}

#[test]
fn should_exit_non_zero_when_the_agent_prompt_cannot_run_without_a_tty() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}my-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: my-skill\ndescription: My test skill\n---\n\n# My Skill\n\nInstructions here.\n",
    );
    let target = test_dir.join("project");
    fs::create_dir_all(&target).unwrap();

    let result = cli(&["add", &s(test_dir)], Some(&target), None);
    assert_ne!(result.exit_code, 0, "{}", result.stdout);
    assert!(
        result.stdout.contains("Installation cancelled"),
        "{}",
        result.stdout
    );
    assert!(result.stderr.contains("not a TTY"), "{}", result.stderr);
    assert!(!target
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"
        ))
        .exists());
    assert!(!target
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"
        ))
        .exists());
}

#[test]
fn deduplicates_copied_install_paths_for_universal_agents_sharing_the_same_directory() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}shared-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: shared-skill\ndescription: Shared install path regression test\n---\n\n# Shared Skill\n",
    );
    let project = test_dir.join("project");
    fs::create_dir_all(&project).unwrap();

    let result = cli(
        &[
            "add",
            &s(&source),
            "-y",
            "--agent",
            "codex",
            "cursor",
            "cline",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(
        result.stdout.contains("Installed 1 skill"),
        "{}",
        result.stdout
    );
    assert!(
        result.stdout.contains("\u{2713} shared-skill (copied)"),
        "{}",
        result.stdout
    );
    assert_eq!(
        count_path_lines(&result.stdout, "shared-skill"),
        1,
        "{}",
        result.stdout
    );
}

#[test]
fn preserves_distinct_copied_install_paths_when_copy_targets_different_agent_directories() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}multi-target-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: multi-target-skill\ndescription: Mixed copied destination regression test\n---\n\n# Multi Target Skill\n",
    );
    let project = test_dir.join("project");
    fs::create_dir_all(&project).unwrap();

    let result = cli(
        &[
            "add",
            &s(&source),
            "-y",
            "--copy",
            "--agent",
            "codex",
            "cursor",
            "openclaw",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(
        result
            .stdout
            .contains("\u{2713} multi-target-skill (copied)"),
        "{}",
        result.stdout
    );
    assert_eq!(
        count_path_lines(&result.stdout, "multi-target-skill"),
        2,
        "{}",
        result.stdout
    );
}

#[test]
fn reports_the_real_copied_destination_in_the_summary_box_for_non_canonical_agents() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("summary-path-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: summary-path-skill\ndescription: Summary box path regression test\n---\n\n# Summary Path Skill\n",
    );
    let project = test_dir.join("project");
    fs::create_dir_all(&project).unwrap();

    let result = cli(
        &["add", &s(&source), "-y", "--copy", "--agent", "openclaw"],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let idx = result
        .stdout
        .find("Installation complete")
        .expect("summary terminator");
    let summary = &result.stdout[..idx];
    assert!(
        summary.contains(&format!("skills{MAIN_SEPARATOR}summary-path-skill")),
        "{summary}"
    );
    assert!(
        !summary.contains(&format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}summary-path-skill"
        )),
        "{summary}"
    );
    assert!(project
        .join(format!(
            "skills{MAIN_SEPARATOR}summary-path-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}summary-path-skill"
        ))
        .exists());
}

#[test]
fn should_describe_eve_project_installs_as_for_the_eve_agent_to_use() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("eve-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: eve-skill\ndescription: Skill for eve wording\n---\n\n# Eve Skill\n\nInstructions here.\n",
    );
    let project = test_dir.join("project");
    fs::create_dir_all(project.join("agent")).unwrap();
    write_file(
        &project.join("package.json"),
        &json!({ "dependencies": { "eve": "^0.11.5" } }).to_string(),
    );

    let result = cli(
        &["add", &s(&source), "-y", "--skill", "eve-skill"],
        Some(&project),
        None,
    );
    assert!(
        result.stdout.contains("Installing to: eve agent"),
        "{}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Installing to: Eve"),
        "{}",
        result.stdout
    );
    assert!(result.stdout.contains("Done!"), "{}", result.stdout);
    assert_eq!(result.exit_code, 0);
    assert!(project
        .join(format!(
            "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}eve-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn should_not_pick_eve_alone_for_a_global_install_in_an_eve_project() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("eve-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: eve-skill\ndescription: Global install from an Eve project\n---\n\n# Eve Skill\n",
    );
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    fs::create_dir_all(project.join("agent")).unwrap();
    fs::create_dir_all(home.join(".codex")).unwrap();
    write_file(
        &project.join("package.json"),
        &json!({ "dependencies": { "eve": "1" } }).to_string(),
    );
    let env = env_with_home(&home, &[]);

    let result = cli(
        &["add", &s(&source), "-g", "-y", "--copy"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}{}", result.stdout, result.stderr);
    assert!(
        !result
            .stdout
            .contains("does not support global skill installation"),
        "{}",
        result.stdout
    );
    assert!(
        result.stdout.lines().any(|line| {
            line.contains("Skipping")
                && line.contains("Eve")
                && line.contains(": no global skills directory")
        }),
        "{}",
        result.stdout
    );
    assert!(home
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}eve-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!project
        .join(format!(
            "agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}eve-skill"
        ))
        .exists());
}

#[test]
fn lets_global_all_override_a_named_project_only_agent() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    let home = test_dir.join("home");
    for d in [&source, &project, &home] {
        fs::create_dir_all(d).unwrap();
    }
    write_file(
        &source.join("SKILL.md"),
        "---\nname: scope-skill\ndescription: Scope\n---\n",
    );
    let env = env_with_home(&home, &[]);
    let supported = agents()
        .iter()
        .filter(|a| a.global_skills_dir.is_some())
        .count();

    let result = cli(
        &["add", &s(&source), "-g", "--agent", "promptscript", "--all"],
        Some(&project),
        Some(&env),
    );
    let output = format!("{}{}", result.stdout, result.stderr);
    assert_eq!(result.exit_code, 0, "{output}");
    assert!(
        output.contains(&format!("Installing to all {supported} agents")),
        "{output}"
    );
    let skipping_count = output
        .lines()
        .filter(|line| line.contains("Skipping") && line.contains(": no global skills directory"))
        .count();
    assert_eq!(skipping_count, 1, "{output}");
    assert!(
        !output.contains("does not support global skill installation"),
        "{output}"
    );
    assert!(home
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}scope-skill{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn keeps_an_explicitly_flagged_eve_subagent_with_detected_agents_and_all() {
    // upstream it.each: detected agents (no extra args), then --all
    let root = tempfile::tempdir().unwrap();
    let rows: Vec<&[&str]> = vec![&[], &["--all"]];
    for (i, extra) in rows.into_iter().enumerate() {
        let case = subroot(root.path(), i);
        let source = case.join("source");
        let project = case.join("project");
        let home = case.join("home");
        for d in [&source, &project, &home] {
            fs::create_dir_all(d).unwrap();
        }
        write_file(
            &source.join("SKILL.md"),
            "---\nname: scope-skill\ndescription: Scope\n---\n",
        );
        fs::create_dir_all(home.join(".codex")).unwrap();
        let env = env_with_home(&home, &[]);
        let source_s = s(&source);
        let mut argv: Vec<&str> =
            vec!["add", &source_s, "-g", "-y", "--subagent", "root", "--json"];
        argv.extend_from_slice(extra);

        let result = cli(&argv, Some(&project), Some(&env));
        assert_eq!(result.exit_code, 1, "row {i} stdout={}", result.stdout);
        assert_eq!(
            parse_json(&result.stdout),
            json!([{
                "name": "scope-skill",
                "status": "failed",
                "error": "Eve does not support global skill installation"
            }]),
            "row {i}"
        );
        assert!(
            home.join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}scope-skill{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists(),
            "row {i}"
        );
    }
}

#[test]
fn should_filter_skills_by_name_with_skill_flag() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_named(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}skill-one")),
        "skill-one",
        "First skill",
    );
    write_named(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}skill-two")),
        "skill-two",
        "Second skill",
    );

    let result = cli(
        &["add", &s(test_dir), "--list", "--skill", "skill-one"],
        Some(test_dir),
        None,
    );
    assert!(result.stdout.contains("skill-one"), "{}", result.stdout);
}

#[test]
fn installs_matching_skills_for_glob_selectors_without_exposing_other_internal_skills() {
    // upstream it.each selectors -> expected installed names
    let root = tempfile::tempdir().unwrap();
    let rows: Vec<(Vec<&str>, Vec<&str>)> = vec![
        (vec!["CORE-*"], vec!["core-one", "core-two"]),
        (vec!["core-@(one|two)"], vec!["core-one", "core-two"]),
        (
            vec!["core-*", "private-special"],
            vec!["core-one", "core-two", "private-special"],
        ),
    ];
    let all_names = [
        "core-one",
        "core-two",
        "core-internal",
        "private-special",
        "other",
    ];
    for (i, (selectors, expected)) in rows.iter().enumerate() {
        let case = subroot(root.path(), i);
        let source = case.join("source");
        let project = case.join("project");
        for name in all_names {
            let internal = name == "core-internal" || name == "private-special";
            write_with_internal(
                &source.join("skills").join(name),
                name,
                "Test skill",
                if internal { Some("true") } else { None },
            );
        }
        fs::create_dir_all(&project).unwrap();
        let env = env_of(&[("INSTALL_INTERNAL_SKILLS", "0")]);
        let source_s = s(&source);
        let mut argv: Vec<&str> = vec!["add", &source_s, "--skill"];
        argv.extend_from_slice(selectors);
        argv.extend_from_slice(&["--agent", "universal", "-y"]);

        let result = cli(&argv, Some(&project), Some(&env));
        assert_eq!(result.exit_code, 0, "row {i} stdout={}", result.stdout);
        for name in all_names {
            assert_eq!(
                project
                    .join(format!(".agents{MAIN_SEPARATOR}skills"))
                    .join(name)
                    .join("SKILL.md")
                    .exists(),
                expected.contains(&name),
                "row {i} skill {name}"
            );
        }
    }
}

#[test]
fn prefers_a_literal_skill_name_that_also_looks_like_a_glob() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    for (i, name) in ["core[api]", "corea"].iter().enumerate() {
        write_file(
            &source
                .join("skills")
                .join(format!("candidate-{i}"))
                .join("SKILL.md"),
            &format!("---\nname: '{name}'\ndescription: Test\n---\n"),
        );
    }
    fs::create_dir_all(&project).unwrap();

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "core[api]",
            "--agent",
            "universal",
            "-y",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(lock_keys(&project), ["core[api]"]);
}

#[test]
fn reports_an_unmatched_skill_glob_without_writing_an_installation_or_lock() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    write_file(
        &source.join(format!(
            "skills{MAIN_SEPARATOR}core-one{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: core-one\ndescription: Test skill\n---\n",
    );
    fs::create_dir_all(&project).unwrap();

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "missing-*",
            "--agent",
            "universal",
            "-y",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    assert!(
        result.stdout.contains("No matching skills"),
        "{}",
        result.stdout
    );
    assert!(!project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .exists());
    assert!(!project.join("skills-lock.json").exists());
}

#[test]
fn includes_internal_skills_matched_by_a_glob_when_explicitly_enabled() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    write_file(
        &source.join(format!(
            "skills{MAIN_SEPARATOR}core-internal{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: core-internal\ndescription: Test\nmetadata:\n  internal: true\n---\n",
    );
    fs::create_dir_all(&project).unwrap();
    let env = env_of(&[("INSTALL_INTERNAL_SKILLS", "1")]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "core-*",
            "--agent",
            "universal",
            "-y",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}core-internal{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn finds_a_selected_skill_nested_under_two_category_levels_when_shallower_skills_exist() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}core-skills{MAIN_SEPARATOR}amazon-bedrock{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: amazon-bedrock\ndescription: Amazon Bedrock skill\n---\n# Amazon Bedrock\n",
    );
    write_file(
        &source.join(format!("skills{MAIN_SEPARATOR}specialized-skills{MAIN_SEPARATOR}database-skills{MAIN_SEPARATOR}amazon-dynamodb{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: amazon-dynamodb\ndescription: Amazon DynamoDB skill\n---\n# Amazon DynamoDB\n",
    );
    let project = test_dir.join("project");
    fs::create_dir_all(&project).unwrap();

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "amazon-dynamodb",
            "--agent",
            "codex",
            "--copy",
            "-y",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(
        result.stdout.contains("Selected 1 skill: amazon-dynamodb"),
        "{}",
        result.stdout
    );
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}amazon-dynamodb{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}

#[test]
fn should_show_error_for_invalid_agent_name() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("test-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: test-skill\ndescription: Test\n---\n# Test\n",
    );

    let result = cli(
        &["add", &s(test_dir), "-y", "--agent", "invalid-agent"],
        Some(test_dir),
        None,
    );
    assert!(
        result.stdout.contains("Invalid agents"),
        "{}",
        result.stdout
    );
    assert_eq!(result.exit_code, 1);
}

#[test]
fn should_reject_an_invalid_agent_name_before_reading_the_source() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let missing = test_dir.join("does-not-exist");

    let result = cli(
        &["add", &s(&missing), "--agent", "claude_code"],
        Some(test_dir),
        None,
    );
    assert!(
        result.stdout.contains("Invalid agents: claude_code"),
        "{}",
        result.stdout
    );
    assert!(!result.stdout.contains("Source:"), "{}", result.stdout);
    assert_eq!(result.exit_code, 1);
}

#[test]
fn should_report_an_invalid_agent_name_in_json_mode_before_reading_the_source() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let missing = test_dir.join("does-not-exist");

    let result = cli(
        &[
            "add",
            &s(&missing),
            "-y",
            "--json",
            "--agent",
            "claude_code",
        ],
        Some(test_dir),
        None,
    );
    assert_eq!(
        parse_json(&result.stdout),
        json!([{ "status": "failed", "error": "Invalid agents: claude_code" }])
    );
    assert_eq!(result.exit_code, 1);
}

#[test]
fn should_suggest_the_closest_agent_for_agent() {
    // upstream it.each (name, closest)
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let missing = test_dir.join("does-not-exist");
    let rows: &[(&str, &str)] = &[
        ("claude", "claude-code"),
        ("claude_code", "claude-code"),
        ("cursor-cli", "cursor"),
        ("copilot", "github-copilot"),
        ("cursr", "cursor"),
        ("windsrf", "windsurf"),
    ];
    for &(name, closest) in rows {
        let result = cli(
            &["add", &s(&missing), "--agent", name],
            Some(test_dir),
            None,
        );
        assert!(
            result.stdout.contains(&format!("Invalid agents: {name}")),
            "{name}: {}",
            result.stdout
        );
        assert!(
            result.stdout.contains(&format!("Did you mean {closest}?")),
            "{name}: {}",
            result.stdout
        );
        assert_eq!(result.exit_code, 1, "{name}");
    }
}

#[test]
fn should_not_suggest_an_agent_for_agent() {
    // upstream it.each(['not-an-agent', 'code'])
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let missing = test_dir.join("does-not-exist");
    for name in ["not-an-agent", "code"] {
        let result = cli(
            &["add", &s(&missing), "--agent", name],
            Some(test_dir),
            None,
        );
        assert!(
            result.stdout.contains(&format!("Invalid agents: {name}")),
            "{name}: {}",
            result.stdout
        );
        assert!(
            !result.stdout.contains("Did you mean"),
            "{name}: {}",
            result.stdout
        );
    }
}

#[test]
fn should_support_add_command_alias_a() {
    let root = tempfile::tempdir().unwrap();
    let result = cli(&["a"], Some(root.path()), None);
    assert!(
        result.stdout.contains("Missing required argument: source"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_restore_from_lock_file_with_i_install_and_no_source() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    for command in ["i", "install"] {
        let result = cli(&[command, "--no-frozen-lockfile"], Some(test_dir), None);
        assert!(
            result
                .stdout
                .contains("No project skills found in skills-lock.json"),
            "{command}: {}",
            result.stdout
        );
        assert!(
            !result.stdout.contains("Missing required argument: source"),
            "{command}"
        );
    }
}

#[test]
fn should_add_with_i_install_when_a_source_is_given() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    for command in ["i", "install"] {
        let result = cli(
            &[command, &format!(".{MAIN_SEPARATOR}missing-skill"), "-y"],
            Some(test_dir),
            None,
        );
        assert!(
            result.stdout.contains("Local path does not exist"),
            "{command}: {}",
            result.stdout
        );
        assert!(
            !result.stdout.contains("skills-lock.json"),
            "{command}: {}",
            result.stdout
        );
    }
}

#[test]
fn should_restore_from_lock_file_with_experimental_install() {
    let root = tempfile::tempdir().unwrap();
    let result = cli(&["experimental_install"], Some(root.path()), None);
    assert!(
        result
            .stdout
            .contains("No project skills found in skills-lock.json"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_output_an_installed_entry_as_a_json_array() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    write_json_skill(&source, "json-add-skill");
    fs::create_dir_all(&project).unwrap();
    let env = env_no_detected(&[]);

    let result = cli(
        &["add", &s(&source), "-y", "--agent", "claude-code", "--json"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert_eq!(parsed.len(), 1, "{:?}", parsed);
    assert_eq!(
        parsed[0].get("name"),
        Some(&json!("json-add-skill")),
        "{:?}",
        parsed[0]
    );
    assert_eq!(
        parsed[0].get("status"),
        Some(&json!("installed")),
        "{:?}",
        parsed[0]
    );
    let src = parsed[0]
        .get("source")
        .and_then(|v| v.as_str())
        .expect("source");
    assert!(src.contains("source"), "{src}");
    assert_eq!(parsed[0].get("ref"), Some(&Value::Null), "{:?}", parsed[0]);
    let hash = parsed[0]
        .get("hash")
        .and_then(|v| v.as_str())
        .expect("hash");
    assert!(!hash.is_empty());
    let path_str = parsed[0]
        .get("path")
        .and_then(|v| v.as_str())
        .expect("path");
    assert!(!path_str.is_empty());
    assert_eq!(
        parsed[0].get("scope"),
        Some(&json!("project")),
        "{:?}",
        parsed[0]
    );
    assert_eq!(
        parsed[0].get("agents"),
        Some(&json!(["Claude Code"])),
        "{:?}",
        parsed[0]
    );
    assert_eq!(
        parsed[0].get("mode"),
        Some(&json!("copy")),
        "{:?}",
        parsed[0]
    );
    assert!(!result.stdout.contains("\u{1b}["), "{}", result.stdout);
    assert!(
        !result.stdout.contains("Installation Summary"),
        "{}",
        result.stdout
    );
    assert!(
        strip_ansi(&result.stderr).contains("Installation Summary"),
        "{}",
        result.stderr
    );
}

#[test]
fn should_output_one_entry_per_skill_for_multi_skill_installs() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    write_json_skill(&source, "skill-one");
    write_json_skill(&source, "skill-two");
    fs::create_dir_all(&project).unwrap();
    let env = env_no_detected(&[]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "-y",
            "--agent",
            "claude-code",
            "--skill",
            "skill-one",
            "skill-two",
            "--json",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert_eq!(parsed.len(), 2, "{:?}", parsed);
    let names: Vec<&str> = parsed
        .iter()
        .map(|e| e.get("name").and_then(|v| v.as_str()).unwrap())
        .collect();
    assert!(names.contains(&"skill-one"), "{names:?}");
    assert!(names.contains(&"skill-two"), "{names:?}");
    assert!(
        parsed
            .iter()
            .all(|e| e.get("status") == Some(&json!("installed"))),
        "{:?}",
        parsed
    );
}

#[test]
fn should_report_requested_skills_that_match_nothing_as_skipped() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    let project = test_dir.join("project");
    write_json_skill(&source, "skill-one");
    fs::create_dir_all(&project).unwrap();
    let env = env_no_detected(&[]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "-y",
            "--agent",
            "claude-code",
            "--skill",
            "skill-one",
            "no-such-skill",
            "--json",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert_eq!(parsed.len(), 2, "{:?}", parsed);
    let skipped = parsed
        .iter()
        .find(|e| e.get("name") == Some(&json!("no-such-skill")))
        .expect("skipped entry");
    assert_eq!(
        skipped.get("status"),
        Some(&json!("skipped")),
        "{:?}",
        skipped
    );
    let reason = skipped
        .get("reason")
        .and_then(|v| v.as_str())
        .expect("reason");
    assert!(reason.contains("No matching skill"), "{reason}");
    let installed = parsed
        .iter()
        .find(|e| e.get("name") == Some(&json!("skill-one")))
        .expect("installed entry");
    assert_eq!(
        installed.get("status"),
        Some(&json!("installed")),
        "{:?}",
        installed
    );
}

#[test]
fn should_reject_json_combined_with_list() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_json_skill(&source, "skill-one");
    let env = env_no_detected(&[]);

    let result = cli(
        &["add", &s(&source), "--list", "--json", "-y"],
        Some(test_dir),
        Some(&env),
    );
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    assert_eq!(
        parse_json(&result.stdout),
        json!([{ "status": "failed", "error": "The --json flag cannot be combined with --list." }])
    );
    assert!(
        result.stderr.contains("cannot be combined with --list"),
        "{}",
        result.stderr
    );
}

#[test]
fn should_install_from_a_generic_git_url_in_json_mode() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source.git");
    let project = test_dir.join("project");
    write_json_skill(&source, "git-json-skill");
    fs::create_dir_all(&project).unwrap();
    git(&source, &["init"]);
    git(&source, &["add", "."]);
    git(&source, &["commit", "-m", "add test skill"]);

    let source_url = format!("file://{}", s(&source));
    let env = env_no_detected(&[]);
    let result = cli(
        &["add", &source_url, "-y", "--agent", "claude-code", "--json"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert_eq!(parsed.len(), 1, "{:?}", parsed);
    assert_eq!(
        parsed[0].get("name"),
        Some(&json!("git-json-skill")),
        "{:?}",
        parsed[0]
    );
    assert_eq!(
        parsed[0].get("status"),
        Some(&json!("installed")),
        "{:?}",
        parsed[0]
    );
    assert_eq!(
        parsed[0].get("source"),
        Some(&json!(source_url)),
        "{:?}",
        parsed[0]
    );
    let hash = parsed[0]
        .get("hash")
        .and_then(|v| v.as_str())
        .expect("hash");
    assert_eq!(hash.len(), 64, "{hash}");
    assert!(
        hash.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
        "{hash}"
    );
}

#[test]
fn should_emit_a_failed_entry_and_parseable_array_for_a_bad_source() {
    let root = tempfile::tempdir().unwrap();
    let env = env_no_detected(&[]);

    let result = cli(
        &[
            "add",
            &format!(".{MAIN_SEPARATOR}definitely-missing-path"),
            "-y",
            "--json",
        ],
        Some(root.path()),
        Some(&env),
    );
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    let parsed = parse_json_array(&result.stdout);
    assert_eq!(parsed.len(), 1, "{:?}", parsed);
    assert_eq!(
        parsed[0].get("status"),
        Some(&json!("failed")),
        "{:?}",
        parsed[0]
    );
    let err = parsed[0]
        .get("error")
        .and_then(|v| v.as_str())
        .expect("error");
    assert!(err.contains("Local path does not exist"), "{err}");
    assert!(
        result.stderr.contains("Local path does not exist"),
        "{}",
        result.stderr
    );
}

#[test]
fn should_fail_cleanly_instead_of_prompting_when_json_is_used_without_y() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let source = test_dir.join("source");
    write_json_skill(&source, "skill-one");
    let env = env_no_detected(&[]);

    let result = cli(&["add", &s(&source), "--json"], Some(test_dir), Some(&env));
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    let parsed = parse_json(&result.stdout);
    assert!(parsed.is_array(), "{parsed:?}");
    assert!(result.stderr.contains("--yes"), "{}", result.stderr);
}

#[test]
fn should_emit_a_parseable_array_when_source_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let env = env_no_detected(&[]);

    let result = cli(&["add", "--json"], Some(root.path()), Some(&env));
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    let parsed = parse_json(&result.stdout);
    assert!(parsed.is_array(), "{parsed:?}");
    assert_eq!(
        parse_json_array(&result.stdout)[0].get("status"),
        Some(&json!("failed"))
    );
    assert!(
        result.stderr.contains("Missing required argument: source"),
        "{}",
        result.stderr
    );
}

#[test]
fn should_emit_a_parseable_array_when_flag_parsing_fails() {
    let root = tempfile::tempdir().unwrap();
    let env = env_no_detected(&[]);

    let result = cli(
        &[
            "add",
            "some/source",
            "--json",
            "-y",
            "--metadata",
            "not-json",
        ],
        Some(root.path()),
        Some(&env),
    );
    assert_eq!(result.exit_code, 1, "{}", result.stdout);
    assert_eq!(parse_json(&result.stdout), json!([]));
    assert!(
        result.stderr.contains("--metadata must be valid JSON"),
        "{}",
        result.stderr
    );
}

#[test]
fn should_skip_internal_skills_by_default() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("internal-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: internal-skill\ndescription: An internal skill\nmetadata:\n  internal: true\n---\n\n# Internal Skill\n\nThis is an internal skill.\n",
    );

    let result = cli(&["add", &s(test_dir), "--list"], Some(test_dir), None);
    assert!(
        !result.stdout.contains("internal-skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_show_internal_skills_when_install_internal_skills_is_1() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("internal-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: internal-skill\ndescription: An internal skill\nmetadata:\n  internal: true\n---\n\n# Internal Skill\n\nThis is an internal skill.\n",
    );
    let env = env_of(&[("INSTALL_INTERNAL_SKILLS", "1")]);

    let result = cli(&["add", &s(test_dir), "--list"], Some(test_dir), Some(&env));
    assert!(
        result.stdout.contains("internal-skill"),
        "{}",
        result.stdout
    );
    assert!(
        result.stdout.contains("An internal skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_show_internal_skills_when_install_internal_skills_is_true() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("internal-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: internal-skill\ndescription: An internal skill\nmetadata:\n  internal: true\n---\n\n# Internal Skill\n\nThis is an internal skill.\n",
    );
    let env = env_of(&[("INSTALL_INTERNAL_SKILLS", "true")]);

    let result = cli(&["add", &s(test_dir), "--list"], Some(test_dir), Some(&env));
    assert!(
        result.stdout.contains("internal-skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_show_non_internal_skills_alongside_internal_when_env_var_is_set() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}internal-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: internal-skill\ndescription: An internal skill\nmetadata:\n  internal: true\n---\n# Internal Skill\n",
    );
    write_file(
        &test_dir.join(format!(
            "skills{MAIN_SEPARATOR}public-skill{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: public-skill\ndescription: A public skill\n---\n# Public Skill\n",
    );

    let without = cli(&["add", &s(test_dir), "--list"], Some(test_dir), None);
    assert!(
        without.stdout.contains("public-skill"),
        "{}",
        without.stdout
    );
    assert!(
        !without.stdout.contains("internal-skill"),
        "{}",
        without.stdout
    );

    let env = env_of(&[("INSTALL_INTERNAL_SKILLS", "1")]);
    let with = cli(&["add", &s(test_dir), "--list"], Some(test_dir), Some(&env));
    assert!(with.stdout.contains("public-skill"), "{}", with.stdout);
    assert!(with.stdout.contains("internal-skill"), "{}", with.stdout);
}

#[test]
fn should_not_treat_metadata_internal_false_as_internal() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("not-internal-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: not-internal-skill\ndescription: Explicitly not internal\nmetadata:\n  internal: false\n---\n# Not Internal\n",
    );

    let result = cli(&["add", &s(test_dir), "--list"], Some(test_dir), None);
    assert!(
        result.stdout.contains("not-internal-skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_not_include_internal_skills_for_the_skill_wildcard() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_with_internal(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}internal-skill")),
        "internal-skill",
        "An internal skill",
        Some("true"),
    );
    write_with_internal(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}public-skill")),
        "public-skill",
        "A public skill",
        None,
    );

    let result = cli(
        &["add", &s(test_dir), "--skill", "*", "--list"],
        Some(test_dir),
        None,
    );
    assert!(result.stdout.contains("public-skill"), "{}", result.stdout);
    assert!(
        !result.stdout.contains("internal-skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_include_internal_skills_when_explicitly_requested_by_name() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_with_internal(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}internal-skill")),
        "internal-skill",
        "An internal skill",
        Some("true"),
    );

    let result = cli(
        &["add", &s(test_dir), "--skill", "internal-skill", "--list"],
        Some(test_dir),
        None,
    );
    assert!(
        result.stdout.contains("internal-skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_include_internal_skills_for_the_wildcard_when_install_internal_skills_is_1() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_with_internal(
        &test_dir.join(format!("skills{MAIN_SEPARATOR}internal-skill")),
        "internal-skill",
        "An internal skill",
        Some("true"),
    );
    let env = env_of(&[("INSTALL_INTERNAL_SKILLS", "1")]);

    let result = cli(
        &["add", &s(test_dir), "--skill", "*", "--list"],
        Some(test_dir),
        Some(&env),
    );
    assert!(
        result.stdout.contains("internal-skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn should_skip_string_metadata_internal_true_skills_by_default() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("string-internal-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: string-internal-skill\ndescription: A string-internal skill\nmetadata:\n  internal: \"true\"\n---\n\n# String Internal Skill\n\nThis is an internal skill.\n",
    );

    let result = cli(&["add", &s(test_dir), "--list"], Some(test_dir), None);
    assert!(
        !result.stdout.contains("string-internal-skill"),
        "{}",
        result.stdout
    );
}

#[test]
fn preserves_git_at_ssh_urls_for_lock_files() {
    assert_eq!(
        get_lock_source("git@github.com:owner/repo.git", Some("owner/repo")),
        "git@github.com:owner/repo.git"
    );
}

#[test]
fn preserves_ssh_urls_for_lock_files() {
    assert_eq!(
        get_lock_source(
            "ssh://git@stash.myrepo.com:7999/my/skills.git",
            Some("my/skills")
        ),
        "ssh://git@stash.myrepo.com:7999/my/skills.git"
    );
}

#[test]
fn keeps_normalized_owner_repo_for_github_https_remotes() {
    assert_eq!(
        get_lock_source("https://github.com/owner/repo.git", Some("owner/repo")),
        "owner/repo"
    );
}

#[test]
fn preserves_self_hosted_https_git_urls_for_lock_files() {
    assert_eq!(
        get_lock_source(
            "https://gitlab.example.com/acme/skills.git",
            Some("acme/skills")
        ),
        "https://gitlab.example.com/acme/skills.git"
    );
}

#[test]
fn preserves_gitlab_com_https_urls_for_lock_files() {
    assert_eq!(
        get_lock_source("https://gitlab.com/acme/skills.git", Some("acme/skills")),
        "https://gitlab.com/acme/skills.git"
    );
}

#[test]
fn records_source_url_for_self_hosted_gitlab_https_sources_in_project_locks() {
    assert_eq!(
        get_project_lock_source_url("git", "https://gitlab.example.com/acme/skills.git"),
        "https://gitlab.example.com/acme/skills.git"
    );
}

#[test]
fn records_source_url_for_gitlab_sources_in_project_locks() {
    assert_eq!(
        get_project_lock_source_url("gitlab", "https://gitlab.com/acme/skills.git"),
        "https://gitlab.com/acme/skills.git"
    );
}

#[test]
fn keeps_github_project_locks_compatible_with_existing_shorthand_entries() {
    // upstream expects undefined; the Rust stub returns String, so undefined is "".
    assert_eq!(
        get_project_lock_source_url("github", "https://github.com/owner/repo.git"),
        ""
    );
}

#[test]
fn default_install_mode_table() {
    // upstream it.each: (targets, global, mode)
    let rows: Vec<(Vec<InstallTarget>, bool, InstallMode)> = vec![
        (
            vec![target(AgentType::Antigravity), target(AgentType::Codex)],
            true,
            InstallMode::Symlink,
        ),
        (
            vec![target(AgentType::Antigravity), target(AgentType::Codex)],
            false,
            InstallMode::Copy,
        ),
        (
            vec![
                target(AgentType::Antigravity),
                target(AgentType::AntigravityCli),
            ],
            true,
            InstallMode::Copy,
        ),
        (
            vec![target(AgentType::Codex), target(AgentType::Cursor)],
            true,
            InstallMode::Copy,
        ),
        (
            vec![target(AgentType::Codex), target(AgentType::ClaudeCode)],
            true,
            InstallMode::Symlink,
        ),
        (
            vec![target(AgentType::Codex), target(AgentType::ClaudeCode)],
            false,
            InstallMode::Symlink,
        ),
        (
            vec![target(AgentType::Antigravity)],
            true,
            InstallMode::Copy,
        ),
        (
            vec![
                target(AgentType::Eve),
                target_sub(AgentType::Eve, "research"),
            ],
            false,
            InstallMode::Copy,
        ),
        (
            vec![
                target(AgentType::Codex),
                target_sub(AgentType::Eve, "research"),
            ],
            false,
            InstallMode::Symlink,
        ),
    ];
    for (targets, global, mode) in &rows {
        assert_eq!(
            default_install_mode(targets, *global),
            *mode,
            "{targets:?} global={global}"
        );
    }
}

fn summary_lines(targets: &[InstallTarget], mode: InstallMode) -> Vec<PathBuf> {
    build_summary_path_lines(
        "my-skill",
        targets,
        mode,
        false,
        Path::new(&format!("{MAIN_SEPARATOR}project")),
    )
    .iter()
    .map(|line| PathBuf::from(strip_ansi(line)))
    .collect()
}

#[test]
fn build_summary_path_lines_uses_each_agent_install_dir_and_deduplicates_shared_dirs_in_copy_mode()
{
    assert_eq!(
        summary_lines(&[target(AgentType::Openclaw)], InstallMode::Copy),
        [PathBuf::from(format!(
            ".{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"
        ))]
    );
    assert_eq!(
        summary_lines(
            &[
                target(AgentType::Codex),
                target(AgentType::Cursor),
                target(AgentType::Openclaw)
            ],
            InstallMode::Copy
        ),
        [
            PathBuf::from(format!(
                ".{MAIN_SEPARATOR}.agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"
            )),
            PathBuf::from(format!(".{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"))
        ]
    );
}

#[test]
fn build_summary_path_lines_uses_canonical_path_in_symlink_mode_and_preserves_eve_subagent_dirs() {
    assert_eq!(
        summary_lines(
            &[target(AgentType::Codex), target(AgentType::Openclaw)],
            InstallMode::Symlink
        ),
        [PathBuf::from(format!(
            ".{MAIN_SEPARATOR}.agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"
        ))]
    );
    assert_eq!(
        summary_lines(&[target_sub(AgentType::Eve, "research")], InstallMode::Copy),
        [PathBuf::from(format!(".{MAIN_SEPARATOR}agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}my-skill"))]
    );
}

#[test]
fn format_project_exclusive_prompt_message_describes_selected_skills_as_for_the_eve_agent_to_use() {
    let skill = Skill {
        name: "eve-skill".to_string(),
        description: "Skill for eve wording".to_string(),
        path: std::env::temp_dir()
            .join("eve-skill")
            .to_string_lossy()
            .into_owned(),
        ..Default::default()
    };
    let message = format_project_exclusive_prompt_message(AgentType::Eve, &[skill]);
    assert_eq!(
        strip_ansi(&message),
        "Detected an eve project. Install eve-skill for your eve agent to use?"
    );
}

#[test]
fn is_internal_skill_metadata_truth_table() {
    // upstream it.each (value, expected)
    let rows: Vec<(Value, bool)> = vec![
        (json!(true), true),
        (json!("true"), true),
        (json!("1"), true),
        (json!(false), false),
        (json!("false"), false),
        (json!("0"), false),
        (json!(""), false),
        (json!("True"), false),
        (json!("TRUE"), false),
        (json!(" true "), false),
        (json!(1), false),
        (json!(0), false),
        (json!(null), false),
        (Value::Null, false), // upstream undefined
        (json!([]), false),
        (json!({}), false),
    ];
    for (value, expected) in &rows {
        assert_eq!(
            is_internal_skill(&json!({ "internal": value })),
            *expected,
            "internal={value:?}"
        );
    }
}

#[test]
fn is_internal_skill_returns_false_for_missing_or_non_record_metadata() {
    assert!(!is_internal_skill(&Value::Null)); // upstream undefined
    assert!(!is_internal_skill(&json!(null)));
    assert!(!is_internal_skill(&json!("internal")));
    assert!(!is_internal_skill(&json!({})));
}

#[test]
fn should_install_internal_skills_env_truth_table() {
    // Merged upstream cases: unset -> false, "1" -> true, "true" -> true, others -> false.
    // Sequential in one test because the env var is process-global.
    std::env::remove_var("INSTALL_INTERNAL_SKILLS");
    assert!(!should_install_internal_skills());

    std::env::set_var("INSTALL_INTERNAL_SKILLS", "1");
    assert!(should_install_internal_skills());

    std::env::set_var("INSTALL_INTERNAL_SKILLS", "true");
    assert!(should_install_internal_skills());

    for value in ["0", "false", "yes"] {
        std::env::set_var("INSTALL_INTERNAL_SKILLS", value);
        assert!(!should_install_internal_skills(), "value={value}");
    }
    std::env::remove_var("INSTALL_INTERNAL_SKILLS");
}

fn error_messages(result: &ParseAddOptionsResult) -> Vec<&str> {
    result.errors.iter().map(|e| e.message.as_str()).collect()
}

#[test]
fn parse_add_options_matches_the_comma_separated_exclusions() {
    // upstream it.each rows: exclude pattern string, excluded names, keep names.
    // upstream collects a Set via namesOf(name)=[name]; the Rust stub takes one
    // Skill and returns bool, so collect excluded names per skill instead.
    let rows: Vec<(&str, Vec<&str>, Vec<&str>)> = vec![
        (
            "skip-[(],beta,skip-me\\,comma",
            vec!["skip-(", "skip-me,comma"],
            vec![],
        ),
        ("draft(,beta", vec!["draft("], vec![]),
        (
            "draft-@(one,two|three),beta",
            vec!["draft-one,two", "draft-three"],
            vec![],
        ),
        (
            "draft[,skip-{one,two},beta",
            vec!["draft[", "skip-one", "skip-two"],
            vec![],
        ),
        (
            "draft{,skip-@(one,two|three),beta",
            vec!["draft{", "skip-one,two", "skip-three"],
            vec![],
        ),
        ("draft-@(one,beta", vec!["draft-@(one"], vec![]),
        (
            "PART[--][[:DIGIT:],],other-[]a,b],beta",
            vec!["part-1", "other-b"],
            vec![],
        ),
        ("part[[:lower:]],beta", vec!["partA"], vec!["part1"]),
    ];
    for (exclude, names, keep) in rows {
        let result = parse(&["source", "--exclude", exclude]);
        assert_eq!(
            error_messages(&result),
            Vec::<&str>::new(),
            "exclude={exclude}"
        );
        let mut candidates: Vec<&str> = Vec::new();
        candidates.extend(names.iter().copied());
        candidates.push("beta");
        candidates.extend(keep.iter().copied());
        candidates.push("keep");
        let mut excluded: Vec<&str> = candidates
            .iter()
            .copied()
            .filter(|name| match_skill_exclusions(&skill_named(name), &result.options.exclude))
            .collect();
        let mut expected: Vec<&str> = names.clone();
        expected.push("beta");
        excluded.sort();
        expected.sort();
        assert_eq!(excluded, expected, "exclude={exclude}");
    }
}

#[test]
fn parse_add_options_keeps_glob_groups_and_escaped_commas_intact_when_parsing_exclusions() {
    let result = parse(&[
        "source",
        "--exclude",
        "skip-{one,{two,three}}, literal-[a,b], escaped\\,comma",
        "--exclude",
        "other",
    ]);
    assert_eq!(
        result.options.exclude,
        [
            "skip-{one,{two,three}}",
            "literal-[a,b]",
            "escaped\\,comma",
            "other"
        ]
    );
}

#[test]
fn parse_add_options_parses_all_flag() {
    let result = parse(&["source", "--all"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.all, Some(true));
}

#[test]
fn parse_add_options_parses_skill_with_wildcard() {
    let result = parse(&["source", "--skill", "*"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.skill, Some(vec!["*".to_string()]));
}

#[test]
fn parse_add_options_parses_agent_with_wildcard() {
    let result = parse(&["source", "--agent", "*"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.agent, Some(vec!["*".to_string()]));
}

#[test]
fn parse_add_options_parses_skill_wildcard_with_specific_agents() {
    let result = parse(&["source", "--skill", "*", "--agent", "claude-code"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.skill, Some(vec!["*".to_string()]));
    assert_eq!(result.options.agent, Some(vec!["claude-code".to_string()]));
}

#[test]
fn parse_add_options_parses_agent_wildcard_with_specific_skills() {
    let result = parse(&["source", "--agent", "*", "--skill", "my-skill"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.agent, Some(vec!["*".to_string()]));
    assert_eq!(result.options.skill, Some(vec!["my-skill".to_string()]));
}

#[test]
fn parse_add_options_parses_combined_flags_with_wildcards() {
    let result = parse(&["source", "-g", "--skill", "*", "-y"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.global, Some(true));
    assert_eq!(result.options.skill, Some(vec!["*".to_string()]));
    assert_eq!(result.options.yes, Some(true));
}

#[test]
fn parse_add_options_parses_full_depth_flag() {
    let result = parse(&["source", "--full-depth"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.full_depth, Some(true));
}

#[test]
fn parse_add_options_parses_json_flag() {
    let result = parse(&["source", "--json"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.json, Some(true));
}

#[test]
fn parse_add_options_parses_json_alongside_other_flags() {
    let result = parse(&["source", "--json", "-y", "--skill", "my-skill"]);
    assert_eq!(result.options.json, Some(true));
    assert_eq!(result.options.yes, Some(true));
    assert_eq!(result.options.skill, Some(vec!["my-skill".to_string()]));
}

#[test]
fn parse_add_options_parses_full_depth_with_other_flags() {
    let result = parse(&["source", "--full-depth", "--list", "-g"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.full_depth, Some(true));
    assert_eq!(result.options.list, Some(true));
    assert_eq!(result.options.global, Some(true));
}

#[test]
fn parse_add_options_parses_valid_json_metadata() {
    let metadata = "{\"origin\":\"workflow\",\"runId\":42}";
    let result = parse(&["source", "--metadata", metadata]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.metadata.as_deref(), Some(metadata));
    assert_eq!(error_messages(&result), Vec::<&str>::new());
}

#[test]
fn parse_add_options_rejects_invalid_json_metadata() {
    let result = parse(&["source", "--metadata", "{not-json}"]);
    assert_eq!(result.options.metadata, None);
    assert_eq!(error_messages(&result), ["--metadata must be valid JSON"]);
}

#[test]
fn parse_add_options_rejects_missing_metadata_value() {
    let result = parse(&["source", "--metadata"]);
    assert_eq!(
        error_messages(&result),
        ["--metadata requires a JSON value"]
    );
}

#[test]
fn parse_add_options_parses_single_subagent_value() {
    let result = parse(&["source", "--subagent", "research"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.subagent, Some(vec!["research".to_string()]));
}

#[test]
fn parse_add_options_parses_multiple_subagent_values() {
    let result = parse(&["source", "--subagent", "root", "research", "writer"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(
        result.options.subagent,
        Some(vec![
            "root".to_string(),
            "research".to_string(),
            "writer".to_string()
        ])
    );
}

#[test]
fn parse_add_options_parses_subagent_alongside_other_flags() {
    let result = parse(&["source", "--subagent", "research", "-y"]);
    assert_eq!(result.source, ["source"]);
    assert_eq!(result.options.subagent, Some(vec!["research".to_string()]));
    assert_eq!(result.options.yes, Some(true));
}

#[test]
fn should_skip_find_skills_prompt_when_y_flag_is_passed() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    write_file(
        &test_dir.join(format!("test-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: yes-flag-test-skill\ndescription: A test skill for -y flag testing\n---\n\n# Yes Flag Test Skill\n\nThis is a test skill for -y flag mode testing.\n",
    );

    let result = cli(
        &[
            "add",
            &s(test_dir),
            "-g",
            "-y",
            "--skill",
            "yes-flag-test-skill",
        ],
        Some(test_dir),
        None,
    );
    assert!(
        !result.stdout.contains("Install the find-skills skill"),
        "{}",
        result.stdout
    );
    assert!(
        !result
            .stdout
            .contains("One-time prompt - you won't be asked again"),
        "{}",
        result.stdout
    );
    assert_eq!(result.exit_code, 0);
}

#[test]
fn should_not_install_find_skills_when_running_inside_an_agent() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let home = test_dir.join("home");
    write_file(
        &test_dir.join(format!("test-skill{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: agent-mode-test-skill\ndescription: A test skill for agent mode testing\n---\n",
    );
    fs::create_dir_all(&home).unwrap();
    let env = env_of(&[("AI_AGENT", "claude"), ("HOME", &s(&home))]);

    let result = cli(
        &["add", &s(test_dir), "--skill", "agent-mode-test-skill"],
        Some(test_dir),
        Some(&env),
    );
    assert!(
        result
            .stdout
            .contains("Agent detected \u{2014} installing non-interactively"),
        "{}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Install the find-skills skill"),
        "{}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("Installing find-skills skill"),
        "{}",
        result.stdout
    );
    assert!(!home
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}find-skills"
        ))
        .exists());
    assert!(!home
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}find-skills"
        ))
        .exists());
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
}

/// upstream gitignore describe setup: source with alpha+beta, empty project.
fn gitignore_fixture(root: &Path) -> (PathBuf, PathBuf) {
    let source = root.join("source");
    let project = root.join("project");
    write_file(
        &source.join(format!(
            "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: alpha\ndescription: Alpha skill\n---\n",
    );
    write_file(
        &source.join(format!(
            "skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: beta\ndescription: Beta skill\n---\n",
    );
    fs::create_dir_all(&project).unwrap();
    (source, project)
}

#[test]
fn parses_gitignore_before_or_after_source_without_consuming_source() {
    let after = parse(&["owner/repo", "--gitignore"]);
    assert_eq!(after.source, ["owner/repo"]);
    assert_eq!(after.options.gitignore, Some(true));
    assert_eq!(error_messages(&after), Vec::<&str>::new());

    let before = parse(&["--gitignore", "owner/repo"]);
    assert_eq!(before.source, ["owner/repo"]);
    assert_eq!(before.options.gitignore, Some(true));
    assert_eq!(error_messages(&before), Vec::<&str>::new());

    let with_value = parse(&["owner/repo", "--gitignore=true"]);
    assert_eq!(with_value.errors.len(), 1);
}

#[test]
fn adds_project_scoped_installed_skill_paths_to_gitignore_and_git_ignores_them() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = gitignore_fixture(root.path());
    git(&project, &["init", "-q"]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "universal",
            "-y",
            "--gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        read_text(&project.join(".gitignore")),
        "# skills:start\n/.agents/skills/alpha\n/.claude/skills/alpha\n# skills:end\n"
    );
    let untracked = git_stdout(&project, &["status", "--porcelain", "-uall"]);
    assert!(!untracked.contains(".agents/skills/alpha"), "{untracked}");
    assert!(!untracked.contains(".claude/skills/alpha"), "{untracked}");
}

#[test]
fn merges_into_existing_managed_block_works_in_copy_mode_and_survives_skills_sync() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = gitignore_fixture(root.path());
    git(&project, &["init", "-q"]);
    write_file(&project.join(".gitignore"), "node_modules/\n");

    let first = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "universal",
            "-y",
            "--gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(first.exit_code, 0, "{}", first.stdout);

    let second = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "beta",
            "-a",
            "claude-code",
            "--copy",
            "-y",
            "--gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(second.exit_code, 0, "{}", second.stdout);

    assert_eq!(
        read_text(&project.join(".gitignore")),
        "node_modules/\n\n# skills:start\n/.agents/skills/alpha\n/.claude/skills/alpha\n/.claude/skills/beta\n# skills:end\n"
    );

    write_file(
        &project.join("package.json"),
        &json!({ "name": "test-project", "dependencies": { "my-lib": "*" } }).to_string(),
    );
    write_file(
        &project.join(format!("node_modules{MAIN_SEPARATOR}my-lib{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}synced{MAIN_SEPARATOR}SKILL.md")),
        "---\nname: synced\ndescription: Synced skill\n---\n",
    );
    write_file(
        &project.join(format!(
            "node_modules{MAIN_SEPARATOR}my-lib{MAIN_SEPARATOR}package.json"
        )),
        &json!({ "name": "my-lib", "version": "1.0.0" }).to_string(),
    );

    let sync = cli(&["sync", "-y", "-a", "claude-code"], Some(&project), None);
    assert_eq!(sync.exit_code, 0, "{}", sync.stdout);
    assert_eq!(
        read_text(&project.join(".gitignore")),
        "node_modules/\n\n# skills:start\n/.agents/skills/alpha\n/.agents/skills/synced\n/.claude/skills/alpha\n/.claude/skills/beta\n/.claude/skills/synced\n# skills:end\n"
    );
}

#[test]
fn skips_folders_already_ignored_in_gitignore() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = gitignore_fixture(root.path());
    write_file(&project.join(".gitignore"), ".claude/skills/\n");

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "universal",
            "-y",
            "--gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        read_text(&project.join(".gitignore")),
        ".claude/skills/\n\n# skills:start\n/.agents/skills/alpha\n# skills:end\n"
    );
}

#[test]
fn does_not_touch_project_gitignore_for_global_installs() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = gitignore_fixture(root.path());
    let fake_home = root.path().join("home");
    fs::create_dir_all(&fake_home).unwrap();
    let env = env_with_home(&fake_home, &[]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-g",
            "-a",
            "universal",
            "-y",
            "--gitignore",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(!project.join(".gitignore").exists());
}

#[test]
fn gitignore_works_with_json_and_quiet_without_polluting_output() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = gitignore_fixture(root.path());

    let json_run = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "universal",
            "-y",
            "--json",
            "--gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(json_run.exit_code, 0, "{}", json_run.stdout);
    let parsed = parse_json_array(&json_run.stdout);
    assert_eq!(parsed.len(), 1, "{:?}", parsed);
    assert_eq!(
        parsed[0].get("name"),
        Some(&json!("alpha")),
        "{:?}",
        parsed[0]
    );
    assert_eq!(
        parsed[0].get("status"),
        Some(&json!("installed")),
        "{:?}",
        parsed[0]
    );
    assert_eq!(
        read_text(&project.join(".gitignore")),
        "# skills:start\n/.agents/skills/alpha\n# skills:end\n"
    );

    let quiet_run = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "beta",
            "-a",
            "universal",
            "-y",
            "--quiet",
            "--gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(quiet_run.exit_code, 0, "{}", quiet_run.stdout);
    assert_eq!(quiet_run.stdout, "");
    assert_eq!(quiet_run.stderr, "");
    assert_eq!(
        read_text(&project.join(".gitignore")),
        "# skills:start\n/.agents/skills/alpha\n/.agents/skills/beta\n# skills:end\n"
    );
}

#[test]
fn does_not_touch_gitignore_when_gitignore_is_not_passed() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = gitignore_fixture(root.path());
    git(&project, &["init", "-q"]);

    let result = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "universal",
            "-y",
        ],
        Some(&project),
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(!project.join(".gitignore").exists());
}

#[test]
fn gitignore_respects_config_setting_and_allows_cli_overrides() {
    let root = tempfile::tempdir().unwrap();
    let (source, project) = gitignore_fixture(root.path());
    write_file(&project.join("skills.config.yaml"), "gitignore: always\n");

    let skipped = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "universal",
            "-y",
            "--no-gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(skipped.exit_code, 0, "{}", skipped.stdout);
    assert!(!project.join(".gitignore").exists());

    let no_config = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "universal",
            "-y",
            "--no-config",
        ],
        Some(&project),
        None,
    );
    assert_eq!(no_config.exit_code, 0, "{}", no_config.stdout);
    assert!(!project.join(".gitignore").exists());

    let from_config = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "alpha",
            "-a",
            "universal",
            "-y",
        ],
        Some(&project),
        None,
    );
    assert_eq!(from_config.exit_code, 0, "{}", from_config.stdout);
    assert_eq!(
        read_text(&project.join(".gitignore")),
        "# skills:start\n/.agents/skills/alpha\n# skills:end\n"
    );

    write_file(&project.join("skills.config.yaml"), "gitignore: false\n");
    let override_run = cli(
        &[
            "add",
            &s(&source),
            "--skill",
            "beta",
            "-a",
            "universal",
            "-y",
            "--gitignore",
        ],
        Some(&project),
        None,
    );
    assert_eq!(override_run.exit_code, 0, "{}", override_run.stdout);
    assert_eq!(
        read_text(&project.join(".gitignore")),
        "# skills:start\n/.agents/skills/alpha\n/.agents/skills/beta\n# skills:end\n"
    );

    assert_eq!(
        parse(&["owner/repo", "--gitignore", "--no-gitignore"])
            .options
            .gitignore,
        Some(false)
    );
    assert_eq!(
        parse(&["owner/repo", "--no-gitignore", "--gitignore"])
            .options
            .gitignore,
        Some(true)
    );
}

#[test]
fn exclude_respects_global_local_yaml_config_unions_with_cli_and_skips_on_no_config() {
    let root = tempfile::tempdir().unwrap();
    let test_dir = root.path();
    let project = test_dir.join("project");
    fs::create_dir_all(&project).unwrap();
    let multi = test_dir.join("multi-source");
    for name in ["alpha", "beta", "gamma", "legacy-one"] {
        write_file(
            &multi.join("skills").join(name).join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: Skill {name}\n---\n\n# {name}\n"),
        );
    }
    let fake_home = test_dir.join("fake-home");
    let global_config_dir = fake_home.join(format!(".config{MAIN_SEPARATOR}skills"));
    fs::create_dir_all(&global_config_dir).unwrap();
    let env = env_of(&[
        ("HOME", &s(&fake_home)),
        ("USERPROFILE", &s(&fake_home)),
        ("XDG_CONFIG_HOME", &s(&fake_home.join(".config"))),
    ]);

    // 1. Global config exclude applies when no local exclude is set.
    write_file(
        &global_config_dir.join("config.yaml"),
        "exclude:\n  - alpha\n",
    );
    let global_run = cli(
        &["add", &s(&multi), "--skill", "*", "-a", "universal", "-y"],
        Some(&project),
        Some(&env),
    );
    assert_eq!(global_run.exit_code, 0, "{}", global_run.stdout);
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gamma{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}legacy-one{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());

    // 2. Local config overrides global exclude; CLI --exclude unions with local exclude.
    let _ = fs::remove_dir_all(project.join(".agents"));
    let _ = fs::remove_file(project.join("skills-lock.json"));
    write_file(
        &project.join("skills.config.yaml"),
        "exclude:\n  - legacy-*\n",
    );
    let union_run = cli(
        &[
            "add",
            &s(&multi),
            "--skill",
            "*",
            "--exclude",
            "gamma",
            "-a",
            "universal",
            "-y",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(union_run.exit_code, 0, "{}", union_run.stdout);
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gamma"
        ))
        .exists());
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}legacy-one"
        ))
        .exists());

    // 3. --no-config skips config exclusions while still honoring CLI --exclude.
    let _ = fs::remove_dir_all(project.join(".agents"));
    let _ = fs::remove_file(project.join("skills-lock.json"));
    let no_config_run = cli(
        &[
            "add",
            &s(&multi),
            "--skill",
            "*",
            "--exclude",
            "gamma",
            "--no-config",
            "-a",
            "universal",
            "-y",
        ],
        Some(&project),
        Some(&env),
    );
    assert_eq!(no_config_run.exit_code, 0, "{}", no_config_run.stdout);
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
    assert!(!project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gamma"
        ))
        .exists());
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}legacy-one{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());
}
