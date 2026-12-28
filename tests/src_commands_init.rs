mod common;
use common::*;
use serde_json::json;
use skills::skills::frontmatter::parse_frontmatter;
use std::path::{Path, MAIN_SEPARATOR};

#[test]
fn init_creates_skill_with_expected_output_and_template() {
    let dir = tempfile::tempdir().unwrap();
    let result = run_cli_output(&["init", "my-test-skill"], Some(dir.path()));
    let output = strip_logo(&result);
    let expected_output = "Initialized skill: my-test-skill\n\nCreated:\n  my-test-skill/SKILL.md\n\nNext steps:\n  1. Edit my-test-skill/SKILL.md to define your skill instructions\n  2. Update the name and description in the frontmatter\n\nPublishing:\n  GitHub:  Push to a repo, then skills add <owner>/<repo>\n  URL:     Host the file, then skills add https://example.com/my-test-skill/SKILL.md\n\nBrowse existing skills for inspiration at https://skills.sh/\n";
    assert_eq!(output, format!("{expected_output}\n"));
    let content = std::fs::read_to_string(
        dir.path()
            .join(format!("my-test-skill{MAIN_SEPARATOR}SKILL.md")),
    )
    .unwrap();
    let expected_content = "\
---\n\
name: my-test-skill\n\
description: A brief description of what this skill does\n\
---\n\
\n\
# my-test-skill\n\
\n\
Instructions for the agent to follow when this skill is activated.\n\
\n\
## When to use\n\
\n\
Describe when this skill should be used.\n\
\n\
## Instructions\n\
\n\
1. First step\n\
2. Second step\n\
3. Additional steps as needed\n";
    assert_eq!(content, expected_content);
    assert_eq!(
        parse_frontmatter(&content).unwrap().data["name"],
        json!("my-test-skill")
    );
}

// Names become directory names; `:` and `"` are illegal in Windows paths.
#[cfg(unix)]
#[test]
fn init_preserves_each_special_name_as_frontmatter_string() {
    for name in [
        "demo: x",
        "my skill # best",
        "true",
        "123",
        "[demo]",
        "say \"hello\"",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let _ = run_cli_output(&["init", name], Some(dir.path()));
        let content = std::fs::read_to_string(dir.path().join(name).join("SKILL.md")).unwrap();
        assert_eq!(
            parse_frontmatter(&content).unwrap().data["name"],
            json!(name),
            "{name}"
        );
    }
}

#[test]
fn init_escapes_cwd_directory_name() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("my skill # best");
    std::fs::create_dir(&cwd).unwrap();
    let _ = run_cli_output(&["init"], Some(&cwd));
    let content = std::fs::read_to_string(cwd.join("SKILL.md")).unwrap();
    assert_eq!(
        parse_frontmatter(&content).unwrap().data["name"],
        json!("my skill # best")
    );
}

