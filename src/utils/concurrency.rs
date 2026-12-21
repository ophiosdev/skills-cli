//! Mirrors `src/utils/concurrency`: env-tunable bounded parallelism.

const DEFAULT_FETCH_CONCURRENCY: usize = 4;
const DEFAULT_HTTP_CONCURRENCY: usize = 10;

fn parse_concurrency_env() -> Option<usize> {
    let raw = std::env::var("SKILLS_CLONE_CONCURRENCY").ok()?;
    parse_int_prefix(&raw)
}

/// Upstream `parseInt(s, 10)`: optional leading whitespace/sign, then a
/// run of decimal digits (`"8abc"` -> 8, `"many"` -> NaN). Only a positive
/// integer result is accepted.
fn parse_int_prefix(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let mut negative = false;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        negative = bytes[i] == b'-';
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    let mut value: usize = 0;
    for &b in &bytes[start..i] {
        value = value.saturating_mul(10).saturating_add((b - b'0') as usize);
    }
    if negative || value == 0 {
        None
    } else {
        Some(value)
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
