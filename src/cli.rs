//! CLI entry: routing, banner, help (mirrors `src/cli`).
use crate::agents::detect::is_running_in_agent;
use crate::commands::add::add::{parse_add_options, run_add};
use crate::commands::completions::run_completions;
use crate::commands::config::run_config;
use crate::commands::find::{parse_find_options, run_find};
use crate::commands::init::{parse_init_options, run_init};
use crate::commands::install::{parse_install_options, run_install_from_lock};
use crate::commands::list::{parse_list_options, run_list};
use crate::commands::migrate::run_migrate;
use crate::commands::remove::{parse_remove_options, run_remove};
use crate::commands::specs::config_specs;
use crate::commands::sync::{parse_sync_options, run_sync};
use crate::commands::update::update::{parse_update_options, run_update};
use crate::commands::use_::{parse_use_options, run_use, use_help};
use crate::config::cli::{load_cli_config, LoadCliConfigOptions};
use crate::diagnostics::{format_error, Diagnostic, Result as DiagResult};
use crate::types::SkillsConfig;
use crate::ui::color::{color_enabled, BOLD, DIM, GRAYS, RESET, TEXT};
use crate::utils::args::{verify_cli_args, ParseCliArgsOptions};
use std::io::IsTerminal;
use std::path::PathBuf;

/// Logo lines (`LOGO_LINES` in `cli`).
pub const BANNER: &str = "███████╗██╗  ██╗██╗██╗     ██╗     ███████╗\n\
██╔════╝██║ ██╔╝██║██║     ██║     ██╔════╝\n\
███████╗█████╔╝ ██║██║     ██║     ███████╗\n\
╚════██║██╔═██╗ ██║██║     ██║     ╚════██║\n\
███████║██║  ██╗██║███████╗███████╗███████║\n\
╚══════╝╚═╝  ╚═╝╚═╝╚══════╝╚══════╝╚══════╝";

fn bold(s: &str) -> String {
    if color_enabled() {
        format!("{BOLD}{s}{RESET}")
    } else {
        s.to_string()
    }
}
fn dim(s: &str) -> String {
    if color_enabled() {
        format!("{DIM}{s}{RESET}")
    } else {
        s.to_string()
    }
}
fn text(s: &str) -> String {
    if color_enabled() {
        format!("{TEXT}{s}{RESET}")
    } else {
        s.to_string()
    }
}

fn show_logo() {
    println!();
    for (i, line) in BANNER.lines().enumerate() {
        if color_enabled() {
            println!("{}{}{}", GRAYS[i], line, RESET);
        } else {
            println!("{line}");
        }
    }
}

/// `(command, argument, description)` rows of the banner, by group.
const BANNER_GROUPS: &[&[(&str, &str, &str)]] = &[
    &[
        ("add", "<package>", "Add a new skill"),
        ("use", "<package>@<skill>", "Use a skill without installing"),
        ("remove", "", "Remove installed skills"),
        ("list", "", "List installed skills"),
        ("find", "[query]", "Search for skills"),
    ],
    &[
        ("update", "", "Update installed skills"),
        (
            "migrate",
            "",
            "Migrate legacy agent skills to .agents/skills",
        ),
    ],
    &[
        ("install", "", "Restore from skills-lock.json"),
        ("init", "[name]", "Create a new skill"),
        ("sync", "", "Sync skills from node_modules"),
        ("config", "", "View and edit YAML configuration"),
    ],
];

fn show_banner() {
    let row_width = |command: &str, arg: &str| {
        let arg_width = if arg.is_empty() { 0 } else { arg.len() + 1 };
        "skills ".len() + command.len() + arg_width
    };
    let width = BANNER_GROUPS
        .iter()
        .flat_map(|group| group.iter())
        .map(|(command, arg, _)| row_width(command, arg))
        .max()
        .unwrap_or(0);

    show_logo();
    println!();
    println!("{}", dim("The open agent skills ecosystem"));
    for group in BANNER_GROUPS {
        println!();
        for (command, arg, description) in *group {
            let mut row = format!("{} {}", dim("skills"), text(command));
            if !arg.is_empty() {
                row.push_str(&format!(" {}", dim(arg)));
            }
            let pad = " ".repeat(width - row_width(command, arg) + 2);
            println!("  {row}{pad}{}", dim(description));
        }
    }
    println!();
    println!("{} skills add vercel-labs/agent-skills", dim("try:"));
    println!();
    println!("Discover more skills at {}", text("https://skills.sh/"));
    println!();
}

