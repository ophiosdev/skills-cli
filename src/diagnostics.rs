//! Diagnostics mirroring `src/diagnostics` (`SKILLS_*` codes).
//!
//! The upstream catalog maps each code to `why(params)` (the user-facing
//! message) and an optional `fix(params)` rendered as its own line by
//! the nostics ANSI formatter. The Rust `Diagnostic` shape is fixed to
//! `{ code, message }`, so `message` carries the rendered `why` at the
//! construction site and `fix` cannot be re-derived from params that are
//! not stored. `format_error` therefore renders `[CODE] message` and
//! re-attaches the fix only where it is a constant (or derivable from
//! the message itself).
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    pub fix: Option<String>,
}

impl Diagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            fix: None,
        }
    }

    pub fn with_fix(mut self, fix: impl Into<String>) -> Self {
        self.fix = Some(fix.into());
        self
    }
}
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for Diagnostic {}

pub type Result<T> = std::result::Result<T, Diagnostic>;

/// Render a caught diagnostic for the terminal, with code and (when
/// recoverable) fix — nostics `ansiFormatter` shape without color:
/// `[CODE] why\n╰▶ fix: …`.
pub fn format_error(error: &Diagnostic) -> String {
    let mut out = format!("[{}] {}", error.code, error.message);
    if let Some(fix) = fix_for(error) {
        out.push_str("\n╰▶ fix: ");
        out.push_str(&fix);
    }
    out
}

/// Constant fixes from the catalog, plus the one fix derivable from the
/// rendered message (`SKILLS_REMOVE_GLOBALLY_TRACKED`).
fn fix_for(error: &Diagnostic) -> Option<String> {
    if let Some(fix) = &error.fix {
        return Some(fix.clone());
    }
    let constant = match error.code.as_str() {
        "SKILLS_UNKNOWN_COMMAND" => "Run skills --help for usage.",
        "SKILLS_REMOVE_UNTRACKED_SKIPPED" => "Remove them by name, e.g. skills remove <name>",
        "SKILLS_REMOVE_UNMANAGED_DIR_KEPT" => "Delete it by hand if you no longer need it",
        "SKILLS_RENAME_MULTIPLE_SKILLS" => "Pick one skill with --skill <name> or <source>@<skill>.",
        "SKILLS_INSTALL_NAME_COLLISION" => "Rename one of the conflicting skills with --rename or the API rename option.",
        "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED" => "Wait for the rate limit to reset, then retry.",
        "SKILLS_WELLKNOWN_INDEX_TOO_LARGE" => "Set wellKnown.maxIndexSize to a larger value (for example `skills config set wellKnown.maxIndexSize 8MiB`).",
        "SKILLS_DOWNLOAD_NOT_LOCKED" => "To let `skills update` fetch it again, serve it from a URL without them.",
        "SKILLS_CATEGORY_DIR_CONFLICT" => "Move or rename the category directory, then install again.",
        "SKILLS_AUDIT_SKIPPED" => "Set GITHUB_TOKEN or run gh auth login so GitHub can confirm it",
        "SKILLS_SKILL_MD_NOT_COPYABLE" => "Install from the folder that SKILL.md links to, or make SKILL.md a real file in the skill folder",
        "SKILLS_DUPLICATE_SKILL_NAME" => "Select another skill, or install with duplicates: 'first'.",
        "SKILLS_SKILL_CONTAINS_SYMLINKS" => "Remove the symlinks from the source, or install with symlinks: 'follow'.",
        "SKILLS_NO_TARGET_AGENTS" => "Name agents that config.agents allows, or widen config.agents.include.",
        "SKILLS_INVALID_PACKAGE_JSON" => "Fix package.json or reinstall the package; previously synced skills are kept until it can be read",
        "SKILLS_CONFIG_PARSE_ERROR" => "Fix the YAML syntax error or run `skills config validate` to inspect the file.",
        "SKILLS_CONFIG_FILE_EXISTS" => "Edit it with `skills config edit` or pass `--force` to overwrite.",
        "SKILLS_SUBMODULE_OTHER_HOST" => "Run `skills config set -g git.submodules all` if you trust this repository",
        "SKILLS_UNVERIFIED_COMMIT_AGE" => "Unset git.verifiedOnly to require GitHub verification.",
        "SKILLS_VERIFICATION_UNSUPPORTED" => "Use a GitHub source or configure GH_HOST for GitHub Enterprise.",
        "SKILLS_VERIFICATION_UNAVAILABLE" => "Check GitHub access and rate limits, then retry.",
        "SKILLS_COMMIT_UNVERIFIED" => "Pin a GitHub-verified commit or check your policy with `skills config get git.verifiedOnly`.",
        "SKILLS_COMMIT_AGE_BLOCKED" => "Wait or pin an older eligible commit.",
        _ => return fix_derived(error),
    };
    Some(constant.to_string())
}

