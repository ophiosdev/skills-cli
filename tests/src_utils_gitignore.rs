mod common;
use common::*;
use skills::utils::gitignore::{
    add_paths_to_gitignore, find_git_root, find_managed_block, parse_gitignore_rules,
    strip_managed_block, update_managed_block, AddPathsToGitignoreOptions, SyncedSkillPath,
    UserGitignoreChecker,
};
use std::path::MAIN_SEPARATOR;
use std::process::Command;

#[test]
fn returns_none_outside_git_repository() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(find_git_root(dir.path()), None);
}
#[test]
fn finds_git_directory_in_cwd_or_ancestor() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let nested = dir.path().join(format!("packages{MAIN_SEPARATOR}web"));
    std::fs::create_dir_all(&nested).unwrap();
    assert_eq!(find_git_root(&nested), Some(dir.path().to_path_buf()));
}
#[test]
fn finds_git_file_for_worktree_or_submodule() {
    let dir = tempfile::tempdir().unwrap();
    write_file(&dir.path().join(".git"), "gitdir: /some/worktree/gitdir\n");
    assert_eq!(find_git_root(dir.path()), Some(dir.path().to_path_buf()));
}
#[test]
fn returns_none_when_markers_absent() {
    let lines = vec!["node_modules".into(), "dist".into()];
    assert_eq!(find_managed_block(&lines), None);
}
#[test]
fn returns_malformed_when_start_marker_has_no_end_marker() {
    let lines = vec![
        "node_modules".into(),
        "# skills:start".into(),
        "/.agents/skills/a".into(),
    ];
    assert_eq!(find_managed_block(&lines), None);
}
#[test]
fn extracts_entries_and_strips_only_managed_section() {
    let content="node_modules\n\n# skills:start\n/.agents/skills/a\n# comment inside block\n/.claude/skills/a\n# skills:end\n\n.env\n".to_string();
    let block =
        find_managed_block(&content.lines().map(str::to_owned).collect::<Vec<_>>()).unwrap();
    assert_eq!(block.start_line, 2);
    assert_eq!(block.end_line, 6);
    assert_eq!(block.entries, ["/.agents/skills/a", "/.claude/skills/a"]);
    assert_eq!(strip_managed_block(&content), "node_modules\n\n\n.env");
}
#[test]
fn returns_none_for_missing_file_with_no_entries() {
    assert_eq!(update_managed_block(None, &[]), None);
}
#[test]
fn creates_sorted_deduplicated_block_for_new_file() {
    let got = update_managed_block(
        None,
        &[
            "/.claude/skills/z".into(),
            "/.agents/skills/a".into(),
            "/.claude/skills/z".into(),
        ],
    );
    assert_eq!(
        got,
        Some("# skills:start\n/.agents/skills/a\n/.claude/skills/z\n# skills:end\n".to_string())
    );
}
#[test]
fn appends_block_separated_by_blank_line() {
    let got = update_managed_block(Some("node_modules\ndist\n"), &["/.agents/skills/a".into()]);
    assert_eq!(
        got,
        Some("node_modules\ndist\n\n# skills:start\n/.agents/skills/a\n# skills:end\n".to_string())
    );
}
#[test]
fn handles_trailing_newline_and_blank_lines() {
    for s in ["node_modules", "node_modules\n\n\n"] {
        assert_eq!(
            update_managed_block(Some(s), &["/.agents/skills/a".into()]),
            Some("node_modules\n\n# skills:start\n/.agents/skills/a\n# skills:end\n".to_string()),
            "existing={s:?}"
        );
    }
}
#[test]
fn replaces_existing_block_without_disturbing_surrounding_lines() {
    let s = "node_modules\n\n# skills:start\n/.agents/skills/old\n# skills:end\n\n.env\n";
    let got = update_managed_block(Some(s), &["/.agents/skills/new".into()]);
    assert_eq!(
        got,
        Some(
            "node_modules\n\n# skills:start\n/.agents/skills/new\n# skills:end\n\n.env\n"
                .to_string()
        )
    );
}
#[test]
fn removes_block_cleanly_when_entries_become_empty() {
    assert_eq!(
        update_managed_block(
            Some("node_modules\n\n# skills:start\n/.agents/skills/a\n# skills:end\n"),
            &[]
        ),
        Some("node_modules\n".to_string())
    );
    assert_eq!(
        update_managed_block(
            Some("node_modules\n\n# skills:start\n/.agents/skills/a\n# skills:end\n\n.env\n"),
            &[]
        ),
        Some("node_modules\n\n.env\n".to_string())
    );
    assert_eq!(
        update_managed_block(
            Some("# skills:start\n/.agents/skills/a\n# skills:end\n\n.env\n"),
            &[]
        ),
        Some(".env\n".to_string())
    );
    assert_eq!(
        update_managed_block(
            Some("# skills:start\n/.agents/skills/a\n# skills:end\n"),
            &[]
        ),
        Some(String::new())
    );
}
#[test]
fn preserves_crlf_line_endings() {
    let got = update_managed_block(
        Some("node_modules\r\ndist\r\n"),
        &["/.agents/skills/a".into()],
    );
    assert_eq!(
        got,
        Some(
            "node_modules\r\ndist\r\n\r\n# skills:start\r\n/.agents/skills/a\r\n# skills:end\r\n"
                .to_string()
        )
    );
}
#[test]
fn returns_none_when_markers_malformed() {
    let s = "node_modules\n# skills:start\n/.agents/skills/a\n";
    assert_eq!(
        update_managed_block(Some(s), &["/.agents/skills/b".into()]),
        None
    );
}
#[test]
fn matches_user_gitignore_patterns() {
    let dir = tempfile::tempdir().unwrap();
    for (content, rel_path, is_dir, expected) in [
        (".agents/", ".agents/skills/foo", false, true),
        (".agents", ".agents/skills/foo", false, true),
        ("/.agents/", ".agents/skills/foo", false, true),
        ("/.agents", ".agents/skills/foo", false, true),
        (".agents/skills/", ".agents/skills/foo", false, true),
        (".agents/skills", ".agents/skills/foo", false, true),
        ("/.agents/skills/", ".agents/skills/foo", false, true),
        ("/.agents/skills", ".agents/skills/foo", false, true),
        (".agents/skills/*", ".agents/skills/foo", false, true),
        (".agents/skills/**", ".agents/skills/foo", false, true),
        ("**/.agents/skills/", ".agents/skills/foo", false, true),
        ("**/skills/", ".agents/skills/foo", false, true),
        ("skills/", ".agents/skills/foo", false, true),
        ("/skills/", ".agents/skills/foo", false, false),
        ("/skills/", "skills/foo", false, true),
        (
            ".agents/skills/*\n!.agents/skills/custom",
            ".agents/skills/foo",
            false,
            true,
        ),
        (
            ".agents/skills/*\n!.agents/skills/foo",
            ".agents/skills/foo",
            false,
            true,
        ),
        (
            ".agents/\n!.agents/skills/",
            ".agents/skills/foo",
            false,
            true,
        ),
        (
            ".agents/*\n!.agents/skills/",
            ".agents/skills/foo",
            false,
            false,
        ),
        (
            "*\n!.agents/\n!.agents/skills/\n!.agents/skills/**",
            ".agents/skills/foo",
            false,
            false,
        ),
        (
            "*\n!.agents/\n!.agents/skills/",
            ".agents/skills/foo",
            false,
            true,
        ),
        ("/.agents/skills/foo", ".agents/skills/foo", false, true),
        (".agents/skills/foo", ".agents/skills/foo", false, true),
        ("/.agents/skills/foo/", ".agents/skills/foo", false, false),
        ("/.agents/skills/foo/", ".agents/skills/foo", true, true),
        (".agents/skills/*/", ".agents/skills/foo", false, false),
        (".agents/skills/*/", ".agents/skills/foo", true, true),
        (
            "# .agents/skills/\nnode_modules\ndist\n",
            ".agents/skills/foo",
            false,
            false,
        ),
        (".agents/skills/???", ".agents/skills/foo", false, true),
        (".agents/skills/[a-z]*", ".agents/skills/foo", false, true),
        (".agents/skills/[!f]*", ".agents/skills/foo", false, false),
    ] {
        let checker = UserGitignoreChecker::new(dir.path(), Some(dir.path()), Some(content));
        assert_eq!(
            checker.is_covered_by_user_rules(rel_path, is_dir),
            expected,
            "content={content:?} rel_path={rel_path} is_dir={is_dir}"
        );
    }
}

