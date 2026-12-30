use serde_json::json;
use skills::skills::frontmatter::{parse_frontmatter, set_frontmatter_name};
use skills::skills::frontmatter_fast::{parse_frontmatter_async, try_fast_parse_simple_yaml};
#[test]
fn reads_yaml_lf_crlf_and_bom() {
    for (n, p) in [
        ("\n", ""),
        ("\r\n", ""),
        ("\n", "\u{feff}"),
        ("\r\n", "\u{feff}"),
    ] {
        let raw = format!("{p}---{n}name: example{n}description: Example skill{n}---{n}# Body{n}");
        let got = parse_frontmatter(&raw).unwrap();
        assert_eq!(got.data["name"], "example");
        assert_eq!(got.data["description"], "Example skill");
        assert_eq!(got.content, format!("# Body{n}"));
    }
}
#[test]
fn leaves_unknown_frontmatter_unsupported() {
    for p in ["", "\u{feff}"] {
        let raw = format!(
            "{p}---zz\n({{ name: \"example\", description: \"Example skill\" }})\n---\n# Body"
        );
        let got = parse_frontmatter(&raw).unwrap();
        assert!(got.data.is_empty());
        assert_eq!(got.content, raw);
    }
}
#[test]
fn preserves_text_without_frontmatter() {
    let raw = "\u{feff}# Body\n";
    let got = parse_frontmatter(raw).unwrap();
    assert!(got.data.is_empty());
    assert_eq!(got.content, raw);
}
#[test]
fn async_and_sync_tolerate_each_prefix() {
    for prefix in [
        "<!-- Absorbed from upstream/repo (MIT). -->\n",
        "<!--\n  Provenance header.\n-->\n",
        "<!-- A -->\n<!-- B -->\n\n",
        "\u{feff}<!-- License -->\r\n",
        "\n\n\n",
    ] {
        let raw = format!("{prefix}---\nname: my-skill\ndescription: A skill.\n---\n# Body\n");
        let sync = parse_frontmatter(&raw).unwrap();
        let asynchronous = parse_frontmatter_async(&raw).unwrap();
        assert_eq!(sync, asynchronous);
    }
}
#[test]
fn reads_lf_yaml() {
    let raw = "---\nname: example\ndescription: Example skill\n---\n# Body\n";
    let got = parse_frontmatter(raw).unwrap();
    assert_eq!(got.data["name"], "example");
    assert_eq!(got.data["description"], "Example skill");
    assert_eq!(got.content, "# Body\n");
}
#[test]
fn reads_crlf_yaml() {
    let raw = "---\r\nname: example\r\ndescription: Example skill\r\n---\r\n# Body\r\n";
    let got = parse_frontmatter(raw).unwrap();
    assert_eq!(got.data["name"], "example");
    assert_eq!(got.data["description"], "Example skill");
    assert_eq!(got.content, "# Body\r\n");
}
#[test]
fn reads_bom_lf_yaml() {
    let raw = "\u{feff}---\nname: example\ndescription: Example skill\n---\n# Body\n";
    let got = parse_frontmatter(raw).unwrap();
    assert_eq!(got.data["name"], "example");
    assert_eq!(got.content, "# Body\n");
}
#[test]
fn reads_bom_crlf_yaml() {
    let raw = "\u{feff}---\r\nname: example\r\ndescription: Example skill\r\n---\r\n# Body\r\n";
    let got = parse_frontmatter(raw).unwrap();
    assert_eq!(got.data["name"], "example");
    assert_eq!(got.content, "# Body\r\n");
}
#[test]
fn async_and_sync_preserve_comment_only_content() {
    let raw = "<!-- Only a comment -->\n\n# Body\n";
    assert_eq!(
        parse_frontmatter_async(raw).unwrap(),
        parse_frontmatter(raw).unwrap()
    );
}
#[test]
fn tolerates_prefix_comments_and_blank_lines() {
    for prefix in [
        "<!-- Absorbed from upstream/repo (MIT). -->\n",
        "<!--\n  Provenance header.\n-->\n",
        "<!-- A -->\n<!-- B -->\n\n",
        "\u{feff}<!-- License -->\r\n",
        "\n\n\n",
    ] {
        let raw = format!("{prefix}---\nname: my-skill\ndescription: A skill.\n---\n# Body\n");
        let got = parse_frontmatter(&raw).unwrap();
        assert_eq!(got.data["name"], "my-skill");
        assert_eq!(got.content, "# Body\n");
    }
}
#[test]
fn keeps_original_raw_content_when_comments_have_no_frontmatter() {
    let raw = "<!-- Only a comment -->\n\n# Body\n";
    let got = parse_frontmatter(raw).unwrap();
    assert!(got.data.is_empty());
    assert_eq!(got.content, raw);
}
#[test]
fn rejects_indented_inline_or_unclosed_delimiters() {
    for raw in [
        "  ---\nname: indented\n---\n",
        "<!-- comment -->---\nname: inline\n---\n",
        "<!-- unclosed\n---\nname: hidden\n---\n",
        &format!("{}<!-- unclosed", " ".repeat(50_000)),
    ] {
        let got = parse_frontmatter(raw).unwrap();
        assert!(got.data.is_empty());
        assert_eq!(got.content, raw);
        let async_got = parse_frontmatter_async(raw).unwrap();
        assert!(async_got.data.is_empty());
        assert_eq!(async_got.content, raw);
    }
}
#[test]
fn parses_simple_nested_frontmatter() {
    let raw="---\nname: my-skill\ndescription: \"Use React's hooks safely\"\nlicense: 'MIT'\nmetadata:\n  author: vercel\n  internal: true\n  draft: false\n---\n# Body\n";
    let got = parse_frontmatter(raw).unwrap();
    assert_eq!(got.data["name"], "my-skill");
    assert_eq!(got.data["description"], "Use React's hooks safely");
    assert_eq!(got.data["license"], "MIT");
    assert_eq!(got.data["metadata"]["author"], "vercel");
    assert_eq!(got.data["metadata"]["internal"], true);
    assert_eq!(got.data["metadata"]["draft"], false);
    assert_eq!(got.content, "# Body\n");
}
#[test]
fn fast_parser_returns_simple_flat_and_nested_data() {
    let body="name: my-skill\ndescription: \"Use React's hooks safely\"\nlicense: 'MIT'\nmetadata:\n  author: vercel\n  internal: true\n  draft: false";
    let got = try_fast_parse_simple_yaml(body).unwrap();
    assert_eq!(got["name"], "my-skill");
    assert_eq!(got["description"], "Use React's hooks safely");
    assert_eq!(got["license"], "MIT");
    assert_eq!(got["metadata"]["author"], "vercel");
    assert_eq!(got["metadata"]["internal"], true);
    assert_eq!(got["metadata"]["draft"], false);
}
#[test]
fn fast_parser_declines_yaml_requiring_full_parser() {
    for body in [
        "name: example\ndescription: >\n  hello\n  world",
        "name: example # inline comment\ndescription: test",
        "name: 123\nversion: 1.5\nempty: null",
        "name: \"line1\\nline2\"\ndescription: ok",
        "name: example\ntags:\n  - a\n  - b",
        "name: example\nmetadata: { internal: true }",
        "name:\ndescription: ok",
    ] {
        assert!(try_fast_parse_simple_yaml(body).is_none());
        let raw = format!("---\n{body}\n---\n# Body\n");
        assert_eq!(
            parse_frontmatter_async(&raw).unwrap(),
            parse_frontmatter(&raw).unwrap()
        );
    }
}
#[test]
fn delegates_invalid_yaml_errors() {
    assert!(parse_frontmatter("---\nname: example\nnote: foo: bar\n---\n# Body\n").is_err());
    assert!(parse_frontmatter_async("---\nname: example\nnote: foo: bar\n---\n# Body\n").is_err());
}
#[test]
fn handles_unicode_and_embedded_line_separators_in_yaml() {
    for sep in ["\r", "\u{2028}", "\u{2029}"] {
        let body = format!("name: {}{}evil", " ".repeat(4_000), sep);
        assert!(try_fast_parse_simple_yaml(&body).is_none());
        let raw = format!("---\n{body}\ndescription: ok\n---\n# Body\n");
        let start = std::time::Instant::now();
        let _ = parse_frontmatter_async(&raw);
        assert!(start.elapsed().as_millis() < 500);
    }
}
#[test]
fn invalid_yaml_errors() {
    let raw = "---\nname: example\nnote: foo: bar\n---\n# Body\n";
    assert!(parse_frontmatter(raw).is_err());
}
#[test]
fn excessively_long_frontmatter_is_parsed() {
    let value = "a".repeat(9000);
    let raw = format!("---\nname: ok\ndescription: {value}\n---\n");
    let got = parse_frontmatter(&raw).unwrap();
    assert_eq!(got.data["name"], "ok");
    assert_eq!(got.data["description"], value);
}
#[test]
fn replaces_name_and_keeps_bytes() {
    let raw = "---\nname: alpha\ndescription: d\nlicense: MIT\n---\n# Body\nname: alpha\n";
    assert_eq!(
        set_frontmatter_name(raw, "beta").unwrap(),
        "---\nname: beta\ndescription: d\nlicense: MIT\n---\n# Body\nname: alpha\n"
    );
}
#[test]
fn keeps_crlf_and_bom() {
    let raw = "\u{feff}---\r\nname: alpha\r\ndescription: d\r\n---\r\n# Body\r\n";
    assert_eq!(
        set_frontmatter_name(raw, "beta").unwrap(),
        "\u{feff}---\r\nname: beta\r\ndescription: d\r\n---\r\n# Body\r\n"
    );
}
#[test]
fn replaces_quoted_or_multiline_name() {
    assert_eq!(
        set_frontmatter_name("---\nname: \"Alpha Skill\"\ndescription: d\n---\n", "beta").unwrap(),
        "---\nname: beta\ndescription: d\n---\n"
    );
    assert_eq!(
        set_frontmatter_name(
            "---\nname: >\n  Alpha\n  Skill\ndescription: d\n---\n",
            "beta"
        )
        .unwrap(),
        "---\nname: beta\ndescription: d\n---\n"
    );
}
#[test]
fn updates_quoted_name_key_without_touching_comment_nested_or_body() {
    let raw =
        "---\r\n\"name\": alpha # original\r\nmetadata:\r\n  name: nested\r\n---\r\n# Body\r\n";
    let renamed = set_frontmatter_name(raw, "beta").unwrap();
    assert_eq!(renamed, raw.replace("alpha", "beta"));
    assert_eq!(
        parse_frontmatter(&renamed).unwrap().data["name"],
        json!("beta")
    );
}
#[test]
fn keeps_next_key_on_own_line_when_replacing_folded_name() {
    let raw = "---\n  name: >-\n    alpha\n  description: d\n---\n";
    let renamed = set_frontmatter_name(raw, "true").unwrap();
    let data = parse_frontmatter(&renamed).unwrap().data;
    assert_eq!(data["name"], json!("true"));
    assert_eq!(data["description"], json!("d"));
}
#[test]
fn fills_empty_name_before_inline_comment() {
    assert_eq!(
        set_frontmatter_name("---\nname: # placeholder\n---\n", "beta").unwrap(),
        "---\nname: beta # placeholder\n---\n"
    );
}
#[test]
fn keeps_long_space_separated_names_on_single_line() {
    let long_name = "word ".repeat(25).trim().to_string();
    let renamed =
        set_frontmatter_name("---\nname: alpha\ndescription: d\n---\n", &long_name).unwrap();
    let data = parse_frontmatter(&renamed).unwrap().data;
    assert_eq!(data["name"], json!(long_name));
    assert_eq!(data["description"], json!("d"));
    assert!(
        renamed.contains(&format!("name: {long_name}\n")),
        "{renamed}"
    );
}
#[test]
fn adds_missing_name_first() {
    assert_eq!(
        set_frontmatter_name("---\ndescription: d\n---\n", "beta").unwrap(),
        "---\nname: beta\ndescription: d\n---\n"
    );
}
#[test]
fn quotes_scalar_name() {
    let renamed = set_frontmatter_name("---\nname: alpha\n---\n", "123").unwrap();
    assert_eq!(
        parse_frontmatter(&renamed).unwrap().data["name"],
        json!("123")
    );
}
#[test]
fn leaves_markdown_without_frontmatter_unchanged() {
    assert_eq!(
        set_frontmatter_name("# Just markdown\n", "beta").unwrap(),
        "# Just markdown\n"
    );
}
#[test]
fn preserves_leading_comments_and_blank_lines() {
    let raw = "<!-- License (MIT) -->\n\n---\nname: alpha\ndescription: d\n---\n# Body\n";
    assert_eq!(
        set_frontmatter_name(raw, "beta").unwrap(),
        "<!-- License (MIT) -->\n\n---\nname: beta\ndescription: d\n---\n# Body\n"
    );
}
#[test]
fn parses_bom_prefixed_skill_md() {
    use skills::skills::discovery::{parse_skill_md, ParseSkillMdOptions};
    for newline in ["\n", "\r\n"] {
        let d = tempfile::tempdir().unwrap();
        let raw=format!("\u{feff}---{newline}name: example{newline}description: Example skill{newline}---{newline}# Body{newline}");
        let p = d.path().join("SKILL.md");
        std::fs::write(&p, &raw).unwrap();
        let skill = parse_skill_md(&p, &ParseSkillMdOptions::default())
            .unwrap()
            .unwrap();
        assert_eq!(skill.name, "example");
        assert_eq!(skill.description, "Example skill");
        assert_eq!(skill.path, d.path().to_string_lossy());
        assert_eq!(skill.raw_content.as_deref(), Some(raw.as_str()));
    }
}

