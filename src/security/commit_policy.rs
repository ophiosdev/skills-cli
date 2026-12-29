//! Minimum age and GitHub verification policy for Git checkouts
//! (upstream `src/security/commit-policy.ts`).

use crate::diagnostics::{warn, Diagnostic, Result};
use crate::sources::blob::{fetch_commit_verification, CommitVerification};
use crate::sources::git::{
    get_head_metadata, git_remote_host, parse_github_repo_url, HeadMetadata,
};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// The `git.minimumAge` / `git.verifiedOnly` settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CommitPolicy {
    /// Whole minutes.
    pub minimum_age: Option<u64>,
    pub verified_only: Option<bool>,
}

impl CommitPolicy {
    /// A positive minimum age requires verification unless explicitly disabled.
    pub fn requires_verified_commit(&self) -> bool {
        self.verified_only
            .unwrap_or(self.minimum_age.unwrap_or(0) > 0)
    }

    pub fn is_active(&self) -> bool {
        self.minimum_age.unwrap_or(0) > 0 || self.verified_only == Some(true)
    }
}

static COMMIT_POLICY: Mutex<Option<CommitPolicy>> = Mutex::new(None);

pub fn set_commit_policy(policy: Option<CommitPolicy>) {
    *COMMIT_POLICY.lock().unwrap_or_else(|e| e.into_inner()) = policy;
}

/// The configured policy, or `None` when it would not check anything.
pub fn commit_policy() -> Option<CommitPolicy> {
    COMMIT_POLICY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .filter(CommitPolicy::is_active)
}

pub fn is_commit_policy_error(error: &Diagnostic) -> bool {
    crate::diagnostics::COMMIT_POLICY_DIAGNOSTIC_CODES.contains(&error.code.as_str())
}

fn verification_hint(implicit: bool) -> &'static str {
    if implicit {
        " git.minimumAge enables git.verifiedOnly by default."
    } else {
        ""
    }
}

fn metadata_unavailable() -> Diagnostic {
    Diagnostic::new(
        "SKILLS_COMMIT_METADATA_UNAVAILABLE",
        "Could not read the checked-out Git commit and its date.",
    )
}

fn verification_unavailable(commit: &str) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_VERIFICATION_UNAVAILABLE",
        format!("Could not obtain the required GitHub verification data for {commit}."),
    )
}

pub fn unverified_commit_age_warning() -> Diagnostic {
    Diagnostic::new(
        "SKILLS_UNVERIFIED_COMMIT_AGE",
        "git.verifiedOnly is false. The committer can backdate a commit to bypass git.minimumAge.",
    )
}

/// Return the exact SHA that passed the policy so callers can pin it.
pub fn check_commit_policy(repo_dir: &Path, url: &str, policy: &CommitPolicy) -> Result<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    evaluate_commit_policy(
        get_head_metadata(repo_dir),
        url,
        policy,
        now,
        fetch_commit_verification,
    )
}