#[test]
fn reads_bracket_expressions_like_git() {
    let dir = tempfile::tempdir().unwrap();
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(init.success());

    let cases = [
        ("[]s]kip", "]kip", true),
        ("[!]]kip", "skip", true),
        ("[!]]kip", "]kip", false),
        ("[[:alpha:]]kip", "skip", true),
        ("[![:upper:][:digit:]]kip", "skip", true),
        ("[[:digit:]_]kip", "skip", false),
        ("[[:nope:]s]kip", "skip", false),
        (r"[\d]kip", "dkip", true),
        (r"[\d]kip", "1kip", false),
        (r"[\w]kip", "skip", false),
        ("[s-a]kip", "skip", true),
        ("[s-a]kip", "bkip", false),
        ("[[:alpha:]", "[a", false),
        ("foo[bar", "foo[bar", false),
    ];

    for (rule, name, ignored) in cases {
        write_file(&dir.path().join(".gitignore"), &format!("{rule}\n"));
        let git = Command::new("git")
            .args([
                "-c",
                "core.ignorecase=false",
                "check-ignore",
                "-q",
                "--no-index",
                name,
            ])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert_eq!(
            git.status.code(),
            Some(if ignored { 0 } else { 1 }),
            "{rule:?} {name:?}"
        );

        let checker =
            UserGitignoreChecker::new(dir.path(), Some(dir.path()), Some(&format!("{rule}\n")));
        assert_eq!(
            checker.is_path_ignored(name, false),
            ignored,
            "{rule:?} {name:?}"
        );
    }
}

