//! Shell completions (`skills completions <shell>`). Mirror only: this module
//! never parses skills argv. The clap tree is built from each command's
//! `OptionSpec` list, so completion flags cannot drift from the real parser.
use crate::commands::add::add::add_specs;
use crate::commands::args::OptionSpec;
use crate::commands::config::config_specs;
use crate::commands::find::find_specs;
use crate::commands::install::install_specs;
use crate::commands::list::list_specs;
use crate::commands::remove::remove_specs;
use crate::commands::sync::sync_specs;
use crate::commands::update::update::update_specs;
use crate::commands::use_::use_specs;
use crate::diagnostics::{Diagnostic, Result};
use clap::{Arg, ArgAction, Command};
use clap_complete::{generate, Shell};
use clap_complete_nushell::Nushell;
use std::io;

const SHELL_NAMES: &str = "bash, elvish, fish, nushell, powershell, zsh";

fn value_name(spec: &OptionSpec) -> String {
    spec.name.replace('-', "_").to_uppercase()
}

fn arg_from_spec(spec: &OptionSpec) -> Arg {
    let mut arg = Arg::new(spec.name.clone()).long(spec.name.clone());
    if let Some(short) = &spec.short {
        if let Some(c) = short.chars().next() {
            arg = arg.short(c);
        }
    }
    arg = match spec.ty.as_str() {
        "boolean" => arg.action(ArgAction::SetTrue),
        "list" => arg.action(ArgAction::Append).value_name(value_name(spec)),
        _ => arg.action(ArgAction::Set).value_name(value_name(spec)),
    };
    // shortcut: sync `--gitignore` takes an optional value; bare means `always`
    // (see the normalization in `parse_sync_options`).
    if spec.name == "gitignore" && spec.ty == "string" {
        arg = arg.num_args(0..=1).default_missing_value("always");
    }
    arg
}

fn args_from_specs(specs: &[OptionSpec]) -> Vec<Arg> {
    specs
        .iter()
        // clap adds `--help` itself; specs carry it for the hand parser.
        .filter(|s| s.name != "help")
        .map(arg_from_spec)
        .collect()
}

fn positional(name: &'static str, multi: bool) -> Arg {
    let arg = Arg::new(name).value_name(name.to_uppercase());
    if multi {
        arg.num_args(0..)
    } else {
        arg.num_args(0..=1)
    }
}

fn subcommand(
    name: &'static str,
    about: &'static str,
    specs: Vec<OptionSpec>,
    aliases: &[&'static str],
    positional: Option<Arg>,
) -> Command {
    let mut cmd = Command::new(name)
        .about(about)
        .args(args_from_specs(&specs))
        .aliases(aliases.iter().copied());
    if let Some(arg) = positional {
        cmd = cmd.arg(arg);
    }
    cmd
}

fn config_command() -> Command {
    let leaf = |name: &'static str, aliases: &[&'static str], positional: Option<Arg>| {
        let mut cmd = Command::new(name).aliases(aliases.iter().copied());
        if let Some(arg) = positional {
            cmd = cmd.arg(arg);
        }
        cmd
    };
    Command::new("config")
        .about("View, edit, and validate YAML configuration")
        .args(args_from_specs(&config_specs()))
        .subcommand(leaf("list", &["ls"], None))
        .subcommand(leaf("get", &[], Some(positional("key", false))))
        .subcommand(leaf("set", &[], Some(positional("key", true))))
        .subcommand(leaf(
            "unset",
            &["rm", "delete"],
            Some(positional("key", false)),
        ))
        .subcommand(leaf("edit", &[], None))
        .subcommand(leaf("path", &[], None))
        .subcommand(leaf("init", &[], None))
        .subcommand(leaf("validate", &["check"], None))
}

pub(crate) fn completions_command() -> Command {
    Command::new("skills")
        .version(env!("CARGO_PKG_VERSION"))
        .disable_version_flag(true)
        .disable_help_subcommand(true)
        .arg(
            Arg::new("version")
                .short('v')
                .long("version")
                .action(ArgAction::Version)
                .help("Show version number"),
        )
        .subcommand(subcommand(
            "add",
            "Add a skill package",
            add_specs(),
            &["a"],
            Some(positional("package", true)),
        ))
        .subcommand(subcommand(
            "use",
            "Generate a prompt for using one skill without installing it",
            use_specs(),
            &[],
            Some(positional("package", false)),
        ))
        .subcommand(subcommand(
            "remove",
            "Remove installed skills",
            remove_specs(),
            &["rm", "r"],
            Some(positional("skills", true)),
        ))
        .subcommand(subcommand(
            "list",
            "List installed skills",
            list_specs(),
            &["ls"],
            None,
        ))
        .subcommand(subcommand(
            "find",
            "Search for skills",
            find_specs(),
            &["search", "f", "s"],
            Some(positional("query", true)),
        ))
        .subcommand(subcommand(
            "update",
            "Update installed skills",
            update_specs(),
            &["check", "upgrade"],
            Some(positional("skills", true)),
        ))
        .subcommand(subcommand(
            "install",
            "Restore skills from skills-lock.json",
            install_specs(),
            &["i"],
            None,
        ))
        // Legacy `experimental_install` alias intentionally absent: hidden
        // pre-1.9 name, completions should not advertise it.
        .subcommand(subcommand(
            "init",
            "Initialize a skill",
            Vec::new(),
            &[],
            Some(positional("name", false)),
        ))
        .subcommand(subcommand(
            "sync",
            "Sync skills from node_modules",
            sync_specs(),
            &["experimental_sync"],
            None,
        ))
        .subcommand(config_command())
}

