//! Ported from referenences/vendor/skills/src/sources/github-host.test
//!
//! upstream stubs `GH_HOST` per case (`vi.stubEnv`) and restores with
//! `vi.unstubAllEnvs()` in `afterEach`. Rust tests share one process
//! environment across parallel test threads, so every case here holds
//! `ENV_LOCK` for its whole body and restores the saved `GH_HOST` on drop.
use skills::sources::github_host::{get_github_host, is_github_host};
use std::sync::{Mutex, MutexGuard};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn new() -> Self {
        let lock = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Self {
            _lock: lock,
            saved: std::env::var_os("GH_HOST"),
        }
    }

    fn set(&self, value: &str) {
        std::env::set_var("GH_HOST", value);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.saved {
            Some(value) => std::env::set_var("GH_HOST", value),
            None => std::env::remove_var("GH_HOST"),
        }
    }
}

#[test]
fn defaults_to_github_com() {
    let env = EnvGuard::new();
    env.set("");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn normalizes_a_single_trailing_dot() {
    let env = EnvGuard::new();
    env.set("github.example.com.");
    assert_eq!(get_github_host(), "github.example.com");
}

#[test]
fn accepts_github_example_com() {
    let env = EnvGuard::new();
    env.set("github.example.com");
    assert_eq!(get_github_host(), "github.example.com");
}

#[test]
fn accepts_ghe_internal() {
    let env = EnvGuard::new();
    env.set("ghe.internal");
    assert_eq!(get_github_host(), "ghe.internal");
}

#[test]
fn accepts_ghe() {
    let env = EnvGuard::new();
    env.set("ghe");
    assert_eq!(get_github_host(), "ghe");
}

#[test]
fn accepts_a_b_example_com() {
    let env = EnvGuard::new();
    env.set("a-b.example.com");
    assert_eq!(get_github_host(), "a-b.example.com");
}

#[test]
fn falls_back_for_leading_dash_label() {
    let env = EnvGuard::new();
    env.set("-h.example.com");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_double_trailing_dot() {
    let env = EnvGuard::new();
    env.set("github.example.com..");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_leading_dot() {
    let env = EnvGuard::new();
    env.set(".github.example.com");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_label_ending_in_dash() {
    let env = EnvGuard::new();
    env.set("example-.com");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_dash_led_sublabel() {
    let env = EnvGuard::new();
    env.set("ghe.-bad.com");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_url_value() {
    let env = EnvGuard::new();
    env.set("https://evil.com");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_user_at_host() {
    let env = EnvGuard::new();
    env.set("user@host");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_user_pass_at_host() {
    let env = EnvGuard::new();
    env.set("user:pass@host");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_host_with_port() {
    let env = EnvGuard::new();
    env.set("host:8080");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_host_with_path() {
    let env = EnvGuard::new();
    env.set("host/path");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_host_with_query() {
    let env = EnvGuard::new();
    env.set("host?x=1");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_host_with_fragment() {
    let env = EnvGuard::new();
    env.set("host#frag");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_ipv6_literal() {
    let env = EnvGuard::new();
    env.set("[::1]");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_host_with_space() {
    let env = EnvGuard::new();
    env.set("bad host");
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn falls_back_for_overlong_label() {
    let env = EnvGuard::new();
    env.set(&format!("{}.com", "a".repeat(64)));
    assert_eq!(get_github_host(), "github.com");
}

#[test]
fn matches_github_and_configured_host_case_insensitively() {
    let env = EnvGuard::new();
    env.set("ghe.internal");
    assert!(is_github_host("GitHub.com"));
    assert!(is_github_host("GHE.Internal"));
    assert!(!is_github_host("other.example.com"));
}

#[test]
fn ignores_single_trailing_dot() {
    let env = EnvGuard::new();
    env.set("github.example.com");
    assert!(is_github_host("github.example.com."));
    assert!(is_github_host("github.com."));
}
