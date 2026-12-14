//! Ported from referenences/vendor/skills/src/commands/args.test.ts.
//! Adapted to central stub: OptionSpec{name,ty,short,value,single},
//! ParsedCliArgs{values,positionals,unknown,errors},
//! verify_cli_args(args,specs,options), parse_add_options infallible.
use serde_json::json;
use skills::commands::args::{
    parse_cli_args, verify_cli_args, OptionSpec, ParseCliArgsOptions, ParsedCliArgs,
};
use skills::commands::{
    add::add::parse_add_options, find::parse_find_options, init::parse_init_options,
    install::parse_install_options, list::parse_list_options, remove::parse_remove_options,
    sync::parse_sync_options, update::update::parse_update_options, use_::parse_use_options,
};

fn spec() -> Vec<OptionSpec> {
    [
        OptionSpec {
            name: "global".into(),
            ty: "boolean".into(),
            short: Some("g".into()),
            value: None,
            single: false,
        },
        OptionSpec {
            name: "yes".into(),
            ty: "boolean".into(),
            short: Some("y".into()),
            value: None,
            single: false,
        },
        OptionSpec {
            name: "agent".into(),
            ty: "list".into(),
            short: Some("a".into()),
            value: Some("an agent name".into()),
            single: false,
        },
        OptionSpec {
            name: "metadata".into(),
            ty: "string".into(),
            short: None,
            value: Some("a JSON value".into()),
            single: false,
        },
        OptionSpec {
            name: "source".into(),
            ty: "string".into(),
            short: Some("s".into()),
            value: Some("a source".into()),
            single: true,
        },
    ]
    .into()
}

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| (*s).to_string()).collect()
}
fn parse(values: &[&str], allow_unknown: bool) -> ParsedCliArgs {
    parse_cli_args(
        &args(values),
        &spec(),
        &ParseCliArgsOptions { allow_unknown },
    )
}
fn messages(parsed: &ParsedCliArgs) -> Vec<&str> {
    parsed.errors.iter().map(|e| e.message.as_str()).collect()
}

#[test]
fn parser_accepts_all_value_syntaxes() {
    for a in [
        &["--agent", "cursor"][..],
        &["--agent=cursor"][..],
        &["-a", "cursor"][..],
        &["-a=cursor"][..],
        &["-acursor"][..],
    ] {
        let p = parse(a, false);
        assert_eq!(p.values, json!({"agent": ["cursor"]}), "{a:?}");
        assert!(p.positionals.is_empty(), "{a:?}");
        assert!(p.unknown.is_empty(), "{a:?}");
        assert!(p.errors.is_empty(), "{a:?}");
    }
}

#[test]
fn parser_collects_space_list_values_and_positionals() {
    let p = parse(&["--agent", "a", "b", "-g", "src"], false);
    assert_eq!(p.values, json!({"agent": ["a", "b"], "global": true}));
    assert_eq!(p.positionals, ["src"]);
    assert!(p.errors.is_empty());
}

#[test]
fn parser_equals_list_form_stops_at_next_argument() {
    let p = parse(&["--agent=a", "src"], false);
    assert_eq!(p.values, json!({"agent": ["a"]}));
    assert_eq!(p.positionals, ["src"]);
    assert_eq!(
        parse(&["--agent=a", "--agent", "b", "c"], false).values,
        json!({"agent": ["a", "b", "c"]})
    );
}

#[test]
fn parser_keeps_equals_and_leading_dash_inside_values() {
    assert_eq!(
        parse(&["--metadata={\"a\":\"b=c\"}"], false).values,
        json!({"metadata": ["{\"a\":\"b=c\"}"]})
    );
    assert_eq!(
        parse(&["--agent=-x"], false).values,
        json!({"agent": ["-x"]})
    );
}

#[test]
fn parser_expands_grouped_switches() {
    assert_eq!(
        parse(&["-gy"], false).values,
        json!({"global": true, "yes": true})
    );
}

