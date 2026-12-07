//! Mandatory pre/post hook pipeline.
//!
//! Every mediated operation passes through [`HookPipeline`]. The pipeline
//! always runs the base policy gate, then the DLP gate, then stage-specific
//! guards. A failure at any stage turns the final decision into `Deny` or
//! `RequireApproval`; nothing is silently downgraded to `Allow`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::dlp::{DlpReport, DlpScanner};
use super::rules::{
    ApprovalScope, DeploymentProfile, HookPoint, PolicyDecision, PolicyEngine, PolicyRequest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookStageStatus {
    Passed,
    Denied,
    RequiresApproval,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookInvocation {
    pub hook_point: HookPoint,
    pub status: HookStageStatus,
    pub reason: Option<String>,
}

/// Observable result of one pipeline execution. `redacted_payload`, when
/// present, is always safe to hand to downstream logging or preview code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookOutcome {
    pub final_decision: PolicyDecision,
    pub invocations: Vec<HookInvocation>,
    pub dlp_report: DlpReport,
    pub redacted_payload: Option<String>,
}

impl HookOutcome {
    pub fn is_allowed(&self) -> bool {
        self.final_decision.is_allow()
    }

    pub fn invocation(&self, hook: HookPoint) -> Option<&HookInvocation> {
        self.invocations
            .iter()
            .find(|entry| entry.hook_point == hook)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HookError {
    #[error("hook {hook_point:?} denied the action: {reason}")]
    Denied {
        hook_point: HookPoint,
        reason: String,
    },
    #[error("hook {hook_point:?} requires {required_scope:?} approval: {reason}")]
    ApprovalRequired {
        hook_point: HookPoint,
        reason: String,
        required_scope: ApprovalScope,
    },
}

#[derive(Debug, Clone)]
pub struct HookPipeline {
    engine: PolicyEngine,
    dlp: DlpScanner,
}

impl Default for HookPipeline {
    fn default() -> Self {
        Self::new(PolicyEngine::default())
    }
}

impl HookPipeline {
    pub fn new(engine: PolicyEngine) -> Self {
        Self {
            engine,
            dlp: DlpScanner::new(),
        }
    }

    pub fn engine(&self) -> &PolicyEngine {
        &self.engine
    }

    /// The canonical, non-optional hook order used by every evaluation.
    pub fn mandatory_hook_points() -> [HookPoint; 10] {
        HookPoint::all()
    }

    /// Run the complete gate. `payload` is content that will be read, written,
    /// logged, exported, or sent to a model; it is scanned locally and never
    /// interpreted by an LLM.
    pub fn evaluate(&self, request: &PolicyRequest, payload: Option<&str>) -> HookOutcome {
        let (redacted_payload, dlp_report) = match payload {
            Some(text) => {
                let (redacted, report) = self.dlp.redact(text);
                (Some(redacted), report)
            }
            None => (None, DlpReport::default()),
        };

        let mut decision = self.engine.evaluate(request);
        if dlp_report.has_findings() {
            let dlp_decision = self.engine.evaluate_with_dlp(request, &dlp_report);
            if matches!(dlp_decision, PolicyDecision::Deny { .. })
                || (decision.is_allow() && !dlp_decision.is_allow())
            {
                decision = dlp_decision;
            }
        }
        if decision.is_allow() {
            if let Some(guard_decision) = self.stage_guard(request, &dlp_report) {
                decision = guard_decision;
            }
        }

        let status = match &decision {
            PolicyDecision::Allow => HookStageStatus::Passed,
            PolicyDecision::Deny { reason: _ } => HookStageStatus::Denied,
            PolicyDecision::RequireApproval { .. } => HookStageStatus::RequiresApproval,
        };
        let reason = decision.reason().map(str::to_string);
        let target_index = request.hook_point.index();
        let invocations = HookPoint::all()
            .iter()
            .enumerate()
            .map(|(index, hook)| {
                let (status, reason) = if index < target_index {
                    (HookStageStatus::Passed, None)
                } else if index == target_index {
                    (status, reason.clone())
                } else {
                    (HookStageStatus::Skipped, None)
                };
                HookInvocation {
                    hook_point: *hook,
                    status,
                    reason,
                }
            })
            .collect();

        HookOutcome {
            final_decision: decision,
            invocations,
            dlp_report,
            redacted_payload,
        }
    }

    /// Strict variant for callers that must stop on approval or denial.
    pub fn enforce(
        &self,
        request: &PolicyRequest,
        payload: Option<&str>,
    ) -> Result<HookOutcome, HookError> {
        let outcome = self.evaluate(request, payload);
        match outcome.final_decision.clone() {
            PolicyDecision::Allow => Ok(outcome),
            PolicyDecision::Deny { reason } => Err(HookError::Denied {
                hook_point: request.hook_point,
                reason,
            }),
            PolicyDecision::RequireApproval {
                reason,
                required_scope,
            } => Err(HookError::ApprovalRequired {
                hook_point: request.hook_point,
                reason,
                required_scope,
            }),
        }
    }

    /// Stage-specific obligations that the generic request evaluator cannot
    /// know (for example, a post-read scan of the bytes actually returned).
    fn stage_guard(&self, request: &PolicyRequest, report: &DlpReport) -> Option<PolicyDecision> {
        let deny = |reason: &str| {
            Some(PolicyDecision::Deny {
                reason: reason.to_string(),
            })
        };
        let sensitive = request.classification.requires_fail_closed();
        let profile = self.engine.profile();

        if report.has_findings()
            && (sensitive || request.is_egress_action())
            && matches!(profile, DeploymentProfile::Standard)
        {
            // The engine already fails closed for these cases; keep the guard
            // explicit so a future engine refactor cannot weaken it.
            return deny("DLP findings on sensitive/egress content require fail-closed denial");
        }

        match request.hook_point {
            HookPoint::PreRead | HookPoint::PostRead => {
                if sensitive && request.matter_id.trim().is_empty() {
                    deny("sensitive reads require matter isolation")
                } else {
                    None
                }
            }
            HookPoint::PreWrite | HookPoint::PostWrite => {
                if sensitive && request.target_hash.trim().is_empty() {
                    deny("sensitive writes require a content hash before execution")
                } else {
                    None
                }
            }
            HookPoint::PreExec => {
                if matches!(
                    profile,
                    DeploymentProfile::HealthcareHipaa | DeploymentProfile::DefenseAirgap
                ) {
                    deny("arbitrary execution is disabled in this deployment profile")
                } else {
                    None
                }
            }
            HookPoint::PreNetwork => {
                if request.destination.trim().is_empty() {
                    deny("network hook requires a destination")
                } else {
                    None
                }
            }
            HookPoint::PreModelCall => {
                let local =
                    request.network_profile.is_local() || local_destination(&request.destination);
                if profile == DeploymentProfile::DefenseAirgap && !local {
                    deny("defense_airgap model calls must be local-only")
                } else {
                    None
                }
            }
            HookPoint::PrePluginInstall => {
                if profile == DeploymentProfile::DefenseAirgap {
                    deny("defense_airgap blocks plugin installation hooks")
                } else {
                    None
                }
            }
            HookPoint::PreDelete => {
                if sensitive && request.target_hash.trim().is_empty() {
                    deny("sensitive deletes require a content hash")
                } else {
                    None
                }
            }
            HookPoint::PreExport => None,
        }
    }
}

fn local_destination(destination: &str) -> bool {
    let value = destination.trim().to_ascii_lowercase();
    value.is_empty()
        || value.starts_with("local:")
        || matches!(
            value.as_str(),
            "local"
                | "localhost"
                | "loopback"
                | "127.0.0.1"
                | "::1"
                | "file"
                | "none"
                | "airgap"
                | "offline"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::rules::{DataClassification, NetworkProfile};

    fn request(
        profile: DeploymentProfile,
        classification: DataClassification,
        hook: HookPoint,
    ) -> PolicyRequest {
        let destination = match profile {
            DeploymentProfile::Enterprise => "https://api.example.com".to_string(),
            DeploymentProfile::Standard => "".to_string(),
            DeploymentProfile::HealthcareHipaa => "".to_string(),
            DeploymentProfile::DefenseAirgap => "".to_string(),
        };
        PolicyRequest::new(
            "actor-1",
            "admin",
            "matter-1",
            classification,
            "write",
            "matter-1/report.docx",
            "abc123hash",
            destination,
            NetworkProfile::Standard,
            hook,
        )
    }

    #[test]
    fn mandatory_hook_points_cover_the_full_lifecycle() {
        let hooks = HookPipeline::mandatory_hook_points();
        assert_eq!(hooks.len(), 10);
        assert_eq!(hooks[0], HookPoint::PreRead);
        assert_eq!(hooks[1], HookPoint::PostRead);
        assert_eq!(hooks[2], HookPoint::PreWrite);
        assert_eq!(hooks[3], HookPoint::PostWrite);
        assert_eq!(hooks[4], HookPoint::PreExec);
        assert_eq!(hooks[5], HookPoint::PreNetwork);
        assert_eq!(hooks[6], HookPoint::PreModelCall);
        assert_eq!(hooks[7], HookPoint::PreExport);
        assert_eq!(hooks[8], HookPoint::PrePluginInstall);
        assert_eq!(hooks[9], HookPoint::PreDelete);
    }

    #[test]
    fn public_read_passes_pre_read_and_skips_later_stages() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::Standard));
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Public,
            HookPoint::PreRead,
        );
        let outcome = pipeline
            .enforce(&req, None)
            .expect("public read should pass");
        assert!(outcome.is_allowed());
        assert_eq!(
            outcome.invocation(HookPoint::PreRead).unwrap().status,
            HookStageStatus::Passed
        );
        assert_eq!(
            outcome.invocation(HookPoint::PreDelete).unwrap().status,
            HookStageStatus::Skipped
        );
    }

    #[test]
    fn post_read_records_all_earlier_pipeline_stages() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::Standard));
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Internal,
            HookPoint::PostRead,
        );
        let outcome = pipeline.evaluate(&req, Some("ordinary business text"));
        assert!(outcome.is_allowed());
        assert_eq!(
            outcome.invocation(HookPoint::PreRead).unwrap().status,
            HookStageStatus::Passed
        );
        assert_eq!(
            outcome.invocation(HookPoint::PostRead).unwrap().status,
            HookStageStatus::Passed
        );
        assert_eq!(
            outcome.invocation(HookPoint::PreWrite).unwrap().status,
            HookStageStatus::Skipped
        );
    }

    #[test]
    fn confidential_payload_with_ssn_fails_closed_at_pre_write() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::Standard));
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        let outcome = pipeline.evaluate(&req, Some("SSN: 123-45-6789 in the draft"));
        assert!(matches!(
            outcome.final_decision,
            PolicyDecision::Deny { .. }
        ));
        assert!(outcome
            .dlp_report
            .has_kind(super::super::dlp::DlpFindingKind::Ssn));
        assert!(outcome
            .redacted_payload
            .as_ref()
            .unwrap()
            .contains(super::super::dlp::REDACTED_SSN));
        assert_eq!(
            outcome.invocation(HookPoint::PreWrite).unwrap().status,
            HookStageStatus::Denied
        );
    }

    #[test]
    fn enterprise_egress_with_secret_is_denied() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::Enterprise));
        let mut req = request(
            DeploymentProfile::Enterprise,
            DataClassification::Public,
            HookPoint::PreNetwork,
        );
        req.action = "network".to_string();
        let outcome = pipeline.evaluate(&req, Some("api_key=abcdef1234567890"));
        assert!(matches!(
            outcome.final_decision,
            PolicyDecision::Deny { .. }
        ));
        assert!(outcome
            .dlp_report
            .has_kind(super::super::dlp::DlpFindingKind::ApiKeyOrSecret));
    }

    #[test]
    fn phi_export_egress_is_denied_and_local_phi_write_needs_approval() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::HealthcareHipaa));
        let mut export = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Phi,
            HookPoint::PreExport,
        );
        export.action = "export".to_string();
        export.destination = "https://api.example.com".to_string();
        assert!(matches!(
            pipeline.evaluate(&export, None).final_decision,
            PolicyDecision::Deny { .. }
        ));

        let write = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Phi,
            HookPoint::PreWrite,
        );
        assert!(matches!(
            pipeline.evaluate(&write, None).final_decision,
            PolicyDecision::RequireApproval {
                required_scope: ApprovalScope::Once,
                ..
            }
        ));
    }

    #[test]
    fn defense_airgap_denies_clean_network_egress() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::DefenseAirgap));
        let mut req = request(
            DeploymentProfile::DefenseAirgap,
            DataClassification::Cui,
            HookPoint::PreNetwork,
        );
        req.action = "network".to_string();
        req.destination = "https://api.example.com".to_string();
        let outcome = pipeline.evaluate(&req, Some("ordinary text"));
        assert!(
            matches!(outcome.final_decision, PolicyDecision::Deny { reason } if reason.contains("zero egress"))
        );
        assert!(outcome.dlp_report.is_clean());
    }

    #[test]
    fn standard_public_write_exposes_redacted_payload() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::Standard));
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Public,
            HookPoint::PreWrite,
        );
        let outcome = pipeline.evaluate(&req, Some("Contact jane@example.com"));
        assert!(outcome.is_allowed());
        assert!(outcome
            .dlp_report
            .has_kind(super::super::dlp::DlpFindingKind::Email));
        assert!(outcome
            .redacted_payload
            .unwrap()
            .contains(super::super::dlp::REDACTED_EMAIL));
    }

    #[test]
    fn enforce_returns_structured_approval_error() {
        let pipeline = HookPipeline::new(PolicyEngine::new(DeploymentProfile::DefenseAirgap));
        let mut req = request(
            DeploymentProfile::DefenseAirgap,
            DataClassification::Cui,
            HookPoint::PreWrite,
        );
        req.action = "write".to_string();
        match pipeline.enforce(&req, None) {
            Err(HookError::ApprovalRequired {
                hook_point,
                required_scope,
                ..
            }) => {
                assert_eq!(hook_point, HookPoint::PreWrite);
                assert_eq!(required_scope, ApprovalScope::MatterSession);
            }
            other => panic!("expected approval error, got {other:?}"),
        }
    }
}
