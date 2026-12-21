use crate::agents::detect::is_running_in_agent;
use crate::commands::args::{bool_spec, parse_cli_args, spec, value_last, ParseCliArgsOptions};
use crate::diagnostics::format_error;
use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::Result;
use crate::sources::search::{
    fetch_search_matches, get_search_api_base, search_ranked_with, SearchSkill,
};
use crate::ui::color::{color_enabled, CYAN, DIM, RESET, TEXT};
use std::io::IsTerminal;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FindOptions {
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseFindOptionsResult {
    pub query: String,
    pub options: FindOptions,
    pub errors: Vec<Diag>,
}
pub fn parse_find_options(args: &[String]) -> Result<ParseFindOptionsResult> {
    let specs = vec![
        spec("owner", "string", None, Some("a GitHub owner"), false),
        bool_spec("no-config", None),
    ];
    let parsed = parse_cli_args(args, &specs, &ParseCliArgsOptions::default());
    let mut errors = parsed.errors;
    let mut owner: Option<String> = None;
    if let Some(owner_value) = value_last(&parsed.values, "owner") {
        match normalize_owner(&owner_value) {
            Some(o) => owner = Some(o),
            None => errors.push(Diag::new(
                "SKILLS_INVALID_OPTION_VALUE",
                "--owner must be a valid GitHub owner",
            )),
        }
    }
    Ok(ParseFindOptionsResult {
        query: parsed.positionals.join(" "),
        options: FindOptions { owner },
        errors,
    })
}

// upstream `normalizeSearchOwner` (sources/search is a later batch's stub):
// trim, lowercase, ^[a-z0-9](?:[a-z0-9-]{0,38})$ case-insensitive.
fn normalize_owner(value: &str) -> Option<String> {
    let owner = value.trim().to_lowercase();
    let mut chars = owner.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    let len = owner.chars().count();
    let rest_ok = owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if first_ok && rest_ok && (1..=39).contains(&len) {
        Some(owner)
    } else {
        None
    }
}
pub fn search_skills_api(query: &str, owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    Ok(fetch_search_matches(query, owner).unwrap_or_default())
}
pub fn search_skills(query: &str, owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    Ok(search_ranked_with(query, |term| search_skills_api(term, owner))?.skills)
}

fn dim(value: &str) -> String {
    if color_enabled() {
        format!("{DIM}{value}{RESET}")
    } else {
        value.to_string()
    }
}
fn text(value: &str) -> String {
    if color_enabled() {
        format!("{TEXT}{value}{RESET}")
    } else {
        value.to_string()
    }
}
fn cyan(value: &str) -> String {
    if color_enabled() {
        format!("{CYAN}{value}{RESET}")
    } else {
        value.to_string()
    }
}

fn format_installs(count: u64) -> String {
    if count == 0 {
        return String::new();
    }
    if count >= 1_000_000 {
        return format_scaled_installs(count, 100_000, "M");
    }
    if count >= 1_000 {
        return format_scaled_installs(count, 100, "K");
    }
    format!("{count} install{}", if count == 1 { "" } else { "s" })
}

fn format_scaled_installs(count: u64, divisor: u64, suffix: &str) -> String {
    let tenths = (count + divisor / 2) / divisor;
    let whole = tenths / 10;
    let fraction = tenths % 10;
    if fraction == 0 {
        format!("{whole}{suffix} installs")
    } else {
        format!("{whole}.{fraction}{suffix} installs")
    }
}

pub fn run_find(args: &[String]) -> Result<i32> {
    let parsed = parse_find_options(args)?;
    if !parsed.errors.is_empty() {
        for error in &parsed.errors {
            eprintln!("{}", format_error(error));
        }
        eprintln!("Usage: skills find <query> [--owner <owner>]");
        return Ok(1);
    }

    let query = &parsed.query;
    let owner = parsed.options.owner.as_deref();
    if !query.is_empty() {
        let ranked = search_ranked_with(query, |term| search_skills_api(term, owner))?;
        let results = &ranked.skills;
        if results.is_empty() {
            let owner_suffix = owner
                .map(|owner| format!(" from owner \"{owner}\""))
                .unwrap_or_default();
            println!(
                "{}",
                dim(&format!("No skills found for \"{query}\"{owner_suffix}"))
            );
            return Ok(0);
        }

        let base = get_search_api_base();
        println!("{} skills add <owner/repo@skill>\n", dim("Install with"));
        for (index, skill) in results.iter().enumerate() {
            if index == ranked.exact_count {
                let heading = if ranked.exact_count == 0 {
                    format!("No skills matched every term in \"{query}\". Partial matches:")
                } else {
                    format!("Partial matches (some terms of \"{query}\"):")
                };
                println!("{}\n", dim(&heading));
            }
            let pkg = if skill.source.is_empty() {
                skill.slug.as_str()
            } else {
                skill.source.as_str()
            };
            let installs = format_installs(skill.installs);
            let badge = if installs.is_empty() {
                String::new()
            } else {
                format!(" {}", cyan(&installs))
            };
            println!(
                "{}{}\n{}\n",
                text(&format!("{pkg}@{}", skill.name)),
                badge,
                dim(&format!("└ {}/{}", base, skill.slug))
            );
        }
        return Ok(0);
    }

    if !std::io::stdin().is_terminal() || is_running_in_agent() {
        println!(
            "{}\n{}\n{}\n\n{}",
            dim("Tip: if running in a coding agent, follow these steps:"),
            dim("  1) skills find [query] [--owner <owner>]"),
            dim("  2) skills add <owner/repo@skill>"),
            dim("Usage: skills find <query> [--owner <owner>]")
        );
        return Ok(0);
    }

    // shortcut: no raw-mode TTY prompt seam, upstream would prompt then runAdd.
    println!("{}\n", dim("Search cancelled"));
    Ok(0)
}
