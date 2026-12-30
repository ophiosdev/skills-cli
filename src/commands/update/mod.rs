mod apply;
mod checkout;
mod deletions;
mod downloads;
mod install;
mod lock_entries;
mod new_skills;
mod options;
mod placement;
pub(crate) mod plugin_groups;
pub mod prune;
pub(crate) mod report;
mod scope;
#[expect(
    clippy::module_inception,
    reason = "update/update.rs mirrors the upstream module layout; test imports use this path"
)]
pub mod update;
mod well_known;
mod well_known_check;
