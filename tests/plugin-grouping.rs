mod common;
use common::*;
use skills::skills::discovery::discover_skills;
use skills::skills::plugin_manifest::get_plugin_groupings;
use std::fs;
use std::path::{MAIN_SEPARATOR, MAIN_SEPARATOR_STR};
#[test]
fn maps_skill_paths_to_plugin_names() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join(".claude-plugin")).unwrap();
    fs::write(d.path().join(format!(".claude-plugin{MAIN_SEPARATOR}marketplace.json")),r#"{"plugins":[{"name":"document-skills","source":"./","skills":["./skills/xlsx","./skills/docx"]},{"name":"example-skills","source":"./","skills":["./skills/art"]}]}"#).unwrap();
    let groups = get_plugin_groupings(d.path());
    assert_eq!(
        groups.get(&d.path().join(format!("skills{MAIN_SEPARATOR}xlsx"))),
        Some(&vec!["document-skills".to_string()])
    );
    assert_eq!(
        groups.get(&d.path().join(format!("skills{MAIN_SEPARATOR}docx"))),
        Some(&vec!["document-skills".to_string()])
    );
    assert_eq!(
        groups.get(&d.path().join(format!("skills{MAIN_SEPARATOR}art"))),
        Some(&vec!["example-skills".to_string()])
    );
}
#[test]
fn handles_nested_plugin_sources() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(
        d.path()
            .join(format!("nested{MAIN_SEPARATOR}.claude-plugin")),
    )
    .unwrap();
    fs::write(d.path().join(format!("nested{MAIN_SEPARATOR}.claude-plugin{MAIN_SEPARATOR}marketplace.json")),r#"{"plugins":[{"name":"nested-plugin","source":"./plugins/my-plugin","skills":["./skills/deep"]}]}"#).unwrap();
    let base = d.path().join("nested");
    let groups = get_plugin_groupings(&base);
    assert_eq!(
        groups.get(&base.join(format!(
            "plugins{MAIN_SEPARATOR}my-plugin{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}deep"
        ))),
        Some(&vec!["nested-plugin".to_string()])
    );
}

#[cfg(windows)]
#[test]
fn keeps_drive_root_when_normalizing_plugin_paths() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("repo");
    fs::create_dir_all(root.join(".claude-plugin")).unwrap();
    fs::write(
        root.join(format!(".claude-plugin{MAIN_SEPARATOR}marketplace.json")),
        r#"{"plugins":[{"name":"outside","source":"./../../../../../../outside","skills":["./skill"]}]}"#,
    )
    .unwrap();
    assert!(get_plugin_groupings(&root).is_empty());

    fs::write(
        root.join(format!(".claude-plugin{MAIN_SEPARATOR}marketplace.json")),
        r#"{"plugins":[{"name":"mixed","source":"./nested/..\\..\\outside","skills":["./skill"]}]}"#,
    )
    .unwrap();
    assert!(get_plugin_groupings(&root).is_empty());

    let verbatim_root = fs::canonicalize(&root).unwrap();
    assert!(get_plugin_groupings(&verbatim_root).is_empty());
}

#[test]
fn sanitizes_manifest_names_and_long_unterminated_escapes() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join(".claude-plugin")).unwrap();
    for p in [
        format!("skills{MAIN_SEPARATOR}x"),
        format!("skills{MAIN_SEPARATOR}y"),
        format!("skills{MAIN_SEPARATOR}z"),
    ] {
        fs::create_dir_all(d.path().join(p)).unwrap();
    }
    let manifest = serde_json::to_string(&serde_json::json!({
        "plugins": [
            { "name": "evil\u{1b}[2Jplugin", "source": "./", "skills": ["./skills/x"] },
            { "name": "\u{1b}[2J   ", "source": "./", "skills": ["./skills/y"] },
            {
                "name": format!("long-{}-plugin", "\u{1b}]\u{1b}P\u{1b}^\u{1b}_".repeat(12_500)),
                "source": "./",
                "skills": ["./skills/z"]
            },
            {
                "name": format!("{}unused", "\u{1b}]".repeat(25_000)),
                "source": "./",
                "skills": []
            },
        ]
    }))
    .unwrap();
    fs::write(
        d.path()
            .join(format!(".claude-plugin{MAIN_SEPARATOR}marketplace.json")),
        manifest,
    )
    .unwrap();
    let start = std::time::Instant::now();
    let groups = get_plugin_groupings(d.path());
    let elapsed = start.elapsed().as_millis();
    assert_eq!(
        groups.get(&d.path().join(format!("skills{MAIN_SEPARATOR}x"))),
        Some(&vec!["evilplugin".to_string()])
    );
    assert!(!groups.contains_key(&d.path().join(format!("skills{MAIN_SEPARATOR}y"))));
    assert_eq!(
        groups.get(&d.path().join(format!("skills{MAIN_SEPARATOR}z"))),
        Some(&vec!["long--plugin".to_string()])
    );
    assert!(elapsed < 500);
}