/// `check_commit_policy` with the checkout, clock and GitHub lookup passed in.
pub fn evaluate_commit_policy(
    head: Option<HeadMetadata>,
    url: &str,
    policy: &CommitPolicy,
    now: i64,
    lookup: impl FnOnce(&str, &str, &str) -> Option<CommitVerification>,
) -> Result<String> {
    let minutes = policy.minimum_age.unwrap_or(0);
    let head = head.ok_or_else(metadata_unavailable)?;
    let commit: String = head.sha.chars().take(12).collect();
    let mut since = head.time;
    if policy.requires_verified_commit() {
        let hint = verification_hint(policy.verified_only.is_none());
        let (Some(repo), Some(host)) = (parse_github_repo_url(url), git_remote_host(url)) else {
            return Err(Diagnostic::new(
                "SKILLS_VERIFICATION_UNSUPPORTED",
                format!("Cannot verify {commit} on this Git host.{hint}"),
            ));
        };
        let record = lookup(&repo.slug, &head.sha, &host)
            .ok_or_else(|| verification_unavailable(&commit))?;
        if !record.verified {
            return Err(Diagnostic::new(
                "SKILLS_COMMIT_UNVERIFIED",
                format!("GitHub has not verified the signature on {commit}.{hint}"),
            ));
        }
        if minutes == 0 {
            return Ok(head.sha);
        }
        let verified_at = record
            .time
            .ok_or_else(|| verification_unavailable(&commit))?;
        // A newly verified, backdated commit must still wait the full interval.
        since = since.max(verified_at);
    } else {
        warn(&unverified_commit_age_warning());
    }

    let eligible = i64::try_from(minutes)
        .ok()
        .and_then(|minutes| minutes.checked_mul(60_000))
        .and_then(|wait| since.checked_add(wait));
    if eligible.is_some_and(|at| at <= now) {
        return Ok(head.sha);
    }
    let when = eligible
        .and_then(format_iso_millis)
        .map(|at| format!(" Eligible at {at}."))
        .unwrap_or_default();
    Err(Diagnostic::new(
        "SKILLS_COMMIT_AGE_BLOCKED",
        format!("Commit {commit} requires a wait of {minutes} minutes.{when}"),
    ))
}

/// JavaScript `Date` range: 100,000,000 days around the epoch.
const MAX_JS_DATE_MS: i64 = 8_640_000_000_000_000;
const DAY_MS: i64 = 86_400_000;

/// `Date.prototype.toISOString`, or `None` outside the range a `Date` holds.
fn format_iso_millis(millis: i64) -> Option<String> {
    if !(-MAX_JS_DATE_MS..=MAX_JS_DATE_MS).contains(&millis) {
        return None;
    }
    let (days, rest) = (millis.div_euclid(DAY_MS), millis.rem_euclid(DAY_MS));
    // Civil date from days since 1970-01-01, counting years from March.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let year = match year {
        0..=9999 => format!("{year:04}"),
        10_000.. => format!("+{year:06}"),
        _ => format!("-{:06}", -year),
    };
    let secs = rest / 1000;
    Some(format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        secs / 3600,
        secs / 60 % 60,
        secs % 60,
        rest % 1000
    ))
}

/// Milliseconds since the epoch of GitHub's `YYYY-MM-DDTHH:MM:SS[.fff]Z`.
pub(crate) fn parse_utc_timestamp(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let number = |from: usize, to: usize| -> Option<i64> {
        let part = bytes.get(from..to)?;
        part.iter()
            .all(u8::is_ascii_digit)
            .then(|| part.iter().fold(0, |n, b| n * 10 + i64::from(b - b'0')))
    };
    let separators = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if separators
        .iter()
        .any(|(at, sep)| bytes.get(*at) != Some(sep))
    {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let fraction = bytes.get(19..)?.strip_suffix(b"Z")?;
    let millis = match fraction.split_first() {
        None => 0,
        Some((b'.', digits)) if !digits.is_empty() && digits.iter().all(u8::is_ascii_digit) => {
            (0..3).fold(0, |n, at| {
                n * 10 + digits.get(at).map_or(0, |b| i64::from(b - b'0'))
            })
        }
        Some(_) => return None,
    };
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let yoe = shifted.rem_euclid(400);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * DAY_MS + (hour * 3600 + minute * 60 + second) * 1000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_round_trip() {
        for text in [
            "1970-01-01T00:00:00.000Z",
            "2000-02-29T23:59:59.999Z",
            "2026-12-20T00:00:01.000Z",
        ] {
            let millis = parse_utc_timestamp(text).unwrap();
            assert_eq!(format_iso_millis(millis).as_deref(), Some(text));
        }
        assert_eq!(
            parse_utc_timestamp("2026-12-20T00:00:00Z"),
            Some(1_797_724_800_000)
        );
        for text in [
            "",
            "2026-12-20",
            "2026-13-20T00:00:00Z",
            "2026-12-20T00:00:00+01:00",
        ] {
            assert_eq!(parse_utc_timestamp(text), None, "{text}");
        }
        assert_eq!(format_iso_millis(i64::MAX), None);
    }
}
