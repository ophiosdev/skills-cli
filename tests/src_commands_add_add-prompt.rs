//!
//! upstream cases: 14 (6 `promptForAgents`, 2 project-prompt `it.each`,
//! Antigravity-in-global, remembered-Antigravity, detected preselection,
//! history-over-detected, global-unsupported preselection, and
//! `chooseTargetAgents` passing detection into the prompt).
//!
//! Deviations from upstream mock mechanics (not outcomes):
//! - upstream mocks `searchMultiselect` (returning exact selections and
//!   capturing its arguments), `getLastSelectedAgents` /
//!   `saveSelectedAgents`, and `detectInstalledAgents`. Those seams have
//!   no Rust equivalent in the stubs (`prompt_for_agents`,
//!   `select_agents_interactive(global)`, `choose_target_agents` are all
//!   unimplemented), so every case drives the real CLI with
//!   `run_cli_with_input` keystrokes: search query + space toggle +
//!   backspaces for the multiselect, Enter/Ctrl+N for clack selects.
//! - History is seeded by writing the global lock file the real
//!   `saveSelectedAgents` writes
//!   (`$XDG_STATE_HOME/skills/.skill-lock.json`, `lastSelectedAgents`),
//!   and read back after the run (same technique as
//!   `tests/sync-agent-memory.rs`). Detected agents are produced with
//!   real marker paths (`~/.claude`, `~/.codex`, `~/.aider-desk`,
//!   `~/.gemini/antigravity`, `promptscript.yaml`, an `eve` project).
//! - upstream asserts exact `initialSelected` / prompt-argument objects. The
//!   CLI equivalents assert (a) prompt text rendered in stdout, (b) the
//!   agents a bare Enter submits (install targets on disk), and (c) the
//!   saved `lastSelectedAgents`. Where upstream's truncated fixture choice
//!   list excluded codex, the CLI offers every agent, so defaults gain
//!   codex; where searchMultiselect returns locked universal agents
//!   along with the selection, saved history is asserted with
//!   contains/not-contains for the locked values.
//! - `chooseTargetAgents` only reaches `selectAgentsInteractive` when
//!   more than one agent is detected (a single detected agent is
//!   auto-selected), so interactive fixtures mark up >= 2 agents.

mod common;
use common::*;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

const SKILL: &str = "agent-prompt-skill";

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    source: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().join("home");
        let project = root.path().join("project");
        let source = root.path().join("source");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        make_skill(&source, SKILL, "Agent prompt regression");
        Self {
            _root: root,
            home,
            project,
            source,
        }
    }

    fn env(&self) -> std::collections::HashMap<String, String> {
        env_of(&[
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
            (
                "XDG_STATE_HOME",
                self.home
                    .join(format!(".local{MAIN_SEPARATOR}state"))
                    .to_str()
                    .unwrap(),
            ),
        ])
    }

    fn global_lock(&self) -> PathBuf {
        self.home.join(format!(
            ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
        ))
    }

    /// upstream `getLastSelectedAgents` mock value, seeded as the lock field the
    /// real `saveSelectedAgents` writes.
    fn seed_history(&self, agents: &[&str]) {
        write_file(
            &self.global_lock(),
            &serde_json::json!({
                "version": 3,
                "skills": {},
                "lastSelectedAgents": agents,
            })
            .to_string(),
        );
    }

    fn saved_agents(&self) -> Vec<String> {
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(self.global_lock()).unwrap()).unwrap();
        v["lastSelectedAgents"]
            .as_array()
            .expect("lastSelectedAgents array")
            .iter()
            .filter_map(|a| a.as_str().map(|s| s.to_string()))
            .collect()
    }

    fn mark_home(&self, rel: &str) {
        std::fs::create_dir_all(self.home.join(rel)).unwrap();
    }

    fn mark_claude_and_codex(&self) {
        self.mark_home(".claude");
        self.mark_home(".codex");
    }

    fn mark_promptscript(&self) {
        write_file(&self.project.join("promptscript.yaml"), "{}\n");
    }

    fn mark_eve_project(&self) {
        std::fs::create_dir_all(self.project.join("agent")).unwrap();
        write_file(
            &self.project.join("package.json"),
            r#"{"dependencies":{"eve":"1"}}"#,
        );
    }

    fn project_canonical_skill(&self) -> PathBuf {
        self.project
            .join(format!(".agents{MAIN_SEPARATOR}skills"))
            .join(SKILL)
    }

    fn global_canonical_skill(&self) -> PathBuf {
        self.home
            .join(format!(".agents{MAIN_SEPARATOR}skills"))
            .join(SKILL)
    }
}