#[test]
fn preserves_all_plugin_groups_and_merges_same_name_duplicates() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    for (dir, name, desc) in [
        ("skills/xlsx", "xlsx", "Spreadsheet skill"),
        ("skills/docx", "docx", "Document skill"),
        (
            "plugins/nested/skills/deep",
            "xlsx",
            "Duplicate xlsx in another plugin",
        ),
    ] {
        let p = root.join(dir.replace('/', MAIN_SEPARATOR_STR));
        fs::create_dir_all(&p).unwrap();
        fs::write(
            p.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\n---\n"),
        )
        .unwrap();
    }
    fs::create_dir_all(root.join(".claude-plugin")).unwrap();
    fs::write(
        root.join(format!(".claude-plugin{MAIN_SEPARATOR}marketplace.json")),
        r#"{"plugins":[{"name":"document-skills","source":"./","skills":["./skills/xlsx","./skills/docx","./skills/xlsx"]},{"name":"office-tools","source":"./","skills":["./skills/xlsx"]},{"name":"nested-plugin","source":"./plugins/nested","skills":["./skills/deep"]}]}"#,
    )
    .unwrap();

    let groups = get_plugin_groupings(root);
    assert_eq!(
        groups.get(&root.join(format!("skills{MAIN_SEPARATOR}xlsx"))),
        Some(&vec![
            "document-skills".to_string(),
            "office-tools".to_string()
        ])
    );
    assert_eq!(
        groups.get(&root.join(format!("skills{MAIN_SEPARATOR}docx"))),
        Some(&vec!["document-skills".to_string()])
    );
    assert_eq!(
        groups.get(&root.join(format!(
            "plugins{MAIN_SEPARATOR}nested{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}deep"
        ))),
        Some(&vec!["nested-plugin".to_string()])
    );

    let skills = discover_skills(root, None, &Default::default()).unwrap();
    let by_name: std::collections::HashMap<&str, &Vec<String>> = skills
        .iter()
        .map(|s| (s.name.as_str(), &s.plugin_names))
        .collect();
    assert_eq!(
        by_name.get("docx"),
        Some(&&vec!["document-skills".to_string()])
    );
    assert_eq!(
        by_name.get("xlsx"),
        Some(&&vec![
            "document-skills".to_string(),
            "office-tools".to_string(),
            "nested-plugin".to_string()
        ])
    );
    // First group still mirrors into plugin_name for lock/summary consumers.
    let xlsx = skills.iter().find(|s| s.name == "xlsx").unwrap();
    assert_eq!(xlsx.plugin_name.as_deref(), Some("document-skills"));
}

#[test]
fn add_list_shows_skill_under_every_plugin_group() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let repo = root.join("repo");
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    for (dir, name) in [
        ("skills/xlsx", "xlsx"),
        ("skills/docx", "docx"),
        ("skills/standalone", "standalone"),
    ] {
        let p = repo.join(dir.replace('/', MAIN_SEPARATOR_STR));
        fs::create_dir_all(&p).unwrap();
        fs::write(
            p.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {name} skill\n---\n"),
        )
        .unwrap();
    }
    fs::create_dir_all(repo.join(".claude-plugin")).unwrap();
    fs::write(
        repo.join(format!(".claude-plugin{MAIN_SEPARATOR}marketplace.json")),
        r#"{"plugins":[{"name":"document-skills","source":"./","skills":["./skills/xlsx","./skills/docx"]},{"name":"office-tools","source":"./","skills":["./skills/xlsx"]}]}"#,
    )
    .unwrap();

    let result = run_cli(
        &["add", repo.to_str().unwrap(), "--list"],
        Some(&project),
        None,
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "{} {}", result.stdout, result.stderr);
    let out = &result.stdout;
    let pos = |needle: &str| {
        out.find(needle)
            .unwrap_or_else(|| panic!("missing {needle:?} in:\n{out}"))
    };
    let doc_header = pos("Document Skills");
    let office_header = pos("Office Tools");
    let general_header = pos("General");
    assert!(
        doc_header < office_header && office_header < general_header,
        "{out}"
    );
    // xlsx listed once per group section: between Document Skills header and
    // Office Tools header, and again between Office Tools and General.
    let doc_section = &out[doc_header..office_header];
    let office_section = &out[office_header..general_header];
    assert!(
        doc_section.contains("xlsx") && doc_section.contains("docx"),
        "{out}"
    );
    assert!(office_section.contains("xlsx"), "{out}");
    assert!(out[general_header..].contains("standalone"), "{out}");
}
