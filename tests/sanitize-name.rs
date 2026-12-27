use skills::skills::sanitize::sanitize_name;

#[test]
fn converts_to_lowercase() {
    assert_eq!(sanitize_name("MySkill"), "myskill");
    assert_eq!(sanitize_name("UPPERCASE"), "uppercase");
}
#[test]
fn replaces_spaces_with_hyphens() {
    assert_eq!(sanitize_name("my skill"), "my-skill");
    assert_eq!(
        sanitize_name("Convex Best Practices"),
        "convex-best-practices"
    );
}
#[test]
fn replaces_multiple_spaces_with_single_hyphen() {
    assert_eq!(sanitize_name("my   skill"), "my-skill");
}
#[test]
fn preserves_dots_and_underscores() {
    assert_eq!(sanitize_name("bun.sh"), "bun.sh");
    assert_eq!(sanitize_name("my_skill"), "my_skill");
    assert_eq!(sanitize_name("skill.v2_beta"), "skill.v2_beta");
}
#[test]
fn preserves_numbers() {
    assert_eq!(sanitize_name("skill123"), "skill123");
    assert_eq!(sanitize_name("v2.0"), "v2.0");
}
#[test]
fn replaces_special_characters_with_hyphens() {
    assert_eq!(sanitize_name("skill@name"), "skill-name");
    assert_eq!(sanitize_name("skill#name"), "skill-name");
    assert_eq!(sanitize_name("skill$name"), "skill-name");
    assert_eq!(sanitize_name("skill!name"), "skill-name");
}
#[test]
fn collapses_multiple_special_characters() {
    assert_eq!(sanitize_name("skill@#$name"), "skill-name");
    assert_eq!(sanitize_name("a!!!b"), "a-b");
}
#[test]
fn prevents_dot_slash_traversal() {
    assert_eq!(sanitize_name("../etc/passwd"), "etc-passwd");
    assert_eq!(sanitize_name("../../secret"), "secret");
}
#[test]
fn prevents_backslash_traversal() {
    assert_eq!(sanitize_name("..\\..\\secret"), "secret");
}
#[test]
fn handles_absolute_paths() {
    assert_eq!(sanitize_name("/etc/passwd"), "etc-passwd");
    assert_eq!(sanitize_name("C:\\Windows\\System32"), "c-windows-system32");
}
#[test]
fn removes_leading_dots() {
    for (s, e) in [
        (".hidden", "hidden"),
        ("..hidden", "hidden"),
        ("...skill", "skill"),
    ] {
        assert_eq!(sanitize_name(s), e);
    }
}
#[test]
fn removes_trailing_dots() {
    assert_eq!(sanitize_name("skill."), "skill");
    assert_eq!(sanitize_name("skill.."), "skill");
}
#[test]
fn removes_leading_hyphens() {
    assert_eq!(sanitize_name("-skill"), "skill");
    assert_eq!(sanitize_name("--skill"), "skill");
}
#[test]
fn removes_trailing_hyphens() {
    assert_eq!(sanitize_name("skill-"), "skill");
    assert_eq!(sanitize_name("skill--"), "skill");
}
#[test]
fn removes_mixed_leading_dots_and_hyphens() {
    assert_eq!(sanitize_name(".-.-skill"), "skill");
    assert_eq!(sanitize_name("-.-.skill"), "skill");
}
#[test]
fn returns_unnamed_for_empty_string() {
    assert_eq!(sanitize_name(""), "unnamed-skill");
}
#[test]
fn returns_unnamed_for_special_characters_only() {
    for s in ["...", "---", "@#$%"] {
        assert_eq!(sanitize_name(s), "unnamed-skill");
    }
}
#[test]
fn truncates_long_ascii_names_at_255_characters() {
    let n = "a".repeat(300);
    assert_eq!(sanitize_name(&n), "a".repeat(255));
}
#[test]
fn removes_unsupported_unicode_after_ascii_name() {
    assert_eq!(sanitize_name("skill日本語"), "skill");
    assert_eq!(sanitize_name("émoji🎉skill"), "moji-skill");
}
#[test]
fn preserves_non_ascii_letters() {
    for (s, e) in [
        ("代码审查", "代码审查"),
        ("数据分析", "数据分析"),
        ("مراجعة الكود", "مراجعة-الكود"),
        ("Проверка Кода", "проверка-кода"),
        ("कोड समीक्षा", "कोड-समीक्षा"),
    ] {
        assert_eq!(sanitize_name(s), e);
    }
}
#[test]
fn sanitizes_unicode_separators_and_format_controls() {
    for (s, e) in [
        ("代码_审查", "代码-审查"),
        ("../代码/审查", "代码-审查"),
        ("..\\代码\0审查..", "代码-审查"),
        ("\u{202e}代码\u{200b}", "代码"),
    ] {
        assert_eq!(sanitize_name(s), e);
    }
}
#[test]
fn normalizes_composed_and_decomposed_unicode() {
    assert_eq!(sanitize_name("и\u{0306}"), sanitize_name("й"));
    assert_eq!(sanitize_name("И\u{0306}"), sanitize_name("Й"));
    assert_eq!(sanitize_name("a\u{0308}o\u{0308}u\u{0308}"), "äöü");
    assert_eq!(sanitize_name("e\u{0301}"), "é");
}
#[test]
fn drops_unattached_combining_marks() {
    for (s, e) in [
        ("\u{0301}", "unnamed-skill"),
        ("\u{0301}-\u{0302}", "unnamed-skill"),
        ("\u{0301}代码", "代码"),
        ("代码 \u{0301}审查", "代码-审查"),
    ] {
        assert_eq!(sanitize_name(s), e);
    }
}
#[test]
fn truncates_unicode_without_splitting_graphemes() {
    let n = sanitize_name(&"码".repeat(300));
    assert_eq!(n, "码".repeat(85));
    assert_eq!(n.len(), 255);
    let n = sanitize_name(&format!("{}क्ष", "क".repeat(83)));
    assert_eq!(n, "क".repeat(83));
    assert_eq!(n.len(), 249);
}
#[test]
fn sanitization_is_idempotent() {
    for s in ["代码 审查", "Проверка Кода"] {
        let once = sanitize_name(s);
        assert_eq!(sanitize_name(&once), once);
    }
}
#[test]
fn handles_github_repository_names() {
    assert_eq!(sanitize_name("vercel/nextjs"), "vercel-nextjs");
    assert_eq!(sanitize_name("owner/repo-name"), "owner-repo-name");
}
#[test]
fn handles_urls() {
    assert_eq!(sanitize_name("https://example.com"), "https-example.com");
}
#[test]
fn handles_mintlify_names() {
    assert_eq!(sanitize_name("docs.example.com"), "docs.example.com");
    assert_eq!(sanitize_name("bun.sh"), "bun.sh");
}

