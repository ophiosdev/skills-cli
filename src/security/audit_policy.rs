#[derive(Debug, Clone, PartialEq, Default)]
pub struct AuditPolicy {
    pub enabled: Option<bool>,
    pub force_enabled: Option<bool>,
    pub exclude: Vec<String>,
}
pub fn get_audit_policy() -> Option<AuditPolicy> {
    todo!("port: security::audit_policy::get_audit_policy")
}
pub fn set_audit_policy(_policy: Option<&AuditPolicy>) {
    todo!("port: security::audit_policy::set_audit_policy")
}