#[test]
fn renames_a_skill_whose_closing_delimiter_has_trailing_whitespace() {
    let raw = "---\r\nname: alpha\r\ndescription: d\r\n---  \t\r\n# Body\r\n";
    let renamed = set_frontmatter_name(raw, "beta").unwrap();
    assert_eq!(renamed, raw.replace("alpha", "beta"));
    for parsed in [
        parse_frontmatter(&renamed).unwrap(),
        parse_frontmatter_async(&renamed).unwrap(),
    ] {
        assert_eq!(parsed.data["name"], json!("beta"));
        assert_eq!(parsed.data["description"], json!("d"));
        assert_eq!(parsed.content, "# Body\r\n");
    }
}

#[test]
fn text_after_the_dashes_does_not_close_the_frontmatter() {
    let raw = "---\nname: alpha\ndescription: |\n  d\n--- \n# Body\n---x\n";
    let parsed = parse_frontmatter(raw).unwrap();
    assert_eq!(parsed.content, "# Body\n---x\n");
    let unclosed = "---\nname: alpha\n---x\n";
    assert_eq!(parse_frontmatter(unclosed).unwrap().content, unclosed);
    assert_eq!(set_frontmatter_name(unclosed, "beta").unwrap(), unclosed);
}

#[test]
fn tolerates_spaces_or_tabs_after_the_opening_delimiter() {
    for (raw, content) in [
        (
            "--- \nname: my-skill\ndescription: A skill.\n---\n# Body\n",
            "# Body\n",
        ),
        (
            "---\t\r\nname: my-skill\r\ndescription: A skill.\r\n---\r\n# Body\r\n",
            "# Body\r\n",
        ),
    ] {
        let got = parse_frontmatter(raw).unwrap();
        assert_eq!(
            json!(got.data),
            json!({"name": "my-skill", "description": "A skill."})
        );
        assert_eq!(got.content, content);
    }
    for raw in [
        "----\nname: my-skill\n---\n",
        "---js\nname: my-skill\n---\n",
        "--- foo\nname: my-skill\n---\n",
    ] {
        let got = parse_frontmatter(raw).unwrap();
        assert!(got.data.is_empty(), "{raw:?}");
        assert_eq!(got.content, raw);
    }
    let raw = "--- \t\r\nname: alpha\r\ndescription: d\r\n---\r\n# Body\r\n";
    assert_eq!(
        set_frontmatter_name(raw, "beta").unwrap(),
        raw.replace("alpha", "beta")
    );
}

