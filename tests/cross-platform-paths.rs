use std::path::MAIN_SEPARATOR;
fn shorten_path(full: &str, cwd: &str, home: &str, sep: &str) -> String {
    if full == home || full.starts_with(&format!("{home}{sep}")) {
        format!("~{}", &full[home.len()..])
    } else if full == cwd || full.starts_with(&format!("{cwd}{sep}")) {
        format!(".{}", &full[cwd.len()..])
    } else {
        full.into()
    }
}
fn is_valid_skill_file(f: &str) -> bool {
    !f.starts_with('/') && !f.starts_with('\\') && !f.contains("..")
}
fn normalize_skill_path(p: &str) -> String {
    let mut x = p.to_owned();
    if x.ends_with("/SKILL.md") || x.ends_with("\\SKILL.md") {
        x.truncate(x.len() - 9)
    } else if x.ends_with("SKILL.md") {
        x.truncate(x.len() - 8)
    }
    if x.ends_with('/') || x.ends_with('\\') {
        x.pop();
    }
    x.replace('\\', "/")
}
#[cfg(unix)]
#[test]
fn replaces_home_unix() {
    assert_eq!(
        shorten_path(
            "/Users/test/documents/file.txt",
            "/Users/test/projects/myproject",
            "/Users/test",
            "/"
        ),
        "~/documents/file.txt"
    );
}
#[cfg(unix)]
#[test]
fn prefers_home_over_cwd_unix() {
    assert_eq!(
        shorten_path(
            "/Users/test/projects/myproject/src/file.txt",
            "/Users/test/projects/myproject",
            "/Users/test",
            "/"
        ),
        "~/projects/myproject/src/file.txt"
    );
}
#[cfg(unix)]
#[test]
fn replaces_cwd_unix() {
    assert_eq!(
        shorten_path(
            "/var/www/myproject/src/file.txt",
            "/var/www/myproject",
            "/Users/test",
            "/"
        ),
        "./src/file.txt"
    );
}
#[cfg(unix)]
#[test]
fn unchanged_unix() {
    assert_eq!(
        shorten_path(
            "/var/log/system.log",
            "/Users/test/projects/myproject",
            "/Users/test",
            "/"
        ),
        "/var/log/system.log"
    );
}
#[cfg(unix)]
#[test]
fn exact_home_unix() {
    assert_eq!(
        shorten_path(
            "/Users/test",
            "/Users/test/projects/myproject",
            "/Users/test",
            "/"
        ),
        "~"
    );
}
#[cfg(unix)]
#[test]
fn exact_cwd_under_home_unix() {
    assert_eq!(
        shorten_path(
            "/Users/test/projects/myproject",
            "/Users/test/projects/myproject",
            "/Users/test",
            "/"
        ),
        "~/projects/myproject"
    );
}
#[cfg(unix)]
#[test]
fn exact_cwd_outside_home_unix() {
    assert_eq!(
        shorten_path(
            "/var/www/myproject",
            "/var/www/myproject",
            "/Users/test",
            "/"
        ),
        "."
    );
}
#[cfg(unix)]
#[test]
fn avoids_partial_home_unix() {
    assert_eq!(
        shorten_path(
            "/Users/tester/file.txt",
            "/Users/test/projects/myproject",
            "/Users/test",
            "/"
        ),
        "/Users/tester/file.txt"
    );
}
#[cfg(unix)]
#[test]
fn avoids_partial_cwd_unix() {
    assert_eq!(
        shorten_path(
            "/Users/test/projects/myproject2/file.txt",
            "/Users/test/projects/myproject",
            "/Users/test",
            "/"
        ),
        "~/projects/myproject2/file.txt"
    );
}
#[cfg(windows)]
#[test]
fn replaces_home_windows() {
    assert_eq!(
        shorten_path(
            "C:\\Users\\test\\documents\\file.txt",
            "C:\\Users\\test\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        "~\\documents\\file.txt"
    );
}
#[cfg(windows)]
#[test]
fn prefers_home_over_cwd_windows() {
    assert_eq!(
        shorten_path(
            "C:\\Users\\test\\projects\\myproject\\src\\file.txt",
            "C:\\Users\\test\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        "~\\projects\\myproject\\src\\file.txt"
    );
}
#[cfg(windows)]
#[test]
fn replaces_cwd_windows() {
    assert_eq!(
        shorten_path(
            "D:\\projects\\myproject\\src\\file.txt",
            "D:\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        ".\\src\\file.txt"
    );
}
#[cfg(windows)]
#[test]
fn unchanged_windows() {
    assert_eq!(
        shorten_path(
            "D:\\logs\\system.log",
            "C:\\Users\\test\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        "D:\\logs\\system.log"
    );
}
#[cfg(windows)]
#[test]
fn exact_home_windows() {
    assert_eq!(
        shorten_path(
            "C:\\Users\\test",
            "C:\\Users\\test\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        "~"
    );
}
#[cfg(windows)]
#[test]
fn exact_cwd_under_home_windows() {
    assert_eq!(
        shorten_path(
            "C:\\Users\\test\\projects\\myproject",
            "C:\\Users\\test\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        "~\\projects\\myproject"
    );
}
#[cfg(windows)]
#[test]
fn exact_cwd_outside_home_windows() {
    assert_eq!(
        shorten_path(
            "D:\\projects\\myproject",
            "D:\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        "."
    );
}
#[cfg(windows)]
#[test]
fn avoids_partial_home_windows() {
    assert_eq!(
        shorten_path(
            "C:\\Users\\tester\\file.txt",
            "C:\\Users\\test\\projects\\myproject",
            "C:\\Users\\test",
            "\\"
        ),
        "C:\\Users\\tester\\file.txt"
    );
}
#[test]
fn accepts_relative_skill_file_paths() {
    for p in ["SKILL.md", "src/helper.txt", "assets/logo.png"] {
        assert!(is_valid_skill_file(p));
    }
}
#[test]
fn rejects_forward_absolute_paths() {
    assert!(!is_valid_skill_file("/etc/passwd"));
    assert!(!is_valid_skill_file("/SKILL.md"));
}
#[test]
fn rejects_backslash_absolute_paths() {
    assert!(!is_valid_skill_file("\\Windows\\System32"));
    assert!(!is_valid_skill_file("\\SKILL.md"));
}
#[test]
fn rejects_traversal_paths() {
    for p in [
        "../../../etc/passwd",
        "foo/../../../etc/passwd",
        "..\\..\\Windows\\System32",
    ] {
        assert!(!is_valid_skill_file(p));
    }
}
#[test]
fn allows_safe_dots() {
    for p in ["file.name.txt", ".hidden", ".config"] {
        assert!(is_valid_skill_file(p));
    }
}
#[test]
fn rejects_double_dot_anywhere() {
    assert!(!is_valid_skill_file("...dots"));
    assert!(!is_valid_skill_file("file..name"));
}
#[cfg(unix)]
#[test]
fn removes_unix_skill_suffix() {
    assert_eq!(
        normalize_skill_path("skills/my-skill/SKILL.md"),
        "skills/my-skill"
    );
}
#[cfg(windows)]
#[test]
fn removes_windows_skill_suffix() {
    assert_eq!(
        normalize_skill_path("skills\\my-skill\\SKILL.md"),
        "skills/my-skill"
    );
}
#[test]
fn removes_bare_skill_filename() {
    assert_eq!(normalize_skill_path("SKILL.md"), "");
}
#[test]
fn removes_trailing_forward_slash() {
    assert_eq!(normalize_skill_path("skills/my-skill/"), "skills/my-skill");
}
#[test]
fn removes_trailing_backslash() {
    assert_eq!(
        normalize_skill_path("skills\\my-skill\\"),
        "skills/my-skill"
    );
}
#[cfg(windows)]
#[test]
fn converts_windows_separators() {
    assert_eq!(
        normalize_skill_path("skills\\.curated\\advanced-skill\\SKILL.md"),
        "skills/.curated/advanced-skill"
    );
}
#[test]
fn normalizes_mixed_separators() {
    assert_eq!(
        normalize_skill_path("skills/category\\my-skill/SKILL.md"),
        "skills/category/my-skill"
    );
}
#[test]
fn handles_root_skill_path() {
    assert_eq!(normalize_skill_path("/SKILL.md"), "");
}
#[cfg(windows)]
#[test]
fn handles_deep_windows_path() {
    assert_eq!(normalize_skill_path("a\\b\\c\\d\\e\\SKILL.md"), "a/b/c/d/e");
}
#[test]
fn platform_separator_is_supported() {
    // The platform separator must be treated as a path separator by
    // normalize_skill_path, whatever it is on this OS.
    let p = format!("a{MAIN_SEPARATOR}SKILL.md");
    assert_eq!(normalize_skill_path(&p), "a");
}
