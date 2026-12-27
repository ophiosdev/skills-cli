use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_dir;
use std::path::MAIN_SEPARATOR;
fn write_skill(root: &std::path::Path, p: &str, name: &str) {
    let d = root.join(p);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} skill\n---\n\n# {name}\n"),
    )
    .unwrap();
}
#[test]
fn reports_symlinked_tree_skill_once() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo-skill"),
        "demo-skill",
    );
    #[cfg(unix)]
    symlink(std::path::Path::new(".agents"), d.path().join(".claude")).unwrap();
    #[cfg(windows)]
    symlink_dir(d.path().join(".agents"), d.path().join(".claude")).unwrap();
    let got = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            include_duplicate_names: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].name, "demo-skill");
    assert_eq!(
        got[0].path,
        d.path()
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}demo-skill"
            ))
            .to_string_lossy()
    );
}
#[test]
fn reports_separate_directories_twice() {
    let d = tempfile::tempdir().unwrap();
    write_skill(
        d.path(),
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}dup-skill"),
        "dup-skill",
    );
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}dup-skill"),
        "dup-skill",
    );
    let got = discover_skills(
        d.path(),
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            include_duplicate_names: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(got.len(), 2);
}

// upstream #2935 discovery cases (unix only).

#[cfg(unix)]
fn symlink_file(target: &std::path::Path, link: &std::path::Path) {
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    symlink(target, link).unwrap();
}

#[cfg(unix)]
#[test]
fn ignores_external_skill_md_symlink_above_nested_skill() {
    let outside = tempfile::tempdir().unwrap();
    let existing_target = outside.path().join("SKILL.md");
    fs::write(
        &existing_target,
        "---\nname: outside-skill\ndescription: outside description\n---\n",
    )
    .unwrap();
    let missing_target = outside.path().join("missing.md");

    for (label, target) in [("existing", &existing_target), ("missing", &missing_target)] {
        let repo = tempfile::tempdir().unwrap();
        let repo_dir = repo.path().join(format!("repo-{label}"));
        write_skill(
            &repo_dir,
            &format!("skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}nested"),
            "nested-skill",
        );
        symlink_file(
            target,
            &repo_dir.join(format!(
                "skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}SKILL.md"
            )),
        );

        for options in [
            DiscoverSkillsOptions::default(),
            DiscoverSkillsOptions {
                skip_full_search: true,
                ..Default::default()
            },
            DiscoverSkillsOptions {
                full_depth: true,
                ..Default::default()
            },
        ] {
            let got = discover_skills(&repo_dir, None, &options).unwrap();
            let names: Vec<&str> = got.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, vec!["nested-skill"], "{label} {options:?}");
        }
    }
}

#[cfg(unix)]
#[test]
fn ignores_external_root_skill_md_symlink_and_discovers_nested() {
    let outside = tempfile::tempdir().unwrap();
    let existing_target = outside.path().join("SKILL.md");
    fs::write(
        &existing_target,
        "---\nname: outside-root\ndescription: outside root description\n---\n",
    )
    .unwrap();
    let missing_target = outside.path().join("missing.md");

    for (label, target) in [("existing", &existing_target), ("missing", &missing_target)] {
        let repo = tempfile::tempdir().unwrap();
        let repo_dir = repo.path().join(format!("root-repo-{label}"));
        write_skill(
            &repo_dir,
            &format!("skills{MAIN_SEPARATOR}nested"),
            "nested-skill",
        );
        symlink_file(target, &repo_dir.join("SKILL.md"));

        let got = discover_skills(&repo_dir, None, &DiscoverSkillsOptions::default()).unwrap();
        let names: Vec<&str> = got.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["nested-skill"], "{label}");
    }
}

#[cfg(unix)]
#[test]
fn still_stops_descending_past_internal_skill_md_symlink() {
    let d = tempfile::tempdir().unwrap();
    write_skill(d.path(), "shared", "shared-skill");
    write_skill(
        d.path(),
        &format!("skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}nested"),
        "nested-skill",
    );
    symlink_file(
        std::path::Path::new(&format!(
            "..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}shared{MAIN_SEPARATOR}SKILL.md"
        )),
        &d.path().join(format!(
            "skills{MAIN_SEPARATOR}category{MAIN_SEPARATOR}SKILL.md"
        )),
    );

    let got = discover_skills(d.path(), None, &DiscoverSkillsOptions::default()).unwrap();
    let names: Vec<&str> = got.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["shared-skill"]);
}

// upstream #2544: discoverSkillsAtPaths reads only requested paths.
#[cfg(unix)]
#[test]
fn discover_at_paths_reads_only_requested_and_blocks_traversal() {
    use skills::skills::discovery::discover_skills_at_paths;
    use std::cell::RefCell;
    use std::rc::Rc;

    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let outside = root.path().join("outside");
    write_skill(&repo, &format!("skills{MAIN_SEPARATOR}alpha"), "alpha");
    write_skill(&outside, "", "secret");

    // Unrelated broken SKILL.md a full walk would warn about.
    let broken_dir = repo.join(format!("skills{MAIN_SEPARATOR}broken"));
    fs::create_dir_all(&broken_dir).unwrap();
    fs::write(
        broken_dir.join("SKILL.md"),
        "---\nname: broken\ndescription: Pass: everything\n---\n",
    )
    .unwrap();
    // Symlink escaping the repository root.
    let escape_dir = repo.join(format!("skills{MAIN_SEPARATOR}escape"));
    fs::create_dir_all(&escape_dir).unwrap();
    symlink(outside.join("SKILL.md"), escape_dir.join("SKILL.md")).unwrap();
    // Non-SKILL.md file.
    fs::write(
        repo.join("README.md"),
        "---\nname: fake\ndescription: fake\n---\n",
    )
    .unwrap();
    // Source-installed project skill tracked in repo's own skills-lock.json.
    write_skill(
        &repo,
        &format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}installed-dep"),
        "installed-dep",
    );
    fs::write(
        repo.join("skills-lock.json"),
        r#"{"version":2,"skills":{"installed-dep":{"source":"other/repo","sourceType":"github","computedHash":"x"}}}"#,
    )
    .unwrap();

    let warnings = Rc::new(RefCell::new(Vec::<String>::new()));
    let handler = {
        let warnings = warnings.clone();
        move |d: &skills::diagnostics::Diagnostic| warnings.borrow_mut().push(d.message.clone())
    };
    let requested: Vec<String> = [
        "skills/alpha/SKILL.md",
        "skills\\alpha\\SKILL.md",
        "skills/missing/SKILL.md",
        "../outside/SKILL.md",
        "skills/escape/SKILL.md",
        "README.md",
        ".agents/skills/installed-dep/SKILL.md",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (skills, missing) = skills::diagnostics::with_warning_handler(handler, || {
        discover_skills_at_paths(&repo, &requested, false)
    })
    .unwrap();

    assert!(
        warnings.borrow().is_empty(),
        "warnings: {:?}",
        warnings.borrow()
    );
    let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["alpha"]);
    assert_eq!(
        missing,
        vec![
            "skills/missing/SKILL.md".to_string(),
            "../outside/SKILL.md".to_string(),
            "skills/escape/SKILL.md".to_string(),
            "README.md".to_string(),
            ".agents/skills/installed-dep/SKILL.md".to_string(),
        ]
    );
}
