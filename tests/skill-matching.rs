use skills::skills::discovery::{
    discover_skills, filter_skills, parse_skill_md, DiscoverSkillsOptions, ParseSkillMdOptions,
};
use skills::types::Skill;
use std::fs;
use std::path::MAIN_SEPARATOR;
fn skill(name: &str, path: &str) -> Skill {
    Skill {
        name: name.into(),
        description: "desc".into(),
        path: path.into(),
        ..Default::default()
    }
}
fn names(v: &[Skill]) -> Vec<String> {
    v.iter().map(|s| s.name.clone()).collect()
}
#[test]
fn matches_exact_name() {
    let ss = vec![skill(
        "foo",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert_eq!(names(&filter_skills(&ss, &["foo".into()])), ["foo"]);
}
#[test]
fn matches_case_insensitive_name() {
    let ss = vec![skill(
        "foo",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert_eq!(names(&filter_skills(&ss, &["FOO".into()])), ["foo"]);
}
#[test]
fn matches_kebab_case_name() {
    let ss = vec![skill(
        "convex-best-practices",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert_eq!(
        names(&filter_skills(&ss, &["convex-best-practices".into()])),
        ["convex-best-practices"]
    );
}
#[test]
fn matches_multiple_names() {
    let ss = vec![
        skill("foo", &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill")),
        skill("bar", &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill")),
    ];
    let mut got = names(&filter_skills(&ss, &["foo".into(), "bar".into()]));
    got.sort();
    assert_eq!(got, ["bar", "foo"]);
}
#[test]
fn matches_quoted_multiword_name() {
    let ss = vec![skill(
        "Convex Best Practices",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert_eq!(
        names(&filter_skills(&ss, &["Convex Best Practices".into()])),
        ["Convex Best Practices"]
    );
}
#[test]
fn matches_quoted_multiword_name_case_insensitively() {
    let ss = vec![skill(
        "Convex Best Practices",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert_eq!(
        names(&filter_skills(&ss, &["convex best practices".into()])),
        ["Convex Best Practices"]
    );
}
#[test]
fn rejects_unquoted_multiword_args() {
    let ss = vec![skill(
        "Convex Best Practices",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert!(filter_skills(&ss, &["Convex".into(), "Best".into(), "Practices".into()]).is_empty());
}
#[test]
fn rejects_partial_words() {
    let ss = vec![skill(
        "Convex Best Practices",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert!(filter_skills(&ss, &["Convex".into(), "Best".into()]).is_empty());
}
#[test]
fn matches_space_and_underscore_slugs() {
    let ss = vec![
        skill(
            "Web Design Guidelines",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
        skill(
            "pr_review",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
    ];
    assert_eq!(
        names(&filter_skills(
            &ss,
            &["web-design-guidelines".into(), "pr-review".into()]
        )),
        ["Web Design Guidelines", "pr_review"]
    );
}
#[test]
fn exact_name_wins_over_slug_match() {
    let ss = vec![
        skill(
            "Web Design Guidelines",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
        skill(
            "pr_review",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
        skill(
            "pr-review",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
    ];
    assert_eq!(
        names(&filter_skills(
            &ss,
            &["pr-review".into(), "web-design-guidelines".into()]
        )),
        ["Web Design Guidelines", "pr-review"]
    );
}
#[test]
fn does_not_return_skill_twice_for_name_and_slug() {
    let ss = vec![skill(
        "pr_review",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    )];
    assert_eq!(
        names(&filter_skills(
            &ss,
            &["pr_review".into(), "pr-review".into()]
        )),
        ["pr_review"]
    );
}
#[test]
fn returns_empty_for_no_match() {
    assert!(filter_skills(
        &[skill(
            "foo",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill")
        )],
        &["nonexistent".into()]
    )
    .is_empty());
}
#[test]
fn returns_empty_for_empty_selector_input() {
    assert!(filter_skills(
        &[skill(
            "foo",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill")
        )],
        &[]
    )
    .is_empty());
}
#[test]
fn rejects_numeric_name() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("SKILL.md");
    fs::write(
        &p,
        "---\nname: 123\ndescription: A skill with numeric name\n---\n\n# Numeric Name Skill\n",
    )
    .unwrap();
    assert!(parse_skill_md(&p, &ParseSkillMdOptions::default())
        .unwrap()
        .is_none());
}
#[test]
fn rejects_boolean_name() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("SKILL.md");
    fs::write(
        &p,
        "---\nname: true\ndescription: A skill with boolean name\n---\n\n# Boolean Name Skill\n",
    )
    .unwrap();
    assert!(parse_skill_md(&p, &ParseSkillMdOptions::default())
        .unwrap()
        .is_none());
}
#[test]
fn rejects_array_name() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("SKILL.md");
    fs::write(&p,"---\nname:\n  - foo\n  - bar\ndescription: A skill with array name\n---\n\n# Array Name Skill\n").unwrap();
    assert!(parse_skill_md(&p, &ParseSkillMdOptions::default())
        .unwrap()
        .is_none());
}
#[test]
fn rejects_numeric_description() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("SKILL.md");
    fs::write(
        &p,
        "---\nname: valid-name\ndescription: 456\n---\n\n# Numeric Description Skill\n",
    )
    .unwrap();
    assert!(parse_skill_md(&p, &ParseSkillMdOptions::default())
        .unwrap()
        .is_none());
}
#[test]
fn accepts_string_name_and_description() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("SKILL.md");
    fs::write(
        &p,
        "---\nname: valid-skill\ndescription: A valid skill\n---\n\n# Valid Skill\n",
    )
    .unwrap();
    let got = parse_skill_md(&p, &ParseSkillMdOptions::default())
        .unwrap()
        .unwrap();
    assert_eq!(got.name, "valid-skill");
    assert_eq!(got.description, "A valid skill");
}
#[test]
fn direct_and_quoted_matching() {
    let ss = vec![
        skill(
            "convex-best-practices",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
        skill(
            "Convex Best Practices",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
        skill(
            "simple-skill",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
        skill("foo", &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill")),
        skill("bar", &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill")),
    ];
    for (q, expected) in [
        (vec!["foo"], vec!["foo"]),
        (vec!["FOO"], vec!["foo"]),
        (vec!["convex-best-practices"], vec!["convex-best-practices"]),
        (vec!["foo", "bar"], vec!["foo", "bar"]),
        (vec!["Convex Best Practices"], vec!["Convex Best Practices"]),
        (vec!["convex best practices"], vec!["Convex Best Practices"]),
        (vec!["Convex", "Best", "Practices"], vec![]),
        (vec!["Convex", "Best"], vec![]),
        (vec!["nonexistent"], vec![]),
        (vec![], vec![]),
    ] {
        let q = q.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let got = filter_skills(&ss, &q);
        let mut ns = names(&got);
        ns.sort();
        let mut ex = expected.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        ex.sort();
        assert_eq!(ns, ex);
    }
}
#[test]
fn slug_match_preference_and_dedup() {
    let ss = vec![
        skill(
            "Web Design Guidelines",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
        skill(
            "pr_review",
            &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
        ),
    ];
    let selectors = vec!["web-design-guidelines".into(), "pr-review".into()];
    assert_eq!(names(&filter_skills(&ss, &selectors)), names(&ss));
    let mut with = ss.clone();
    with.push(skill(
        "pr-review",
        &format!("{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skill"),
    ));
    let sels = vec!["pr-review".into(), "web-design-guidelines".into()];
    assert_eq!(
        names(&filter_skills(&with, &sels)),
        vec!["Web Design Guidelines", "pr-review"]
    );
    let sels = vec!["pr_review".into(), "pr-review".into()];
    assert_eq!(names(&filter_skills(&ss, &sels)), vec!["pr_review"]);
}
#[test]
fn parse_skill_md_non_string_values_and_warnings() {
    let d = tempfile::tempdir().unwrap();
    for(content,valid)in[("---\nname: 123\ndescription: A skill with numeric name\n---\n\n# Numeric Name Skill\n",false),("---\nname: true\ndescription: A skill with boolean name\n---\n\n# Boolean Name Skill\n",false),("---\nname:\n  - foo\n  - bar\ndescription: A skill with array name\n---\n\n# Array Name Skill\n",false),("---\nname: valid-name\ndescription: 456\n---\n\n# Numeric Description Skill\n",false),("---\nname: valid-skill\ndescription: A valid skill\n---\n\n# Valid Skill\n",true)]{fs::write(d.path().join("SKILL.md"),content).unwrap();let parsed=parse_skill_md(&d.path().join("SKILL.md"),&ParseSkillMdOptions::default()).unwrap();assert_eq!(parsed.is_some(),valid);if let Some(s)=parsed{assert_eq!(s.name,"valid-skill");}}
}
#[test]
fn parse_failures_blank_metadata_and_internal_skill() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("SKILL.md");
    for(content,valid)in[("---\nname: my-skill\ndescription: Configure the harness: Hooks, MCP Servers, Skills\n---\n\n# My Skill\n",false),("---\ndescription: A skill with no name\n---\n\n# No Name\n",false),("---\nname: nameless\n---\n\n# No Description\n",false),("---\nname: \"   \"\ndescription: A valid description\n---\n",false),("---\nname: \" valid-skill \"\ndescription: \" A valid description \"\n---\n",true),("---\nname: internal-skill\ndescription: An internal skill\nmetadata:\n  internal: true\n---\n\n# Internal Skill\n",false)]{fs::write(&p,content).unwrap();let got=parse_skill_md(&p,&ParseSkillMdOptions::default()).unwrap();assert_eq!(got.is_some(),valid);if let Some(s)=got{assert_eq!(s.name,"valid-skill");assert_eq!(s.description,"A valid description");assert_eq!(s.raw_content.as_deref(),Some(content));}}
    let missing = parse_skill_md(
        &d.path()
            .join(format!("does-not-exist{MAIN_SEPARATOR}SKILL.md")),
        &ParseSkillMdOptions::default(),
    )
    .unwrap();
    assert!(missing.is_none());
    let broken = d.path().join(format!("skills{MAIN_SEPARATOR}broken-skill"));
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("SKILL.md"),"---\nname: broken-skill\ndescription: Configure the harness: Hooks, MCP Servers, Skills\n---\n").unwrap();
    assert!(
        discover_skills(d.path(), None, &DiscoverSkillsOptions::default())
            .unwrap()
            .is_empty()
    );
}
#[test]
fn yaml_error_is_skipped_once_during_discovery() {
    let d = tempfile::tempdir().unwrap();
    let sd = d.path().join(format!("skills{MAIN_SEPARATOR}broken-skill"));
    fs::create_dir_all(&sd).unwrap();
    fs::write(sd.join("SKILL.md"),"---\nname: broken-skill\ndescription: Configure the harness: Hooks, MCP Servers, Skills\n---\n").unwrap();
    assert!(
        discover_skills(d.path(), None, &DiscoverSkillsOptions::default())
            .unwrap()
            .is_empty()
    );
}
#[test]
fn blank_required_fields_cases() {
    for (label, name, desc, empty) in [
        ("spaces in name", "   ", "A valid description", "name"),
        ("tabs in name", " \t ", "A valid description", "name"),
        ("spaces in description", "valid-skill", "   ", "description"),
        (
            "newlines in description",
            "valid-skill",
            " \n ",
            "description",
        ),
        ("both fields blank", " \t ", " \n ", "name, description"),
    ] {
        let _ = label;
        let raw = format!(
            "---\nname: {}\ndescription: {}\n---\n",
            serde_json::to_string(name).unwrap(),
            serde_json::to_string(desc).unwrap()
        );
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("SKILL.md");
        fs::write(&p, raw).unwrap();
        assert!(
            parse_skill_md(&p, &ParseSkillMdOptions::default())
                .unwrap()
                .is_none(),
            "{empty}"
        );
    }
    let broken = tempfile::tempdir().unwrap();
    let p = broken.path().join("SKILL.md");
    fs::write(&p,"---\nname: my-skill\ndescription: Configure the harness: Hooks, MCP Servers, Skills\n---\n\n# My Skill\n").unwrap();
    assert!(parse_skill_md(&p, &ParseSkillMdOptions::default())
        .unwrap()
        .is_none());
    let blank_dir = broken
        .path()
        .join(format!("skills{MAIN_SEPARATOR}blank-skill"));
    let valid_dir = broken
        .path()
        .join(format!("skills{MAIN_SEPARATOR}valid-skill"));
    fs::create_dir_all(&blank_dir).unwrap();
    fs::create_dir_all(&valid_dir).unwrap();
    fs::write(
        blank_dir.join("SKILL.md"),
        "---\nname: \"   \"\ndescription: A description\n---\n",
    )
    .unwrap();
    let valid_content =
        "---\nname: \" valid-skill \"\ndescription: \" A valid description \"\n---\n";
    fs::write(valid_dir.join("SKILL.md"), valid_content).unwrap();
    let found = discover_skills(broken.path(), None, &DiscoverSkillsOptions::default()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "valid-skill");
    assert_eq!(found[0].description, "A valid description");
    assert_eq!(found[0].raw_content.as_deref(), Some(valid_content));
    let internal = broken.path().join("internal.md");
    fs::write(&internal,"---\nname: internal-skill\ndescription: An internal skill\nmetadata:\n  internal: true\n---\n\n# Internal Skill\n").unwrap();
    assert!(parse_skill_md(&internal, &ParseSkillMdOptions::default())
        .unwrap()
        .is_none());
}
#[test]
fn metadata_mapping_is_preserved_and_non_mapping_omitted() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("SKILL.md");
    for (meta, expected) in [
        ("\n  origin: workflow\n  runId: 42", true),
        (" private", false),
        ("\n  - private\n  - generated", false),
        (" null", false),
    ] {
        let raw=format!("---\nname: metadata-skill\ndescription: A skill with metadata\nmetadata:{meta}\n---\n\n# Metadata Skill\n");
        fs::write(&p, raw).unwrap();
        let skill = parse_skill_md(&p, &ParseSkillMdOptions::default())
            .unwrap()
            .unwrap();
        if expected {
            let metadata = skill.metadata.as_ref().unwrap();
            assert_eq!(metadata["origin"], "workflow");
            assert_eq!(metadata["runId"], 42);
        } else {
            assert!(skill.metadata.is_none());
        }
    }
}
