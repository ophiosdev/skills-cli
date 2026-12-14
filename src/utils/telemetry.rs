use serde_json::Map;
pub fn set_detected_agent(_agent_name: Option<&str>) {
    todo!("port: utils::telemetry::set_detected_agent")
}
pub fn set_telemetry_enabled(_enabled: Option<bool>) {
    todo!("port: utils::telemetry::set_telemetry_enabled")
}
pub fn set_version(_version: &str) {
    todo!("port: utils::telemetry::set_version")
}
pub fn is_telemetry_env_opted_out() -> bool {
    todo!("port: utils::telemetry::is_telemetry_env_opted_out")
}
pub fn is_enabled() -> bool {
    todo!("port: utils::telemetry::is_enabled")
}
pub fn track(_data: &Map<String, serde_json::Value>) {
    todo!("port: utils::telemetry::track")
}
pub fn flush_telemetry(_timeout_ms: u64) {
    todo!("port: utils::telemetry::flush_telemetry")
}