fn fix_derived(error: &Diagnostic) -> Option<String> {
    if error.code == "SKILLS_REMOVE_GLOBALLY_TRACKED" {
        let skills = error.message.strip_prefix("Tracked in the global lock: ")?;
        let joined = skills.split(", ").collect::<Vec<_>>().join(" ");
        return Some(format!("Remove globally with: skills remove {joined} -g"));
    }
    None
}

pub fn is_diagnostic(error: &Diagnostic, codes: &[&str]) -> bool {
    codes.contains(&error.code.as_str())
}

pub fn is_known_code(code: &str) -> bool {
    BASE_DIAGNOSTIC_CODES.contains(&code)
        || COMMIT_POLICY_DIAGNOSTIC_CODES.contains(&code)
        || GIT_CLONE_DIAGNOSTIC_CODES.contains(&code)
        || REJECTED_ARCHIVE_DIAGNOSTIC_CODES.contains(&code)
        || CONFIG_DIAGNOSTIC_CODES.contains(&code)
}

type WarningHandler = Rc<dyn Fn(&Diagnostic)>;

thread_local! {
    static WARNING_HANDLER: RefCell<Option<WarningHandler>> = const { RefCell::new(None) };
}

struct HandlerGuard(Option<WarningHandler>);
impl Drop for HandlerGuard {
    fn drop(&mut self) {
        WARNING_HANDLER.with(|h| *h.borrow_mut() = self.0.take());
    }
}

fn run_with_handler<T>(
    handler: Option<WarningHandler>,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let previous = WARNING_HANDLER.with(|h| std::mem::replace(&mut *h.borrow_mut(), handler));
    let _guard = HandlerGuard(previous);
    f()
}

/// Report a non-fatal problem. Inside a warning-handler scope it goes to
/// that handler; otherwise (the CLI) it is printed to stderr.
pub fn warn(warning: &Diagnostic) {
    let handler = WARNING_HANDLER.with(|h| h.borrow().clone());
    match handler {
        Some(handler) => handler(warning),
        None => eprintln!("{}", format_error(warning)),
    }
}

/// Run `f` with warnings routed to `handler` instead of the console.
pub fn with_warning_handler<T>(
    handler: impl Fn(&Diagnostic) + 'static,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    run_with_handler(Some(Rc::new(handler)), f)
}

/// Run `f` with warnings dropped (upstream `withWarnings(undefined, fn)`).
pub fn with_warnings<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    run_with_handler(Some(Rc::new(|_| {})), f)
}

/// Strict cross-shell safe allowlists for unquoted copy-paste command hints.
fn matches_allowlist(value: &str, first: &str, rest: &str) -> bool {
    let allowed = |c: char, extra: &str| c.is_ascii_alphanumeric() || extra.contains(c);
    let mut chars = value.chars();
    chars.next().is_some_and(|c| allowed(c, first)) && chars.all(|c| allowed(c, rest))
}

fn is_safe_ssh_user(user: &str) -> bool {
    matches_allowlist(user, "_", "._+-")
}

pub(crate) fn is_safe_ssh_host(host: &str) -> bool {
    matches_allowlist(host, "", "._-")
}

fn is_safe_ssh_path(path: &str) -> bool {
    matches_allowlist(path, "._+-", "._/+-")
}