fn gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err()
}

/// Search-multiselect keystrokes: type `query`, space to toggle the first
/// match, then backspace the query away.
fn toggle(query: &str) -> String {
    format!("{} {}", query, "\u{7f}".repeat(query.len()))
}

/// Toggle off each of the default preselections except opencode
/// (upstream P5 mock returns exactly ['opencode']).
fn pick_opencode_only() -> String {
    let mut input = String::new();
    input.push_str(&toggle("claude-code"));
    input.push_str(&toggle("codex"));
    input.push_str(&toggle("grok"));
    input
}

const AGENT_PROMPT: &str = "Which agents do you want to install to?";
const SCOPE_PROMPT: &str = "Installation scope";
/// Enter on the first scope option (Project), then confirm Proceed with y.
const PROJECT_AND_CONFIRM: &str = "\ry";
/// Enter to submit the agent prompt as preselected, then confirm.
const SUBMIT_AND_CONFIRM: &str = "\ry";

// ---------------------------------------------------------------------------
// promptForAgents (no detected agents -> all-agents prompt, no locked section)
// ---------------------------------------------------------------------------

#[test]
fn prompt_for_agents_uses_default_agents_when_no_history_exists() {
    // upstream: history undefined, choices [opencode, cursor, claude-code, grok]
    // -> initialSelected [claude-code, opencode, grok] (codex not offered).
    // CLI offers every agent, so the default set also includes codex: a
    // bare Enter submits exactly the DEFAULT_SELECTED_AGENTS set.
    let f = Fixture::new();

    let mut input = String::from("\r"); // submit defaults
    input.push_str(PROJECT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("Select agents to install skills to"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(SCOPE_PROMPT),
        "stdout={}",
        result.stdout
    );

    let saved = f.saved_agents();
    assert_eq!(saved.len(), 4, "saved={saved:?}");
    for agent in ["claude-code", "opencode", "codex", "grok"] {
        assert!(saved.contains(&agent.to_string()), "saved={saved:?}");
    }
    assert!(f.project_canonical_skill().join("SKILL.md").exists());
}

#[test]
fn prompt_for_agents_uses_last_selected_agents_when_history_exists() {
    // upstream: history ['cursor'] -> initialSelected ['cursor'].
    let f = Fixture::new();
    f.seed_history(&["cursor"]);

    let mut input = String::from("\r"); // submit preselected history as-is
    input.push_str(PROJECT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    // The preselected history is rendered in the prompt's selected summary.
    assert!(result.stdout.contains("Cursor"), "stdout={}", result.stdout);
    // Submitting untouched preselection saves exactly the history set,
    // proving the defaults were NOT used.
    assert_eq!(f.saved_agents(), vec!["cursor".to_string()]);
    assert!(f.project_canonical_skill().join("SKILL.md").exists());
}

#[test]
fn prompt_for_agents_filters_out_invalid_agents_from_history() {
    // upstream: history ['cursor', 'invalid-agent'] -> initialSelected ['cursor'].
    let f = Fixture::new();
    f.seed_history(&["cursor", "invalid-agent"]);

    let mut input = String::from("\r");
    input.push_str(PROJECT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(f.saved_agents(), vec!["cursor".to_string()]);
    assert!(
        !result.stdout.contains("invalid-agent"),
        "stdout={}",
        result.stdout
    );
    assert!(f.project_canonical_skill().join("SKILL.md").exists());
}

#[test]
fn prompt_for_agents_uses_default_agents_if_all_history_agents_are_invalid() {
    // upstream: history ['invalid-agent'] -> falls back to filtered defaults.
    let f = Fixture::new();
    f.seed_history(&["invalid-agent"]);

    let mut input = String::from("\r");
    input.push_str(PROJECT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    let saved = f.saved_agents();
    assert_eq!(saved.len(), 4, "saved={saved:?}");
    for agent in ["claude-code", "opencode", "codex", "grok"] {
        assert!(saved.contains(&agent.to_string()), "saved={saved:?}");
    }
    assert!(
        !saved.contains(&"invalid-agent".to_string()),
        "saved={saved:?}"
    );
    assert!(
        !result.stdout.contains("invalid-agent"),
        "stdout={}",
        result.stdout
    );
}

#[test]
fn prompt_for_agents_saves_selected_agents_if_not_cancelled() {
    // upstream: multiselect -> ['opencode']; saveSelectedAgents(['opencode']).
    let f = Fixture::new();

    let mut input = pick_opencode_only();
    input.push('\r'); // submit [opencode]
    input.push_str(PROJECT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(f.saved_agents(), vec!["opencode".to_string()]);
    assert!(f
        .project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .join("SKILL.md")
        .exists()); // opencode is universal: canonical .agents/skills (upstream asserts saved agents only)
    assert!(gone(
        &f.project
            .join(format!(".claude{MAIN_SEPARATOR}skills"))
            .join(SKILL)
    ));
    assert!(f.project_canonical_skill().join("SKILL.md").exists());
}

#[test]
fn prompt_for_agents_does_not_save_agents_if_cancelled() {
    // upstream: multiselect -> cancelSymbol; saveSelectedAgents not called.
    // CLI: Ctrl+C cancels the multiselect (`exitInstallationCancelled`):
    // non-TTY stdin exits 1 with SKILLS_PROMPT_REQUIRES_TTY, and the
    // seeded history is left untouched.
    let f = Fixture::new();
    f.seed_history(&["cursor"]);

    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy"],
        "\u{3}", // Ctrl+C
        Some(&f.project),
        Some(&f.env()),
    );

    let combined = format!("{}{}", result.stdout, result.stderr);
    assert_eq!(result.exit_code, 1, "combined={combined}");
    assert!(
        combined.contains("Installation cancelled"),
        "combined={combined}"
    );
    assert!(
        result.stderr.contains("SKILLS_PROMPT_REQUIRES_TTY"),
        "stderr={}",
        result.stderr
    );
    assert_eq!(f.saved_agents(), vec!["cursor".to_string()]);
    assert!(gone(&f.project_canonical_skill()));
}

// ---------------------------------------------------------------------------
// selectAgentsInteractive — project prompt unchanged ({}, {global:false})
// upstream asserts the exact prompt argument object: message, non-universal
// (minus eve) items with skillsDir hints, initialSelected [], locked
// Universal section with hiddenCount. CLI fixtures mark claude-code+codex
// detected so chooseTargetAgents reaches the interactive prompt; the
// detected fallback preselects claude-code (deviation from upstream's direct
// call with no installedAgents). Eve exclusion is probed by searching
// "eve" (renders "No matches found").
// ---------------------------------------------------------------------------

#[test]
fn select_agents_interactive_keeps_the_project_prompt_unchanged_with_default_options() {
    let f = Fixture::new();
    f.mark_claude_and_codex();

    let mut input = String::from("\r"); // scope prompt -> Project
    input.push_str("eve");
    input.push_str(&"\u{7f}".repeat(3));
    input.push_str(SUBMIT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains(SCOPE_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Universal (.agents/skills)"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("always included"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("No matches found"),
        "stdout={}",
        result.stdout
    );
    // First selectable item with its project skillsDir hint.
    assert!(
        result.stdout.contains("AiderDesk (.aider-desk/skills)"),
        "stdout={}",
        result.stdout
    );
    assert!(f.project_canonical_skill().join("SKILL.md").exists());
    assert!(f
        .project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .exists());
}

#[test]
fn select_agents_interactive_keeps_the_project_prompt_unchanged_with_global_false() {
    let f = Fixture::new();
    f.mark_claude_and_codex();

    let mut input = String::from("eve");
    input.push_str(&"\u{7f}".repeat(3));
    input.push_str(SUBMIT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy", "--project"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    // --project presets the scope: no Installation scope prompt.
    assert!(
        !result.stdout.contains(SCOPE_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Universal (.agents/skills)"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("always included"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("No matches found"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("AiderDesk (.aider-desk/skills)"),
        "stdout={}",
        result.stdout
    );
    assert!(f.project_canonical_skill().join("SKILL.md").exists());
    let saved = f.saved_agents();
    assert!(
        saved.contains(&"claude-code".to_string()),
        "saved={saved:?}"
    );
    assert!(!saved.contains(&"eve".to_string()), "saved={saved:?}");
}

// ---------------------------------------------------------------------------
// selectAgentsInteractive — global mode
// ---------------------------------------------------------------------------

#[test]
fn select_agents_interactive_offers_antigravity_as_a_selectable_agent_in_global_mode() {
    // upstream: items contain antigravity/antigravity-cli with globalSkillsDir
    // hints; locked items do not contain them; locked contains codex.
    // CLI: searching "antigravity" and toggling it on installs into its
    // global dir (~/.gemini/config/skills), proving it is selectable in
    // global mode (it is covered-by-canonical in project mode).
    let f = Fixture::new();
    f.mark_claude_and_codex();

    let mut input = toggle("antigravity");
    input.push_str(SUBMIT_AND_CONFIRM);
    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy", "--global"],
        &input,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains(SCOPE_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Universal (.agents/skills)"),
        "stdout={}",
        result.stdout
    );
    assert!(result.stdout.contains("Codex"), "stdout={}", result.stdout);
    assert!(
        result.stdout.contains(".gemini/config/skills"),
        "stdout={}",
        result.stdout
    );
    assert!(f
        .home
        .join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
        ))
        .join(SKILL)
        .exists());
    assert!(f.global_canonical_skill().join("SKILL.md").exists());
    let saved = f.saved_agents();
    assert!(
        saved.contains(&"antigravity".to_string()),
        "saved={saved:?}"
    );
}

#[test]
fn select_agents_interactive_prechecks_a_remembered_antigravity_selection_in_global_mode_only() {
    // upstream history ['antigravity', 'codex', 'claude-code']:
    // global -> initialSelected ['antigravity', 'claude-code'];
    // project -> initialSelected ['claude-code'].
    let global = Fixture::new();
    global.mark_claude_and_codex();
    global.seed_history(&["antigravity", "codex", "claude-code"]);
    let result = run_cli_with_input(
        &["add", global.source.to_str().unwrap(), "--copy", "--global"],
        SUBMIT_AND_CONFIRM,
        Some(&global.project),
        Some(&global.env()),
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    // Antigravity was preselected from history: submitting untouched
    // installs into its own global dir.
    assert!(global
        .home
        .join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
        ))
        .join(SKILL)
        .exists());
    assert!(global
        .home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .exists());
    let saved = global.saved_agents();
    assert!(
        saved.contains(&"antigravity".to_string()),
        "saved={saved:?}"
    );
    assert!(
        saved.contains(&"claude-code".to_string()),
        "saved={saved:?}"
    );

    let project = Fixture::new();
    project.mark_claude_and_codex();
    project.seed_history(&["antigravity", "codex", "claude-code"]);
    let result = run_cli_with_input(
        &[
            "add",
            project.source.to_str().unwrap(),
            "--copy",
            "--project",
        ],
        SUBMIT_AND_CONFIRM,
        Some(&project.project),
        Some(&project.env()),
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(project.project_canonical_skill().join("SKILL.md").exists());
    assert!(gone(
        &project
            .home
            .join(format!(
                ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
            ))
            .join(SKILL)
    ));
    let saved = project.saved_agents();
    assert!(
        saved.contains(&"claude-code".to_string()),
        "saved={saved:?}"
    );
    assert!(
        !saved.contains(&"antigravity".to_string()),
        "saved={saved:?}"
    );
}

#[test]
fn select_agents_interactive_preselects_detected_selectable_agents_when_no_prior_history_exists() {
    // upstream global: installed [claude-code, aider-desk, codex, antigravity]
    // -> initialSelected [claude-code, aider-desk, antigravity].
    let global = Fixture::new();
    global.mark_home(".claude");
    global.mark_home(".aider-desk");
    global.mark_home(".codex");
    global.mark_home(&format!(".gemini{MAIN_SEPARATOR}antigravity"));
    let result = run_cli_with_input(
        &["add", global.source.to_str().unwrap(), "--copy", "--global"],
        SUBMIT_AND_CONFIRM,
        Some(&global.project),
        Some(&global.env()),
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(global
        .home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .exists());
    assert!(global
        .home
        .join(format!(".aider-desk{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .exists());
    assert!(global
        .home
        .join(format!(
            ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
        ))
        .join(SKILL)
        .exists());
    assert!(global.global_canonical_skill().join("SKILL.md").exists());
    let saved = global.saved_agents();
    for agent in ["claude-code", "aider-desk", "antigravity"] {
        assert!(saved.contains(&agent.to_string()), "saved={saved:?}");
    }

    // upstream project: installed [claude-code, codex, antigravity]
    // -> initialSelected [claude-code] (codex/antigravity covered).
    let project = Fixture::new();
    project.mark_home(".claude");
    project.mark_home(".codex");
    project.mark_home(&format!(".gemini{MAIN_SEPARATOR}antigravity"));
    let result = run_cli_with_input(
        &[
            "add",
            project.source.to_str().unwrap(),
            "--copy",
            "--project",
        ],
        SUBMIT_AND_CONFIRM,
        Some(&project.project),
        Some(&project.env()),
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(project
        .project
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .exists());
    assert!(project.project_canonical_skill().join("SKILL.md").exists());
    assert!(gone(
        &project
            .home
            .join(format!(
                ".gemini{MAIN_SEPARATOR}config{MAIN_SEPARATOR}skills"
            ))
            .join(SKILL)
    ));
    let saved = project.saved_agents();
    assert!(
        saved.contains(&"claude-code".to_string()),
        "saved={saved:?}"
    );
    assert!(
        !saved.contains(&"antigravity".to_string()),
        "saved={saved:?}"
    );
}

#[test]
fn select_agents_interactive_keeps_prior_history_over_detected_agents_even_when_history_has_only_universal_agents(
) {
    // upstream: history ['cursor'], installed ['claude-code'], global
    // -> initialSelected [] (cursor is covered by the canonical dir, so
    // the filtered history is empty and the detected fallback is not used).
    let f = Fixture::new();
    f.mark_claude_and_codex();
    f.seed_history(&["cursor"]);

    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy", "--global"],
        SUBMIT_AND_CONFIRM,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    // Detected claude-code was NOT preselected: no claude global install.
    assert!(gone(
        &f.home
            .join(format!(".claude{MAIN_SEPARATOR}skills"))
            .join(SKILL)
    ));
    // Locked universal agents still install the canonical copy.
    assert!(f.global_canonical_skill().join("SKILL.md").exists());
    let saved = f.saved_agents();
    assert!(
        !saved.contains(&"claude-code".to_string()),
        "saved={saved:?}"
    );
    assert!(saved.contains(&"codex".to_string()), "saved={saved:?}");
}

#[test]
fn select_agents_interactive_does_not_preselect_global_unsupported_agents_in_global_mode() {
    // upstream: installed [claude-code, promptscript, eve], global
    // -> initialSelected ['claude-code'] (promptscript/eve have no
    // global skills dir and are not offered).
    let f = Fixture::new();
    f.mark_home(".claude");
    f.mark_promptscript();
    f.mark_eve_project();

    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy", "--global"],
        SUBMIT_AND_CONFIRM,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result
            .stdout
            .contains("Where should Eve skills be installed?"),
        "stdout={}",
        result.stdout
    );
    assert!(f
        .home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .exists());
    assert!(f.global_canonical_skill().join("SKILL.md").exists());
    assert!(gone(
        &f.project
            .join(format!("agent{MAIN_SEPARATOR}skills"))
            .join(SKILL)
    ));
    let saved = f.saved_agents();
    assert!(
        saved.contains(&"claude-code".to_string()),
        "saved={saved:?}"
    );
    assert!(
        !saved.contains(&"promptscript".to_string()),
        "saved={saved:?}"
    );
    assert!(!saved.contains(&"eve".to_string()), "saved={saved:?}");
}

#[test]
fn choose_target_agents_passes_detected_agents_to_the_interactive_prompt() {
    // upstream: detectInstalledAgents -> ['claude-code', 'codex', 'promptscript'],
    // chooseTargetAgents({global:true}) -> prompt initialSelected
    // ['claude-code'] (codex locked/covered, promptscript unsupported).
    let f = Fixture::new();
    f.mark_claude_and_codex();
    f.mark_promptscript();

    let result = run_cli_with_input(
        &["add", f.source.to_str().unwrap(), "--copy", "--global"],
        SUBMIT_AND_CONFIRM,
        Some(&f.project),
        Some(&f.env()),
    );

    assert_eq!(
        result.exit_code, 0,
        "stdout={}\nstderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains(AGENT_PROMPT),
        "stdout={}",
        result.stdout
    );
    // Global preset by flag: chooseTargetAgents asks no scope prompt.
    assert!(
        !result.stdout.contains(SCOPE_PROMPT),
        "stdout={}",
        result.stdout
    );
    // Detected claude-code preselected by the untouched submit;
    // promptscript (detected but global-unsupported) is not.
    assert!(f
        .home
        .join(format!(".claude{MAIN_SEPARATOR}skills"))
        .join(SKILL)
        .exists());
    assert!(f.global_canonical_skill().join("SKILL.md").exists());
    let saved = f.saved_agents();
    assert!(
        saved.contains(&"claude-code".to_string()),
        "saved={saved:?}"
    );
    assert!(
        !saved.contains(&"promptscript".to_string()),
        "saved={saved:?}"
    );
}
