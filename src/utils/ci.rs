//! Mirrors `src/utils/ci`: CI detection from environment variables.

const CI_ENV_VARS: &[&str] = &[
    "CI",
    "GITHUB_ACTIONS",
    "GITLAB_CI",
    "CIRCLECI",
    "TRAVIS",
    "BUILDKITE",
    "JENKINS_URL",
    "TEAMCITY_VERSION",
];

pub fn is_ci() -> bool {
    // upstream: `Boolean(process.env[name])` — present and non-empty counts.
    CI_ENV_VARS
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}