/// Whether a value can be shown inside a copy-paste command without quotes.
pub fn is_safe_unquoted_arg(value: &str) -> bool {
    matches_allowlist(value, "._/", "._/:@+-")
}

/// `user@host:2222/path` is scp-like syntax, which has no port: Git reads
/// `2222` as part of the path.
pub fn ssh_port_hint(url: &str) -> Option<String> {
    let (user, rest) = url.split_once('@')?;
    let (host, rest) = rest.split_once(':')?;
    let (port, path) = rest.split_once('/')?;
    let not_in = |value: &str, extra: &str| {
        !value.is_empty()
            && !value
                .chars()
                .any(|c| c.is_whitespace() || "@/:".contains(c) || extra.contains(c))
    };
    if !not_in(user, "")
        || !not_in(host, "[]")
        || path.is_empty()
        || port.starts_with('0')
        || !port.chars().all(|c| c.is_ascii_digit())
        || port.parse::<u16>().is_err()
    {
        return None;
    }
    if !is_safe_ssh_user(user) || !is_safe_ssh_host(host) || !is_safe_ssh_path(path) {
        return Some(format!(
            "If {port} is an SSH port: user@host:path URLs cannot set a port, so Git used port 22. Use the ssh://user@host:port/path URL form."
        ));
    }
    Some(format!(
        "If {port} is an SSH port: {user}@{host}:path URLs cannot set a port, so Git used port 22 and the path \"{port}/{path}\". Use: skills add ssh://{user}@{host}:{port}/{path}"
    ))
}

