//! Work-harness IPC surface.
//!
//! Thin, fail-closed Tauri commands over the deterministic subsystems in
//! `policy/`, `audit/`, `evidence/`, `skills/`, `mcp/`, `office/`, `kernel/`,
//! `local_ai/` and `storage/`. Every mutating command appends a structured,
//! hash-only event to the audit ledger.
//!
//! Nothing here consults a model for an authorization decision: the model is
//! an untrusted planner, and all gates are pure Rust.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{Duration as ChronoDuration, Utc};
use ed25519_dalek::SigningKey;
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::AppState;
use crate::audit::{
    export_siem_jsonl, AuditEvent, AuditLedger, AuditVerificationReport, BundleSummary,
    SignedCheckpoint,
};
use crate::evidence::{
    ClaimBinding, ClaimVerifier, ClaimVerification, EvidenceStore, ImmutableSource, IngestRequest,
};
use crate::kernel::{sha256_hex, HarnessStage, KernelStateMachine, KernelStateSummary, StageTransition};
use crate::local_ai::profiles::VramProfile;
use crate::mcp::{
    binary_sha256, DeploymentProfile as McpProfile, McpBroker, NetworkPolicy, PinnedServerRecord,
};
use crate::office::safety::{inspect_office_archive_named, ArchiveInspection};
use crate::policy::{
    ApprovalRecord, ApprovalScope, ApprovalStore, DataClassification,
    DeploymentProfile as PolicyProfile, DlpFindingKind, DlpScanner, HookPoint, NetworkProfile,
    PolicyDecision, PolicyEngine, PolicyRequest,
};
use crate::providers::airgap::{AirGapGuard, DeploymentProfile as AirGapProfile};
use crate::skills::{
    builtin_granted_capabilities, builtin_skills, builtin_trust_roots,
    verify_skill_package as verify_signed_skill_package, SkillPackage,
};
use crate::storage::encryption::{LegalHold, LegalHoldRegistry};
use crate::storage::Database;

const HARNESS_ACTOR: &str = "system";
const HARNESS_ROLE: &str = "harness";
const HARNESS_CLASSIFICATION: &str = "internal";
const HARNESS_POLICY_DECISION: &str = "allow";

