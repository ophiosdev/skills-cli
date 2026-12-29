pub(crate) mod plugin_groups;
pub mod prune;
#[expect(
    clippy::module_inception,
    reason = "update/update.rs mirrors the upstream module layout; test imports use this path"
)]
pub mod update;
