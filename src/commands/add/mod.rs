#[expect(
    clippy::module_inception,
    reason = "add/add.rs mirrors the upstream module layout"
)]
pub mod add;
pub mod output;
pub mod strict_install;
pub mod well_known;
