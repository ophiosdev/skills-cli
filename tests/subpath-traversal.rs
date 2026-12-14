//! Ported from referenences/vendor/skills/tests/subpath-traversal.test.ts
use skills::diagnostics::Result;
use skills::skills::discovery::is_subpath_safe;
use skills::sources::parser::{parse_source, sanitize_subpath, ParseSourceOptions};
use std::fmt::Debug;
use std::path::Path;

fn assert_unsafe_subpath<T: Debug>(result: Result<T>, label: &str) {
    let err = result.unwrap_err();
    assert!(err.to_string().contains("Unsafe subpath"), "{label}: {err}");
}

#[test]
fn allows_normal_subpaths() {
    for path in ["skills/my-skill", "path/to/skill", "src"] {
        assert_eq!(sanitize_subpath(path).unwrap(), path);
    }
}
#[test]
fn rejects_parent_segments_and_backslash_traversal() {
    for path in [
        "../etc",
        "../../etc/passwd",
        "skills/../../etc",
        "a/b/../../../etc",
        "..\\etc",
        "..\\..\\secret",
    ] {
        assert_unsafe_subpath(sanitize_subpath(path), path);
    }
}
#[test]
fn allows_dot_names_that_are_not_traversal() {
    for path in [
        ".hidden",
        "file.txt",
        "path/to/.config",
        "..skill",
        "skill..",
    ] {
        assert_eq!(sanitize_subpath(path).unwrap(), path);
    }
}
#[test]
fn detects_paths_that_escape_base() {
    for path in ["..", "../etc", "../../etc/passwd", "skills/../../.."] {
        assert!(!is_subpath_safe(Path::new("/tmp/repo"), path));
    }
    for path in ["skills", "skills/my-skill", "a/b/c"] {
        assert!(is_subpath_safe(Path::new("/tmp/repo"), path));
    }
}
#[test]
fn normalized_internal_traversal_can_stay_inside() {
    assert!(is_subpath_safe(Path::new("/tmp/repo"), "skills/../other"));
    assert!(is_subpath_safe(Path::new("/tmp/repo"), "."));
    assert!(is_subpath_safe(Path::new("/tmp/repo"), "skills/.."));
}
#[test]
fn rejects_github_and_gitlab_tree_traversal() {
    for url in [
        "https://github.com/owner/repo/tree/main/../../etc",
        "https://github.com/owner/repo/tree/main/a/b/../../../etc",
        "https://gitlab.com/owner/repo/-/tree/main/../../etc",
    ] {
        assert_unsafe_subpath(parse_source(url, &ParseSourceOptions::default()), url);
    }
    assert_eq!(
        parse_source(
            "https://github.com/owner/repo/tree/main/skills/my-skill",
            &ParseSourceOptions::default()
        )
        .unwrap()
        .subpath
        .as_deref(),
        Some("skills/my-skill")
    );
    assert_eq!(
        parse_source(
            "https://gitlab.com/owner/repo/-/tree/main/src/skills",
            &ParseSourceOptions::default()
        )
        .unwrap()
        .subpath
        .as_deref(),
        Some("src/skills")
    );
}
#[test]
fn rejects_shorthand_and_azure_path_traversal() {
    for url in [
        "owner/repo/../../etc",
        "https://dev.azure.com/fabrikam/Fiber/_git/skills?path=../../etc",
        "https://dev.azure.com/fabrikam/Fiber/_git/skills?path=%2e%2e/%2e%2e/etc",
    ] {
        assert_unsafe_subpath(parse_source(url, &ParseSourceOptions::default()), url);
    }
    assert_eq!(
        parse_source("owner/repo/skills/my-skill", &ParseSourceOptions::default())
            .unwrap()
            .subpath
            .as_deref(),
        Some("skills/my-skill")
    );
}
