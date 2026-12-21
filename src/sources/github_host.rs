const DEFAULT_GITHUB_HOST: &str = "github.com";

/// RFC 1123 hostname check ported from `VALID_HOSTNAME` in github-host:
/// total length 1..=253, dot-separated labels of 1..=63 chars that never
/// start or end with `-`.
fn is_valid_hostname(hostname: &str) -> bool {
    if hostname.is_empty() || hostname.len() > 253 {
        return false;
    }
    hostname.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

/// Return the GitHub host selected by the GitHub CLI (`GH_HOST`).
///
/// `GH_HOST` is expected to be a hostname, not a URL. Invalid values fall
/// back to `github.com` instead of being interpolated into clone URLs or
/// passed to `gh` as flags.
pub fn get_github_host() -> String {
    let configured = match std::env::var("GH_HOST") {
        Ok(v) => v.trim().to_owned(),
        Err(_) => return DEFAULT_GITHUB_HOST.to_string(),
    };
    if configured.is_empty() {
        return DEFAULT_GITHUB_HOST.to_string();
    }
    // Mirror the `new URL("https://" + configured)` rejection in the upstream
    // original: userinfo, a port, any path/query/fragment, or characters a
    // URL host parser would reject all fall back to the default host.
    if configured.chars().any(|c| {
        c == '/'
            || c == '\\'
            || c == '?'
            || c == '#'
            || c == '@'
            || c == ':'
            || c == '['
            || c == ']'
            || c == '%'
            || c.is_whitespace()
            || c.is_control()
    }) {
        return DEFAULT_GITHUB_HOST.to_string();
    }
    // A single trailing dot is the valid fully qualified form of a hostname.
    let hostname = configured.strip_suffix('.').unwrap_or(&configured);
    let hostname = hostname.to_lowercase();
    if is_valid_hostname(&hostname) {
        hostname
    } else {
        DEFAULT_GITHUB_HOST.to_string()
    }
}

/// Whether a host is GitHub.com or the configured GitHub Enterprise host.
pub fn is_github_host(host: &str) -> bool {
    let normalized = host.to_lowercase();
    let normalized = normalized
        .strip_suffix('.')
        .unwrap_or(&normalized)
        .to_owned();
    normalized == DEFAULT_GITHUB_HOST || normalized == get_github_host().to_lowercase()
}
