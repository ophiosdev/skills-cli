//! Mirrors `src/utils/concurrency`: env-tunable bounded parallelism.

const DEFAULT_FETCH_CONCURRENCY: usize = 4;
const DEFAULT_HTTP_CONCURRENCY: usize = 10;

fn parse_concurrency_env() -> Option<usize> {
    let raw = std::env::var("SKILLS_CLONE_CONCURRENCY").ok()?;
    parse_strict_positive(&raw).and_then(|v| usize::try_from(v).ok())
}

/// Strict decimal env value: `^[0-9]+$` and a positive safe integer
/// (`"50MB"`, `" 10 "`, `"+10"` are ignored, not prefix-parsed).
pub(crate) fn parse_strict_positive(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: u64 = raw.parse().ok()?;
    if value == 0 || value > 9_007_199_254_740_991 {
        return None;
    }
    Some(value)
}

#[cfg(test)]
mod strict_positive_tests {
    use super::parse_strict_positive;

    #[test]
    fn strict_positive_rejects_units_and_unsafe_integers() {
        for bad in [
            "",
            "   ",
            "0",
            "-5",
            "NaN",
            "Infinity",
            "50MB",
            "10m",
            "12.5",
            "10abc",
            "1e3",
            "0x10",
            "+10",
            " 10 ",
            "9007199254740992",
        ] {
            assert_eq!(parse_strict_positive(bad), None, "{bad:?}");
        }
        for (raw, expected) in [("600000", 600_000_u64), ("001500", 1500), ("1", 1)] {
            assert_eq!(parse_strict_positive(raw), Some(expected), "{raw:?}");
        }
    }
}

/// How many sources may clone or download at once; override with SKILLS_CLONE_CONCURRENCY.
pub fn fetch_concurrency() -> usize {
    parse_concurrency_env().unwrap_or(DEFAULT_FETCH_CONCURRENCY)
}

/// How many lightweight HTTP API calls (e.g. GitHub Trees, audits) may run at once.
pub fn http_concurrency() -> usize {
    parse_concurrency_env().unwrap_or(DEFAULT_HTTP_CONCURRENCY)
}

/// Map `items` through `f` with at most `limit` invocations in flight
/// (scoped worker threads pulling from a shared counter); results keep
/// input order.
pub fn map_concurrent<T, R, F>(items: &[T], limit: usize, f: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    let limit = limit.max(1).min(items.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel::<(usize, R)>();
    std::thread::scope(|scope| {
        for _ in 0..limit {
            let tx = tx.clone();
            let next = &next;
            let f = &f;
            scope.spawn(move || loop {
                // Relaxed suffices: the counter needs only atomicity; results
                // are synchronized through the mpsc channel / thread scope.
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if index >= items.len() {
                    break;
                }
                if tx.send((index, f(&items[index]))).is_err() {
                    break;
                }
            });
        }
        drop(tx);
        let mut results: Vec<Option<R>> =
            std::iter::repeat_with(|| None).take(items.len()).collect();
        for (index, value) in rx {
            results[index] = Some(value);
        }
        results
            .into_iter()
            .map(|value| value.expect("map_concurrent: every item produced a result"))
            .collect()
    })
}

pub(crate) fn group_values_preserving<T>(
    items: Vec<T>,
    key_of: &dyn Fn(&T) -> String,
) -> Vec<Vec<T>> {
    let mut groups: Vec<(String, Vec<T>)> = Vec::new();
    for item in items {
        let key = key_of(&item);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(item),
            None => groups.push((key, vec![item])),
        }
    }
    groups.into_iter().map(|(_, members)| members).collect()
}
