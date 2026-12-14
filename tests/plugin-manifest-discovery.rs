//! Ported from referenences/vendor/skills/tests/plugin-manifest-discovery.test.ts - step 1: tests only, lib is todo!() stubs.
use skills::skills::discovery::discover_skills;
use std::fs;
fn skill(root: &std::path::Path, dir: &str, name: &str, desc: &str) {
    let p = root.join(dir);
    fs::create_dir_all(&p).unwrap();
    fs::write(
        p.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {desc}\n---\n"),
    )
    .unwrap();
}
fn manifest(root: &std::path::Path, file: &str, data: &str) {
    let p = root.join(".claude-plugin");
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join(file), data).unwrap();
}
fn names(root: &std::path::Path) -> Vec<String> {
    discover_skills(root, None, &Default::default())
        .unwrap()
        .iter()
        .map(|s| s.name.clone())
        .collect()
}
#[test]
fn discovers_marketplace_declared_skill() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"name":"test-plugin","source":"./plugins/test-plugin","skills":["./skills/test-skill"]}]}"#,
    );
    skill(
        d.path(),
        "plugins/test-plugin/skills/test-skill",
        "manifest-skill",
        "Skill discovered via manifest",
    );
    assert_eq!(names(d.path()), ["manifest-skill"]);
}
#[test]
fn respects_metadata_plugin_root() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"metadata":{"pluginRoot":"./plugins"},"plugins":[{"name":"my-plugin","source":"my-plugin","skills":["./skills/my-skill"]}]}"#,
    );
    skill(
        d.path(),
        "plugins/my-plugin/skills/my-skill",
        "pluginroot-skill",
        "Test",
    );
    assert_eq!(names(d.path()), ["pluginroot-skill"]);
}
#[test]
fn discovers_plugin_json_skill() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"name":"single-plugin","skills":["./skills/single-skill"]}"#,
    );
    skill(
        d.path(),
        "skills/single-skill",
        "single-plugin-skill",
        "Test",
    );
    assert_eq!(names(d.path()), ["single-plugin-skill"]);
}
#[test]
fn skips_remote_source_objects() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"name":"remote-plugin","source":{"source":"github","repo":"owner/repo"},"skills":["./skills/remote-skill"]}]}"#,
    );
    assert!(names(d.path()).is_empty());
}
#[test]
fn missing_manifest_is_empty() {
    assert!(names(tempfile::tempdir().unwrap().path()).is_empty());
}
#[test]
fn invalid_json_is_empty() {
    let d = tempfile::tempdir().unwrap();
    manifest(d.path(), "marketplace.json", "not valid json");
    assert!(names(d.path()).is_empty());
}
#[test]
fn deduplicates_manifest_and_priority_skill() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"skills":["./skills/dupe-skill"]}"#,
    );
    skill(d.path(), "skills/dupe-skill", "dupe-skill", "Test");
    assert_eq!(names(d.path()).len(), 1);
}
#[test]
fn discovers_skills_from_multiple_plugins() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"name":"plugin-a","source":"./plugin-a","skills":["./skills/skill-1","./skills/skill-2"]},{"name":"plugin-b","source":"./plugin-b","skills":["./skills/skill-3"]}]}"#,
    );
    for (p, n) in [
        ("plugin-a/skills/skill-1", "skill-1"),
        ("plugin-a/skills/skill-2", "skill-2"),
        ("plugin-b/skills/skill-3", "skill-3"),
    ] {
        skill(d.path(), p, n, "Test");
    }
    let mut n = names(d.path());
    n.sort();
    assert_eq!(n, ["skill-1", "skill-2", "skill-3"]);
}
#[test]
fn handles_root_level_plugin_without_source() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"name":"root-plugin","skills":["./skills/root-skill"]}]}"#,
    );
    skill(d.path(), "skills/root-skill", "root-skill", "Test");
    assert_eq!(names(d.path()), ["root-skill"]);
}
#[test]
fn discovers_adjacent_skills_when_plugin_json_omits_array() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"name":"plugin-without-skills-field","description":"A plugin that does not declare skills explicitly"}"#,
    );
    skill(
        d.path(),
        "skills/undeclared-skill",
        "undeclared-skill",
        "Discovered from conventional skills/ directory",
    );
    assert_eq!(names(d.path()), ["undeclared-skill"]);
}
#[test]
fn discovers_adjacent_skills_when_plugin_array_is_empty() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"name":"plugin-with-empty-skills","skills":[]}"#,
    );
    skill(
        d.path(),
        "skills/empty-array-skill",
        "empty-array-skill",
        "Test",
    );
    assert_eq!(names(d.path()), ["empty-array-skill"]);
}
#[test]
fn discovers_marketplace_plugin_without_skills_array() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"name":"plugin-no-skills-field","source":"./my-plugin"}]}"#,
    );
    skill(
        d.path(),
        "my-plugin/skills/auto-discovered",
        "auto-discovered",
        "Found via conventional skills/ in plugin",
    );
    assert_eq!(names(d.path()), ["auto-discovered"]);
}
#[test]
fn discovers_explicit_and_conventional_skills_together() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"name":"mixed-plugin","source":"./mixed","skills":["./custom-skills/explicit-skill"]}]}"#,
    );
    skill(
        d.path(),
        "mixed/custom-skills/explicit-skill",
        "explicit-skill",
        "Explicitly declared",
    );
    skill(
        d.path(),
        "mixed/skills/conventional-skill",
        "conventional-skill",
        "Found via convention",
    );
    let mut n = names(d.path());
    n.sort();
    assert_eq!(n, ["conventional-skill", "explicit-skill"]);
}
#[test]
fn rejects_manifest_traversal_outside_base() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"source":"../../../etc","skills":["./passwd"]},{"source":"legit","skills":["../../../outside/skill"]}]}"#,
    );
    skill(
        d.path(),
        "legit/skills/valid-skill",
        "valid-skill",
        "A valid skill inside basePath",
    );
    assert_eq!(names(d.path()), ["valid-skill"]);
}
#[test]
fn rejects_absolute_manifest_paths() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"skills":["/etc/passwd","/tmp/malicious-skill"]}"#,
    );
    skill(
        d.path(),
        "skills/safe-skill",
        "safe-skill",
        "Safe skill in conventional location",
    );
    assert_eq!(names(d.path()), ["safe-skill"]);
}
#[test]
fn rejects_plugin_root_without_dot_slash() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"metadata":{"pluginRoot":"custom-plugins"},"plugins":[{"source":"./my-plugin","skills":["./custom-skills/my-skill"]}]}"#,
    );
    skill(
        d.path(),
        "custom-plugins/my-plugin/custom-skills/my-skill",
        "unreachable-skill",
        "Should not be found - pluginRoot lacks ./",
    );
    skill(
        d.path(),
        "skills/standard-skill",
        "standard-skill",
        "Found via standard location",
    );
    assert_eq!(names(d.path()), ["standard-skill"]);
}
#[test]
fn rejects_plugin_source_without_dot_slash() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "marketplace.json",
        r#"{"plugins":[{"source":"bare-plugin","skills":["./skills/skill1"]},{"source":"./valid-plugin","skills":["./skills/skill2"]}]}"#,
    );
    skill(
        d.path(),
        "bare-plugin/skills/skill1",
        "bare-skill",
        "Should not be found",
    );
    skill(
        d.path(),
        "valid-plugin/skills/skill2",
        "valid-skill",
        "Should be found",
    );
    assert_eq!(names(d.path()), ["valid-skill"]);
}
#[test]
fn rejects_skill_path_without_dot_slash() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"skills":["invalid-loc/bare-skill","./valid-loc/valid-skill"]}"#,
    );
    skill(
        d.path(),
        "invalid-loc/bare-skill",
        "bare-skill",
        "Should not be found - path lacks ./",
    );
    skill(
        d.path(),
        "valid-loc/valid-skill",
        "valid-skill",
        "Should be found - path has ./",
    );
    skill(
        d.path(),
        "skills/standard",
        "standard-skill",
        "Standard location",
    );
    let mut n = names(d.path());
    n.sort();
    assert_eq!(n, ["standard-skill", "valid-skill"]);
}
#[test]
fn discovers_nested_manifest_directories() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"name":"nested-plugin","skills":["./skills/group-a/","./skills/group-a/subgroup/"]}"#,
    );
    skill(d.path(), "skills/group-a/skill-1", "skill-1", "Test");
    skill(
        d.path(),
        "skills/group-a/subgroup/skill-2",
        "skill-2",
        "Test",
    );
    let mut n = names(d.path());
    n.sort();
    assert_eq!(n, ["skill-1", "skill-2"]);
}
#[test]
fn discovers_nested_nonstandard_manifest_directories() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"name":"custom-nested-plugin","skills":["./custom-skills/group-a/","./custom-skills/group-a/subgroup/"]}"#,
    );
    skill(d.path(), "custom-skills/group-a/skill-1", "skill-1", "Test");
    skill(
        d.path(),
        "custom-skills/group-a/subgroup/skill-2",
        "skill-2",
        "Test",
    );
    skill(
        d.path(),
        "skills/standard",
        "standard-skill",
        "Standard location",
    );
    let mut n = names(d.path());
    n.sort();
    assert_eq!(n, ["skill-1", "skill-2", "standard-skill"]);
}
#[test]
fn does_not_discover_undeclared_siblings() {
    let d = tempfile::tempdir().unwrap();
    manifest(
        d.path(),
        "plugin.json",
        r#"{"name":"direct-plugin","skills":["./custom-skills/declared-skill"]}"#,
    );
    skill(
        d.path(),
        "custom-skills/declared-skill",
        "declared-skill",
        "Declared directly",
    );
    skill(
        d.path(),
        "custom-skills/undeclared-sibling",
        "undeclared-sibling",
        "Should not be discovered",
    );
    assert_eq!(names(d.path()), ["declared-skill"]);
}
