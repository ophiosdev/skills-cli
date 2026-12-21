pub fn normalized_hostname(hostname: &str) -> String {
    let lowered = hostname.to_lowercase();
    let lowered = lowered.strip_suffix('.').unwrap_or(&lowered).to_owned();
    lowered.strip_prefix("www.").unwrap_or(&lowered).to_owned()
}

/// Public Gitea/Forgejo hosts whose bare `owner/repo` pages are repo pages, not packs.
pub fn is_gitea_host(hostname: &str) -> bool {
    let host = normalized_hostname(hostname);
    host == "codeberg.org" || host.starts_with("gitea.")
}