#[test]
fn bracket_validation_scans_long_patterns_once() {
    use std::time::Instant;

    let start = Instant::now();
    let malformed = "[[:".repeat(8_000);
    let malformed_named = "[[:a:]".repeat(4_000);
    let valid = format!("{}x]", "[[:".repeat(8_000));
    assert!(parse_gitignore_rules(&malformed).is_empty());
    assert!(parse_gitignore_rules(&malformed_named).is_empty());
    assert_eq!(parse_gitignore_rules(&valid).len(), 1);
    assert!(start.elapsed().as_secs() < 2);
}

#[test]
fn ignores_entries_inside_managed_block() {
    let dir = tempfile::tempdir().unwrap();
    let content = "node_modules\n\n# skills:start\n/.agents/skills/foo\n# skills:end\n";
    let checker = UserGitignoreChecker::new(dir.path(), Some(dir.path()), Some(content));
    assert!(!checker.is_covered_by_user_rules(".agents/skills/foo", false));
}
#[test]
fn detects_nested_gitignore_files_inside_target_folders() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(format!(".agents{MAIN_SEPARATOR}skills"))).unwrap();
    write_file(
        &dir.path().join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.gitignore"
        )),
        "*\n",
    );
    let checker = UserGitignoreChecker::new(dir.path(), Some(dir.path()), Some("node_modules\n"));
    assert!(checker.is_covered_by_user_rules(".agents/skills/foo", false));
    assert!(!checker.is_covered_by_user_rules(".claude/skills/foo", false));
}
#[test]
fn respects_ancestor_gitignore_in_monorepo_subdirectories() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let sub_dir = dir.path().join(format!("packages{MAIN_SEPARATOR}web"));
    std::fs::create_dir_all(&sub_dir).unwrap();
    write_file(
        &dir.path().join(".gitignore"),
        ".agents/skills/\n.claude/\n",
    );
    let checker = UserGitignoreChecker::new(&sub_dir, Some(dir.path()), Some("dist\n"));
    assert!(!checker.is_covered_by_user_rules(".agents/skills/foo", false));
    assert!(checker.is_covered_by_user_rules(".claude/skills/foo", false));
}
#[test]
fn matches_real_git_status_behavior_for_symlinks_and_directories() {
    let dir = tempfile::tempdir().unwrap();
    write_file(
        &dir.path()
            .join(format!("node_modules{MAIN_SEPARATOR}pkg{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}sym-skill{MAIN_SEPARATOR}SKILL.md")),
        "hi",
    );
    std::fs::create_dir_all(dir.path().join(format!(".agents{MAIN_SEPARATOR}skills"))).unwrap();
    let sym_link = dir.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}sym-skill"
    ));
    #[cfg(unix)]
    std::os::unix::fs::symlink(format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}node_modules{MAIN_SEPARATOR}pkg{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}sym-skill"), &sym_link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(
        dir.path().join(format!(
            "node_modules{MAIN_SEPARATOR}pkg{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}sym-skill"
        )),
        &sym_link,
    )
    .unwrap();
    write_file(
        &dir.path().join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}copy-skill{MAIN_SEPARATOR}SKILL.md"
        )),
        "hi",
    );

    let mut cases: Vec<(&str, &str, bool, bool)> = vec![
        (".agents/", ".agents/skills/sym-skill", false, true),
        (".agents/skills/", ".agents/skills/sym-skill", false, true),
        (
            "/.agents/skills/sym-skill",
            ".agents/skills/sym-skill",
            false,
            true,
        ),
        (".agents/skills/*", ".agents/skills/sym-skill", false, true),
        (
            "/.claude/skills/copy-skill/",
            ".claude/skills/copy-skill",
            true,
            true,
        ),
        (
            "/.claude/skills/copy-skill",
            ".claude/skills/copy-skill",
            true,
            true,
        ),
        (".claude/skills/*", ".claude/skills/copy-skill", true, true),
        (".claude/skills/*/", ".claude/skills/copy-skill", true, true),
        (
            ".agents/*\n!.agents/skills/",
            ".agents/skills/sym-skill",
            false,
            false,
        ),
        (
            "*\n!.agents/\n!.agents/skills/\n!.agents/skills/**",
            ".agents/skills/sym-skill",
            false,
            false,
        ),
    ];
    // On Windows, junctions behave like directories in git rather than POSIX symlinks.
    if !cfg!(windows) {
        cases.push((
            "/.agents/skills/sym-skill/",
            ".agents/skills/sym-skill",
            false,
            false,
        ));
        cases.push((
            ".agents/skills/*/",
            ".agents/skills/sym-skill",
            false,
            false,
        ));
    }
    for (rule, rel_path, is_dir, expected) in cases {
        let content = format!("node_modules/\n{rule}\n");
        let checker = UserGitignoreChecker::new(dir.path(), Some(dir.path()), Some(&content));
        assert_eq!(
            checker.is_path_ignored(rel_path, is_dir),
            expected,
            "rule={rule:?} rel_path={rel_path} is_dir={is_dir}"
        );
    }
}
#[test]
fn preserves_teammate_entries_for_active_skills_and_removes_pruned_skills() {
    let existing = "node_modules\n\n# skills:start\n/.agents/skills/active-skill\n/.claude/skills/active-skill\n/.agents/skills/pruned-skill\n/.claude/skills/pruned-skill\n# skills:end\n";
    assert_eq!(
        update_managed_block(
            Some(existing),
            &[
                "/.agents/skills/active-skill".into(),
                "/.claude/skills/active-skill".into(),
                "/.windsurf/skills/active-skill".into(),
            ],
        ),
        Some(
            "node_modules\n\n# skills:start\n/.agents/skills/active-skill\n/.claude/skills/active-skill\n/.windsurf/skills/active-skill\n# skills:end\n"
                .to_string()
        )
    );
}
#[test]
fn preserves_entries_added_outside_sync() {
    let existing = "node_modules\n\n# skills:start\n/.agents/skills/added-skill\n/.claude/skills/added-skill\n/.agents/skills/pruned-skill\n# skills:end\n";
    assert_eq!(
        update_managed_block(
            Some(existing),
            &[
                "/.agents/skills/added-skill".into(),
                "/.agents/skills/synced-skill".into(),
                "/.claude/skills/added-skill".into(),
            ],
        ),
        Some(
            "node_modules\n\n# skills:start\n/.agents/skills/added-skill\n/.agents/skills/synced-skill\n/.claude/skills/added-skill\n# skills:end\n"
                .to_string()
        )
    );
}
#[test]
fn preserves_unlocked_non_sync_paths() {
    let existing = "node_modules\n\n# skills:start\n/.windsurf/skills/secret\n/agent/subagents/priv/skills/secret\n# skills:end\n";
    assert_eq!(
        update_managed_block(
            Some(existing),
            &[
                "/.agents/skills/secret".into(),
                "/.windsurf/skills/secret".into(),
                "/agent/subagents/priv/skills/secret".into(),
            ],
        ),
        Some(
            "node_modules\n\n# skills:start\n/.agents/skills/secret\n/.windsurf/skills/secret\n/agent/subagents/priv/skills/secret\n# skills:end\n"
                .to_string()
        )
    );
}
#[test]
fn creates_merges_and_skips_ignored_paths() {
    let dir = tempfile::tempdir().unwrap();
    let synced = |rel_path: &str, is_dir: bool| SyncedSkillPath {
        rel_path: rel_path.into(),
        is_dir,
    };
    let first = add_paths_to_gitignore(&AddPathsToGitignoreOptions {
        cwd: dir.path().to_path_buf(),
        paths: vec![
            synced(".agents/skills/alpha", true),
            synced(".claude/skills/alpha", false),
        ],
    })
    .unwrap();
    assert_eq!(first.status, "created");
    assert_eq!(
        first.added,
        vec![
            "/.agents/skills/alpha".to_string(),
            "/.claude/skills/alpha".to_string()
        ]
    );
    assert_eq!(first.removed, Vec::<String>::new());

    let second = add_paths_to_gitignore(&AddPathsToGitignoreOptions {
        cwd: dir.path().to_path_buf(),
        paths: vec![synced(".agents/skills/beta", true)],
    })
    .unwrap();
    assert_eq!(second.status, "updated");
    assert_eq!(second.added, vec!["/.agents/skills/beta".to_string()]);
    assert_eq!(second.removed, Vec::<String>::new());
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        "# skills:start\n/.agents/skills/alpha\n/.agents/skills/beta\n/.claude/skills/alpha\n# skills:end\n"
    );

    write_file(
        &dir.path().join(".gitignore"),
        ".agents/skills/\n.claude/\n",
    );
    let covered = add_paths_to_gitignore(&AddPathsToGitignoreOptions {
        cwd: dir.path().to_path_buf(),
        paths: vec![
            synced(".agents/skills/gamma", true),
            synced(".claude/skills/gamma", false),
        ],
    })
    .unwrap();
    assert_eq!(covered.status, "unchanged");
    assert_eq!(covered.added, Vec::<String>::new());
    assert_eq!(covered.removed, Vec::<String>::new());
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
        ".agents/skills/\n.claude/\n"
    );
}

