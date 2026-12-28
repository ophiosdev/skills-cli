//! Install summary, install results and security note of `add`, checked
//! against upstream's `cli-preview/__snapshots__/add__*.txt` (#3262).

mod common;

use common::{run_cli, strip_ansi, write_file};
use skills::commands::add::output::{
    build_install_result_lines, build_install_summary, format_confirm_proceed_message,
    CategoryConflict, InstallPlan, InstallResultRow, SummaryItem,
};
use skills::security::audit::{build_security_lines, AuditResponse};
use skills::skills::targets::InstallTarget;
use skills::types::{AgentType, InstallMode};
use std::collections::HashMap;
use std::path::{Path, MAIN_SEPARATOR_STR};

fn item(name: &str, plugin: Option<&str>) -> SummaryItem {
    SummaryItem {
        name: name.to_string(),
        plugin_name: plugin.map(str::to_string),
        extra: Vec::new(),
    }
}

/// Upstream's snapshots use `/`; paths are printed with the native separator.
fn native(path: &str) -> String {
    path.replace('/', MAIN_SEPARATOR_STR)
}

/// `expected` below the shared `.agents/skills` folder line.
fn in_agents_dir(expected: &str) -> String {
    format!("{}\n{expected}", native(".agents/skills"))
}

fn agent(id: &str) -> AgentType {
    AgentType::from_str_id(id).unwrap_or_else(|| panic!("unknown agent {id}"))
}

fn summary(items: &[SummaryItem], agents: &[&str], mode: InstallMode, cwd: &Path) -> String {
    let targets: Vec<InstallTarget> = agents
        .iter()
        .map(|id| InstallTarget {
            agent: agent(id),
            subagent: None,
        })
        .collect();
    let (_, lines) = build_install_summary(items, &targets, mode, false, cwd, true);
    strip_ansi(&lines.join("\n"))
}

const MANY_AGENTS: &[&str] = &[
    "codex",
    "cursor",
    "opencode",
    "gemini-cli",
    "github-copilot",
    "amp",
    "kilo",
    "claude-code",
    "continue",
    "junie",
    "kiro-cli",
    "augment",
    "trae",
];

#[test]
fn summary_shows_each_folder_and_the_shared_agents_once() {
    let cwd = tempfile::tempdir().unwrap();
    let web = Some("vercel-web");
    assert_eq!(
        summary(
            &[
                item("vercel-react-best-practices", web),
                item("web-design-guidelines", web),
                item("release-notes", None),
            ],
            &["codex", "cursor", "claude-code", "windsurf"],
            InstallMode::Symlink,
            cwd.path(),
        ),
        in_agents_dir(
            "  vercel-react-best-practices  Vercel Web
  web-design-guidelines        Vercel Web
  release-notes

universal: Codex, Cursor, Windsurf
symlink: Claude Code"
        )
    );
    assert_eq!(
        summary(
            &[item("vercel-react-best-practices", None)],
            &["codex"],
            InstallMode::Copy,
            cwd.path(),
        ),
        in_agents_dir("  vercel-react-best-practices\n\nuniversal: Codex")
    );
    assert!(summary(
        &[item("one", None), item("two", None)],
        MANY_AGENTS,
        InstallMode::Symlink,
        cwd.path(),
    )
    .ends_with(
        "universal (10): Codex, Cursor, OpenCode +7 more\nsymlink: Claude Code, Continue, Trae"
    ));
}

