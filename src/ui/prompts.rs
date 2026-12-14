use crate::diagnostics::{Diagnostic, Result};
use crate::types::Spinner;
pub fn is_quiet() -> bool {
    todo!("port: ui::prompts::is_quiet")
}
pub fn with_quiet_output<T>(_f: impl FnOnce() -> T) -> T {
    todo!("port: ui::prompts::with_quiet_output")
}
pub fn silent_spinner() -> Spinner {
    todo!("port: ui::prompts::silent_spinner")
}
pub fn log_info(_message: &str) {
    todo!("port: ui::prompts::log_info")
}
pub fn error_outro(_message: &str) -> String {
    todo!("port: ui::prompts::error_outro")
}
pub fn diagnostic_detail(_message: &str) -> String {
    todo!("port: ui::prompts::diagnostic_detail")
}
pub fn confirmation_note(_message: &str, _title: &str, _required: bool) -> String {
    todo!("port: ui::prompts::confirmation_note")
}
pub fn security_note(_message: &str, _title: &str) -> String {
    todo!("port: ui::prompts::security_note")
}
pub fn confirmation_lines(_title: &str, _lines: &[String]) -> Vec<String> {
    todo!("port: ui::prompts::confirmation_lines")
}
pub fn agent_detected_note(_agent_name: &str, _action: &str) -> String {
    todo!("port: ui::prompts::agent_detected_note")
}
pub fn configure_prompt_keybindings() {
    todo!("port: ui::prompts::configure_prompt_keybindings")
}