#[cfg(unix)]
#[test]
fn refuses_to_read_or_write_through_symlinked_or_non_regular_gitignore() {
    let d = tempfile::tempdir().unwrap();
    let project = d.path().join("project");
    let external = d.path().join("external");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    let external_file = external.join("gitconfig");
    let original = "[user]\n\tname = keep\n";
    write_file(&external_file, original);
    let gitignore = project.join(".gitignore");
    std::os::unix::fs::symlink(&external_file, &gitignore).unwrap();

    let paths = vec![SyncedSkillPath {
        rel_path: ".agents/skills/added-skill".to_string(),
        is_dir: false,
    }];
    let res = add_paths_to_gitignore(&AddPathsToGitignoreOptions {
        cwd: project.clone(),
        paths: paths.clone(),
    })
    .unwrap();
    assert_eq!(res.status, "unsafe");
    assert!(res.added.is_empty() && res.removed.is_empty());
    assert_eq!(std::fs::read_to_string(&external_file).unwrap(), original);
    assert!(std::fs::symlink_metadata(&gitignore)
        .unwrap()
        .file_type()
        .is_symlink());

    // Dangling symlink must neither create the external target nor overwrite the link.
    std::fs::remove_file(&gitignore).unwrap();
    let dangling = external.join("created-via-dangling");
    std::os::unix::fs::symlink(&dangling, &gitignore).unwrap();
    let res = add_paths_to_gitignore(&AddPathsToGitignoreOptions {
        cwd: project.clone(),
        paths,
    })
    .unwrap();
    assert_eq!(res.status, "unsafe");
    assert!(!dangling.exists());
    assert!(std::fs::symlink_metadata(&gitignore)
        .unwrap()
        .file_type()
        .is_symlink());

    // Non-regular entry (directory) is skipped cleanly without throwing.
    std::fs::remove_file(&gitignore).unwrap();
    std::fs::create_dir(&gitignore).unwrap();
    let res = add_paths_to_gitignore(&AddPathsToGitignoreOptions {
        cwd: project.clone(),
        paths: vec![SyncedSkillPath {
            rel_path: ".agents/skills/added-skill".to_string(),
            is_dir: false,
        }],
    })
    .unwrap();
    assert_eq!(res.status, "unsafe");

    // Nested symlinked .gitignore is ignored rather than followed by the checker.
    let external_ignore = external.join("rules");
    write_file(&external_ignore, "*\n");
    let nested = project.join(format!(".agents{MAIN_SEPARATOR}skills"));
    std::fs::create_dir_all(&nested).unwrap();
    std::os::unix::fs::symlink(&external_ignore, nested.join(".gitignore")).unwrap();
    let checker = UserGitignoreChecker::new(&project, Some(&project), None);
    assert!(!checker.is_covered_by_user_rules(".agents/skills/foo", false));
}

#[test]
fn ignores_a_leading_utf8_bom_the_way_git_does() {
    let dir = tempfile::tempdir().unwrap();
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(init.success());
    std::fs::create_dir_all(dir.path().join(".agents/skills/foo")).unwrap();
    // Only a BOM at the very start is skipped; later ones are part of the pattern.
    for (content, ignored) in [
        ("\u{feff}.agents/\n", true),
        ("node_modules/\n\u{feff}.agents/\n", false),
    ] {
        write_file(&dir.path().join(".gitignore"), content);
        let git = Command::new("git")
            .args(["check-ignore", "-q", "--no-index", ".agents/skills/foo"])
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert_eq!(git.success(), ignored, "git: {content:?}");
        let result = add_paths_to_gitignore(&AddPathsToGitignoreOptions {
            cwd: dir.path().to_path_buf(),
            paths: vec![SyncedSkillPath {
                rel_path: ".agents/skills/foo".to_string(),
                is_dir: true,
            }],
        })
        .unwrap();
        assert_eq!(result.added.is_empty(), ignored, "{content:?}");
    }
}