/// The plan reads the real working directory, so this case needs a process.
#[test]
fn summary_lists_overwrites_and_category_conflicts_per_skill() {
    let project = tempfile::tempdir().unwrap();
    let skill = |name: &str| format!("---\nname: {name}\ndescription: {name}\n---\n");
    let root = project.path();
    let react = "vercel-react-best-practices";
    for (dir, name) in [
        (format!("source/skills/{react}"), react),
        ("source/skills/frontend".to_string(), "frontend"),
        (format!(".agents/skills/{react}"), react),
        (format!(".claude/skills/{react}"), react),
        (".claude/skills/frontend/react-perf".into(), "react-perf"),
        (
            ".claude/skills/frontend/tailwind-audit".into(),
            "tailwind-audit",
        ),
    ] {
        write_file(&root.join(dir).join("SKILL.md"), &skill(name));
    }
    let result = run_cli(
        &[
            "add",
            "./source",
            "-y",
            "--symlink",
            "-a",
            "codex",
            "claude-code",
            "windsurf",
            "--skill",
            react,
            "frontend",
        ],
        Some(root),
        None,
        None,
        None,
    );
    let stdout = strip_ansi(&result.stdout);
    for block in [
        "\
│      vercel-react-best-practices
│        universal: Codex, Windsurf
│        symlink: Claude Code
│        overwrites: Codex, Claude Code, Windsurf
",
        "\
│      frontend
│        universal: Codex, Windsurf
│        conflicts with category: Claude Code (frontend/ contains react-perf, tailwind-audit)
",
    ] {
        assert!(stdout.contains(block), "missing:\n{block}\nin:\n{stdout}");
    }
    assert!(
        stdout.contains(&format!(
            "│\n◇  Installation Summary\n│    {}\n",
            native(".agents/skills")
        )),
        "{stdout}"
    );
    assert!(
        stdout
            .contains("└  Done! Review skills before use; they run with full agent permissions.\n"),
        "{stdout}"
    );
}

fn row(cwd: &Path, skill: &str, agent: &str) -> InstallResultRow {
    let canonical = cwd.join(".agents").join("skills").join(skill);
    let canonical = canonical.to_string_lossy().into_owned();
    InstallResultRow {
        skill: skill.to_string(),
        agent: agent.to_string(),
        path: canonical.clone(),
        canonical_path: Some(canonical),
        success: true,
        mode: "symlink".to_string(),
        ..Default::default()
    }
}

#[test]
fn results_list_agents_per_skill_unless_every_skill_shares_them() {
    let cwd = Path::new("/project");
    let react = "vercel-react-best-practices";
    let design = "web-design-guidelines";
    let mixed = [
        row(cwd, react, "Codex"),
        row(cwd, react, "Claude Code"),
        InstallResultRow {
            symlink_failed: true,
            ..row(cwd, react, "Trae")
        },
        InstallResultRow {
            skipped: true,
            skip_reason: Some("missing-agent-project-directory".to_string()),
            ..row(cwd, react, "Continue")
        },
        row(cwd, design, "Codex"),
        InstallResultRow {
            success: false,
            canonical_path: None,
            error: Some("EACCES".to_string()),
            ..row(cwd, design, "Kilo Code")
        },
    ];
    let agents = ["codex", "claude-code", "trae", "continue", "kilo"].map(agent);
    let lines = build_install_result_lines(&mixed, &agents, false, cwd);
    assert_eq!(
        strip_ansi(&lines.join("\n")),
        in_agents_dir(
            "  ✓ vercel-react-best-practices
    universal: Codex, Kilo Code
    symlinked: Claude Code
    copied: Trae
    skipped: Continue (project directory not found)

  ✓ web-design-guidelines
    universal: Codex"
        )
    );

    let shared: Vec<InstallResultRow> = ["one", "two"]
        .iter()
        .flat_map(|skill| {
            ["Codex", "Claude Code", "Continue", "Trae"].map(|agent| row(cwd, skill, agent))
        })
        .collect();
    let agents: Vec<AgentType> = MANY_AGENTS.iter().map(|id| agent(id)).collect();
    let lines = build_install_result_lines(&shared, &agents, false, cwd);
    assert_eq!(
        strip_ansi(&lines.join("\n")),
        in_agents_dir(
            "  ✓ one
  ✓ two

universal (10): Codex, Cursor, OpenCode +7 more
symlinked: Claude Code, Continue, Trae"
        )
    );
}

