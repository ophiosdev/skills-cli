//! Ported from referenences/vendor/skills/src/commands/parse-remove-options.test.ts.
use skills::commands::remove::{parse_remove_options, RemoveOptions};

fn parse(args: &[&str]) -> Result<(Vec<String>, RemoveOptions), skills::diagnostics::Diagnostic> {
    parse_remove_options(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
}

#[test]
fn parses_positional_skill_names_and_yes() {
    let (skills, options) = parse(&["skill-one", "skill-two", "-y"]).unwrap();
    assert_eq!(skills, ["skill-one", "skill-two"]);
    assert!(options.yes);
    assert!(!options.global && !options.all && !options.quiet && !options.lockfile);
}

#[test]
fn parses_skill_flag_and_global_scope() {
    let (skills, options) = parse(&["--skill", "skill-one", "skill-two", "-g"]).unwrap();
    assert_eq!(skills, ["skill-one", "skill-two"]);
    assert!(options.global);
    let (skills2, options2) = parse(&["-s", "skill-one", "-g"]).unwrap();
    assert_eq!(skills2, ["skill-one"]);
    assert!(options2.global);
}

#[test]
fn skill_flag_does_not_drop_following_name_with_all() {
    let (skills, options) = parse(&["--skill", "agent-thread-visualizer", "--all", "-y"]).unwrap();
    assert_eq!(skills, ["agent-thread-visualizer"]);
    assert!(options.all);
    assert!(options.yes);
}

#[test]
fn all_implies_yes() {
    let (skills, options) = parse(&["--all"]).unwrap();
    assert!(skills.is_empty());
    assert!(options.all);
    assert!(options.yes);
}

#[test]
fn rejects_unknown_long_option() {
    assert_eq!(
        parse(&["--dry-run", "skill-one", "-y"])
            .unwrap_err()
            .message,
        "Unknown option: --dry-run"
    );
}

#[test]
fn rejects_misspelled_agent_option() {
    assert_eq!(
        parse(&["--agnet", "claude-code", "skill-one", "-y"])
            .unwrap_err()
            .message,
        "Unknown option: --agnet"
    );
}

#[test]
fn rejects_unknown_short_option() {
    assert_eq!(
        parse(&["-z", "skill-one"]).unwrap_err().message,
        "Unknown option: -z"
    );
}
