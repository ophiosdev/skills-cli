//! UTC timestamps in the JavaScript `toISOString` format.

/// JavaScript `Date` range: 100,000,000 days around the epoch.
const MAX_JS_DATE_MS: i64 = 8_640_000_000_000_000;
pub(crate) const DAY_MS: i64 = 86_400_000;

/// `Date.prototype.toISOString`, or `None` outside the range a `Date` holds.
pub(crate) fn format_iso_millis(millis: i64) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_like_to_iso_string() {
        for (millis, text) in [
            (0, "1970-01-01T00:00:00.000Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
            (951_868_799_999, "2000-02-29T23:59:59.999Z"),
            (1_797_724_800_000, "2026-12-20T00:00:00.000Z"),
            (253_402_300_800_000, "+010000-01-01T00:00:00.000Z"),
            (-62_198_755_200_000, "-000001-01-01T00:00:00.000Z"),
        ] {
            assert_eq!(format_iso_millis(millis).as_deref(), Some(text));
        }
        assert!(format_iso_millis(MAX_JS_DATE_MS).is_some());
        assert_eq!(format_iso_millis(MAX_JS_DATE_MS + 1), None);
    }
}
