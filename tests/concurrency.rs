use skills::utils::concurrency::{fetch_concurrency, http_concurrency, map_concurrent};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_env() -> std::sync::MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Saves `SKILLS_CLONE_CONCURRENCY`, applies the requested value
/// (`None` removes it), and restores the saved value on drop —
/// including during unwinding, so a panicking assert cannot leak
/// the override into other tests. Drop only calls
/// `set_var`/`remove_var` with a constant key, so it cannot panic.
struct EnvGuard {
    previous: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn set(value: Option<&str>) -> Self {
        let previous = std::env::var_os("SKILLS_CLONE_CONCURRENCY");
        match value {
            Some(v) => std::env::set_var("SKILLS_CLONE_CONCURRENCY", v),
            None => std::env::remove_var("SKILLS_CLONE_CONCURRENCY"),
        }
        Self { previous }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(v) => std::env::set_var("SKILLS_CLONE_CONCURRENCY", v),
            None => std::env::remove_var("SKILLS_CLONE_CONCURRENCY"),
        }
    }
}

#[test]
fn preserves_input_order_when_tasks_finish_out_of_order() {
    let values = [30, 10, 20];
    let result = map_concurrent(&values, 3, |ms| {
        thread::sleep(Duration::from_millis(*ms));
        *ms
    });
    assert_eq!(result, [30, 10, 20]);
}

#[test]
fn limits_concurrent_tasks() {
    let active = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let items = [0, 1, 2, 3, 4, 5];
    let results = map_concurrent(&items, 2, |item| {
        let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
        peak.fetch_max(now_active, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(10));
        active.fetch_sub(1, Ordering::SeqCst);
        item * 2
    });
    assert_eq!(results, [0, 2, 4, 6, 8, 10]);
    assert_eq!(peak.load(Ordering::SeqCst), 2);
}

#[test]
fn returns_empty_for_no_items() {
    let items: [usize; 0] = [];
    let result = map_concurrent(&items, 4, |_| 1);
    assert!(result.is_empty());
}

#[test]
fn defaults_fetch_concurrency_to_four() {
    let _lock = lock_env();
    let _env = EnvGuard::set(None);
    assert_eq!(fetch_concurrency(), 4);
}

#[test]
fn reads_clone_concurrency_from_environment() {
    let _lock = lock_env();
    let _env = EnvGuard::set(Some("8"));
    assert_eq!(fetch_concurrency(), 8);
}

#[test]
fn ignores_invalid_clone_concurrency_values() {
    let _lock = lock_env();
    let _env = EnvGuard::set(Some("0"));
    for value in [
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
        "many",
    ] {
        std::env::set_var("SKILLS_CLONE_CONCURRENCY", value);
        assert_eq!(fetch_concurrency(), 4, "{value:?}");
        assert_eq!(http_concurrency(), 10, "{value:?}");
    }
    std::env::remove_var("SKILLS_CLONE_CONCURRENCY");
    assert_eq!(fetch_concurrency(), 4);
    assert_eq!(http_concurrency(), 10);
}

#[test]
fn honours_valid_clone_concurrency_values() {
    let _lock = lock_env();
    let _env = EnvGuard::set(Some("1"));
    for (value, limit) in [
        ("1", 1usize),
        ("8", 8),
        ("008", 8),
        ("9007199254740991", 9_007_199_254_740_991usize),
    ] {
        std::env::set_var("SKILLS_CLONE_CONCURRENCY", value);
        assert_eq!(fetch_concurrency(), limit, "{value:?}");
        assert_eq!(http_concurrency(), limit, "{value:?}");
    }
}