#[test]
fn copied_results_show_at_most_four_paths() {
    let cwd = Path::new("/project");
    let rows: Vec<InstallResultRow> = ["a", "b", "c", "d", "e"]
        .iter()
        .map(|dir| InstallResultRow {
            path: format!("/project/.{dir}/skills/one"),
            canonical_path: None,
            mode: "copy".to_string(),
            ..row(cwd, "one", dir)
        })
        .collect();
    let render = |rows: &[InstallResultRow]| {
        strip_ansi(&build_install_result_lines(rows, &[], false, cwd).join("\n"))
    };
    assert_eq!(
        render(&rows),
        format!(
            "✓ one (copied)\n  → ./{}\n  → ./{}\n  → ./{}\n  … +2 more paths",
            native(".a/skills/one"),
            native(".b/skills/one"),
            native(".c/skills/one"),
        )
    );
    assert!(render(&rows[..4]).ends_with(&format!("  → ./{}", native(".d/skills/one"))));
}

#[test]
fn confirm_message_names_overwrites_and_flagged_findings() {
    let mut plan = InstallPlan::default();
    assert_eq!(
        format_confirm_proceed_message(&plan, false),
        "Proceed with installation?"
    );
    let overwrites = || HashMap::from([("codex".to_string(), true)]);
    plan.overwrite_status.insert("one".into(), overwrites());
    plan.overwrite_status.insert("blocked".into(), overwrites());
    // A conflicting target is skipped, so nothing there is overwritten.
    plan.category_conflicts.insert(
        "blocked".into(),
        HashMap::from([("codex".to_string(), CategoryConflict::default())]),
    );
    assert_eq!(
        format_confirm_proceed_message(&plan, false),
        "Proceed with installation? (1 existing skill will be overwritten)"
    );
    assert_eq!(
        format_confirm_proceed_message(&plan, true),
        "Security findings flagged above. Proceed with installation anyway?"
    );
}

#[test]
fn security_note_groups_findings_by_skill_with_one_review_link() {
    let data: HashMap<&str, serde_json::Value> = HashMap::from([
        (
            "vercel-react-best-practices",
            serde_json::json!({
                "ath": { "risk": "safe" }, "socket": { "risk": "safe", "alerts": 0 }, "snyk": { "risk": "safe" }
            }),
        ),
        (
            "ci-deploy-helper",
            serde_json::json!({
                "ath": { "risk": "low" },
                "socket": {
                    "risk": "medium", "alerts": 1, "status": "warn", "riskLevel": "medium",
                    "summary": "Invokes a shell script that reads environment tokens during deployment.",
                    "categories": ["shell_execution", "env_access"]
                },
                "snyk": {
                    "risk": "medium", "status": "warn", "riskLevel": "medium",
                    "summary": "Downloads a remote binary without pinning a SHA-256 checksum.",
                    "categories": ["unpinned_download"]
                }
            }),
        ),
    ]);
    let data = AuditResponse {
        skills: data
            .into_iter()
            .map(|(slug, value)| (slug.to_string(), serde_json::from_value(value).unwrap()))
            .collect(),
    };
    let names = |slugs: &[&str]| -> Vec<(String, String)> {
        slugs
            .iter()
            .map(|slug| (slug.to_string(), slug.to_string()))
            .collect()
    };
    let render = |slugs: &[&str]| {
        strip_ansi(
            &build_security_lines(Some(&data), &names(slugs), "acme/agent-skills").join("\n"),
        )
    };
    assert_eq!(
        render(&["vercel-react-best-practices", "ci-deploy-helper"]),
        "                             Gen        Socket      Snyk
vercel-react-best-practices  Safe       0 alerts    Safe
ci-deploy-helper             Low        1 alert     Medium

Review before installing:

ci-deploy-helper
  Socket · Medium · shell execution, env access
    Invokes a shell script that reads environment tokens during deployment.
  Snyk · Medium · unpinned download
    Downloads a remote binary without pinning a SHA-256 checksum.
  https://skills.sh/acme/agent-skills/ci-deploy-helper"
    );
    assert!(render(&["vercel-react-best-practices"])
        .ends_with("\n\nDetails: https://skills.sh/acme/agent-skills"));
}