#[test]
fn parser_makes_every_argument_after_double_dash_positional() {
    let p = parse(&["--agent", "a", "--", "b", "--global"], false);
    assert_eq!(p.values, json!({"agent": ["a"]}));
    assert_eq!(p.positionals, ["b", "--global"]);
    assert!(p.unknown.is_empty() && p.errors.is_empty());
}

#[test]
fn parser_reports_missing_values() {
    let p = parse(&["--agent", "-y"], false);
    assert_eq!(p.values, json!({}));
    assert_eq!(messages(&p), ["--agent requires an agent name"]);
    assert_eq!(
        messages(&parse(&["--agent="], false)),
        ["--agent requires an agent name"]
    );
    assert_eq!(
        messages(&parse(&["-a"], false)),
        ["-a requires an agent name"]
    );
    assert_eq!(
        messages(&parse(&["--metadata"], false)),
        ["--metadata requires a JSON value"]
    );
}

#[test]
fn parser_rejects_values_on_boolean_options() {
    let p = parse(&["--global=true", "src"], false);
    assert_eq!(p.values, json!({}));
    assert_eq!(p.positionals, ["src"]);
    assert_eq!(messages(&p), ["--global does not take a value"]);
}

#[test]
fn parser_rejects_unknown_options_by_default() {
    let p = parse(&["--force", "src", "--frozen-lockfile=1", "-gz"], false);
    assert_eq!(p.values, json!({"global": true}));
    assert_eq!(p.positionals, ["src"]);
    assert_eq!(p.unknown, ["--force", "--frozen-lockfile", "-z"]);
    assert_eq!(
        messages(&p),
        [
            "Unknown option: --force",
            "Unknown option: --frozen-lockfile",
            "Unknown option: -z"
        ]
    );
}

#[test]
fn parser_allows_unknown_options_when_requested() {
    let p = parse(&["--force", "src", "--frozen-lockfile=1"], true);
    assert_eq!(p.positionals, ["src"]);
    assert_eq!(p.unknown, ["--force", "--frozen-lockfile"]);
    assert_eq!(p.values, json!({}));
    assert!(p.errors.is_empty());
}

#[test]
fn parser_accepts_color_switches_without_values() {
    let p = parse(&["--color", "--no-color", "src"], false);
    assert_eq!(p.values, json!({}));
    assert_eq!(p.positionals, ["src"]);
    assert!(p.unknown.is_empty(), "unknown: {:?}", p.unknown);
    assert!(p.errors.is_empty());
    assert_eq!(
        messages(&parse(&["--color=always"], false)),
        ["--color does not take a value"]
    );
    assert_eq!(
        messages(&parse(&["--no-color=1"], false)),
        ["--no-color does not take a value"]
    );
}

#[test]
fn parser_rejects_prototype_property_names_not_in_spec() {
    let p = parse(&["--__proto__", "x"], false);
    assert_eq!(p.unknown, ["--__proto__"]);
    assert_eq!(messages(&p), ["Unknown option: --__proto__"]);
    let p2 = parse(&["--toString=1"], false);
    assert_eq!(p2.unknown, ["--toString"]);
    assert_eq!(messages(&p2), ["Unknown option: --toString"]);
}

#[test]
fn parser_enforces_single_string_option() {
    let p = parse(&["--source", "one"], false);
    assert_eq!(p.values, json!({"source": "one"}));
    assert!(p.errors.is_empty());
    let dup = parse(
        &["-s", "one", "--source", "two", "--source", "three"],
        false,
    );
    assert_eq!(dup.values, json!({"source": "one"}));
    assert_eq!(messages(&dup), ["Only one --source value can be provided"]);
}

#[test]
fn verify_returns_parsed_valid_values_and_positionals() {
    let p = verify_cli_args(
        &args(&["-g", "--source", "repo", "skill-a"]),
        &spec(),
        &ParseCliArgsOptions::default(),
    )
    .unwrap();
    assert_eq!(p.values, json!({"global": true, "source": "repo"}));
    assert_eq!(p.positionals, ["skill-a"]);
    assert!(p.unknown.is_empty() && p.errors.is_empty());
}