fn read<T>(lock: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn write<T>(lock: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn hash(value: &str) -> String {
    sha256_hex(value.as_bytes())
}

/// Positive readiness fixture for the DLP subsystem: it must yield both an SSN
/// and an e-mail finding.
const DLP_SELFTEST_POSITIVE: &str =
    "dlp readiness probe: ssn 123-45-6789 contact dlp-probe@example.com";
/// Negative control: this must stay clean, so a scanner that flags everything
/// cannot report itself ready.
const DLP_SELFTEST_NEGATIVE: &str = "dlp readiness control: no sensitive values here";

/// INV-H5: `dlp_ready` must mean "this scanner detects sensitive data", not
/// "this scanner found nothing in the word `clean`" — the old probe was true
/// for any scanner, including one whose pattern set was empty. Readiness is
/// proven by a positive detection plus a clean control.
fn dlp_self_test(scanner: &DlpScanner) -> bool {
    let positive = scanner.scan(DLP_SELFTEST_POSITIVE);
    let negative = scanner.scan(DLP_SELFTEST_NEGATIVE);
    positive.has_kind(DlpFindingKind::Ssn)
        && positive.has_kind(DlpFindingKind::Email)
        && negative.is_clean()
}

/// Audit event identifiers must be opaque: a bare 64-char hex digest can
/// accidentally match the ledger's conservative Luhn/date PII detectors.
/// Chunking into short groups preserves traceability without that risk.
fn opaque_id(id: &str) -> String {
    let bytes = id.as_bytes();
    bytes
        .chunks(8)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingBoundApproval {
    pub request_id: String,
    pub action: String,
    pub target_path: String,
    pub diff_sha256: String,
    pub destination: String,
    pub scope: ApprovalScope,
    pub expires_at_utc: String,
    pub requester_id: String,
    pub matter_id: String,
    pub reason: String,
}

/// Shared state for every harness command. All subsystems are guarded so a
/// single poisoned lock cannot silently disable a gate: poison is recovered
/// deterministically and failures are surfaced as command errors.
pub struct HarnessState {
    pub policy: RwLock<PolicyEngine>,
    pub approvals: RwLock<ApprovalStore>,
    pub audit: RwLock<AuditLedger>,
    pub evidence: RwLock<EvidenceStore>,
    pub mcp: RwLock<McpBroker>,
    /// Shared with `Database` deletion gates: a hold placed here blocks real
    /// matter/artifact deletion, not just listing in the harness panel.
    pub legal_holds: Arc<RwLock<LegalHoldRegistry>>,
    pub kernels: RwLock<HashMap<String, KernelStateMachine>>,
    pub dlp: RwLock<DlpScanner>,
    pub pending_approvals: RwLock<HashMap<String, PendingBoundApproval>>,
    pub deployment_profile: RwLock<PolicyProfile>,
    /// Index of every approval request ever created in this process; lets the
    /// UI list granted approvals even though `ApprovalStore` has no iterator.
    pub approval_index: RwLock<HashMap<String, ApprovalListItem>>,
    /// Local mirror of broker pins: `McpBroker` exposes point lookups only.
    pub mcp_pins: RwLock<HashMap<String, PinnedServerRecord>>,
    approval_signing_key: SigningKey,
}

impl HarnessState {
    /// Construct harness state over an existing database. The audit ledger is
    /// in-memory (durable SQLite is supported by `AuditLedger` but would need
    /// a persisted signing key across restarts); CLI exports write WORM/SIEM
    /// bundles to disk on demand.
    pub fn new(db: &Database) -> Result<Self, String> {
        let mut seed = [0u8; 32];
        OsRng.fill_bytes(&mut seed);
        let approval_signing_key = SigningKey::from_bytes(&seed);
        let verifying_hex = hex::encode(approval_signing_key.verifying_key().to_bytes());
        let audit = AuditLedger::in_memory().map_err(|e| e.to_string())?;
        Ok(Self {
            policy: RwLock::new(PolicyEngine::new(PolicyProfile::Standard)),
            approvals: RwLock::new(ApprovalStore::new().with_verifying_key_hex(verifying_hex)),
            audit: RwLock::new(audit),
            evidence: RwLock::new(EvidenceStore::new()),
            mcp: RwLock::new(McpBroker::new()),
            legal_holds: db.legal_holds(),
            kernels: RwLock::new(HashMap::new()),
            dlp: RwLock::new(DlpScanner::new()),
            pending_approvals: RwLock::new(HashMap::new()),
            deployment_profile: RwLock::new(PolicyProfile::Standard),
            approval_index: RwLock::new(HashMap::new()),
            mcp_pins: RwLock::new(HashMap::new()),
            approval_signing_key,
        })
    }

    /// Append a structured event. Only opaque identifiers/hashes are recorded;
    /// document bodies, prompts and raw PII/PHI never enter the ledger.
    fn record_audit(
        &self,
        action: &str,
        outcome: &str,
        matter_id: Option<&str>,
        approval_id: Option<&str>,
    ) -> Result<(), String> {
        let mut event = crate::audit::AuditEventInput::new(
            HARNESS_ACTOR,
            HARNESS_ROLE,
            action,
            outcome,
        )
        .with_classification(HARNESS_CLASSIFICATION)
        .with_policy_decision(HARNESS_POLICY_DECISION);
        if let Some(matter_id) = matter_id.filter(|id| !id.trim().is_empty()) {
            event = event.add_input_hash(hash(matter_id));
        }
        if let Some(approval_id) = approval_id.filter(|id| !id.trim().is_empty()) {
            event = event.with_approval(opaque_id(approval_id));
        }
        read(&self.audit).append(event).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn current_profile(&self) -> PolicyProfile {
        *read(&self.deployment_profile)
    }

    fn mcp_profile(&self) -> McpProfile {
        match self.current_profile() {
            PolicyProfile::Standard => McpProfile::Standard,
            PolicyProfile::Enterprise => McpProfile::Enterprise,
            PolicyProfile::HealthcareHipaa => McpProfile::HealthcareHipaa,
            PolicyProfile::DefenseAirgap => McpProfile::DefenseAirgap,
        }
    }
}

// ---------------------------------------------------------------------------
// Wire structs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DeploymentProfileView {
    pub profile: String,
    pub policy_engine: String,
    pub airgap_guard: String,
    pub mcp_broker: String,
    pub hard_zero_egress: bool,
    pub dlp_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessOverview {
    pub deployment_profile: String,
    pub policy_integrity_failure: Option<String>,
    pub approvals_granted: usize,
    pub approvals_pending: usize,
    pub audit_events: usize,
    pub audit_checkpoints: usize,
    pub audit_valid: bool,
    pub evidence_sources: usize,
    pub signed_builtin_skills: usize,
    pub pinned_mcp_servers: usize,
    pub kernel_tasks: usize,
    pub active_legal_holds: usize,
    pub dlp_ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyActionInput {
    pub actor_id: String,
    pub actor_role: String,
    pub matter_id: String,
    pub classification: DataClassification,
    pub action: String,
    #[serde(default)]
    pub target_path: Option<String>,
    #[serde(default)]
    pub target_hash: Option<String>,
    #[serde(default)]
    pub destination: Option<String>,
    #[serde(default)]
    pub network_profile: Option<NetworkProfile>,
    pub hook_point: HookPoint,
    /// When present, the fail-closed DLP gate is applied to this text.
    #[serde(default)]
    pub content: Option<String>,
    /// When present, the approval store is checked against this exact digest.
    #[serde(default)]
    pub diff_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyEvaluation {
    pub request_id: String,
    pub profile: String,
    pub decision: PolicyDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBoundApprovalInput {
    pub actor_id: String,
    pub actor_role: String,
    pub matter_id: String,
    pub classification: DataClassification,
    pub action: String,
    #[serde(default)]
    pub target_path: Option<String>,
    #[serde(default)]
    pub diff_sha256: Option<String>,
    #[serde(default)]
    pub destination: Option<String>,
    #[serde(default)]
    pub network_profile: Option<NetworkProfile>,
    pub hook_point: HookPoint,
    #[serde(default)]
    pub scope: Option<ApprovalScope>,
    #[serde(default)]
    pub ttl_seconds: Option<i64>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoundApprovalView {
    pub request_id: String,
    pub action: String,
    pub target_path: String,
    pub diff_sha256: String,
    pub scope: ApprovalScope,
    pub expires_at_utc: String,
    pub requester_id: String,
    pub matter_id: String,
    pub reason: String,
}

impl From<&PendingBoundApproval> for BoundApprovalView {
    fn from(pending: &PendingBoundApproval) -> Self {
        Self {
            request_id: pending.request_id.clone(),
            action: pending.action.clone(),
            target_path: pending.target_path.clone(),
            diff_sha256: pending.diff_sha256.clone(),
            scope: pending.scope,
            expires_at_utc: pending.expires_at_utc.clone(),
            requester_id: pending.requester_id.clone(),
            matter_id: pending.matter_id.clone(),
            reason: pending.reason.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalListItem {
    pub request_id: String,
    pub status: String,
    pub action: String,
    pub target_path: String,
    pub diff_sha256: String,
    pub scope: ApprovalScope,
    pub expires_at_utc: String,
    pub approver_id: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolveBoundApprovalInput {
    pub request_id: String,
    pub approver_id: String,
    pub action: String,
    pub target_path: String,
    pub diff_sha256: String,
    pub approve: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalResolution {
    pub request_id: String,
    pub status: String,
    pub approver_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DlpScanResult {
    pub clean: bool,
    pub finding_count: usize,
    pub kinds: Vec<String>,
    pub severity: String,
    pub safe_summary: String,
    pub redacted: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditChainStatus {
    pub valid: bool,
    pub events: usize,
    pub checkpoints: usize,
    pub tip_hash: String,
    pub public_key_hex: String,
    pub first_invalid_seq: Option<u64>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceIngestInput {
    pub matter_id: String,
    pub classification: String,
    pub filename: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub bytes_base64: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub is_html: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceSourceView {
    pub source_hash: String,
    pub matter_id: String,
    pub classification: String,
    pub filename: String,
    pub mime_type: String,
    pub ingested_at_utc: String,
    pub anchor_count: usize,
    pub content_chars: usize,
}

impl From<&ImmutableSource> for EvidenceSourceView {
    fn from(source: &ImmutableSource) -> Self {
        Self {
            source_hash: source.source_hash.clone(),
            matter_id: source.matter_id.clone(),
            classification: source.classification.clone(),
            filename: source.filename.clone(),
            mime_type: source.mime_type.clone(),
            ingested_at_utc: source.ingested_at_utc.clone(),
            anchor_count: source.anchors.len(),
            content_chars: source.content_text.chars().count(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimLedgerInput {
    pub matter_id: String,
    pub classification: String,
    #[serde(default)]
    pub claims: Vec<ClaimBinding>,
    #[serde(default)]
    pub output_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeakFindingView {
    pub source_hash: String,
    pub matter_id: String,
    pub classification: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeakReportView {
    pub clean: bool,
    pub finding_count: usize,
    pub findings: Vec<LeakFindingView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimLedgerReport {
    pub matter_id: String,
    pub total: usize,
    pub verified: usize,
    pub blocking: usize,
    pub verdicts: Vec<ClaimVerification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leak_report: Option<LeakReportView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedSkillView {
    pub skill_id: String,
    pub version: String,
    pub risk_tier: String,
    pub sha256_tree: String,
    pub signer_key_hex: String,
    pub verified: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillVerificationResult {
    pub verified: bool,
    pub skill_id: String,
    pub version: String,
    pub root_id: Option<String>,
    pub signer_key_hex: String,
    pub sha256_tree: String,
    pub admitted_capabilities: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpPinView {
    pub server_id: String,
    pub binary_path: String,
    pub binary_sha256: String,
    pub tool_schema_sha256: String,
    pub network_policy: Option<NetworkPolicy>,
    pub allowed_paths: Vec<String>,
    pub approved_at_utc: String,
    pub blocked: bool,
    pub block_reason: Option<String>,
}

impl From<&PinnedServerRecord> for McpPinView {
    fn from(record: &PinnedServerRecord) -> Self {
        Self {
            server_id: record.server_id.clone(),
            binary_path: record.binary_path.to_string_lossy().into_owned(),
            binary_sha256: record.binary_sha256.clone(),
            tool_schema_sha256: record.tool_schema_sha256.clone(),
            network_policy: record.network_policy.clone(),
            allowed_paths: record
                .allowed_paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            approved_at_utc: record.approved_at_utc.clone(),
            blocked: false,
            block_reason: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinMcpServerInput {
    pub server_id: String,
    pub binary_path: String,
    /// When omitted, the executable digest is computed from `binary_path`.
    #[serde(default)]
    pub binary_sha256: Option<String>,
    pub tool_schema_sha256: String,
    #[serde(default)]
    pub network_policy: Option<NetworkPolicy>,
    #[serde(default)]
    pub allowed_paths: Vec<String>,
    #[serde(default)]
    pub approved_at_utc: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyMcpPinInput {
    pub server_id: String,
    /// JSON value of the observed `tools/list` result.
    pub tools_list_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpPinVerification {
    pub server_id: String,
    pub profile: String,
    pub verified: bool,
    pub blocked: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfficeSafetyInput {
    #[serde(default)]
    pub bytes_base64: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KernelTaskView {
    pub summary: KernelStateSummary,
    pub history: Vec<StageTransition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdvanceKernelStageInput {
    pub task_id: String,
    #[serde(default)]
    pub matter_id: Option<String>,
    pub target_stage: HarnessStage,
    pub idempotency_key: String,
    /// Required when `target_stage` is `aborted`. The kernel refuses a
    /// reasonless abort, so the audit trail can never lose the reason.
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VramProfileView {
    pub id: String,
    pub legacy_tuning_id: String,
    pub min_vram_mib: u64,
    pub min_vram_gb: f64,
    pub max_context: i64,
    pub kv_format: String,
    pub kv_offload: String,
    pub vram_experts_gb: String,
    pub parallel: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegalHoldInput {
    #[serde(default)]
    pub hold_id: Option<String>,
    pub matter_id: String,
    #[serde(default)]
    pub artifact_id: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegalHoldResult {
    pub released: bool,
    pub hold: Option<LegalHold>,
}

// ---------------------------------------------------------------------------
// HarnessState operations (testable without a Tauri runtime)
// ---------------------------------------------------------------------------

impl HarnessState {
    fn profile_view(&self) -> DeploymentProfileView {
        let profile = self.current_profile();
        DeploymentProfileView {
            profile: profile.as_str().to_string(),
            policy_engine: read(&self.policy).profile().as_str().to_string(),
            airgap_guard: AirGapGuard::profile().as_str().to_string(),
            mcp_broker: self.mcp_profile().to_string(),
            hard_zero_egress: profile.hard_zero_egress(),
            dlp_required: matches!(
                profile,
                PolicyProfile::HealthcareHipaa | PolicyProfile::DefenseAirgap
            ),
        }
    }

    fn set_profile(&self, raw: &str) -> Result<DeploymentProfileView, String> {
        let profile = match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "standard" => PolicyProfile::Standard,
            "enterprise" => PolicyProfile::Enterprise,
            "healthcare_hipaa" => PolicyProfile::HealthcareHipaa,
            "defense_airgap" | "air_gap" | "air_gapped" | "airgap" => {
                PolicyProfile::DefenseAirgap
            }
            other => {
                return Err(format!(
                    "unknown deployment profile '{other}'; expected standard, enterprise, healthcare_hipaa or defense_airgap"
                ))
            }
        };
        // Enforce fail-closed env lock: when the environment pinned DefenseAirgap,
        // runtime IPC cannot widen egress to a lower profile.
        if let Some(env_locked) = crate::providers::airgap::DeploymentProfile::from_env() {
            if matches!(
                env_locked,
                crate::providers::airgap::DeploymentProfile::DefenseAirgap
            ) && profile != PolicyProfile::DefenseAirgap
            {
                return Err(
                    "deployment profile is locked to defense_airgap by environment variable; cannot downgrade at runtime"
                        .to_string(),
                );
            }
        }
        // INV-H4: audit first, then swap every enforcer inside one critical
        // section. Nothing is mutated until the audit sink accepted the event,
        // so a failed audit can no longer leave a half-applied profile behind.
        self.record_audit(
            "set_deployment_profile",
            &format!("profile={}", profile.as_str()),
            None,
            None,
        )?;
        let airgap = match profile {
            PolicyProfile::Standard => AirGapProfile::Standard,
            PolicyProfile::Enterprise => AirGapProfile::Enterprise,
            PolicyProfile::HealthcareHipaa => AirGapProfile::HealthcareHipaa,
            PolicyProfile::DefenseAirgap => AirGapProfile::DefenseAirgap,
        };
        // A fail-closed engine must stay fail-closed: `PolicyEngine::new`
        // would otherwise silently replace an integrity-failed engine with a
        // healthy one and re-open every gate it was denying.
        let mut engine = PolicyEngine::new(profile);
        if let Some(reason) = read(&self.policy).integrity_failure().map(str::to_string) {
            engine = engine.with_integrity_failure(reason);
        }
        // Transport guard first, and outside our own locks: persistence of the
        // profile is owned by the boot-installed `AirGapGuard` profile observer
        // (lib.rs), which touches SQLite, so this keeps the guard/DB lock order
        // unchanged. A concurrent reader may briefly see a guard stricter than
        // the reported profile, never a profile that claims airgap while an
        // enforcer is still permissive.
        AirGapGuard::set_profile(airgap);
        if AirGapGuard::profile() != airgap {
            // Fail closed rather than report a profile the transport does not
            // actually enforce.
            AirGapGuard::set_profile(AirGapProfile::DefenseAirgap);
            return Err(
                "airgap guard did not accept the deployment profile; failing closed".to_string(),
            );
        }
        // Both in-memory enforcers are swapped while both write locks are held,
        // so no reader can observe a torn (policy, reported profile) pair.
        let mut policy = write(&self.policy);
        let mut reported = write(&self.deployment_profile);
        *policy = engine;
        *reported = profile;
        drop(reported);
        drop(policy);
        Ok(self.profile_view())
    }

    fn overview(&self) -> Result<HarnessOverview, String> {
        let profile = self.current_profile();
        let verification = read(&self.audit).verify_chain().map_err(|e| e.to_string())?;
        Ok(HarnessOverview {
            deployment_profile: profile.as_str().to_string(),
            policy_integrity_failure: read(&self.policy).integrity_failure().map(str::to_string),
            approvals_granted: read(&self.approval_index)
                .values()
                .filter(|item| item.status == "granted")
                .count(),
            approvals_pending: read(&self.pending_approvals).len(),
            audit_events: verification.events_verified,
            audit_checkpoints: verification.checkpoints_verified,
            audit_valid: verification.valid,
            evidence_sources: read(&self.evidence).len(),
            signed_builtin_skills: builtin_skills().len(),
            pinned_mcp_servers: read(&self.mcp_pins).len(),
            kernel_tasks: read(&self.kernels).len(),
            active_legal_holds: read(&self.legal_holds).active_holds().len(),
            dlp_ready: dlp_self_test(&read(&self.dlp)),
        })
    }

    fn evaluate_policy(&self, input: PolicyActionInput) -> PolicyEvaluation {
        let request = PolicyRequest::new(
            &input.actor_id,
            &input.actor_role,
            &input.matter_id,
            input.classification,
            &input.action,
            input.target_path.unwrap_or_default(),
            input.target_hash.unwrap_or_default(),
            input.destination.unwrap_or_default(),
            input.network_profile.unwrap_or_default(),
            input.hook_point,
        );
        let request_id = request.approval_request_id();
        let engine = read(&self.policy);
        let decision = if let Some(diff) = clean_optional(input.diff_sha256) {
            engine.evaluate_with_approval(&request, &read(&self.approvals), &diff)
        } else if let Some(content) = input.content {
            engine.evaluate_with_content(&request, &content)
        } else {
            engine.evaluate(&request)
        };
        PolicyEvaluation {
            request_id,
            profile: engine.profile().as_str().to_string(),
            decision,
        }
    }

    fn create_bound_approval(
        &self,
        input: CreateBoundApprovalInput,
    ) -> Result<BoundApprovalView, String> {
        if input.actor_id.trim().is_empty() || input.actor_role.trim().is_empty() {
            return Err("actor_id and actor_role are required".to_string());
        }
        let scope = input.scope.unwrap_or_default();
        let ttl = input.ttl_seconds.unwrap_or(3600).clamp(30, 86_400);
        let expires_at_utc = (Utc::now() + ChronoDuration::seconds(ttl))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let request = PolicyRequest::new(
            &input.actor_id,
            &input.actor_role,
            &input.matter_id,
            input.classification,
            &input.action,
            input.target_path.clone().unwrap_or_default(),
            input.diff_sha256.clone().unwrap_or_default(),
            input.destination.clone().unwrap_or_default(),
            input.network_profile.unwrap_or_default(),
            input.hook_point,
        );
        let request_id = request.approval_request_id();
        let pending = PendingBoundApproval {
            request_id: request_id.clone(),
            action: input.action,
            target_path: input.target_path.unwrap_or_default(),
            diff_sha256: input.diff_sha256.unwrap_or_default(),
            destination: input.destination.unwrap_or_default(),
            scope,
            expires_at_utc: expires_at_utc.clone(),
            requester_id: input.actor_id,
            matter_id: input.matter_id.clone(),
            reason: clean_optional(input.reason).unwrap_or_else(|| "operator request".to_string()),
        };
        let view = BoundApprovalView::from(&pending);
        let item = ApprovalListItem {
            request_id: request_id.clone(),
            status: "pending".to_string(),
            action: pending.action.clone(),
            target_path: pending.target_path.clone(),
            diff_sha256: pending.diff_sha256.clone(),
            scope: pending.scope,
            expires_at_utc: pending.expires_at_utc.clone(),
            approver_id: None,
            reason: pending.reason.clone(),
        };
        write(&self.approval_index).insert(request_id.clone(), item);
        write(&self.pending_approvals).insert(request_id.clone(), pending);
        self.record_audit(
            "create_bound_approval_request",
            "pending",
            Some(&input.matter_id),
            Some(&request_id),
        )?;
        Ok(view)
    }

    fn list_bound_approvals(&self) -> Vec<ApprovalListItem> {
        let mut items: Vec<ApprovalListItem> = read(&self.approval_index).values().cloned().collect();
        items.sort_by(|a, b| a.request_id.cmp(&b.request_id));
        items
    }

    fn resolve_bound_approval(
        &self,
        input: ResolveBoundApprovalInput,
    ) -> Result<ApprovalResolution, String> {
        let pending = {
            let pending = read(&self.pending_approvals);
            pending
                .get(&input.request_id)
                .cloned()
                .ok_or_else(|| format!("approval request not found: {}", input.request_id))?
        };
        let bindings_match = pending.action == input.action
            && pending.target_path == input.target_path
            && pending.diff_sha256 == input.diff_sha256;
        if !bindings_match {
            self.record_audit(
                "resolve_bound_approval",
                "binding_mismatch",
                Some(&pending.matter_id),
                Some(&input.request_id),
            )?;
            return Err("approval binding mismatch: action, target path or diff hash changed".into());
        }
        let approver_id = input.approver_id.trim().to_string();
        let two_person_required = matches!(
            self.current_profile(),
            PolicyProfile::HealthcareHipaa | PolicyProfile::DefenseAirgap
        );
        let self_approval = two_person_required
            && approver_id.eq_ignore_ascii_case(&pending.requester_id);
        let (status, reason) = if !input.approve {
            ("denied", "approver denied the bound request".to_string())
        } else if approver_id.is_empty() {
            return Err("approver_id is required".to_string());
        } else if self_approval {
            (
                "denied",
                "two-person review required: approver must differ from actor".to_string(),
            )
        } else {
            let record = ApprovalRecord::new(
                &pending.request_id,
                &pending.action,
                &pending.target_path,
                &pending.diff_sha256,
                pending.scope,
                &pending.expires_at_utc,
                &approver_id,
                &self.approval_signing_key,
            )
            .map_err(|e| e.to_string())?;
            read(&self.approvals)
                .insert(record.clone())
                .map_err(|e| e.to_string())?;
            if let Some(item) = write(&self.approval_index).get_mut(&input.request_id) {
                item.status = "granted".to_string();
                item.approver_id = Some(record.approver_id.clone());
            }
            ("approved", "signed bound approval stored".to_string())
        };
        write(&self.pending_approvals).remove(&input.request_id);
        self.record_audit(
            "resolve_bound_approval",
            status,
            Some(&pending.matter_id),
            Some(&input.request_id),
        )?;
        Ok(ApprovalResolution {
            request_id: input.request_id,
            status: status.to_string(),
            approver_id,
            reason,
        })
    }

    fn scan_dlp(&self, text: &str) -> DlpScanResult {
        let (redacted, report) = read(&self.dlp).redact(text);
        DlpScanResult {
            clean: report.is_clean(),
            finding_count: report.findings.len(),
            kinds: report
                .kinds()
                .into_iter()
                .map(|kind| kind.label().to_string())
                .collect(),
            severity: format!("{:?}", report.severity()).to_ascii_lowercase(),
            safe_summary: report.safe_summary(),
            redacted,
        }
    }

    fn audit_status(&self) -> Result<AuditChainStatus, String> {
        let ledger = read(&self.audit);
        let report: AuditVerificationReport = ledger.verify_chain().map_err(|e| e.to_string())?;
        Ok(AuditChainStatus {
            valid: report.valid,
            events: report.events_verified,
            checkpoints: report.checkpoints_verified,
            tip_hash: ledger.tip_hash().map_err(|e| e.to_string())?,
            public_key_hex: ledger.public_key_hex().to_string(),
            first_invalid_seq: report.first_invalid_seq,
            errors: report.errors,
        })
    }

    fn audit_events(&self, limit: Option<usize>) -> Result<Vec<AuditEvent>, String> {
        let mut events = read(&self.audit).events().map_err(|e| e.to_string())?;
        if let Some(limit) = limit {
            if events.len() > limit {
                events.truncate(limit);
            }
        }
        Ok(events)
    }

    fn create_checkpoint(&self) -> Result<SignedCheckpoint, String> {
        self.record_audit("create_audit_checkpoint", "appended", None, None)?;
        read(&self.audit)
            .checkpoint()
            .map_err(|e| e.to_string())
    }

    fn export_siem_bundle(&self, output_path: Option<String>) -> Result<BundleSummary, String> {
        let path = clean_optional(output_path)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!(
                    "kotoba-audit-{}.jsonl",
                    uuid::Uuid::new_v4().simple()
                ))
            });
        self.record_audit("export_audit_siem_bundle", "exported", None, None)?;
        let bundle = export_siem_jsonl(&*read(&self.audit), &path).map_err(|e| e.to_string())?;
        Ok(bundle)
    }

    fn ingest_evidence(&self, input: EvidenceIngestInput) -> Result<EvidenceSourceView, String> {
        let request = if let Some(url) = clean_optional(input.url) {
            IngestRequest::url(
                &input.matter_id,
                &input.classification,
                url,
                input.text.unwrap_or_default(),
                input.is_html,
            )
        } else if let Some(text) = input.text {
            IngestRequest::text(&input.matter_id, &input.classification, &input.filename, text)
        } else {
            let bytes = BASE64
                .decode(input.bytes_base64.unwrap_or_default())
                .map_err(|e| format!("invalid bytes_base64: {e}"))?;
            IngestRequest::new_bytes(
                &input.matter_id,
                &input.classification,
                &input.filename,
                input.mime_type.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| "application/octet-stream".to_string()),
                bytes,
            )
        };
        let source = write(&self.evidence)
            .ingest(request)
            .map_err(|e| e.to_string())?;
        let view = EvidenceSourceView::from(&source);
        self.record_audit(
            "ingest_evidence_source",
            "ingested",
            Some(&input.matter_id),
            None,
        )?;
        let _ = view.source_hash; // hash already recorded via the event's matter binding
        Ok(view)
    }

    fn list_evidence(&self, matter_id: Option<String>) -> Vec<EvidenceSourceView> {
        let store = read(&self.evidence);
        let sources: Vec<_> = match clean_optional(matter_id) {
            Some(matter_id) => store.sources_for_matter(&matter_id),
            None => store.all_sources(),
        };
        sources.iter().map(|source| EvidenceSourceView::from(*source)).collect()
    }

    fn verify_claims(&self, input: ClaimLedgerInput) -> ClaimLedgerReport {
        let verifier = ClaimVerifier::from_store(
            &input.matter_id,
            &input.classification,
            &read(&self.evidence),
        );
        let verdicts = verifier.verify_all(&input.claims);
        let verified = verdicts.iter().filter(|verdict| verdict.is_verified()).count();
        let blocking = verdicts.iter().filter(|verdict| verdict.status.is_blocking()).count();
        let leak_report = clean_optional(input.output_text).map(|text| {
            let report = verifier.verify_output(&text);
            LeakReportView {
                clean: report.clean,
                finding_count: report.findings.len(),
                findings: report
                    .findings
                    .into_iter()
                    .map(|finding| LeakFindingView {
                        source_hash: finding.source_hash,
                        matter_id: finding.matter_id,
                        classification: finding.classification,
                        reason: finding.reason,
                    })
                    .collect(),
            }
        });
        ClaimLedgerReport {
            matter_id: input.matter_id,
            total: verdicts.len(),
            verified,
            blocking,
            verdicts,
            leak_report,
        }
    }

    fn list_signed_skills(&self) -> Vec<SignedSkillView> {
        let roots = builtin_trust_roots();
        builtin_skills()
            .into_iter()
            .map(|package| {
                let id = package.manifest.id.clone();
                match verify_signed_skill_package(&package, &roots) {
                    Ok(report) => SignedSkillView {
                        skill_id: report.skill_id,
                        version: report.version,
                        risk_tier: report.risk_tier.as_str().to_string(),
                        sha256_tree: report.sha256_tree,
                        signer_key_hex: report.signer_key_hex,
                        verified: true,
                        reason: format!("trusted root {}", report.root_id),
                    },
                    Err(error) => SignedSkillView {
                        skill_id: id,
                        version: package.manifest.version.clone(),
                        risk_tier: package.manifest.risk_tier.as_str().to_string(),
                        sha256_tree: package.manifest.sha256_tree.clone(),
                        signer_key_hex: package.public_key_hex.clone(),
                        verified: false,
                        reason: error.to_string(),
                    },
                }
            })
            .collect()
    }

    fn verify_skill(&self, package: SkillPackage) -> SkillVerificationResult {
        let roots = builtin_trust_roots();
        match verify_signed_skill_package(&package, &roots) {
            Ok(report) => SkillVerificationResult {
                verified: true,
                skill_id: report.skill_id,
                version: report.version,
                root_id: Some(report.root_id),
                signer_key_hex: report.signer_key_hex,
                sha256_tree: report.sha256_tree,
                admitted_capabilities: builtin_granted_capabilities(),
                reason: "digest, offline trust root and Ed25519 signature verified".to_string(),
            },
            Err(error) => SkillVerificationResult {
                verified: false,
                skill_id: package.manifest.id.clone(),
                version: package.manifest.version.clone(),
                root_id: None,
                signer_key_hex: package.public_key_hex.clone(),
                sha256_tree: package.manifest.sha256_tree.clone(),
                admitted_capabilities: Vec::new(),
                reason: error.to_string(),
            },
        }
    }

    fn list_mcp_pins(&self) -> Vec<McpPinView> {
        let broker = read(&self.mcp);
        let mut views: Vec<McpPinView> = read(&self.mcp_pins)
            .values()
            .map(|record| {
                let mut view = McpPinView::from(record);
                view.blocked = broker.is_blocked(&record.server_id);
                view.block_reason = broker.block_reason(&record.server_id).map(str::to_string);
                view
            })
            .collect();
        views.sort_by(|a, b| a.server_id.cmp(&b.server_id));
        views
    }

    fn pin_mcp_server(&self, input: PinMcpServerInput) -> Result<McpPinView, String> {
        let server_id = input.server_id.trim().to_string();
        if server_id.is_empty() {
            return Err("server_id is required".to_string());
        }
        let binary_path = PathBuf::from(&input.binary_path);
        let digest = match clean_optional(input.binary_sha256) {
            Some(digest) => digest,
            None => binary_sha256(&binary_path).map_err(|e| e.to_string())?,
        };
        let record = PinnedServerRecord {
            server_id: server_id.clone(),
            binary_path,
            binary_sha256: digest,
            tool_schema_sha256: input.tool_schema_sha256,
            network_policy: input.network_policy,
            allowed_paths: input.allowed_paths.into_iter().map(PathBuf::from).collect(),
            approved_at_utc: input
                .approved_at_utc
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        };
        write(&self.mcp)
            .approve(record.clone())
            .map_err(|e| e.to_string())?;
        write(&self.mcp_pins).insert(server_id.clone(), record);
        self.record_audit("pin_mcp_server", "approved", None, Some(&hash(&server_id)))?;
        Ok(self
            .list_mcp_pins()
            .into_iter()
            .find(|view| view.server_id == server_id)
            .ok_or_else(|| "pinned server not found after approval".to_string())?)
    }

    fn verify_mcp_pin(&self, input: VerifyMcpPinInput) -> McpPinVerification {
        let server_id = input.server_id.clone();
        let tools_list: serde_json::Value = match serde_json::from_str(&input.tools_list_json) {
            Ok(value) => value,
            Err(error) => {
                return McpPinVerification {
                    server_id,
                    profile: self.mcp_profile().to_string(),
                    verified: false,
                    blocked: false,
                    reason: format!("invalid tools_list_json: {error}"),
                }
            }
        };
        let outcome = write(&self.mcp).authorize(&server_id, &tools_list, self.mcp_profile());
        let (verified, blocked, reason) = match outcome {
            Ok(()) => (true, false, "pin and tool schema verified".to_string()),
            Err(error) => {
                let blocked = write(&self.mcp).is_blocked(&server_id);
                (false, blocked, error.to_string())
            }
        };
        // `authorize` can persist a sticky drift block, so this read-only-looking
        // verification is an audited mutation.
        let outcome_label = if verified {
            "verified"
        } else if blocked {
            "drift_blocked"
        } else {
            "rejected"
        };
        if let Err(error) = self.record_audit(
            "verify_mcp_server_pin",
            outcome_label,
            None,
            Some(&hash(&server_id)),
        ) {
            return McpPinVerification {
                server_id,
                profile: self.mcp_profile().to_string(),
                verified: false,
                blocked: true,
                reason: format!("audit sink failure (fail closed): {error}"),
            };
        }
        McpPinVerification {
            server_id,
            profile: self.mcp_profile().to_string(),
            verified,
            blocked,
            reason,
        }
    }

    fn inspect_office(&self, input: OfficeSafetyInput) -> Result<ArchiveInspection, String> {
        let bytes = if let Some(path) = clean_optional(input.path) {
            std::fs::read(&path).map_err(|e| format!("read office file: {e}"))?
        } else {
            BASE64
                .decode(input.bytes_base64.unwrap_or_default())
                .map_err(|e| format!("invalid bytes_base64: {e}"))?
        };
        Ok(inspect_office_archive_named(
            &bytes,
            clean_optional(input.filename).as_deref(),
        ))
    }

    fn kernel_state(&self, task_id: &str) -> Result<KernelTaskView, String> {
        let kernels = read(&self.kernels);
        let machine = kernels
            .get(task_id)
            .ok_or_else(|| format!("kernel task not found: {task_id}"))?;
        Ok(KernelTaskView {
            summary: machine.summary(),
            history: machine.history().to_vec(),
        })
    }

    fn advance_kernel_stage(
        &self,
        input: AdvanceKernelStageInput,
    ) -> Result<KernelStateSummary, String> {
        let mut kernels = write(&self.kernels);
        let machine = kernels.entry(input.task_id.clone()).or_insert_with(|| {
            KernelStateMachine::new(&input.task_id, input.matter_id.as_deref().unwrap_or(""))
        });
        // `advance_to` refuses the `Aborted` stage (INV-K8), so an abort over
        // IPC is routed through `abort()`, which requires a reason.
        let aborting = input.target_stage == HarnessStage::Aborted;
        let changed = if aborting {
            let reason = clean_optional(input.reason.clone()).ok_or_else(|| {
                "aborting a kernel task requires a non-empty reason".to_string()
            })?;
            machine
                .abort(reason, &input.idempotency_key)
                .map_err(|e| e.to_string())?
        } else {
            machine
                .advance_to(input.target_stage, &input.idempotency_key)
                .map_err(|e| e.to_string())?
        };
        let summary = machine.summary();
        drop(kernels);
        self.record_audit(
            "advance_kernel_stage",
            match (changed, aborting) {
                (true, true) => "aborted",
                (true, false) => "advanced",
                (false, _) => "replay",
            },
            input.matter_id.as_deref(),
            Some(&hash(&input.idempotency_key)),
        )?;
        Ok(summary)
    }

    fn vram_profiles(&self) -> Vec<VramProfileView> {
        [
            VramProfile::Compact10Gb,
            VramProfile::Balanced64k,
            VramProfile::Fast112k,
        ]
        .into_iter()
        .map(|profile| VramProfileView {
            id: profile.id().to_string(),
            legacy_tuning_id: profile.legacy_tuning_id().to_string(),
            min_vram_mib: profile.min_vram_mib(),
            min_vram_gb: profile.min_vram_mib() as f64 / 1024.0,
            max_context: profile.max_context(),
            kv_format: profile.kv_format().to_string(),
            kv_offload: profile.kv_offload().to_string(),
            vram_experts_gb: profile.vram_experts_gb().to_string(),
            parallel: profile.parallel(),
        })
        .collect()
    }

    fn list_holds(&self) -> Vec<LegalHold> {
        read(&self.legal_holds).all_holds()
    }

    fn set_hold(&self, input: LegalHoldInput) -> Result<LegalHoldResult, String> {
        if let Some(hold_id) = clean_optional(input.hold_id) {
            let mut registry = write(&self.legal_holds);
            let released = registry.release(&hold_id);
            let hold = registry.all_holds().into_iter().find(|h| h.id == hold_id);
            drop(registry);
            self.record_audit(
                "set_legal_hold",
                if released { "released" } else { "not_found" },
                Some(&input.matter_id),
                Some(&hash(&hold_id)),
            )?;
            return Ok(LegalHoldResult { released, hold });
        }
        if input.matter_id.trim().is_empty() {
            return Err("matter_id is required".to_string());
        }
        let reason = clean_optional(input.reason).unwrap_or_else(|| "legal hold".to_string());
        let hold = match clean_optional(input.artifact_id) {
            Some(artifact_id) => write(&self.legal_holds).hold_artifact(
                &input.matter_id,
                &artifact_id,
                &reason,
            ),
            None => write(&self.legal_holds).hold_matter(&input.matter_id, &reason),
        };
        self.record_audit(
            "set_legal_hold",
            "placed",
            Some(&input.matter_id),
            Some(&hash(&hold.id)),
        )?;
        Ok(LegalHoldResult {
            released: false,
            hold: Some(hold),
        })
    }
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_harness_overview(state: State<'_, AppState>) -> Result<HarnessOverview, String> {
    state.harness.overview()
}

#[tauri::command]
pub fn get_deployment_profile(
    state: State<'_, AppState>,
) -> Result<DeploymentProfileView, String> {
    Ok(state.harness.profile_view())
}

#[tauri::command]
pub fn set_deployment_profile(
    state: State<'_, AppState>,
    profile: String,
) -> Result<DeploymentProfileView, String> {
    state.harness.set_profile(&profile)
}

#[tauri::command]
pub fn evaluate_policy_action(
    state: State<'_, AppState>,
    input: PolicyActionInput,
) -> Result<PolicyEvaluation, String> {
    Ok(state.harness.evaluate_policy(input))
}

#[tauri::command]
pub fn create_bound_approval_request(
    state: State<'_, AppState>,
    input: CreateBoundApprovalInput,
) -> Result<BoundApprovalView, String> {
    state.harness.create_bound_approval(input)
}

#[tauri::command]
pub fn list_bound_approvals(
    state: State<'_, AppState>,
) -> Result<Vec<ApprovalListItem>, String> {
    Ok(state.harness.list_bound_approvals())
}

#[tauri::command]
pub fn resolve_bound_approval(
    state: State<'_, AppState>,
    input: ResolveBoundApprovalInput,
) -> Result<ApprovalResolution, String> {
    state.harness.resolve_bound_approval(input)
}

#[tauri::command]
pub fn scan_dlp_text(
    state: State<'_, AppState>,
    text: String,
) -> Result<DlpScanResult, String> {
    Ok(state.harness.scan_dlp(&text))
}

#[tauri::command]
pub fn get_audit_chain_status(
    state: State<'_, AppState>,
) -> Result<AuditChainStatus, String> {
    state.harness.audit_status()
}

#[tauri::command]
pub fn list_audit_events(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<AuditEvent>, String> {
    state.harness.audit_events(limit)
}

#[tauri::command]
pub fn create_audit_checkpoint(
    state: State<'_, AppState>,
) -> Result<SignedCheckpoint, String> {
    state.harness.create_checkpoint()
}

#[tauri::command]
pub fn export_audit_siem_bundle(
    state: State<'_, AppState>,
    output_path: Option<String>,
) -> Result<BundleSummary, String> {
    state.harness.export_siem_bundle(output_path)
}

#[tauri::command]
pub fn ingest_evidence_source(
    state: State<'_, AppState>,
    input: EvidenceIngestInput,
) -> Result<EvidenceSourceView, String> {
    state.harness.ingest_evidence(input)
}

#[tauri::command]
pub fn list_evidence_sources(
    state: State<'_, AppState>,
    matter_id: Option<String>,
) -> Result<Vec<EvidenceSourceView>, String> {
    Ok(state.harness.list_evidence(matter_id))
}

#[tauri::command]
pub fn verify_claims_ledger(
    state: State<'_, AppState>,
    input: ClaimLedgerInput,
) -> Result<ClaimLedgerReport, String> {
    Ok(state.harness.verify_claims(input))
}

#[tauri::command]
pub fn list_signed_skills(
    state: State<'_, AppState>,
) -> Result<Vec<SignedSkillView>, String> {
    Ok(state.harness.list_signed_skills())
}

#[tauri::command]
pub fn verify_skill_package(
    state: State<'_, AppState>,
    package: SkillPackage,
) -> Result<SkillVerificationResult, String> {
    Ok(state.harness.verify_skill(package))
}

#[tauri::command]
pub fn list_pinned_mcp_servers(
    state: State<'_, AppState>,
) -> Result<Vec<McpPinView>, String> {
    Ok(state.harness.list_mcp_pins())
}

#[tauri::command]
pub fn pin_mcp_server(
    state: State<'_, AppState>,
    input: PinMcpServerInput,
) -> Result<McpPinView, String> {
    state.harness.pin_mcp_server(input)
}

#[tauri::command]
pub fn verify_mcp_server_pin(
    state: State<'_, AppState>,
    input: VerifyMcpPinInput,
) -> Result<McpPinVerification, String> {
    Ok(state.harness.verify_mcp_pin(input))
}

#[tauri::command]
pub fn inspect_office_file_safety(
    state: State<'_, AppState>,
    input: OfficeSafetyInput,
) -> Result<ArchiveInspection, String> {
    state.harness.inspect_office(input)
}

#[tauri::command]
pub fn get_kernel_task_state(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<KernelTaskView, String> {
    state.harness.kernel_state(&task_id)
}

#[tauri::command]
pub fn advance_kernel_stage(
    state: State<'_, AppState>,
    input: AdvanceKernelStageInput,
) -> Result<KernelStateSummary, String> {
    state.harness.advance_kernel_stage(input)
}

#[tauri::command]
pub fn get_local_ai_vram_profiles(
    _state: State<'_, AppState>,
) -> Result<Vec<VramProfileView>, String> {
    Ok(_state.harness.vram_profiles())
}

#[tauri::command]
pub fn list_legal_holds(state: State<'_, AppState>) -> Result<Vec<LegalHold>, String> {
    Ok(state.harness.list_holds())
}

#[tauri::command]
pub fn set_legal_hold(
    state: State<'_, AppState>,
    input: LegalHoldInput,
) -> Result<LegalHoldResult, String> {
    state.harness.set_hold(input)
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::DlpReport;
    use std::sync::Mutex;

    fn state() -> HarnessState {
        let db = Database::open_in_memory().expect("in-memory database");
        HarnessState::new(&db).expect("harness state")
    }

    fn approval_input() -> CreateBoundApprovalInput {
        CreateBoundApprovalInput {
            actor_id: "actor-1".into(),
            actor_role: "editor".into(),
            matter_id: "matter-1".into(),
            classification: DataClassification::Confidential,
            action: "write".into(),
            target_path: Some("matter-1/brief.md".into()),
            diff_sha256: Some(hash("diff-v1")),
            destination: None,
            network_profile: None,
            hook_point: HookPoint::PreWrite,
            scope: Some(ApprovalScope::Once),
            ttl_seconds: Some(600),
            reason: Some("test request".into()),
        }
    }

    #[test]
    fn overview_reports_all_subsystems() {
        let harness = state();
        let overview = harness.overview().expect("overview");
        assert_eq!(overview.deployment_profile, "standard");
        // INV-H5: readiness is a positive detection, not "nothing found in the
        // word `clean`" (which is true for any scanner, including a blind one).
        assert!(overview.dlp_ready);
        let scanner = DlpScanner::new();
        let positive = scanner.scan(DLP_SELFTEST_POSITIVE);
        assert!(positive.has_kind(DlpFindingKind::Ssn));
        assert!(positive.has_kind(DlpFindingKind::Email));
        assert!(scanner.scan(DLP_SELFTEST_NEGATIVE).is_clean());
        assert!(dlp_self_test(&scanner));
        assert!(overview.audit_valid);
        assert_eq!(overview.audit_events, 0);
        assert!(overview.signed_builtin_skills > 0);
        assert_eq!(overview.active_legal_holds, 0);
    }

    #[test]
    fn deployment_profile_syncs_policy_and_airgap_guard() {
        static PROFILE_TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = PROFILE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let harness = state();
        let view = harness.set_profile("defense_airgap").expect("airgap profile");
        assert_eq!(view.profile, "defense_airgap");
        assert_eq!(view.policy_engine, "defense_airgap");
        assert_eq!(view.airgap_guard, AirGapProfile::DefenseAirgap.as_str());
        assert_eq!(view.mcp_broker, "defense_airgap");
        assert!(view.hard_zero_egress && view.dlp_required);
        assert_eq!(harness.audit_status().unwrap().events, 1);
        let _ = harness.set_profile("standard").expect("reset profile");
        assert!(!AirGapGuard::profile().is_airgapped());
    }

    #[test]
    fn bound_approval_is_action_target_hash_bound_and_audited() {
        let harness = state();
        let created = harness
            .create_bound_approval(approval_input())
            .expect("approval request");
        assert_eq!(created.requester_id, "actor-1");
        assert_eq!(harness.list_bound_approvals()[0].status, "pending");

        let resolution = harness
            .resolve_bound_approval(ResolveBoundApprovalInput {
                request_id: created.request_id.clone(),
                approver_id: "reviewer-7".into(),
                action: "write".into(),
                target_path: "matter-1/brief.md".into(),
                diff_sha256: hash("diff-v1"),
                approve: true,
            })
            .expect("approval resolution");
        assert_eq!(resolution.status, "approved");
        assert_eq!(harness.list_bound_approvals()[0].status, "granted");

        let evaluation = harness.evaluate_policy(PolicyActionInput {
            actor_id: "actor-1".into(),
            actor_role: "editor".into(),
            matter_id: "matter-1".into(),
            classification: DataClassification::Confidential,
            action: "write".into(),
            target_path: Some("matter-1/brief.md".into()),
            target_hash: Some(hash("diff-v1")),
            destination: None,
            network_profile: None,
            hook_point: HookPoint::PreWrite,
            content: None,
            diff_sha256: Some(hash("diff-v1")),
        });
        assert!(evaluation.decision.is_allow(), "{:?}", evaluation.decision);
        assert_eq!(harness.audit_status().unwrap().events, 2);

        // A different diff hash cannot consume the bound approval.
        let second = harness.create_bound_approval(approval_input()).unwrap();
        let invalid = harness.resolve_bound_approval(ResolveBoundApprovalInput {
            request_id: second.request_id,
            approver_id: "reviewer-7".into(),
            action: "write".into(),
            target_path: "matter-1/brief.md".into(),
            diff_sha256: hash("diff-v2"),
            approve: true,
        });
        assert!(invalid.is_err());
    }

    #[test]
    fn dlp_scan_redacts_and_summarizes_without_raw_matches() {
        let harness = state();
        let result = harness.scan_dlp("email test@example.com and 123-45-6789");
        assert!(!result.clean);
        assert!(result.finding_count >= 2);
        assert!(!result.redacted.contains("test@example.com"));
        assert!(!result.redacted.contains("123-45-6789"));
        assert!(!result.safe_summary.contains("test@example.com"));
        let clean = harness.scan_dlp("no sensitive values here");
        assert!(clean.clean);
        assert!(DlpReport::default().is_clean());
    }

    #[test]
    fn audit_checkpoint_and_export_are_verifiable() {
        let harness = state();
        harness
            .record_audit("unit_test", "started", None, None)
            .unwrap();
        let checkpoint = harness.create_checkpoint().unwrap();
        assert!(checkpoint.verify_signature().unwrap());
        let status = harness.audit_status().unwrap();
        assert!(status.valid);
        assert_eq!(status.events, 2);
        assert_eq!(status.checkpoints, 1);

        let dir = std::env::temp_dir().join(format!("kotoba-harness-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bundle.jsonl");
        let bundle = harness
            .export_siem_bundle(Some(path.to_string_lossy().into_owned()))
            .unwrap();
        assert_eq!(bundle.event_count, 3);
        let verification = crate::audit::verify_jsonl_bundle(&path, status.public_key_hex.as_str())
            .expect("standalone bundle verification");
        assert!(verification.valid, "{:?}", verification.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evidence_ingest_and_claim_verification_are_matter_scoped() {
        let harness = state();
        let source = harness
            .ingest_evidence(EvidenceIngestInput {
                matter_id: "matter-1".into(),
                classification: "confidential".into(),
                filename: "brief.txt".into(),
                mime_type: None,
                text: Some("Revenue increased to 42 percent in Q3.".into()),
                bytes_base64: None,
                url: None,
                is_html: false,
            })
            .unwrap();
        assert_eq!(harness.list_evidence(None).len(), 1);
        assert_eq!(harness.list_evidence(Some("matter-1".into())).len(), 1);
        assert_eq!(harness.list_evidence(Some("matter-2".into())).len(), 0);
        assert_eq!(harness.audit_status().unwrap().events, 1);

        let claim = ClaimBinding::new(
            "claim-1",
            "Revenue increased to 42 percent in Q3.",
            source.source_hash.clone(),
            crate::evidence::SourceAnchor::Url {
                url: "brief.txt".into(),
                offset: 0,
            },
        )
        .with_quote("Revenue increased to 42 percent in Q3.");
        let report = harness.verify_claims(ClaimLedgerInput {
            matter_id: "matter-1".into(),
            classification: "confidential".into(),
            claims: vec![claim],
            output_text: None,
        });
        assert_eq!(report.total, 1);
        assert_eq!(report.verified, 1);
        assert_eq!(report.blocking, 0);
    }

    #[test]
    fn skills_and_mcp_pins_are_verified_fail_closed() {
        let harness = state();
        let skills = harness.list_signed_skills();
        assert!(!skills.is_empty());
        assert!(skills.iter().all(|skill| skill.verified));

        let mut package = builtin_skills().into_iter().next().expect("builtin skill");
        let verified = harness.verify_skill(package.clone());
        assert!(verified.verified, "{}", verified.reason);
        package.instructions_md.push_str(" tampered");
        let tampered = harness.verify_skill(package);
        assert!(!tampered.verified);

        let binary = std::env::temp_dir().join(format!("kotoba-mcp-bin-{}", uuid::Uuid::new_v4().simple()));
        std::fs::write(&binary, b"fake binary").unwrap();
        let digest = binary_sha256(&binary).unwrap();
        let tools = serde_json::json!({ "tools": [{ "name": "echo", "inputSchema": { "type": "object" } }] });
        let pin = harness
            .pin_mcp_server(PinMcpServerInput {
                server_id: "test-server".into(),
                binary_path: binary.to_string_lossy().into_owned(),
                binary_sha256: Some(digest),
                tool_schema_sha256: crate::mcp::tools_list_schema_sha256(&tools).unwrap(),
                network_policy: None,
                allowed_paths: Vec::new(),
                approved_at_utc: None,
            })
            .unwrap();
        assert!(!pin.blocked);
        let verification = harness.verify_mcp_pin(VerifyMcpPinInput {
            server_id: "test-server".into(),
            tools_list_json: tools.to_string(),
        });
        assert!(verification.verified, "{}", verification.reason);
        let drift = harness.verify_mcp_pin(VerifyMcpPinInput {
            server_id: "test-server".into(),
            tools_list_json: serde_json::json!({ "tools": [] }).to_string(),
        });
        assert!(!drift.verified && drift.blocked);
        assert_eq!(harness.list_mcp_pins()[0].block_reason.as_deref().unwrap().contains("tool_schema"), true);
        let _ = std::fs::remove_file(&binary);
    }

    #[test]
    fn kernel_stage_and_legal_holds_are_recorded() {
        let harness = state();
        let before = harness.audit_status().unwrap().events;
        let summary = harness
            .advance_kernel_stage(AdvanceKernelStageInput {
                task_id: "task-1".into(),
                matter_id: Some("matter-1".into()),
                target_stage: HarnessStage::Plan,
                idempotency_key: "key-1".into(),
                reason: None,
            })
            .unwrap();
        assert_eq!(summary.stage, HarnessStage::Plan);
        assert_eq!(harness.kernel_state("task-1").unwrap().history.len(), 1);
        // INV-K1: replaying the same (stage, key) is a no-op, not a conflict —
        // the kernel fingerprints the immutable target stage only.
        let replay = harness
            .advance_kernel_stage(AdvanceKernelStageInput {
                task_id: "task-1".into(),
                matter_id: Some("matter-1".into()),
                target_stage: HarnessStage::Plan,
                idempotency_key: "key-1".into(),
                reason: None,
            })
            .expect("replay is a no-op");
        assert_eq!(replay.stage, HarnessStage::Plan);
        assert_eq!(harness.kernel_state("task-1").unwrap().history.len(), 1);

        // INV-K8: aborting over IPC needs a reason and can never be reached
        // through `advance_to`.
        let reasonless = harness.advance_kernel_stage(AdvanceKernelStageInput {
            task_id: "task-1".into(),
            matter_id: Some("matter-1".into()),
            target_stage: HarnessStage::Aborted,
            idempotency_key: "key-abort".into(),
            reason: None,
        });
        assert!(reasonless.is_err());
        let aborted = harness
            .advance_kernel_stage(AdvanceKernelStageInput {
                task_id: "task-1".into(),
                matter_id: Some("matter-1".into()),
                target_stage: HarnessStage::Aborted,
                idempotency_key: "key-abort".into(),
                reason: Some("operator cancelled".into()),
            })
            .expect("abort with reason");
        assert_eq!(aborted.stage, HarnessStage::Aborted);
        assert_eq!(
            harness
                .kernel_state("task-1")
                .unwrap()
                .history
                .last()
                .unwrap()
                .reason
                .as_deref(),
            Some("operator cancelled")
        );

        let hold = harness
            .set_hold(LegalHoldInput {
                hold_id: None,
                matter_id: "matter-1".into(),
                artifact_id: None,
                reason: Some("litigation".into()),
            })
            .unwrap();
        assert!(hold.hold.is_some());
        assert!(harness.list_holds()[0].is_active());
        assert!(read(&harness.legal_holds).is_matter_held("matter-1"));
        // advance + replay + abort + hold are all audited.
        assert_eq!(harness.audit_status().unwrap().events, before + 4);
        assert_eq!(harness.vram_profiles().len(), 3);
    }
}