/// Every code in the base catalog (`baseDiagnostics` in upstream).
pub const BASE_DIAGNOSTIC_CODES: &[&str] = &[
    "SKILLS_INVALID_AGENTS",
    "SKILLS_OPTION_REQUIRES_VALUE",
    "SKILLS_OPTION_TAKES_NO_VALUE",
    "SKILLS_UNKNOWN_OPTION",
    "SKILLS_INVALID_OPTION_VALUE",
    "SKILLS_DUPLICATE_OPTION",
    "SKILLS_REMOVE_ALL_WITH_NAMES",
    "SKILLS_PROMPT_REQUIRES_TTY",
    "SKILLS_MISSING_ARGUMENT",
    "SKILLS_MULTIPLE_SOURCES",
    "SKILLS_UNKNOWN_COMMAND",
    "SKILLS_REMOVE_GLOBALLY_TRACKED",
    "SKILLS_REMOVE_UNTRACKED_SKIPPED",
    "SKILLS_REMOVE_UNMANAGED_DIR_KEPT",
    "SKILLS_UNSAFE_SUBPATH",
    "SKILLS_SUBPATH_OUTSIDE_REPO",
    "SKILLS_NO_MATCHING_SKILLS",
    "SKILLS_NO_VALID_SKILLS",
    "SKILLS_MULTIPLE_SKILLS_IN_SOURCE",
    "SKILLS_SUBMODULE_FETCH_FAILED",
    "SKILLS_INSTALL_NAME_COLLISION",
    "SKILLS_RENAME_MULTIPLE_SKILLS",
    "SKILLS_AMBIGUOUS_SKILL_SELECTOR",
    "SKILLS_CONFLICTING_SKILL_SELECTORS",
    "SKILLS_LOCAL_PATH_NOT_FOUND",
    "SKILLS_WELLKNOWN_SCOPE_NOT_FOUND",
    "SKILLS_WELLKNOWN_DIGEST_MISMATCH",
    "SKILLS_WELLKNOWN_FILE_FETCH_FAILED",
    "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED",
    "SKILLS_WELLKNOWN_INDEX_TOO_LARGE",
    "SKILLS_WELLKNOWN_INDEX_NOT_FOUND",
    "SKILLS_SKILL_SKIPPED",
    "SKILLS_DOWNLOAD_HTTP_ERROR",
    "SKILLS_DOWNLOAD_TOO_LARGE",
    "SKILLS_DOWNLOAD_NO_BODY",
    "SKILLS_DOWNLOAD_EMPTY",
    "SKILLS_DOWNLOAD_NOT_A_SKILL",
    "SKILLS_DOWNLOAD_NOT_LOCKED",
    "SKILLS_ARCHIVE_INVALID",
    "SKILLS_ARCHIVE_MULTI_DISK_ZIP",
    "SKILLS_ARCHIVE_UNSUPPORTED_COMPRESSION",
    "SKILLS_ARCHIVE_UNSUPPORTED_FORMAT",
    "SKILLS_ARCHIVE_MISSING_SKILL_MD",
    "SKILLS_WELLKNOWN_ARCHIVE_UNSAFE_PATH",
    "SKILLS_WELLKNOWN_ARCHIVE_TOO_LARGE",
    "SKILLS_WELLKNOWN_ARCHIVE_TOO_MANY_FILES",
    "SKILLS_UNSAFE_SKILL_NAME",
    "SKILLS_CATEGORY_DIR_CONFLICT",
    "SKILLS_UNVERIFIED_COMMIT_AGE",
    "SKILLS_AUDIT_FLAGGED",
    "SKILLS_AUDIT_BLOCKED",
    "SKILLS_CONFIG_LOCK_BUSY",
    "SKILLS_AUDIT_SKIPPED",
    "SKILLS_CLEANUP_OUTSIDE_TEMP_DIR",
    "SKILLS_BROKEN_SYMLINK",
    "SKILLS_LOCK_MISSING_SOURCE_URL",
    "SKILLS_INVALID_LOCAL_LOCK",
    "SKILLS_INVALID_GLOBAL_LOCK",
    "SKILLS_LOCAL_LOCK_BUSY",
    "SKILLS_GLOBAL_LOCK_BUSY",
    "SKILLS_SYMLINK_OUTSIDE_SKILL",
    "SKILLS_SYMLINK_CYCLE",
    "SKILLS_SKILL_MD_NOT_COPYABLE",
    "SKILLS_INVALID_PACKAGE_JSON",
    "SKILLS_PACKAGE_SKILLS_NOT_ARRAY",
    "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
    "SKILLS_PACKAGE_SKILLS_NOT_GIT_SOURCE",
    "SKILLS_PACKAGE_SKILLS_DUPLICATE_REF",
    "SKILLS_PACKAGE_SKILLS_REF_NOT_ALLOWED",
    "SKILLS_PACKAGE_SKILLS_UNRESOLVED_NPM",
    "SKILLS_NOTION_CLI_MISSING",
    "SKILLS_NOTION_API_FAILED",
    "SKILLS_NOTION_API_TIMEOUT",
    "SKILLS_NOTION_API_OUTPUT_TOO_LARGE",
    "SKILLS_NOTION_CLI_START_FAILED",
    "SKILLS_NOTION_RESPONSE_MISSING_FIELD",
    "SKILLS_NOTION_RESPONSE_INVALID_FIELD",
    "SKILLS_NOTION_INVALID_PACK",
    "SKILLS_NOTION_INVALID_LIST_RESPONSE",
    "SKILLS_NOTION_INVALID_DIRECTORY_RESPONSE",
    "SKILLS_NOTION_INVALID_JSON",
    "SKILLS_NOTION_INVALID_CURSOR",
    "SKILLS_NOTION_NO_PACKS",
    "SKILLS_NOTION_NO_MATCHING_PACKS",
    "SKILLS_NOTION_PACK_CHANGED",
    "SKILLS_NOTION_PACK_PREPARE_FAILED",
    "SKILLS_NOTION_PACK_NO_SKILLS",
    "SKILLS_USE_AGENT_UNSUPPORTED",
    "SKILLS_USE_AGENT_COMMAND_NOT_FOUND",
    "SKILLS_USE_AGENT_WILDCARD",
    "SKILLS_USE_MULTIPLE_AGENTS",
    "SKILLS_USE_NO_MATCHING_SKILL",
    "SKILLS_SEARCH_FAILED",
    "SKILLS_SOURCE_FETCH_FAILED",
    "SKILLS_SOURCE_DISPOSED",
    "SKILLS_DUPLICATE_SKILL_NAME",
    "SKILLS_SKILL_CONTAINS_SYMLINKS",
    "SKILLS_AGENT_NOT_ALLOWED",
    "SKILLS_NO_TARGET_AGENTS",
    "SKILLS_GLOBAL_INSTALL_UNSUPPORTED",
    "SKILLS_INSTALL_FAILED",
    "SKILLS_REMOVE_FAILED",
    "SKILLS_LOCK_WRITE_FAILED",
    "SKILLS_PROVIDER_ALREADY_REGISTERED",
];

