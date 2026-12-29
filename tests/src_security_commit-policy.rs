//! Port of upstream `src/security/commit-policy.test.ts`.

use skills::diagnostics::{format_error, with_warning_handler, Diagnostic, Result};
use skills::security::commit_policy::{evaluate_commit_policy, CommitPolicy};
use skills::sources::blob::{parse_commit_verification, CommitVerification};
use skills::sources::git::HeadMetadata;
use std::cell::RefCell;
use std::rc::Rc;

/// 2026-12-20T00:00:00Z
const NOW: i64 = 1_797_724_800_000;
const CUTOFF: i64 = NOW - 60_000;

fn sha() -> String {
    "a".repeat(40)
}

const AGE: CommitPolicy = CommitPolicy {
    minimum_age: Some(1),
    verified_only: None,
};
const VERIFIED: CommitPolicy = CommitPolicy {
    minimum_age: None,
    verified_only: Some(true),
};

fn check(
    policy: CommitPolicy,
    head_time: i64,
    record: Option<(bool, Option<i64>)>,
) -> Result<String> {
    let head = HeadMetadata {
        sha: sha(),
        time: head_time,
    };
    evaluate_commit_policy(
        Some(head),
        "git@github.com:owner/repo.git",
        &policy,
        NOW,
        |slug, commit, host| {
            assert_eq!((slug, commit, host), ("owner/repo", &*sha(), "github.com"));
            record.map(|(verified, time)| CommitVerification { verified, time })
        },
    )
}

fn code(result: Result<String>) -> String {
    result.unwrap_err().code
}

#[test]
fn checks_both_clocks_against_the_inclusive_cutoff_for_the_exact_checkout() {
    assert_eq!(check(AGE, CUTOFF, Some((true, Some(CUTOFF)))), Ok(sha()));
    for (head, verified) in [(CUTOFF, CUTOFF + 1000), (CUTOFF + 1000, CUTOFF)] {
        let error = check(AGE, head, Some((true, Some(verified)))).unwrap_err();
        assert_eq!(
            format_error(&error),
            "[SKILLS_COMMIT_AGE_BLOCKED] Commit aaaaaaaaaaaa requires a wait of 1 minutes. \
             Eligible at 2026-12-20T00:00:01.000Z.\n\
             ╰▶ fix: Wait or pin an older eligible commit."
        );
    }
}

#[test]
fn requires_a_signature_even_without_an_age_when_requested() {
    assert!(!CommitPolicy {
        minimum_age: Some(0),
        verified_only: None
    }
    .is_active());
    let error = check(VERIFIED, CUTOFF, Some((false, None))).unwrap_err();
    assert_eq!(
        error.message,
        "GitHub has not verified the signature on aaaaaaaaaaaa."
    );
    assert_eq!(check(VERIFIED, CUTOFF, Some((true, None))), Ok(sha()));
}

#[test]
fn never_falls_back_to_the_committer_date_when_verification_is_required() {
    let unsigned = check(AGE, CUTOFF, Some((false, None))).unwrap_err();
    assert!(unsigned
        .message
        .contains("git.minimumAge enables git.verifiedOnly"));
    for record in [Some((true, None)), None] {
        assert_eq!(
            code(check(AGE, CUTOFF, record)),
            "SKILLS_VERIFICATION_UNAVAILABLE"
        );
    }
    let no_lookup = |_: &str, _: &str, _: &str| -> Option<CommitVerification> {
        panic!("must not contact GitHub")
    };
    let url = "https://github.com/owner/repo";
    assert_eq!(
        code(evaluate_commit_policy(None, url, &AGE, NOW, no_lookup)),
        "SKILLS_COMMIT_METADATA_UNAVAILABLE"
    );
    let head = Some(HeadMetadata {
        sha: sha(),
        time: 0,
    });
    let url = "https://git.example.test/owner/repo.git";
    assert_eq!(
        code(evaluate_commit_policy(head, url, &AGE, NOW, no_lookup)),
        "SKILLS_VERIFICATION_UNSUPPORTED"
    );
}

#[test]
fn only_uses_the_committer_clock_with_an_explicit_opt_out_and_warns() {
    let warnings: Rc<RefCell<Vec<Diagnostic>>> = Rc::default();
    let sink = warnings.clone();
    let result = with_warning_handler(
        move |warning| sink.borrow_mut().push(warning.clone()),
        || {
            let head = HeadMetadata {
                sha: sha(),
                time: CUTOFF,
            };
            let policy = CommitPolicy {
                verified_only: Some(false),
                ..AGE
            };
            evaluate_commit_policy(Some(head), "file:///repo", &policy, NOW, |_, _, _| {
                panic!("must not contact GitHub")
            })
        },
    );
    assert_eq!(result, Ok(sha()));
    let codes: Vec<String> = warnings.borrow().iter().map(|w| w.code.clone()).collect();
    assert_eq!(codes, ["SKILLS_UNVERIFIED_COMMIT_AGE"]);
}

#[test]
fn only_accepts_a_verification_record_for_the_requested_commit() {
    let body = |id: &str, verified: serde_json::Value| {
        serde_json::json!({
            "sha": id,
            "verification": { "verified": verified, "verified_at": "2026-12-19T23:59:00Z" }
        })
        .to_string()
    };
    assert_eq!(
        parse_commit_verification(&sha(), body(&sha(), true.into()).as_bytes()),
        Some(CommitVerification {
            verified: true,
            time: Some(CUTOFF)
        })
    );
    for invalid in [
        body(&"b".repeat(40), true.into()),
        body(&sha(), "true".into()),
        "null".to_string(),
        String::new(),
    ] {
        assert_eq!(parse_commit_verification(&sha(), invalid.as_bytes()), None);
    }
}
