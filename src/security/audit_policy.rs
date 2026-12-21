use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuditPolicy {
    pub enabled: Option<bool>,
    pub force_enabled: Option<bool>,
    pub exclude: Vec<String>,
}

static AUDIT_POLICY: Mutex<Option<AuditPolicy>> = Mutex::new(None);

pub fn get_audit_policy() -> Option<AuditPolicy> {
    AUDIT_POLICY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn set_audit_policy(policy: Option<&AuditPolicy>) {
    *AUDIT_POLICY.lock().unwrap_or_else(|e| e.into_inner()) = policy.cloned();
}

/// upstream `isEnvOptOut`/`isOptOutEnv`: present and not "0"/"false" (after trim/lowercase).
pub(crate) fn is_env_opt_out(value: Option<&str>) -> bool {
    let Some(value) = value else { return false };
    if value.is_empty() {
        return false;
    }
    let normalized = value.trim().to_lowercase();
    normalized != "0" && normalized != "false"
}

/// Telemetry.env opt-outs still gate audits (upstream `isAuditEnabled` fallback via
/// `isTelemetryEnabled`); kept here though telemetry tracking itself is removed.
pub(crate) fn is_audit_env_opted_out() -> bool {
    is_env_opt_out(std::env::var("DISABLE_TELEMETRY").ok().as_deref())
        || is_env_opt_out(std::env::var("DO_NOT_TRACK").ok().as_deref())
}