/// A checkout refused by the commit policy (`commitPolicyDiagnostics`).
pub const COMMIT_POLICY_DIAGNOSTIC_CODES: &[&str] = &[
    "SKILLS_COMMIT_METADATA_UNAVAILABLE",
    "SKILLS_VERIFICATION_UNSUPPORTED",
    "SKILLS_VERIFICATION_UNAVAILABLE",
    "SKILLS_COMMIT_UNVERIFIED",
    "SKILLS_COMMIT_AGE_BLOCKED",
];

/// Git clone failures (`gitCloneDiagnostics` in upstream), matched as a group.
pub const GIT_CLONE_DIAGNOSTIC_CODES: &[&str] = &[
    "SKILLS_UNSUPPORTED_GIT_TRANSPORT",
    "SKILLS_GIT_CLONE_TIMEOUT",
    "SKILLS_GIT_AUTH_FAILED",
    "SKILLS_GIT_SAML_SSO_BLOCKED",
    "SKILLS_GIT_CLONE_FAILED",
    "SKILLS_SUBMODULE_OTHER_HOST",
];

/// A readable archive whose contents are refused (`rejectedArchiveDiagnostics`).
pub const REJECTED_ARCHIVE_DIAGNOSTIC_CODES: &[&str] = &[
    "SKILLS_ARCHIVE_UNSAFE_PATH",
    "SKILLS_ARCHIVE_ENCRYPTED_ENTRY",
    "SKILLS_ARCHIVE_LINK_ENTRY",
    "SKILLS_ARCHIVE_TOO_MANY_FILES",
    "SKILLS_ARCHIVE_TOO_LARGE",
];

/// Config file diagnostics (`configDiagnostics` in upstream).
pub const CONFIG_DIAGNOSTIC_CODES: &[&str] = &[
    "SKILLS_CONFIG_PARSE_ERROR",
    "SKILLS_CONFIG_UNKNOWN_KEY",
    "SKILLS_CONFIG_LOCAL_KEY_IGNORED",
    "SKILLS_CONFIG_INVALID_VALUE",
    "SKILLS_CONFIG_INVALID_AGENTS",
    "SKILLS_CONFIG_DUPLICATE_FILE",
    "SKILLS_CONFIG_KEY_GLOBAL_ONLY",
    "SKILLS_CONFIG_UNKNOWN_SET_KEY",
    "SKILLS_CONFIG_FILE_EXISTS",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_port_hints_never_put_unsafe_values_in_a_command() {
        for url in [
            "git@git.example.com:2222/org/repo$(id)",
            "git@git.example.com:2222/org/repo;id",
            "git@git.example.com:2222/org/%PATH%",
            "git@git.example.com:2222/org/my repo",
            "git@git.example.com:2222/org/repo' && id",
            "git@git.example.com:2222/org/repo`id`",
            "git@git.example.com:2222/org/repo\nid",
            "git@git.example.com:2222/org/\u{1b}]0;repo",
            "git@git.example.com:2222/org\\repo",
            "git@host';id;':2222/org/repo.git",
            "-oProxyCommand=id@git.example.com:2222/org/repo",
        ] {
            assert_eq!(
                ssh_port_hint(url).as_deref(),
                Some("If 2222 is an SSH port: user@host:path URLs cannot set a port, so Git used port 22. Use the ssh://user@host:port/path URL form."),
                "{url}"
            );
        }
    }
}