pub fn print_help() {
    show_help();
}

fn show_help() {
    let examples: &[(&str, Option<&str>)] = &[
        ("skills add vercel-labs/agent-skills", None),
        (
            "skills use vercel-labs/agent-skills@vercel-optimize | claude",
            None,
        ),
        (
            "skills use vercel-labs/agent-skills --skill vercel-optimize --agent claude-code",
            None,
        ),
        ("skills add vercel-labs/agent-skills -g", None),
        (
            "skills add vercel-labs/agent-skills --agent claude-code cursor",
            None,
        ),
        (
            "skills add vercel-labs/agent-skills --skill pr-review commit",
            None,
        ),
        (
            "skills add vercel-labs/agent-skills --json -y",
            Some("JSON output"),
        ),
        ("skills remove", Some("interactive remove")),
        ("skills remove web-design", Some("remove by name")),
        ("skills rm --global frontend-design", None),
        ("skills list", Some("list project skills")),
        ("skills ls -g", Some("list global skills")),
        ("skills ls -a claude-code", Some("filter by agent")),
        ("skills ls --json", Some("JSON output")),
        ("skills find", Some("interactive search")),
        ("skills find upstream", Some("search by keyword")),
        (
            "skills find react --owner vercel",
            Some("search within an owner"),
        ),
        ("skills update", None),
        ("skills update my-skill", Some("update a single skill")),
        ("skills update -g", Some("update global skills only")),
        (
            "skills migrate --dry-run",
            Some("preview legacy skill migration"),
        ),
        ("skills migrate -g -y", Some("migrate global legacy skills")),
        ("skills install", Some("restore from skills-lock.json")),
        ("skills init my-skill", None),
        ("skills sync", Some("sync from node_modules")),
        ("skills sync -y", Some("sync without prompts")),
        ("skills config", Some("show effective configuration")),
        (
            "skills config set -g scope global",
            Some("set global default scope"),
        ),
    ];
    let example_width = examples
        .iter()
        .filter(|(_, d)| d.is_some())
        .map(|(c, _)| c.len())
        .max()
        .unwrap_or(0);
    let formatted_examples = examples
        .iter()
        .map(|(command, description)| {
            let comment = match description {
                Some(d) => format!(
                    "{}{}",
                    " ".repeat(example_width - command.len() + 2),
                    dim(&format!("# {d}"))
                ),
                None => String::new(),
            };
            format!("  {} {}{}", dim("$"), command, comment)
        })
        .collect::<Vec<_>>()
        .join("\n");

    let help = format!(
        r#"
{u} skills <command> [options]

{manage}
  add <package>           Add a skill package (alias: a)
                          e.g. vercel-labs/agent-skills
                               notion
                               https://notion.so/<skill-page>
                               https://github.com/vercel-labs/agent-skills
  use <package>@<skill>   Generate a prompt for using one skill without installing it
  remove [skills]         Remove installed skills
  list, ls                List installed skills
  find [query]            Search for skills interactively

{find_options}
  --owner <owner>         Search only repositories from a GitHub owner

{updates}
  check [skills...]       Check for updates and local changes without installing
  update [skills...]      Update skills to latest versions (alias: upgrade)
  migrate                 Copy legacy agent skills into .agents/skills

{migrate_options}
  -g, --global           Migrate global skills into ~/.agents/skills
  --dry-run              Show planned copies and symlink cleanups without changing files
  -y, --yes              Skip confirmation prompts
  --all                  Include untracked legacy skills alongside locked skills
  --json                 Output results as JSON (machine-readable, no ANSI codes)

{update_options}
  -g, --global           Update global skills only
  -p, --project          Update project skills only
  -y, --yes              Skip scope prompt (auto-detect: project if in a project, else global)
  --source <source>      Only check or update skills from this lock source
  --prune                Remove verified project skills deleted upstream
  --discover             Install new skills from tracked Git sources
  --bypass-audit         Skip skills.sh security audit checks
  --json                 Output check or update results as JSON (update requires -y)

{project}
  install                 Restore skills from skills-lock.json (alias: i)
                          With a package, works like add
  init [name]             Initialize a skill (creates <name>/SKILL.md or ./SKILL.md)
  sync                    Sync skills from node_modules into agent directories
  config [subcommand]     View, edit, and validate local/global YAML configuration

{install_options}
  -a, --agent <agents>   Link to these agents (default: last selected, else detected)
  --copy                 Copy skills into agent directories instead of linking them
  --dry-run              Show what would be restored without installing anything
  --frozen-lockfile      Fail instead of changing skills-lock.json (default in CI)
  --no-frozen-lockfile   Allow skills-lock.json to change in CI
  --force                Reinstall skills that are already installed

{add_options}
  -g, --global           Install skill globally (user-level) instead of project-level
  -p, --project          Install skill to the current project (overrides scope: global)
  -a, --agent <agents>   Specify agents to install to (use '*' for all agents)
  -s, --skill <skills>   Specify skill names or glob patterns (use '*' for all skills)
  -l, --list             List available skills in the repository without installing
  -y, --yes              Skip confirmation prompts
  --copy                 Copy files instead of symlinking to agent directories
  --symlink              Symlink to agent directories (overrides mode: copy)
  --rename <name>        Install the one selected skill under a new name
  --metadata <json>      Attach valid JSON metadata to the install
  --subagent <names>     Install to Eve subagents (use 'root' for the root agent)
  --all                  Shorthand for --skill '*' --agent '*' -y
  --exclude <skills>     Skip skill names or glob patterns
  --full-depth           Search all subdirectories even when a root SKILL.md exists
  --no-full-depth        Disable full-depth discovery (overrides fullDepth: true)
  --no-lockfile          Skip writing skills-lock.json or the global lock file
  --no-config            Ignore YAML config files
  --json                 Output results as JSON (machine-readable, no ANSI codes)
  -q, --quiet            Suppress informational output
  --audit                Run skills.sh security audit checks (overrides audit: false)
  --bypass-audit         Skip skills.sh security audit checks
  --gitignore            Add project-scoped installed skill paths to .gitignore
  --no-gitignore         Do not modify .gitignore (overrides gitignore: always)

{use_options}
  -s, --skill <skill>    Specify the skill to use
  -a, --agent <agent>    Start one supported agent interactively
  --full-depth           Search all subdirectories even when a root SKILL.md exists
  --bypass-audit         Skip skills.sh security audit checks

{remove_options}
  -g, --global           Remove from global scope
  -a, --agent <agents>   Remove from specific agents (omit to clean all agent links)
  -s, --skill <skills>   Specify skills to remove (use '*' for all skills)
  -y, --yes              Skip confirmation prompts
  -q, --quiet            Suppress informational output
  --json                 Output results as JSON (requires skill names or --all, and -y)
  --all                  Remove every installed skill (-y implied). Do not combine with named skills.

{sync_options}
  -a, --agent <agents>   Specify agents to install to (use '*' for all agents)
  -y, --yes              Skip confirmation prompts
  --copy                 Copy skills instead of linking them to node_modules
  --dry-run              Show what would change without changing anything
  --no-cleanup           Keep skills whose package no longer ships them
  --no-remote            Skip git sources listed in package.json skills fields
  --frozen-lockfile      Fail instead of changing skills-lock.json (default in CI)
  --no-frozen-lockfile   Allow skills-lock.json to change in CI
  --gitignore [mode]     Manage .gitignore for synced skills: auto, always, never (default: auto)
  --no-gitignore         Do not modify .gitignore
  -r, --recursive        Also sync the dependencies of each workspace package
  --include <patterns>   Only sync matching packages (<pkg>) or skills (<pkg>#<skill>)
  --exclude <patterns>   Skip matching packages (<pkg>) or skills (<pkg>#<skill>)

{list_options_list}
  -g, --global           List global skills (default: project)
  -a, --agent <agents>   Filter by specific agents
  --json                 Output as JSON (machine-readable, no ANSI codes)

{options}
  --help, -h              Show this help message
  --version, -v           Show version number

{examples_header}
{formatted_examples}

Discover more skills at {discover}
"#,
        u = bold("Usage:"),
        manage = bold("Manage Skills:"),
        find_options = bold("Find Options:"),
        updates = bold("Updates:"),
        migrate_options = bold("Migrate Options:"),
        update_options = bold("Update Options:"),
        project = bold("Project:"),
        install_options = bold("Install Options:"),
        add_options = bold("Add Options:"),
        use_options = bold("Use Options:"),
        remove_options = bold("Remove Options:"),
        sync_options = bold("Sync Options:"),
        list_options_list = bold("List Options:"),
        options = bold("Options:"),
        examples_header = bold("Examples:"),
        formatted_examples = formatted_examples,
        discover = text("https://skills.sh/"),
    );
    println!("{help}");
}

fn show_remove_help() {
    let dollar = dim("$");
    let comment = |s: &str| dim(&format!("# {s}"));
    let help = format!(
        r#"
{u} skills remove [skills...] [options]

{description}
  Remove installed skills from agents. If no skill names are provided,
  an interactive selection menu will be shown.

{arguments}
  skills            Optional skill names to remove (space-separated)

{options}
  -g, --global       Remove from global scope (~/) instead of project scope
  -a, --agent        Remove from specific agents (omit to clean all agent links)
  -s, --skill        Specify skills to remove (use '*' for all skills)
  -y, --yes          Skip confirmation prompts
  -q, --quiet        Suppress informational output
  --json             Output results as JSON (requires skill names or --all, and -y)
  --all              Remove every installed skill (-y implied). Do not combine with named skills.

{examples_header}
  {dollar} skills remove                           {c1}
  {dollar} skills remove my-skill                   {c2}
  {dollar} skills remove skill1 skill2 -y           {c3}
  {dollar} skills remove --global my-skill          {c4}
  {dollar} skills rm my-skill --agent claude-code   {c5}
  {dollar} skills remove --all                      {c6}
  {dollar} skills remove --skill '*' -a cursor      {c7}

Discover more skills at {discover}
"#,
        u = bold("Usage:"),
        description = bold("Description:"),
        arguments = bold("Arguments:"),
        options = bold("Options:"),
        examples_header = bold("Examples:"),
        dollar = dollar,
        c1 = comment("interactive selection"),
        c2 = comment("remove specific skill"),
        c3 = comment("remove multiple skills"),
        c4 = comment("remove from global scope"),
        c5 = comment("remove from specific agent"),
        c6 = comment("remove all skills"),
        c7 = comment("remove all skills from cursor"),
        discover = text("https://skills.sh/"),
    );
    println!("{help}");
}

fn report(error: &Diagnostic) -> i32 {
    eprintln!("Error: {}", format_error(error));
    1
}

fn finish(result: DiagResult<i32>) -> i32 {
    match result {
        Ok(code) => code,
        Err(error) => report(&error),
    }
}

fn load(
    args: &[String],
    no_config: bool,
    audit_override: Option<bool>,
) -> DiagResult<SkillsConfig> {
    load_cli_config(
        args,
        &LoadCliConfigOptions {
            no_config,
            audit_override,
            ..Default::default()
        },
    )
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn run(args: &[String]) -> i32 {
    // Ctrl+C during cooked phases (spinner/clone) must not strand a hidden
    // cursor; prompts in raw mode receive ^C as a byte instead. See prompts.
    crate::ui::prompts::install_sigint_restore();
    if args.is_empty() {
        if !is_running_in_agent() {
            show_banner();
        }
        return 0;
    }

    let command = args[0].as_str();
    let rest: &[String] = &args[1..];

    if command == "--version" || command == "-v" {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    if command == "--help" || command == "-h" {
        print_help();
        return 0;
    }

    // Subcommand --help/-h short-circuits before dispatch (see cli).
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        return match command {
            "remove" | "rm" | "r" => {
                show_remove_help();
                0
            }
            "config" => finish(run_config(&["--help".to_string()], &cwd())),
            _ => {
                print_help();
                0
            }
        };
    }

    if command == "list" || command == "ls" {
        if let Err(error) = load(rest, false, None) {
            return report(&error);
        }
        if let Err(error) = parse_list_options(rest) {
            return report(&error);
        }
        return finish(run_list(rest));
    }

    if command == "completions" {
        return finish(run_completions(rest));
    }

    if command == "config" {
        // Mirror CONFIG_OPTIONS validation; run_config re-parses.
        let specs = config_specs();
        if let Err(error) = verify_cli_args(rest, &specs, &ParseCliArgsOptions::default()) {
            return report(&error);
        }
        return finish(run_config(rest, &cwd()));
    }

    let in_agent = is_running_in_agent();
    run_command(command, rest, in_agent)
}

fn run_command(command: &str, rest: &[String], in_agent: bool) -> i32 {
    match command {
        "find" | "search" | "f" | "s" => {
            let parsed = match parse_find_options(rest) {
                Ok(parsed) => parsed,
                Err(error) => return report(&error),
            };
            if parsed.errors.is_empty() {
                if let Err(error) = load(rest, false, None) {
                    return report(&error);
                }
                // Only the interactive picker opens with the logo.
                if parsed.query.is_empty() && std::io::stdin().is_terminal() && !in_agent {
                    show_logo();
                    println!();
                }
            }
            finish(run_find(rest))
        }
        "init" => {
            if let Err(error) = parse_init_options(rest) {
                return report(&error);
            }
            if !in_agent {
                show_logo();
            }
            println!();
            finish(run_init(rest))
        }
        "experimental_install" => {
            let options = match parse_install_options(rest) {
                Ok(options) => options,
                Err(error) => return report(&error),
            };
            if let Err(error) = load(rest, options.no_config, None) {
                return report(&error);
            }
            if !in_agent {
                show_logo();
            }
            finish(run_install_from_lock(rest))
        }
        "i" | "install" | "a" | "add" => {
            let parsed = parse_add_options(rest);
            // `skills install` with no source restores skills-lock.json.
            if (command == "i" || command == "install") && parsed.source.is_empty() {
                let options = match parse_install_options(rest) {
                    Ok(options) => options,
                    Err(error) => return report(&error),
                };
                if let Err(error) = load(rest, options.no_config, None) {
                    return report(&error);
                }
                if !in_agent {
                    show_logo();
                }
                return finish(run_install_from_lock(rest));
            }
            if !parsed.errors.is_empty() {
                for error in &parsed.errors {
                    eprintln!("Error: {}", format_error(error));
                }
                // JSON mode promises exactly one JSON value on stdout.
                if parsed.options.json == Some(true) {
                    println!("[]");
                }
                return 1;
            }
            if !in_agent && parsed.options.json != Some(true) && parsed.options.quiet != Some(true)
            {
                show_logo();
            }
            if let Err(error) = load(
                rest,
                parsed.options.no_config.unwrap_or(false),
                parsed.options.audit,
            ) {
                return report(&error);
            }
            finish(run_add(&parsed.source, &parsed.options))
        }
        "use" => {
            let parsed = match parse_use_options(rest) {
                Ok(parsed) => parsed,
                Err(error) => return report(&error),
            };
            let audit_override = if parsed.options.audit {
                Some(true)
            } else if parsed.options.bypass_audit {
                Some(false)
            } else {
                None
            };
            if let Err(error) = load(rest, parsed.options.no_config, audit_override) {
                return report(&error);
            }
            if !parsed.errors.is_empty() {
                // upstream runUse fail(): bare formatError per diagnostic, no prefix.
                for error in &parsed.errors {
                    eprintln!("{}", format_error(error));
                    if error.code == "SKILLS_MISSING_ARGUMENT" {
                        eprintln!("\n{}", use_help());
                    }
                }
                return 1;
            }
            match run_use(&parsed.source, &parsed.options) {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("{}", format_error(&error));
                    if error.code == "SKILLS_MISSING_ARGUMENT" {
                        eprintln!("\n{}", use_help());
                    }
                    1
                }
            }
        }
        "remove" | "rm" | "r" => {
            let (skills, options) = match parse_remove_options(rest) {
                Ok(parsed) => parsed,
                Err(error) => return report(&error),
            };
            if let Err(error) = load(rest, options.no_config, None) {
                return report(&error);
            }
            finish(run_remove(&skills, &options))
        }
        "sync" | "experimental_sync" => {
            let options = match parse_sync_options(rest) {
                Ok(options) => options,
                Err(error) => return report(&error),
            };
            if let Err(error) = load(rest, options.no_config, None) {
                return report(&error);
            }
            if !in_agent {
                show_logo();
            }
            finish(run_sync(rest, &options))
        }
        "check" | "update" | "upgrade" => {
            let audit_override = if rest.iter().any(|a| a == "--audit") {
                Some(true)
            } else if rest.iter().any(|a| a == "--bypass-audit") {
                Some(false)
            } else {
                None
            };
            if let Err(error) = load(rest, false, audit_override) {
                return report(&error);
            }
            if let Err(error) = parse_update_options(rest) {
                return report(&error);
            }
            let mode = if command == "check" {
                "check"
            } else {
                "update"
            };
            finish(run_update(rest, mode))
        }
        "migrate" => {
            let no_config = rest.iter().any(|a| a == "--no-config");
            let config = match load(rest, no_config, None) {
                Ok(config) => config,
                Err(error) => return report(&error),
            };
            match run_migrate(rest, Some(&config)) {
                Ok(code) => code,
                Err(error) => report(&error),
            }
        }
        _ => {
            println!(
                "{}",
                format_error(&Diagnostic::new(
                    "SKILLS_UNKNOWN_COMMAND",
                    format!("Unknown command: {command}"),
                ))
            );
            1
        }
    }
}