#[test]
fn edge_cases() {
    for s in ["", "...", "---", "@#$%"] {
        assert_eq!(sanitize_name(s), "unnamed-skill");
    }
    let long = "a".repeat(300);
    assert_eq!(sanitize_name(&long), "a".repeat(255));
    assert_eq!(sanitize_name(&long).len(), 255);
    assert_eq!(sanitize_name("skill日本語"), "skill");
    assert_eq!(sanitize_name("émoji🎉skill"), "moji-skill");
}
#[test]
fn unicode_names_without_ascii_letters_or_digits() {
    for (s, e) in [
        ("代码审查", "代码审查"),
        ("数据分析", "数据分析"),
        ("مراجعة الكود", "مراجعة-الكود"),
        ("Проверка Кода", "проверка-кода"),
        ("कोड समीक्षा", "कोड-समीक्षा"),
        ("代码_审查", "代码-审查"),
        ("../代码/审查", "代码-审查"),
        ("..\\代码\0审查..", "代码-审查"),
        ("\u{202e}代码\u{200b}", "代码"),
    ] {
        assert_eq!(sanitize_name(s), e);
    }
    assert_eq!(sanitize_name("и\u{0306}"), sanitize_name("й"));
    assert_eq!(sanitize_name("И\u{0306}"), sanitize_name("Й"));
    assert_eq!(sanitize_name("a\u{0308}o\u{0308}u\u{0308}"), "äöü");
    assert_eq!(sanitize_name("e\u{0301}"), "é");
    assert_eq!(sanitize_name("\u{0301}"), "unnamed-skill");
    assert_eq!(sanitize_name("\u{0301}-\u{0302}"), "unnamed-skill");
    assert_eq!(sanitize_name("\u{0301}代码"), "代码");
    assert_eq!(sanitize_name("代码 \u{0301}审查"), "代码-审查");
    let limited = sanitize_name(&"码".repeat(300));
    assert_eq!(limited, "码".repeat(85));
    assert_eq!(limited.len(), 255);
    let conjunct = format!("{}क्ष", "क".repeat(83));
    let limited_conjunct = sanitize_name(&conjunct);
    assert_eq!(limited_conjunct, "क".repeat(83));
    assert_eq!(limited_conjunct.len(), 249);
    for s in ["代码 审查", "Проверка Кода", &"码".repeat(300)] {
        let once = sanitize_name(s);
        assert_eq!(sanitize_name(&once), once);
    }
}

#[test]
fn trims_leading_trailing_and_all_dot_hyphen_punctuation() {
    assert_eq!(sanitize_name("my-skill"), "my-skill");
    assert_eq!(sanitize_name("..leading"), "leading");
    assert_eq!(sanitize_name("--leading"), "leading");
    assert_eq!(sanitize_name("trailing.."), "trailing");
    assert_eq!(sanitize_name("trailing--"), "trailing");
    assert_eq!(sanitize_name("..a.b.."), "a.b");
    assert_eq!(sanitize_name("-.-a_b-.-"), "a_b");
    assert_eq!(sanitize_name(" .-.a.-.b.-. "), "a.-.b");
    assert_eq!(sanitize_name("..."), "unnamed-skill");
    assert_eq!(sanitize_name("---"), "unnamed-skill");
    assert_eq!(sanitize_name(".-.--."), "unnamed-skill");
    assert_eq!(sanitize_name(""), "unnamed-skill");
}

#[test]
fn handles_long_dot_and_hyphen_runs() {
    let dot_run = format!("a{}b", ".".repeat(100_000));
    let alternating_run = format!("a{}b", ".-".repeat(50_000));
    let all_dots = ".".repeat(100_000);
    let all_alternating = ".-".repeat(50_000);
    assert_eq!(sanitize_name(&dot_run), format!("a{}", ".".repeat(254)));
    assert_eq!(
        sanitize_name(&alternating_run),
        format!("a{}", ".-".repeat(127))
    );
    assert_eq!(sanitize_name(&all_dots), "unnamed-skill");
    assert_eq!(sanitize_name(&all_alternating), "unnamed-skill");
}
