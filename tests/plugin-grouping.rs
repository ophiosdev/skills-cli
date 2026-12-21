use skills::skills::plugin_manifest::get_plugin_groupings;
use std::fs;
#[test]
fn maps_skill_paths_to_plugin_names() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join(".claude-plugin")).unwrap();
    fs::write(d.path().join(".claude-plugin/marketplace.json"),r#"{"plugins":[{"name":"document-skills","source":"./","skills":["./skills/xlsx","./skills/docx"]},{"name":"example-skills","source":"./","skills":["./skills/art"]}]}"#).unwrap();
    let groups = get_plugin_groupings(d.path());
    assert_eq!(
        groups.get(&d.path().join("skills/xlsx")),
        Some(&"document-skills".to_string())
    );
    assert_eq!(
        groups.get(&d.path().join("skills/docx")),
        Some(&"document-skills".to_string())
    );
    assert_eq!(
        groups.get(&d.path().join("skills/art")),
        Some(&"example-skills".to_string())
    );
}
#[test]
fn handles_nested_plugin_sources() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("nested/.claude-plugin")).unwrap();
    fs::write(d.path().join("nested/.claude-plugin/marketplace.json"),r#"{"plugins":[{"name":"nested-plugin","source":"./plugins/my-plugin","skills":["./skills/deep"]}]}"#).unwrap();
    let base = d.path().join("nested");
    let groups = get_plugin_groupings(&base);
    assert_eq!(
        groups.get(&base.join("plugins/my-plugin/skills/deep")),
        Some(&"nested-plugin".to_string())
    );
}

#[cfg(windows)]
#[test]
fn keeps_drive_root_when_normalizing_plugin_paths() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("repo");
    fs::create_dir_all(root.join(".claude-plugin")).unwrap();
    fs::write(
        root.join(".claude-plugin/marketplace.json"),
        r#"{"plugins":[{"name":"outside","source":"./../../../../../../outside","skills":["./skill"]}]}"#,
    )
    .unwrap();
    assert!(get_plugin_groupings(&root).is_empty());

    fs::write(
        root.join(".claude-plugin/marketplace.json"),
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
    for p in ["skills/x", "skills/y", "skills/z"] {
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
    fs::write(d.path().join(".claude-plugin/marketplace.json"), manifest).unwrap();
    let start = std::time::Instant::now();
    let groups = get_plugin_groupings(d.path());
    let elapsed = start.elapsed().as_millis();
    assert_eq!(
        groups.get(&d.path().join("skills/x")),
        Some(&"evilplugin".to_string())
    );
    assert!(!groups.contains_key(&d.path().join("skills/y")));
    assert_eq!(
        groups.get(&d.path().join("skills/z")),
        Some(&"long--plugin".to_string())
    );
    assert!(elapsed < 500);
}
