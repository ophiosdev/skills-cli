use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LockFileShape {
    pub version: u64,
    #[serde(default)]
    pub skills: Map<String, Value>,
}
pub fn is_node_error_code(_code: &str, _codes: &[&str]) -> bool {
    todo!("port: lock::file::is_node_error_code")
}
pub fn read_lock_file(_path: &Path) -> Result<LockFileShape> {
    todo!("port: lock::file::read_lock_file")
}
pub fn stringify_lock(_lock: &LockFileShape) -> Result<String> {
    todo!("port: lock::file::stringify_lock")
}
pub fn write_lock_file(_path: &Path, _lock: &LockFileShape) -> Result<()> {
    todo!("port: lock::file::write_lock_file")
}
pub fn write_file_atomic(_path: &Path, _content: &str) -> Result<()> {
    todo!("port: lock::file::write_file_atomic")
}
pub fn with_file_lock<T>(_path: &Path, _f: impl FnOnce() -> Result<T>) -> Result<T> {
    todo!("port: lock::file::with_file_lock")
}
