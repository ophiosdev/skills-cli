pub mod notice;
pub mod prune;
pub mod relocation;
pub mod source;
#[expect(
    clippy::module_inception,
    reason = "update/update.rs mirrors the upstream module layout; test imports use this path"
)]
pub mod update;
