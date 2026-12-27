//! Shell completions (`skills completions <shell>`). Mirror only: this module
//! never parses skills argv. The clap tree is built from each command's
//! `OptionSpec` list, so completion flags cannot drift from the real parser.
use crate::commands::add::add::add_specs;
use crate::commands::args::OptionSpec;
use crate::commands::config::config_specs;
use crate::commands::find::find_specs;
use crate::commands::install::install_specs;
use crate::commands::list::list_specs;
use crate::commands::migrate::migrate_specs;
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
        // Visible, not hidden: clap_complete generators only emit visible
        // aliases, and this tree never renders real CLI help.
        .visible_aliases(aliases.iter().copied());
    if let Some(arg) = positional {
        cmd = cmd.arg(arg);
    }
    cmd
}

fn config_command() -> Command {
    let leaf = |name: &'static str, aliases: &[&'static str], positional: Option<Arg>| {
        // Config flags parse after the leaf too (`config set -g …`), so each
        // leaf carries the full config specs in the completion tree.
        let mut cmd = Command::new(name)
            .args(args_from_specs(&config_specs()))
            .visible_aliases(aliases.iter().copied());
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
            "migrate",
            "Migrate legacy agent skills",
            migrate_specs(),
            &[],
            None,
        ))
        .subcommand(subcommand(
            "install",
            "Restore skills from skills-lock.json",
            install_specs(),
            &["i"],
            Some(positional("source", true)),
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
        .subcommand(
            Command::new("completions")
                .about("Generate shell completion script")
                .arg(
                    Arg::new("shell")
                        .value_name("SHELL")
                        .required(true)
                        .value_parser(["bash", "elvish", "fish", "nushell", "powershell", "zsh"]),
                ),
        )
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
            ("migrate", migrate_specs()),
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
    fn tree_covers_aliases_config_leaves_and_completions_itself() {
        let root = completions_command();
        let visible = |name: &str| {
            find_sub(&root, name)
                .get_visible_aliases()
                .collect::<Vec<_>>()
        };
        assert!(visible("remove").contains(&"rm"));
        assert!(visible("remove").contains(&"r"));
        assert!(visible("list").contains(&"ls"));
        assert!(visible("update").contains(&"check"));
        assert!(visible("update").contains(&"upgrade"));
        assert!(visible("sync").contains(&"experimental_sync"));
        assert!(visible("find").contains(&"search"));

        // `completions` itself completes shell names.
        let completions = find_sub(&root, "completions");
        let shell_arg = completions
            .get_arguments()
            .find(|a| a.get_id() == "shell")
            .expect("completions shell positional");
        let values: Vec<String> = shell_arg
            .get_value_parser()
            .possible_values()
            .map(|values| values.map(|v| v.get_name().to_string()).collect())
            .unwrap_or_default();
        assert_eq!(
            values,
            ["bash", "elvish", "fish", "nushell", "powershell", "zsh"]
        );

        // Config flags parse after leaves (`config set -g …`).
        let config = find_sub(&root, "config");
        for leaf_name in [
            "list", "get", "set", "unset", "edit", "path", "init", "validate",
        ] {
            let leaf = find_sub(config, leaf_name);
            let longs: Vec<&str> = leaf.get_arguments().filter_map(|a| a.get_long()).collect();
            for flag in ["global", "local", "json", "force"] {
                assert!(longs.contains(&flag), "config {leaf_name} missing --{flag}");
            }
        }
        let unset = find_sub(config, "unset");
        let unset_aliases: Vec<&str> = unset.get_visible_aliases().collect();
        assert!(unset_aliases.contains(&"rm") && unset_aliases.contains(&"delete"));
        let validate = find_sub(config, "validate");
        assert!(validate
            .get_visible_aliases()
            .collect::<Vec<_>>()
            .contains(&"check"));
    }

    #[test]
    fn unknown_shell_is_diagnostic() {
        let err = run_completions(&["tcsh".to_string()]).unwrap_err();
        assert_eq!(err.code, "SKILLS_INVALID_OPTION_VALUE");
        let err = run_completions(&[]).unwrap_err();
        assert_eq!(err.code, "SKILLS_MISSING_ARGUMENT");
    }
}