#[test]
fn keeps_yaml_whitespace_and_keyword_keys_like_a_full_parser() {
    assert!(try_fast_parse_simple_yaml("null: foo\ndescription: ok").is_none());
    for (body, expected) in [
        ("flag: true\u{a0}", json!({"flag": "true\u{a0}"})),
        ("desc: hello\u{3000}", json!({"desc": "hello\u{3000}"})),
        ("val: a\u{feff}", json!({"val": "a\u{feff}"})),
        ("val: a\u{b}", json!({"val": "a\u{b}"})),
        ("null: foo", json!({"": "foo"})),
        ("Null: bar", json!({"": "bar"})),
        ("NULL: baz", json!({"": "baz"})),
        ("True: yes", json!({"true": "yes"})),
        ("False: no", json!({"false": "no"})),
        ("metadata:\n  null: bar", json!({"metadata": {"": "bar"}})),
    ] {
        let got = parse_frontmatter(&format!("---\n{body}\n---\n# Body\n")).unwrap();
        assert_eq!(json!(got.data), expected, "{body:?}");
    }
    for body in [
        "name: \"hello\"\u{a0}",
        "key: \u{a0}\n  sub: val",
        "null: foo\nNull: bar",
        "true: a\nTrue: b",
    ] {
        assert!(
            parse_frontmatter(&format!("---\n{body}\n---\n# Body\n")).is_err(),
            "{body:?}"
        );
    }
}
