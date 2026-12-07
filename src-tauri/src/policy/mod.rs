//! Fail-closed RBAC/ABAC policy engine, mandatory hooks, DLP, and deployment
//! profiles.
//!
//! The policy loop is pure Rust: model output is never consulted for a
//! decision. Load `kotoba-policy.json` (JSON or YAML) with [`PolicyEngine::load`]
//! and use [`HookPipeline`] at every mediated operation.

pub mod dlp;
pub mod hooks;
pub mod rules;

pub use dlp::{
    DlpFinding, DlpFindingKind, DlpReport, DlpScanner, DlpSeverity, REDACTED_CARD, REDACTED_CUI,
    REDACTED_DOB, REDACTED_EMAIL, REDACTED_MRN, REDACTED_PATIENT, REDACTED_PHONE, REDACTED_SECRET,
    REDACTED_SSN,
};
pub use hooks::{HookError, HookInvocation, HookOutcome, HookPipeline, HookStageStatus};
pub use rules::{
    ApprovalRecord, ApprovalScope, ApprovalStore, ApprovalValidity, DataClassification,
    DeploymentProfile, DlpMode, HookPoint, NetworkProfile, PolicyDecision, PolicyDocument,
    PolicyEngine, PolicyError, PolicyRequest, PolicyRule, RuleEffect,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_api_exposes_the_shared_wave_one_contract() {
        let profile: DeploymentProfile = serde_json::from_str("\"healthcare_hipaa\"").unwrap();
        assert_eq!(profile, DeploymentProfile::HealthcareHipaa);

        let hook: HookPoint = serde_json::from_str("\"pre_plugin_install\"").unwrap();
        assert_eq!(hook, HookPoint::PrePluginInstall);

        let decision = PolicyDecision::Deny {
            reason: "blocked".to_string(),
        };
        assert!(decision.reason().unwrap().contains("blocked"));

        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::Standard));
        let _cloned_pipeline = pipeline.clone();
        assert_eq!(HookPipeline::mandatory_hook_points().len(), 10);
        assert!(DlpScanner::default().scan("clean text").is_clean());
    }
}
