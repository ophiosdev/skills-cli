//! Shared per-command `OptionSpec` lists (single registry for parsers and completions).

use crate::utils::args::{bool_spec, spec, OptionSpec};

pub(crate) fn add_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("project", Some("p")),
        bool_spec("yes", Some("y")),
        bool_spec("list", Some("l")),
        bool_spec("all", None),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
        spec("skill", "list", Some("s"), Some("a skill name"), false),
        spec(
            "exclude",
            "list",
            None,
            Some("a skill name or pattern"),
            false,
        ),
        spec("metadata", "string", None, Some("a JSON value"), false),
        bool_spec("full-depth", None),
        bool_spec("no-full-depth", None),
        bool_spec("include-internal", None),
        bool_spec("no-include-internal", None),
        bool_spec("no-lockfile", None),
        bool_spec("no-config", None),
        bool_spec("json", None),
        bool_spec("quiet", Some("q")),
        bool_spec("copy", None),
        bool_spec("symlink", None),
        spec("subagent", "list", None, Some("a subagent name"), false),
        spec("rename", "string", None, Some("a skill name"), false),
        bool_spec("bypass-audit", None),
        bool_spec("audit", None),
        bool_spec("gitignore", None),
        bool_spec("no-gitignore", None),
    ]
}

pub(crate) fn config_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("local", Some("l")),
        bool_spec("global", Some("g")),
        bool_spec("json", None),
        bool_spec("force", None),
        bool_spec("help", Some("h")),
    ]
}

pub(crate) fn find_specs() -> Vec<OptionSpec> {
    vec![
        spec("owner", "string", None, Some("a GitHub owner"), false),
        bool_spec("no-config", None),
    ]
}

pub(crate) fn install_specs() -> Vec<OptionSpec> {
    vec![
        spec("agent", "list", Some("a"), Some("an agent name"), false),
        bool_spec("copy", None),
        bool_spec("dry-run", None),
        bool_spec("frozen-lockfile", None),
        bool_spec("no-frozen-lockfile", None),
        bool_spec("force", None),
        bool_spec("no-config", None),
    ]
}

pub(crate) fn list_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("project", Some("p")),
        bool_spec("json", None),
        bool_spec("no-config", None),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
    ]
}

pub(crate) fn migrate_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("dry-run", None),
        bool_spec("yes", Some("y")),
        bool_spec("all", None),
        bool_spec("json", None),
    ]
}

pub(crate) fn remove_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("project", Some("p")),
        bool_spec("yes", Some("y")),
        bool_spec("all", None),
        bool_spec("quiet", Some("q")),
        bool_spec("json", None),
        bool_spec("no-lockfile", None),
        bool_spec("no-config", None),
        spec("skill", "list", Some("s"), Some("a skill name"), false),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
    ]
}

pub(crate) fn sync_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("yes", Some("y")),
        bool_spec("copy", None),
        bool_spec("symlink", None),
        bool_spec("dry-run", None),
        bool_spec("no-cleanup", None),
        bool_spec("no-remote", None),
        bool_spec("frozen-lockfile", None),
        bool_spec("no-frozen-lockfile", None),
        spec(
            "gitignore",
            "string",
            None,
            Some("'auto', 'always', or 'never'"),
            false,
        ),
        bool_spec("no-gitignore", None),
        bool_spec("no-config", None),
        bool_spec("recursive", Some("r")),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
        spec("include", "list", None, Some("a pattern"), false),
        spec("exclude", "list", None, Some("a pattern"), false),
    ]
}

pub(crate) fn update_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("project", Some("p")),
        bool_spec("yes", Some("y")),
        bool_spec("prune", None),
        bool_spec("discover", None),
        bool_spec("bypass-audit", None),
        bool_spec("audit", None),
        bool_spec("no-config", None),
        bool_spec("json", None),
        spec("source", "string", None, Some("a skill source"), true),
    ]
}

pub(crate) fn use_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("help", Some("h")),
        bool_spec("full-depth", None),
        bool_spec("no-full-depth", None),
        bool_spec("bypass-audit", None),
        bool_spec("audit", None),
        bool_spec("no-config", None),
        spec("skill", "string", Some("s"), Some("a skill name"), true),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
    ]
}