#[test]
fn init_allows_multiple_skills_in_same_directory() {
    let dir = tempfile::tempdir().unwrap();
    run_cli_output(&["init", "hydration-fix"], Some(dir.path()));
    run_cli_output(&["init", "waterfall-data-fetching"], Some(dir.path()));
    assert!(dir
        .path()
        .join(format!("hydration-fix{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    assert!(dir
        .path()
        .join(format!("waterfall-data-fetching{MAIN_SEPARATOR}SKILL.md"))
        .exists());
    assert_eq!(
        parse_frontmatter(
            &std::fs::read_to_string(
                dir.path()
                    .join(format!("hydration-fix{MAIN_SEPARATOR}SKILL.md"))
            )
            .unwrap()
        )
        .unwrap()
        .data["name"],
        json!("hydration-fix")
    );
}

#[test]
fn init_without_name_writes_skill_in_cwd_and_shows_hints() {
    let dir = tempfile::tempdir().unwrap();
    let output = strip_logo(&run_cli_output(&["init"], Some(dir.path())));
    for expected in [
        "Initialized skill:",
        "Created:\n  SKILL.md",
        "Publishing:",
        "GitHub:",
        "skills add <owner>/<repo>",
        "URL:",
        "skills add https://example.com/SKILL.md",
    ] {
        assert!(output.contains(expected), "missing {expected}:\n{output}");
    }
    assert!(dir.path().join("SKILL.md").exists());
}

#[test]
fn init_publishing_hints_include_named_skill_path() {
    let dir = tempfile::tempdir().unwrap();
    let output = strip_logo(&run_cli_output(&["init", "my-skill"], Some(dir.path())));
    assert!(output.contains("Publishing:"));
    assert!(output.contains("GitHub:  Push to a repo, then skills add <owner>/<repo>"));
    assert!(output
        .contains("URL:     Host the file, then skills add https://example.com/my-skill/SKILL.md"));
}

#[test]
fn init_uses_last_directory_as_name_but_keeps_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let rel = Path::new(".agents").join("skills").join("my-skill");
    let output = strip_logo(&run_cli_output(
        &["init", &rel.to_string_lossy()],
        Some(dir.path()),
    ));
    let content = std::fs::read_to_string(dir.path().join(&rel).join("SKILL.md")).unwrap();
    assert!(content.contains("name: my-skill\n"), "{content}");
    assert!(content.contains("# my-skill\n"), "{content}");
    assert!(
        output.contains("https://example.com/.agents/skills/my-skill/SKILL.md"),
        "{output}"
    );
}

#[test]
fn init_dot_uses_current_directory_name() {
    let dir = tempfile::tempdir().unwrap();
    let _ = run_cli_output(&["init", "."], Some(dir.path()));
    let content = std::fs::read_to_string(dir.path().join("SKILL.md")).unwrap();
    let expected = dir
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(
        content.contains(&format!("name: {expected}\n")),
        "{content}"
    );
}

#[test]
fn init_reports_existing_skill() {
    let dir = tempfile::tempdir().unwrap();
    run_cli_output(&["init", "existing-skill"], Some(dir.path()));
    let output = strip_logo(&run_cli_output(
        &["init", "existing-skill"],
        Some(dir.path()),
    ));
    assert_eq!(output, "Skill already exists at existing-skill/SKILL.md\n");
    // Second init must not clobber first file.
    let content = std::fs::read_to_string(
        dir.path()
            .join(format!("existing-skill{MAIN_SEPARATOR}SKILL.md")),
    )
    .unwrap();
    assert_eq!(
        parse_frontmatter(&content).unwrap().data["name"],
        json!("existing-skill")
    );
}

#[test]
fn init_resolves_absolute_paths_inside_and_outside_the_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    // The child process sees the real path of its working directory.
    let root = std::fs::canonicalize(dir.path()).unwrap();
    #[cfg(windows)]
    let root = std::path::PathBuf::from(root.to_str().unwrap().trim_start_matches(r"\\?\"));
    let cwd = root.join("project");
    std::fs::create_dir(&cwd).unwrap();

    let inside = cwd.join("my-skill");
    let output = run_cli_output(&["init", inside.to_str().unwrap()], Some(&cwd));
    let content = std::fs::read_to_string(inside.join("SKILL.md")).unwrap();
    assert!(content.contains("name: my-skill\n"));
    assert!(output.contains("Edit my-skill/SKILL.md"), "{output}");
    assert!(output.contains("https://example.com/my-skill/SKILL.md"));

    let outside = root.join("outside");
    let file = outside.join("SKILL.md");
    let output = run_cli_output(&["init", outside.to_str().unwrap()], Some(&cwd));
    let content = std::fs::read_to_string(&file).unwrap();
    assert!(content.contains("name: outside\n"));
    assert!(
        output.contains(&format!("Edit {}", file.display())),
        "{output}"
    );
    assert!(output.contains("https://example.com/outside/SKILL.md"));
    let again = run_cli_output(&["init", outside.to_str().unwrap()], Some(&cwd));
    assert!(again.contains(&format!("Skill already exists at {}", file.display())));
}

#[cfg(unix)]
#[test]
fn init_rejects_root_paths_without_a_skill_name() {
    let dir = tempfile::tempdir().unwrap();
    for (args, cwd) in [
        (vec!["init", "/"], dir.path()),
        (vec!["init"], Path::new("/")),
    ] {
        let result = run_cli(&args, Some(cwd), None, None, None);
        assert_eq!(result.exit_code, 1, "{args:?}");
        assert!(
            result.stderr.contains("SKILLS_INVALID_OPTION_VALUE"),
            "{args:?}: {}",
            result.stderr
        );
    }
}