#[test]
fn verify_returns_first_invalid_option_error() {
    for (a, expected) in [
        (&["--wat"][..], "Unknown option: --wat"),
        (&["--global=true"][..], "--global does not take a value"),
        (&["--agent"][..], "--agent requires an agent name"),
        (
            &["--source", "a", "--source", "b"][..],
            "Only one --source value can be provided",
        ),
    ] {
        let r = verify_cli_args(&args(a), &spec(), &ParseCliArgsOptions::default());
        assert_eq!(r.unwrap_err().message, expected, "{a:?}");
    }
}

#[test]
fn error_returning_command_parsers_report_unknown_options() {
    let add = parse_add_options(&args(&["owner/repo", "--dry-run", "-z"]));
    assert_eq!(
        add.errors
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>(),
        ["Unknown option: --dry-run", "Unknown option: -z"]
    );
    assert_eq!(add.source, ["owner/repo"]);
    let find = parse_find_options(&args(&["react", "--global"])).unwrap();
    assert_eq!(find.errors[0].message, "Unknown option: --global");
    assert_eq!(find.query, "react");
    let use_args = parse_use_options(&args(&["owner/repo", "--wat"])).unwrap();
    assert_eq!(use_args.errors[0].message, "Unknown option: --wat");
    assert_eq!(use_args.source, ["owner/repo"]);
}

#[test]
fn throwing_command_parsers_reject_unknown_options() {
    assert_eq!(
        parse_init_options(&args(&["--global"]))
            .unwrap_err()
            .message,
        "Unknown option: --global"
    );
    assert_eq!(
        parse_install_options(&args(&["--global"]))
            .unwrap_err()
            .message,
        "Unknown option: --global"
    );
    assert_eq!(
        parse_list_options(&args(&["--all"])).unwrap_err().message,
        "Unknown option: --all"
    );
    assert_eq!(
        parse_remove_options(&args(&["--dry-run"]))
            .unwrap_err()
            .message,
        "Unknown option: --dry-run"
    );
    assert_eq!(
        parse_sync_options(&args(&["--force"])).unwrap_err().message,
        "Unknown option: --force"
    );
    assert_eq!(
        parse_update_options(&args(&["--dry-run"]))
            .unwrap_err()
            .message,
        "Unknown option: --dry-run"
    );
}

#[test]
fn parses_install_options_and_negated_frozen_lockfile() {
    let p = parse_install_options(&args(&[
        "-a",
        "claude-code",
        "--dry-run",
        "--frozen-lockfile",
        "--force",
    ]))
    .unwrap();
    assert_eq!(p.agent.unwrap(), ["claude-code"]);
    assert!(p.dry_run && p.frozen_lockfile && p.force);
    assert!(!p.no_config && !p.no_telemetry);
    let neg = parse_install_options(&args(&["--no-frozen-lockfile"])).unwrap();
    assert!(!neg.frozen_lockfile);
    assert!(neg.agent.is_none() && !neg.dry_run && !neg.force);
}

#[test]
fn parses_init_name_and_double_dash_name() {
    assert_eq!(parse_init_options(&[]).unwrap().name, None);
    assert_eq!(
        parse_init_options(&args(&["my-skill"]))
            .unwrap()
            .name
            .as_deref(),
        Some("my-skill")
    );
    assert_eq!(
        parse_init_options(&args(&["--", "-my-skill"]))
            .unwrap()
            .name
            .as_deref(),
        Some("-my-skill")
    );
}

#[test]
fn parses_add_equals_syntax_for_skill_and_agent() {
    let r = parse_add_options(&args(&["owner/repo", "--skill=foo"]));
    assert!(r.errors.is_empty());
    assert_eq!(r.source, ["owner/repo"]);
    assert_eq!(r.options.skill.unwrap(), ["foo"]);
    let r2 = parse_add_options(&args(&["--agent=claude-code", "owner/repo"]));
    assert_eq!(r2.source, ["owner/repo"]);
    assert_eq!(r2.options.agent.unwrap(), ["claude-code"]);
    assert!(r2.errors.is_empty());
}
