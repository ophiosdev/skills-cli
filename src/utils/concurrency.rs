pub fn fetch_concurrency() -> usize {
    todo!("port: utils::concurrency::fetch_concurrency")
}
pub fn http_concurrency() -> usize {
    todo!("port: utils::concurrency::http_concurrency")
}
/// Sequential map preserves order; parallel impl lands with the feature port.
pub fn map_concurrent<T, R>(items: &[T], _limit: usize, f: impl Fn(&T) -> R) -> Vec<R> {
    items.iter().map(f).collect()
}
