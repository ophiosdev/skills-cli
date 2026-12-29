mod common;
use common::assert_err_contains;
use skills::sources::parser::{
    get_owner_repo, has_github_root_fragment_ref, may_have_unencoded_ref_slash, parse_add_source,
    parse_add_source_with_options, parse_source, ParseSourceOptions,
};
use skills::types::{ParsedSource, SourceKind};

fn parse(input: &str) -> skills::diagnostics::Result<ParsedSource> {
    parse_source(input, &ParseSourceOptions::default())
}

fn fields(
    input: &str,
    kind: SourceKind,
    url: &str,
    reference: Option<&str>,
    subpath: Option<&str>,
    filter: Option<&str>,
) {
    let got = parse(input).unwrap();
    assert_eq!(got.kind, kind, "{input}: kind");
    assert_eq!(got.url, url, "{input}: url");
    assert_eq!(got.r#ref.as_deref(), reference, "{input}: ref");
    assert_eq!(got.subpath.as_deref(), subpath, "{input}: subpath");
    assert_eq!(got.skill_filter.as_deref(), filter, "{input}: skill_filter");
    assert_eq!(got.local_path, None, "{input}: local_path");
}

#[test]
fn github_and_gitlab_web_url_cases() {
    let rows = [
        ("https://github.com/owner/repo", SourceKind::Github, "https://github.com/owner/repo.git", None, None),
        ("https://github.com/owner/repo.git", SourceKind::Github, "https://github.com/owner/repo.git", None, None),
        ("https://github.com/owner/repo.git#feature/install", SourceKind::Github, "https://github.com/owner/repo.git", Some("feature/install"), None),
        ("https://github.com/owner/repo/blob/main/README.md#L10", SourceKind::Github, "https://github.com/owner/repo.git", None, None),
        ("https://github.com/owner/repo/tree/feature-branch", SourceKind::Github, "https://github.com/owner/repo.git", Some("feature-branch"), None),
        ("https://github.com/owner/repo/tree/main/skills/my-skill", SourceKind::Github, "https://github.com/owner/repo.git", Some("main"), Some("skills/my-skill")),
        ("https://github.com/owner/repo/tree/feature/my-feature", SourceKind::Github, "https://github.com/owner/repo.git", Some("feature"), Some("my-feature")),
        ("https://gitlab.com/owner/repo", SourceKind::Gitlab, "https://gitlab.com/owner/repo.git", None, None),
        ("https://gitlab.com/owner/repo/-/tree/develop", SourceKind::Gitlab, "https://gitlab.com/owner/repo.git", Some("develop"), None),
        ("https://gitlab.com/owner/repo/-/tree/main/src/skills", SourceKind::Gitlab, "https://gitlab.com/owner/repo.git", Some("main"), Some("src/skills")),
        ("https://gitlab.com/owner/repo.git", SourceKind::Gitlab, "https://gitlab.com/owner/repo.git", None, None),
        ("https://gitlab.com/group/subgroup/repo", SourceKind::Gitlab, "https://gitlab.com/group/subgroup/repo.git", None, None),
        ("https://gitlab.com/coresofthq/ai/agent-skills", SourceKind::Gitlab, "https://gitlab.com/coresofthq/ai/agent-skills.git", None, None),
        ("https://gitlab.com/org/team/project/repo.git", SourceKind::Gitlab, "https://gitlab.com/org/team/project/repo.git", None, None),
        ("https://gitlab.com/group/subgroup/repo/-/tree/main", SourceKind::Gitlab, "https://gitlab.com/group/subgroup/repo.git", Some("main"), None),
        ("https://gitlab.com/group/subgroup/repo/-/tree/main/path/to/skill", SourceKind::Gitlab, "https://gitlab.com/group/subgroup/repo.git", Some("main"), Some("path/to/skill")),
        ("https://gitlab.com/group/subgroup/repo/", SourceKind::Gitlab, "https://gitlab.com/group/subgroup/repo.git", None, None),
        ("https://gitlab.com/owner/repo/-/tree/develop?ref_type=heads", SourceKind::Gitlab, "https://gitlab.com/owner/repo.git", Some("develop"), None),
        ("https://gitlab.com/owner/repo/-/tree/develop/?ref_type=heads", SourceKind::Gitlab, "https://gitlab.com/owner/repo.git", Some("develop"), None),
        ("https://gitlab.com/owner/repo/-/tree/main/src/skills?ref_type=heads", SourceKind::Gitlab, "https://gitlab.com/owner/repo.git", Some("main"), Some("src/skills")),
        ("https://gitlab.example.com/group/subgroup/repo/-/tree/v1.2.0/path/to/skill?ref_type=tags", SourceKind::Gitlab, "https://gitlab.example.com/group/subgroup/repo.git", Some("v1.2.0"), Some("path/to/skill")),
        ("https://github.com/owner/repo/tree/main/skills/foo?plain=1", SourceKind::Github, "https://github.com/owner/repo.git", Some("main"), Some("skills/foo")),
        ("https://github.com/owner/repo/tree/main/", SourceKind::Github, "https://github.com/owner/repo.git", Some("main"), None),
        ("https://github.com/owner/repo.git/tree/main/skills//foo/", SourceKind::Github, "https://github.com/owner/repo.git", Some("main"), Some("skills/foo")),
        ("https://github.com/owner/repo/tree/feature%2Fx/my%20skill", SourceKind::Github, "https://github.com/owner/repo.git", Some("feature/x"), Some("my skill")),
        ("https://github.com/owner/repo/tree/main/skills#@review", SourceKind::Github, "https://github.com/owner/repo.git", Some("main"), Some("skills")),
        ("https://gitlab.com/group/sub/repo/-/blob/main/skills/foo/SKILL.md", SourceKind::Gitlab, "https://gitlab.com/group/sub/repo.git", None, None),
        ("https://gitlab.com/group/repo/-/merge_requests?scope=all", SourceKind::Gitlab, "https://gitlab.com/group/repo.git", None, None),
        ("https://gitlab.com/group/repo/-/tree/main/my%20skill?ref_type=heads#@review", SourceKind::Gitlab, "https://gitlab.com/group/repo.git", Some("main"), Some("my skill")),
        ("https://user:token@git.corp.com:8443/group/repo.git/-/tree/main/skills/", SourceKind::Gitlab, "https://user:token@git.corp.com:8443/group/repo.git", Some("main"), Some("skills")),
        ("https://git.corp.com/group/subgroup/project/-/tree/main/src", SourceKind::Gitlab, "https://git.corp.com/group/subgroup/project.git", Some("main"), Some("src")),
        ("https://gitlab.example.com/org/repo/-/tree/v1.0", SourceKind::Gitlab, "https://gitlab.example.com/org/repo.git", Some("v1.0"), None),
        ("https://git.corp.com:8443/group/repo/-/tree/main", SourceKind::Gitlab, "https://git.corp.com:8443/group/repo.git", Some("main"), None),
        ("http://git.local/group/repo/-/tree/dev", SourceKind::Gitlab, "http://git.local/group/repo.git", Some("dev"), None),
        ("https://gitlab.com/~user/project/-/tree/main", SourceKind::Gitlab, "https://gitlab.com/~user/project.git", Some("main"), None),
    ];
    for (input, ty, url, r, sub) in rows {
        let filter = match input {
            "https://github.com/owner/repo/tree/main/skills#@review" => Some("review"),
            "https://gitlab.com/group/repo/-/tree/main/my%20skill?ref_type=heads#@review" => {
                Some("review")
            }
            _ => None,
        };
        fields(input, ty, url, r, sub, filter);
    }
}

#[test]
fn azure_and_gitea_cases() {
    let rows = [
        ("https://dev.azure.com/fabrikam/FabrikamFiber/_git/skills", "https://dev.azure.com/fabrikam/FabrikamFiber/_git/skills", None, None),
        ("https://dev.azure.com/fabrikam/FabrikamFiber/_git/skills.git", "https://dev.azure.com/fabrikam/FabrikamFiber/_git/skills", None, None),
        ("https://dev.azure.com/fabrikam/FabrikamFiber/_git/skills?path=/skills/web-design&version=GBmain", "https://dev.azure.com/fabrikam/FabrikamFiber/_git/skills", Some("main"), Some("skills/web-design")),
        ("https://dev.azure.com/fabrikam/Fiber/_git/skills?version=GTv1.2.0", "https://dev.azure.com/fabrikam/Fiber/_git/skills", Some("v1.2.0"), None),
        ("https://dev.azure.com/fabrikam/Fiber/_git/skills?version=GC2c732a035bae9fb21e7823d37b2b9553e272f0c6", "https://dev.azure.com/fabrikam/Fiber/_git/skills", None, None),
        ("https://fabrikam.visualstudio.com/FabrikamFiber/_git/skills", "https://fabrikam.visualstudio.com/FabrikamFiber/_git/skills", None, None),
        ("https://ado.example.com/DefaultCollection/MyProject/_git/skills", "https://ado.example.com/DefaultCollection/MyProject/_git/skills", None, None),
        ("https://ado.example.com/tfs/DefaultCollection/MyProject/_git/skills", "https://ado.example.com/tfs/DefaultCollection/MyProject/_git/skills", None, None),
        ("https://dev.azure.com/My%20Org/My%20Project/_git/agent-skills", "https://dev.azure.com/My%20Org/My%20Project/_git/agent-skills", None, None),
        ("https://dev.azure.com/fabrikam/Fiber/_git/skills#release-2026", "https://dev.azure.com/fabrikam/Fiber/_git/skills", Some("release-2026"), None),
        ("https://dev.azure.com/fabrikam/Fiber/_git/skills/", "https://dev.azure.com/fabrikam/Fiber/_git/skills", None, None),
        ("https://codeberg.org/owner/repo#main@my%20skill", "https://codeberg.org/owner/repo.git", Some("main"), None),
        ("https://gitea.example.com:3000/owner/repo/src/branch/main/skills/my-skill?plain=1#other@review", "https://gitea.example.com:3000/owner/repo.git", Some("main"), Some("skills/my-skill")),
        ("gitea:codeberg.org/acme/skills/src/tag/release.git", "https://codeberg.org/acme/skills.git", Some("release.git"), None),
        ("https://codeberg.org/acme/skills/src/commit/0123456789012345678901234567890123456789/skills/review.git", "https://codeberg.org/acme/skills.git", Some("0123456789012345678901234567890123456789"), Some("skills/review.git")),
        ("gitea:owner/repo", "https://gitea.com/owner/repo.git", None, None),
        ("https://gitea.example.com/scm/forge/src/branch/acme/skills.git#main@review", "https://gitea.example.com/scm/forge/src/branch/acme/skills.git", Some("main"), None),
        ("gitea:git.example.com/scm/forge/raw/acme/skills.git", "https://git.example.com/scm/forge/raw/acme/skills.git", None, None),
        ("https://codeberg.org/acme/skills/src/branch/main/skills/archive/v1.0.0.zip", "https://codeberg.org/acme/skills.git", Some("main"), Some("skills/archive/v1.0.0.zip")),
    ];
    for (input, url, r, sub) in rows {
        let filter = match input {
            "https://codeberg.org/owner/repo#main@my%20skill" => Some("my skill"),
            "https://gitea.example.com:3000/owner/repo/src/branch/main/skills/my-skill?plain=1#other@review" => {
                Some("review")
            }
            "https://gitea.example.com/scm/forge/src/branch/acme/skills.git#main@review" => {
                Some("review")
            }
            _ => None,
        };
        fields(input, SourceKind::Git, url, r, sub, filter);
    }
    for url in [
        "https://gitea.example.com/forge/acme/skills/archive/feature/review.zip",
        "https://gitea.example.com/acme/skills/raw/tag/v1.0.0/SKILL.md#overview",
        "https://gitea.example.com/acme/skills/releases/latest/download/review.tgz",
        "https://git.example.com/acme/skills/raw/feature/review/SKILL.md#overview",
    ] {
        let input = if url.starts_with("https://git.example.com") {
            format!("gitea:{url}")
        } else {
            url.to_owned()
        };
        let got = parse(&input).unwrap();
        assert_eq!(got.kind, SourceKind::Download, "{input}");
        assert_eq!(got.url, url, "{input}");
        let add = parse_add_source(&input).unwrap();
        assert_eq!(add.kind, SourceKind::Download, "{input}");
        assert_eq!(add.url, url, "{input}");
        assert_eq!(got.r#ref, None, "{input}: ref");
        assert_eq!(got.subpath, None, "{input}: subpath");
        assert_eq!(got.skill_filter, None, "{input}: skill_filter");
        assert_eq!(got.local_path, None, "{input}: local_path");
        assert_eq!(add.r#ref, None, "{input}: add ref");
        assert_eq!(add.subpath, None, "{input}: add subpath");
        assert_eq!(add.skill_filter, None, "{input}: add skill_filter");
        assert_eq!(add.local_path, None, "{input}: add local_path");
    }
    for url in [
        "https://codeberg.org/acme/skills/src/branch/main/../../../archive/v1.zip",
        "gitea:git.example.com/acme/skills/src/branch/main/%2e%2e/%2e%2e/archive/v1.zip",
    ] {
        assert_err_contains(parse(url), "Unsafe subpath", url);
    }
    for input in [
        "gitea:",
        "gitea:ftp://git.example.com/owner/repo",
        "gitea:git.example.com/owner/repo/src/branch",
    ] {
        assert_err_contains(parse(input), "gitea: must be", input);
    }
}

#[test]
fn github_host_matching_cases() {
    let rows = [
        (
            "https://GitHub.com/owner/repo",
            "https://github.com/owner/repo.git",
            None,
            None,
        ),
        (
            "https://www.github.com/owner/repo",
            "https://github.com/owner/repo.git",
            None,
            None,
        ),
        (
            "github.com/owner/repo",
            "https://github.com/owner/repo.git",
            None,
            None,
        ),
        (
            "https://github.com/owner/repo?tab=readme-ov-file",
            "https://github.com/owner/repo.git",
            None,
            None,
        ),
        (
            "https://github.com/owner/repo.git/",
            "https://github.com/owner/repo.git",
            None,
            None,
        ),
        (
            "https://github.com/owner/repo/tree/main/",
            "https://github.com/owner/repo.git",
            Some("main"),
            None,
        ),
        (
            "https://github.com/owner/repo/tree/main/skills/x/?plain=1",
            "https://github.com/owner/repo.git",
            Some("main"),
            Some("skills/x"),
        ),
    ];
    for (input, url, r, sub) in rows {
        fields(input, SourceKind::Github, url, r, sub, None);
    }
    let notgitlab = parse("https://notgitlab.com/group/repo").unwrap();
    assert_ne!(notgitlab.kind, SourceKind::Gitlab);
    assert_eq!(notgitlab.url, "https://notgitlab.com/group/repo");
    assert_eq!(notgitlab.r#ref, None);
    assert_eq!(notgitlab.subpath, None);
    assert_eq!(notgitlab.skill_filter, None);
    assert_eq!(notgitlab.local_path, None);
}

#[test]
fn generic_download_proxy_and_well_known_cases() {
    for url in [
        "https://raw.githubusercontent.com/acme/skills/main/SKILL.md",
        "https://github.com/acme/skills/releases/download/v1/skills.tgz",
        "https://github.com/acme/skills/archive/refs/heads/main.zip",
        "https://gitlab.com/acme/skills/-/archive/main/skills-main.tar.gz",
    ] {
        let got = parse(url).unwrap();
        assert_eq!(got.kind, SourceKind::Download);
        assert_eq!(got.url, url);
        assert_eq!(got.r#ref, None);
        assert_eq!(got.subpath, None);
        assert_eq!(got.skill_filter, None);
        assert_eq!(got.local_path, None);
    }
    let proxies = [
        (
            "https://gh-proxy.org/github.com/giikin/skills",
            "https://gh-proxy.org/github.com/giikin/skills.git",
            None,
            None,
        ),
        (
            "https://gh-proxy.org/github.com/giikin/skills.git",
            "https://gh-proxy.org/github.com/giikin/skills.git",
            None,
            None,
        ),
        (
            "https://gh-proxy.org/https://github.com/giikin/skills/",
            "https://gh-proxy.org/https://github.com/giikin/skills.git",
            None,
            None,
        ),
        (
            "https://gh-proxy.org/github.com/owner/repo/tree/main/skills/my-skill",
            "https://gh-proxy.org/github.com/owner/repo.git",
            Some("main"),
            Some("skills/my-skill"),
        ),
        (
            "https://gh-proxy.org/github.com/owner/repo#v1.0.0@my-skill",
            "https://gh-proxy.org/github.com/owner/repo.git",
            Some("v1.0.0"),
            None,
        ),
        (
            "https://mirror.example.com:8443/gitlab.com/group/sub/repo.git",
            "https://mirror.example.com:8443/gitlab.com/group/sub/repo.git",
            None,
            None,
        ),
    ];
    for (input, url, r, sub) in proxies {
        let filter = match input {
            "https://gh-proxy.org/github.com/owner/repo#v1.0.0@my-skill" => Some("my-skill"),
            _ => None,
        };
        fields(input, SourceKind::Git, url, r, sub, filter);
    }
    for url in [
        "https://git.example.com/owner/repo",
        "https://internal.example.com/download?id=123",
    ] {
        let got = parse(url).unwrap();
        assert_eq!(got.kind, SourceKind::WellKnown);
        assert_eq!(got.url, url);
        assert_eq!(got.r#ref, None);
        assert_eq!(got.subpath, None);
        assert_eq!(got.skill_filter, None);
        assert_eq!(got.local_path, None);
    }
    let artifact = "https://gh-proxy.org/https://github.com/owner/repo/archive/main.zip";
    fields(artifact, SourceKind::WellKnown, artifact, None, None, None);
}

#[test]
fn github_shorthand_pins_filters_aliases_and_prefixes() {
    let rows = [
        (
            "owner/repo",
            "https://github.com/owner/repo.git",
            None,
            None,
            None,
        ),
        (
            "owner/repo/skills/my-skill",
            "https://github.com/owner/repo.git",
            None,
            Some("skills/my-skill"),
            None,
        ),
        (
            "owner/repo/",
            "https://github.com/owner/repo.git",
            None,
            None,
            None,
        ),
        (
            "owner/repo@my-skill",
            "https://github.com/owner/repo.git",
            None,
            None,
            Some("my-skill"),
        ),
        (
            "vercel-labs/agent-skills@find-skills",
            "https://github.com/vercel-labs/agent-skills.git",
            None,
            None,
            Some("find-skills"),
        ),
        (
            "mattpocock/skills@v1.3.1",
            "https://github.com/mattpocock/skills.git",
            Some("v1.3.1"),
            None,
            None,
        ),
        (
            "owner/repo@v1.2.3-beta.1+build.5",
            "https://github.com/owner/repo.git",
            Some("v1.2.3-beta.1+build.5"),
            None,
            None,
        ),
        (
            "owner/repo#my-branch",
            "https://github.com/owner/repo.git",
            Some("my-branch"),
            None,
            None,
        ),
        (
            "owner/repo/skills/my-skill#feature/skills",
            "https://github.com/owner/repo.git",
            Some("feature/skills"),
            Some("skills/my-skill"),
            None,
        ),
        (
            "owner/repo#my-branch@my-skill",
            "https://github.com/owner/repo.git",
            Some("my-branch"),
            None,
            Some("my-skill"),
        ),
        (
            "github:owner/repo",
            "https://github.com/owner/repo.git",
            None,
            None,
            None,
        ),
        (
            "github:owner/repo/skills/my-skill",
            "https://github.com/owner/repo.git",
            None,
            Some("skills/my-skill"),
            None,
        ),
        (
            "github:owner/repo@my-skill",
            "https://github.com/owner/repo.git",
            None,
            None,
            Some("my-skill"),
        ),
        (
            "github:googleworkspace/cli",
            "https://github.com/googleworkspace/cli.git",
            None,
            None,
            None,
        ),
        (
            "github:owner/repo#feature/install",
            "https://github.com/owner/repo.git",
            Some("feature/install"),
            None,
            None,
        ),
        (
            "owner/repo.git",
            "https://github.com/owner/repo.git",
            None,
            None,
            None,
        ),
        (
            "github:owner/repo.git",
            "https://github.com/owner/repo.git",
            None,
            None,
            None,
        ),
        (
            "owner/repo.git/skills/foo",
            "https://github.com/owner/repo.git",
            None,
            Some("skills/foo"),
            None,
        ),
        (
            "owner/repo.git@my-skill",
            "https://github.com/owner/repo.git",
            None,
            None,
            Some("my-skill"),
        ),
        (
            "https://x-access-token:SECRET@github.com/owner/repo/tree/main/skills",
            "https://github.com/owner/repo.git",
            Some("main"),
            Some("skills"),
            None,
        ),
    ];
    for (input, url, r, sub, filter) in rows {
        fields(input, SourceKind::Github, url, r, sub, filter);
    }
    fields(
        "https://oauth2:SECRET@gitlab.com/group/repo",
        SourceKind::Gitlab,
        "https://gitlab.com/group/repo.git",
        None,
        None,
        None,
    );
    for tag in ["1.2.3", "v1.2", "2026.10.1", "1.0.0-rc.1"] {
        fields(
            &format!("owner/repo@{tag}"),
            SourceKind::Github,
            "https://github.com/owner/repo.git",
            Some(tag),
            None,
            None,
        );
    }
    fields(
        "owner/repo@d22f72308106ef62f558cbde16dacb1f21031ae3",
        SourceKind::Github,
        "https://github.com/owner/repo.git",
        Some("d22f72308106ef62f558cbde16dacb1f21031ae3"),
        None,
        None,
    );
    for name in ["find-skills", "v2", "2", "v1.x", "web-design-guidelines"] {
        fields(
            &format!("owner/repo@{name}"),
            SourceKind::Github,
            "https://github.com/owner/repo.git",
            None,
            None,
            Some(name),
        );
    }
    let sha = "owner/repo@d22f72308106ef62f558cbde16dacb1f21031ae3";
    fields(
        sha,
        SourceKind::Github,
        "https://github.com/owner/repo.git",
        Some("d22f72308106ef62f558cbde16dacb1f21031ae3"),
        None,
        None,
    );
    fields(
        "coinbase/agentWallet",
        SourceKind::Github,
        "https://github.com/coinbase/agentic-wallet-skills.git",
        None,
        None,
        None,
    );
    fields(
        "vercel-labs/vercel-skills",
        SourceKind::Github,
        "https://github.com/vercel-labs/agent-skills.git",
        None,
        None,
        None,
    );
    fields(
        "gitlab:owner/repo",
        SourceKind::Gitlab,
        "https://gitlab.com/owner/repo.git",
        None,
        None,
        None,
    );
    fields(
        "gitlab:group/subgroup/repo",
        SourceKind::Gitlab,
        "https://gitlab.com/group/subgroup/repo.git",
        None,
        None,
        None,
    );
}

#[test]
fn fragment_filter_cases() {
    let rows = [
        ("owner/repo/", None),
        ("github:owner/repo.git/", None),
        ("https://www.github.com/owner/repo", None),
        ("https://www.gitlab.com/group/subgroup/repo", None),
        ("https://github.com/owner/repo", None),
        ("https://gitlab.com/group/subgroup/repo", None),
        ("https://gitlab.example.com/group/repo/-/tree/main", None),
        (
            "https://gitlab.example.com/group/repo/-/tree/main/skills",
            Some("skills"),
        ),
        ("https://git.example.com/owner/repo.git", None),
        ("ssh://git@example.com:2222/owner/repo", None),
        ("ssh://git@example.com/owner/repo.git", None),
        ("git@example.com:owner/repo.git", None),
        ("git@github.com:owner/repo/tree/main", None),
        ("git@github.com:owner/repo/tree/main/skills", Some("skills")),
    ];
    for (src, sub) in rows {
        let input = format!("{src}#main@my%20skill");
        let got = parse(&input).unwrap();
        assert_eq!(got.r#ref.as_deref(), Some("main"), "{input}");
        assert_eq!(got.skill_filter.as_deref(), Some("my skill"), "{input}");
        assert_eq!(got.subpath.as_deref(), sub, "{input}");
        assert!(!got.url.contains('#'));
    }
    for src in [
        "https://github.com/owner/repo/tree/main#other@review",
        "https://gitlab.example.com/group/repo/-/tree/main#other@review",
        "git@github.com:owner/repo/tree/main#other@review",
    ] {
        let got = parse(src).unwrap();
        assert_eq!(got.r#ref.as_deref(), Some("main"));
        assert_eq!(got.skill_filter.as_deref(), Some("review"));
    }
}

#[test]
fn local_paths_git_fallbacks_and_traversal() {
    let local_rows = [
        ("./my-skills", "/work/project", "/work/project/my-skills"),
        ("../other-skills", "/work/project", "/work/other-skills"),
        (".", "/work/project", "/work/project"),
        ("/home/user/skills", "/work/project", "/home/user/skills"),
    ];
    for (input, cwd, expected) in local_rows {
        let got = parse_source(
            input,
            &ParseSourceOptions {
                cwd: Some(cwd.into()),
                github_host: None,
            },
        )
        .unwrap();
        assert_eq!(got.kind, SourceKind::Local, "{input}: kind");
        assert_eq!(got.url, expected, "{input}: url");
        assert_eq!(
            got.local_path.as_deref(),
            Some(expected),
            "{input}: local_path"
        );
        assert_eq!(got.r#ref, None, "{input}: ref");
        assert_eq!(got.subpath, None, "{input}: subpath");
        assert_eq!(got.skill_filter, None, "{input}: skill_filter");
    }
    let windows_rows = [
        (".\\my skills", "C:\\work\\project\\my skills"),
        ("..\\my skills", "C:\\work\\my skills"),
    ];
    for (input, expected) in windows_rows {
        let got = parse_source(
            input,
            &ParseSourceOptions {
                cwd: Some("C:\\work\\project".into()),
                github_host: None,
            },
        )
        .unwrap();
        assert_eq!(got.kind, SourceKind::Local, "{input}: kind");
        assert_eq!(got.url, expected, "{input}: url");
        assert_eq!(
            got.local_path.as_deref(),
            Some(expected),
            "{input}: local_path"
        );
        assert_eq!(got.r#ref, None, "{input}: ref");
        assert_eq!(got.subpath, None, "{input}: subpath");
        assert_eq!(got.skill_filter, None, "{input}: skill_filter");
    }
    let rows = [
        (
            "git@github.com:owner/repo.git",
            "git@github.com:owner/repo.git",
            None,
            None,
        ),
        (
            "git@github.com:owner/repo.git#feature/install",
            "git@github.com:owner/repo.git",
            Some("feature/install"),
            None,
        ),
        (
            "git@github.com:owner/repo/tree/mybranch",
            "git@github.com:owner/repo.git",
            Some("mybranch"),
            None,
        ),
        (
            "git@github.com:owner/repo/tree/mybranch/skills/foo",
            "git@github.com:owner/repo.git",
            Some("mybranch"),
            Some("skills/foo"),
        ),
        (
            "git@github.com:owner/repo.git/tree/mybranch",
            "git@github.com:owner/repo.git",
            Some("mybranch"),
            None,
        ),
        (
            "git@git.example.com:group/repo/tree/mybranch.git",
            "git@git.example.com:group/repo/tree/mybranch.git",
            None,
            None,
        ),
        (
            "https://git.example.com/owner/repo.git",
            "https://git.example.com/owner/repo.git",
            None,
            None,
        ),
        (
            "https://git.example.com/owner/repo.git#release-2026",
            "https://git.example.com/owner/repo.git",
            Some("release-2026"),
            None,
        ),
        (
            "ssh://git@git.example.com:7999/owner/repo.git#release-2026",
            "ssh://git@git.example.com:7999/owner/repo.git",
            Some("release-2026"),
            None,
        ),
    ];
    for (input, url, r, sub) in rows {
        fields(input, SourceKind::Git, url, r, sub, None);
    }
    for input in [
        "https://github.com/owner/repo/tree/main/../../etc?x=1",
        "https://github.com/owner/repo/tree/main/%2e%2e/etc",
        "https://gitlab.com/owner/repo/-/tree/main/..%2F..%2Fetc",
        "https://git.corp.com/owner/repo/-/tree/main/a/../../etc",
        "https://codeberg.org/acme/skills/src/branch/main/../../../archive/v1.zip",
        "gitea:git.example.com/acme/skills/src/branch/main/%2e%2e/%2e%2e/archive/v1.zip",
        "git@github.com:owner/repo/tree/main/../../etc",
    ] {
        assert_err_contains(parse(input), "Unsafe subpath", input);
    }
    for input in [
        "gitea:",
        "gitea:ftp://git.example.com/owner/repo",
        "gitea:git.example.com/owner/repo/src/branch",
    ] {
        assert_err_contains(parse(input), "gitea: must be", input);
    }
}

#[test]
fn default_cwd_resolves_relative_local_paths() {
    let cwd = std::env::current_dir().unwrap();
    for (input, expected) in [
        (".", cwd.clone()),
        ("./skills", cwd.join("skills")),
        ("./nested/../skills", cwd.join("skills")),
    ] {
        for parsed in [parse(input).unwrap(), parse_add_source(input).unwrap()] {
            assert_eq!(parsed.kind, SourceKind::Local, "{input}");
            assert_eq!(std::path::Path::new(&parsed.url), expected, "{input}");
            assert_eq!(parsed.local_path.as_deref(), Some(parsed.url.as_str()));
        }
    }
    let absolute = cwd.join("skills");
    let parsed = parse_add_source(absolute.to_str().unwrap()).unwrap();
    assert_eq!(parsed.kind, SourceKind::Local);
    assert_eq!(std::path::Path::new(&parsed.url), absolute);
}

#[test]
fn add_source_selector_and_alias_cases() {
    let url = "https://registry.example.com/pack?version=1%2F2";
    let selected = "https://registry.example.com/pack?version=1%2F2#@Friendly%20Skill";
    let got = parse_add_source(selected).unwrap();
    assert_eq!(got.kind, SourceKind::WellKnown);
    assert_eq!(got.url, url);
    assert_eq!(got.skill_filter.as_deref(), Some("Friendly Skill"));
    assert_eq!(parse(selected).unwrap().url, selected);
    for anchor in ["#overview", "#overview#@healthy"] {
        let got = parse_add_source(&format!("{url}{anchor}")).unwrap();
        assert_eq!(got.url, format!("{url}{anchor}"));
        assert_eq!(got.skill_filter, None);
    }
    let artifact = "https://codeload.github.com/acme/skills/tar.gz/main#@healthy";
    let got = parse_add_source(artifact).unwrap();
    assert_eq!(got.kind, SourceKind::Download);
    assert_eq!(got.url, artifact);
    for (url, filter) in [
        ("https://registry.example.com/repos.git/pack", "healthy"),
        ("https://registry.example.com/pack", "*.git"),
    ] {
        let got = parse_add_source(&format!("{url}#@{filter}")).unwrap();
        assert_eq!(got.kind, SourceKind::WellKnown);
        assert_eq!(got.url, url);
        assert_eq!(got.skill_filter.as_deref(), Some(filter));
        assert_eq!(got.r#ref, None);
        assert_eq!(got.subpath, None);
        assert_eq!(got.local_path, None);
    }
    for url in [
        "https://github.com.example.com/owner/repo",
        "https://example.com/?next=github.com/owner/repo",
    ] {
        let got = parse(url).unwrap();
        assert_ne!(got.kind, SourceKind::Github);
        assert_eq!(got.url, url);
    }
}

#[test]
fn get_owner_repo_case_table() {
    let rows = [
        ("https://github.com/owner/repo", Some("owner/repo")),
        ("https://github.com/owner/repo.git", Some("owner/repo")),
        (
            "https://github.com/owner/repo/tree/main/skills/my-skill",
            Some("owner/repo"),
        ),
        ("owner/repo", Some("owner/repo")),
        ("owner/repo/skills/my-skill", Some("owner/repo")),
        ("https://gitlab.com/owner/repo", Some("owner/repo")),
        (
            "https://gitlab.com/owner/repo/-/tree/main/skills",
            Some("owner/repo"),
        ),
        (
            "https://gitlab.com/coresofthq/ai/agent-skills",
            Some("coresofthq/ai/agent-skills"),
        ),
        ("./my-skills", None),
        ("/home/user/skills", None),
        ("https://git.example.com/owner/repo.git", Some("owner/repo")),
        ("git@github.com:owner/repo.git", Some("owner/repo")),
        ("https://gitlab.company.com/team/repo", Some("team/repo")),
        (
            "https://git.internal.io/myteam/skills.git",
            Some("myteam/skills"),
        ),
        (
            "https://gitlab.com/group/subgroup/repo",
            Some("group/subgroup/repo"),
        ),
        (
            "https://gitlab.com/org/team/project/repo.git",
            Some("org/team/project/repo"),
        ),
        (
            "https://gitlab.com/group/subgroup/repo?ref=main",
            Some("group/subgroup/repo"),
        ),
        (
            "https://gitlab.company.com/division/team/repo.git",
            Some("division/team/repo"),
        ),
        ("git@gitlab.com:owner/repo.git", Some("owner/repo")),
        (
            "git@gitlab.com:group/subgroup/project/repo.git",
            Some("group/subgroup/project/repo"),
        ),
        ("git@github.com:owner/repo", Some("owner/repo")),
        ("git@github.com:repo.git", None),
        (
            "git@git.company.com:org/team/repo.git",
            Some("org/team/repo"),
        ),
        (
            "ssh://git@git.company.com:7999/org/team/repo.git",
            Some("org/team/repo"),
        ),
    ];
    for (input, expected) in rows {
        assert_eq!(
            get_owner_repo(&parse(input).unwrap()).as_deref(),
            expected,
            "{input}"
        );
    }
    for url in [
        "https://git.example.com/owner/repo?ref=main",
        "https://git.example.com/owner/repo#readme",
        "https://git.example.com/owner/repo.git?ref=main",
    ] {
        let parsed = ParsedSource {
            kind: SourceKind::Git,
            url: url.into(),
            ..Default::default()
        };
        assert_eq!(
            get_owner_repo(&parsed).as_deref(),
            Some("owner/repo"),
            "{url}"
        );
    }
}

#[test]
fn prefix_and_github_enterprise_source_cases() {
    for fragment in [
        "#release%40v1@review",
        "#release%2540v1@review",
        "#main@code%40review",
        "#main@code%2520review",
        "#@review",
        "#feature/install@review",
    ] {
        assert_eq!(
            parse(&format!("github:owner/repo{fragment}")).unwrap(),
            parse(&format!("owner/repo{fragment}")).unwrap(),
            "{fragment}"
        );
    }
    for fragment in ["#release%40v1", "#release%2540v1", "#feature/install"] {
        assert_eq!(
            parse(&format!("gitlab:owner/repo{fragment}")).unwrap(),
            parse(&format!("https://gitlab.com/owner/repo{fragment}")).unwrap(),
            "{fragment}"
        );
    }
    for (input, url, r, sub, filter) in [
        (
            "acme/agent-skills",
            "https://github.example.com/acme/agent-skills.git",
            None,
            None,
            None,
        ),
        (
            "github:acme/agent-skills@review",
            "https://github.example.com/acme/agent-skills.git",
            None,
            None,
            Some("review"),
        ),
        (
            "https://github.example.com/acme/agent-skills/tree/main/skills/review",
            "https://github.example.com/acme/agent-skills.git",
            Some("main"),
            Some("skills/review"),
            None,
        ),
        (
            "https://github.example.com/acme/agent-skills/tree/main/skills/review/?x=1",
            "https://github.example.com/acme/agent-skills.git",
            Some("main"),
            Some("skills/review"),
            None,
        ),
        (
            "https://github.com/owner/repo",
            "https://github.com/owner/repo.git",
            None,
            None,
            None,
        ),
    ] {
        let opts = ParseSourceOptions {
            github_host: Some("github.example.com".into()),
            cwd: None,
        };
        let got = parse_source(input, &opts).unwrap();
        assert_eq!(got.url, url);
        assert_eq!(got.r#ref.as_deref(), r);
        assert_eq!(got.subpath.as_deref(), sub);
        assert_eq!(got.skill_filter.as_deref(), filter);
    }
}

#[test]
fn bare_domain_and_existing_local_target_cases() {
    for domain in [
        "openagreements.org",
        "skills.example.com",
        "skills.example.com:8443",
        "my-skills.example-host.com",
    ] {
        fields(
            domain,
            SourceKind::WellKnown,
            &format!("https://{domain}"),
            None,
            None,
            None,
        );
    }
    for input in [
        "repo.git",
        "repo.GIT",
        "intranet",
        "github.com",
        "gitlab.com",
        "raw.githubusercontent.com",
        "example.com:99999",
        "127.0.0.1",
        "1.2.3",
    ] {
        fields(input, SourceKind::Git, input, None, None, None);
    }
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    std::fs::create_dir_all(base.join("example.com")).unwrap();
    std::fs::create_dir_all(base.join("bare.example.com.git")).unwrap();
    std::fs::write(base.join("skills.bundle"), "").unwrap();
    for input in ["example.com", "bare.example.com", "skills.bundle"] {
        let got = parse_source(
            input,
            &ParseSourceOptions {
                cwd: Some(base.display().to_string()),
                github_host: None,
            },
        )
        .unwrap();
        assert_eq!(got.kind, SourceKind::Git);
        assert_eq!(got.url, input);
        assert_eq!(got.r#ref, None);
        assert_eq!(got.subpath, None);
        assert_eq!(got.skill_filter, None);
        assert_eq!(got.local_path, None);
    }
    let https = parse_source(
        "https://example.com",
        &ParseSourceOptions {
            cwd: Some(base.display().to_string()),
            github_host: None,
        },
    )
    .unwrap();
    assert_eq!(https.kind, SourceKind::WellKnown);
    assert_eq!(https.url, "https://example.com");
    assert_eq!(https.r#ref, None);
    assert_eq!(https.subpath, None);
    assert_eq!(https.skill_filter, None);
    assert_eq!(https.local_path, None);
    let local = parse_source(
        "./example.com",
        &ParseSourceOptions {
            cwd: Some(base.display().to_string()),
            github_host: None,
        },
    )
    .unwrap();
    let expected_local = base.join("example.com").display().to_string();
    assert_eq!(local.kind, SourceKind::Local);
    assert_eq!(local.url, expected_local);
    assert_eq!(local.local_path.as_deref(), Some(expected_local.as_str()));
    assert_eq!(local.r#ref, None);
    assert_eq!(local.subpath, None);
    assert_eq!(local.skill_filter, None);
}

#[test]
fn github_root_fragment_ref_cases() {
    for url in [
        "https://github.com/owner/repo#readme",
        "https://github.com/owner/repo/#readme",
        "https://github.com/owner/repo?tab=readme-ov-file#agent-skills",
        "github.com/owner/repo#readme",
    ] {
        assert!(has_github_root_fragment_ref(url), "{url}");
    }
    for url in [
        "https://github.com/owner/repo.git#foo",
        "github.com/owner/repo.git#foo",
        "https://github.com/owner/repo/tree/main/skills#readme",
        "https://github.com/owner/repo#@skill",
        "https://github.com/owner/repo#",
        "https://gitlab.com/owner/repo#readme",
        "owner/repo#readme",
        "git@github.com:owner/repo#readme",
    ] {
        assert!(!has_github_root_fragment_ref(url), "{url}");
    }
}

#[test]
fn ssh_tree_ref_and_subpath_are_decoded_after_splitting() {
    fields(
        "git@github.com:owner/repo.git/tree/feature%2Fx/my%20skill#@review",
        SourceKind::Git,
        "git@github.com:owner/repo.git",
        Some("feature/x"),
        Some("my skill"),
        Some("review"),
    );
    // An encoded slash must not smuggle a traversal past the split.
    assert_err_contains(
        parse("git@github.com:owner/repo/tree/main/..%2F..%2Fetc"),
        "Unsafe subpath",
        "encoded traversal",
    );
}

#[test]
fn prefixed_shorthand_preserves_pinned_github_host() {
    let source = "github:acme/agent-skills/skills/review#release%2Fv1";
    for host in ["github.example.com", "github.com"] {
        let got = parse_source(
            source,
            &ParseSourceOptions {
                cwd: None,
                github_host: Some(host.into()),
            },
        )
        .unwrap();
        assert_eq!(got.url, format!("https://{host}/acme/agent-skills.git"));
        assert_eq!(got.r#ref.as_deref(), Some("release/v1"));
        assert_eq!(got.subpath.as_deref(), Some("skills/review"));
    }
}

#[test]
fn unencoded_ref_slash_cases() {
    let options = ParseSourceOptions::default();
    for url in [
        "https://github.com/owner/repo/tree/feature/foo",
        "https://github.com/owner/repo/tree/feature/foo/skills/x#@review",
        "github.com/owner/repo/tree/feature/foo",
        "https://gitlab.com/group/subgroup/repo/-/tree/feature/foo/skills?ref_type=heads",
        "https://gitlab.example.com/group/repo/-/tree/feature/foo",
        "gitlab:group/repo/-/tree/feature/foo",
        "https://proxy.example.com/https://github.com/owner/repo/tree/feature/foo",
    ] {
        assert!(may_have_unencoded_ref_slash(url, &options), "{url}");
    }
    let sha_url = format!(
        "https://github.com/owner/repo/tree/{}/skills",
        "a".repeat(40)
    );
    for url in [
        "https://github.com/owner/repo/tree/feature%2Ffoo/skills",
        "https://github.com/owner/repo/tree/feature",
        "https://github.com/owner/repo/tree/feature/",
        sha_url.as_str(),
        "https://github.com/owner/repo#feature",
        "owner/repo/tree/feature/foo#feature",
        "https://dev.azure.com/org/project/_git/repo?path=/tree/feature&version=GBfeature",
        "git@github.com:owner/repo/tree/feature/foo",
        "./tree/feature/foo",
    ] {
        assert!(!may_have_unencoded_ref_slash(url, &options), "{url}");
    }
    let enterprise = ParseSourceOptions {
        cwd: None,
        github_host: Some("github.example.com".into()),
    };
    assert!(may_have_unencoded_ref_slash(
        "https://github.example.com/owner/repo/tree/feature/foo",
        &enterprise
    ));
}

#[test]
fn hosted_artifacts_on_www_hosts_are_downloads() {
    for url in [
        "https://github.com/acme/skills/releases/download/v1/skills.tgz",
        "https://www.github.com/acme/skills/releases/download/v1/skills.tgz",
        "https://gitlab.com/acme/skills/-/archive/main/skills-main.tar.gz",
        "https://www.gitlab.com/acme/skills/-/archive/main/skills-main.tar.gz",
    ] {
        fields(url, SourceKind::Download, url, None, None, None);
    }
}

#[test]
fn ssh_tree_paths_ignore_a_trailing_slash() {
    for (path, subpath) in [("main/", None), ("main/skills/", Some("skills"))] {
        fields(
            &format!("git@github.com:owner/repo/tree/{path}"),
            SourceKind::Git,
            "git@github.com:owner/repo.git",
            Some("main"),
            subpath,
            None,
        );
    }
}

#[test]
fn scp_style_fragment_is_a_git_ref_for_any_ssh_user() {
    fields(
        "org-123@github.com:owner/repo.git#v1",
        SourceKind::Git,
        "org-123@github.com:owner/repo.git",
        Some("v1"),
        None,
        None,
    );
    fields(
        "deploy@git.example.com:team/skills#v1@review",
        SourceKind::Git,
        "deploy@git.example.com:team/skills",
        Some("v1"),
        None,
        Some("review"),
    );
}

#[test]
fn bare_domain_selects_a_skill_like_its_https_url() {
    let cwd = tempfile::tempdir().unwrap();
    let options = ParseSourceOptions {
        cwd: Some(cwd.path().to_string_lossy().into_owned()),
        ..Default::default()
    };
    let got =
        parse_add_source_with_options("skills.example.com:8443#@code%20review", &options).unwrap();
    assert_eq!(got.kind, SourceKind::WellKnown);
    assert_eq!(got.url, "https://skills.example.com:8443");
    assert_eq!(got.skill_filter.as_deref(), Some("code review"));

    // An existing local folder with that exact name wins.
    std::fs::create_dir(cwd.path().join("skills.example.com#@review")).unwrap();
    let local = parse_add_source_with_options("skills.example.com#@review", &options);
    assert!(local.map_or(true, |source| source.kind != SourceKind::WellKnown));
}