pub fn run_completions(args: &[String]) -> Result<i32> {
    let Some(name) = args.first() else {
        return Err(Diagnostic::new(
            "SKILLS_MISSING_ARGUMENT",
            format!("Missing shell: expected one of: {SHELL_NAMES}"),
        ));
    };
    let mut cmd = completions_command();
    match name.as_str() {
        "bash" => generate(Shell::Bash, &mut cmd, "skills", &mut io::stdout()),
        "elvish" => generate(Shell::Elvish, &mut cmd, "skills", &mut io::stdout()),
        "fish" => generate(Shell::Fish, &mut cmd, "skills", &mut io::stdout()),
        // Nushell has its own generator crate; not a `Shell` variant.
        "nushell" => generate(Nushell, &mut cmd, "skills", &mut io::stdout()),
        "powershell" => generate(Shell::PowerShell, &mut cmd, "skills", &mut io::stdout()),
        "zsh" => generate(Shell::Zsh, &mut cmd, "skills", &mut io::stdout()),
        _ => {
            return Err(Diagnostic::new(
                "SKILLS_INVALID_OPTION_VALUE",
                format!("Unknown shell: {name} (expected one of: {SHELL_NAMES})"),
            ));
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_sub<'a>(cmd: &'a Command, name: &str) -> &'a Command {
        cmd.get_subcommands()
            .find(|c| c.get_name() == name)
            .unwrap_or_else(|| panic!("missing subcommand {name}"))
    }

    #[test]
    fn every_spec_flag_reaches_clap_tree() {
        let root = completions_command();
        let cases: &[(&str, Vec<OptionSpec>)] = &[
            ("add", add_specs()),
            ("use", use_specs()),
            ("remove", remove_specs()),
            ("list", list_specs()),
            ("find", find_specs()),
            ("update", update_specs()),
            ("install", install_specs()),
            ("sync", sync_specs()),
            ("config", config_specs()),
        ];
        for (name, specs) in cases {
            let sub = find_sub(&root, name);
            let longs: Vec<&str> = sub.get_arguments().filter_map(|a| a.get_long()).collect();
            for spec in specs.iter().filter(|s| s.name != "help") {
                assert!(
                    longs.contains(&spec.name.as_str()),
                    "{name} missing --{} in completions tree",
                    spec.name
                );
            }
        }
    }

    #[test]
    fn scripts_generate_for_all_shells() {
        for shell in [
            Shell::Bash,
            Shell::Elvish,
            Shell::Fish,
            Shell::PowerShell,
            Shell::Zsh,
        ] {
            let mut cmd = completions_command();
            let mut buf: Vec<u8> = Vec::new();
            generate(shell, &mut cmd, "skills", &mut buf);
            let script = String::from_utf8(buf).unwrap();
            assert!(script.len() > 500, "{shell:?} script suspiciously short");
            assert!(script.contains("skills"), "{shell:?} script lacks bin name");
            assert!(
                script.contains("agent"),
                "{shell:?} script lacks --agent flag"
            );
        }

        let mut cmd = completions_command();
        let mut buf: Vec<u8> = Vec::new();
        generate(Nushell, &mut cmd, "skills", &mut buf);
        let script = String::from_utf8(buf).unwrap();
        assert!(script.len() > 500, "nushell script suspiciously short");
        assert!(script.contains("skills"), "nushell script lacks bin name");
        assert!(
            script.contains("agent"),
            "nushell script lacks --agent flag"
        );
    }

    #[test]
    fn unknown_shell_is_diagnostic() {
        let err = run_completions(&["tcsh".to_string()]).unwrap_err();
        assert_eq!(err.code, "SKILLS_INVALID_OPTION_VALUE");
        let err = run_completions(&[]).unwrap_err();
        assert_eq!(err.code, "SKILLS_MISSING_ARGUMENT");
    }
}
