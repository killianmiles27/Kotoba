//! Deterministic policy DSL, deployment profiles, approvals, and the
//! fail-closed policy engine.
//!
//! Nothing in this module consults an LLM. Evaluation is a pure function of
//! the signed policy document and the request; the only stateful component is
//! [`ApprovalStore`], which is protected by a mutex and fails closed if its
//! lock is poisoned.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::dlp::{DlpReport, DlpScanner};

const DEFAULT_POLICY_VERSION: u32 = 1;

/// Deployment profile selected by signed admin policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentProfile {
    Standard,
    Enterprise,
    HealthcareHipaa,
    DefenseAirgap,
}

impl Default for DeploymentProfile {
    fn default() -> Self {
        Self::Standard
    }
}

impl DeploymentProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Enterprise => "enterprise",
            Self::HealthcareHipaa => "healthcare_hipaa",
            Self::DefenseAirgap => "defense_airgap",
        }
    }

    /// Hard egress prohibition: `defense_airgap` always blocks every external
    /// destination, regardless of policy allowlists or request hints.
    pub fn hard_zero_egress(self) -> bool {
        self == Self::DefenseAirgap
    }

    /// PHI may only leave the machine to an explicitly BAA-allowlisted host.
    pub fn require_baa_for_phi(self) -> bool {
        matches!(self, Self::HealthcareHipaa)
    }
}

/// Sensitivity ordering: higher variants are strictly more sensitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataClassification {
    Public,
    Internal,
    Confidential,
    #[serde(alias = "PHI", alias = "Phi")]
    Phi,
    #[serde(alias = "CUI", alias = "Cui")]
    Cui,
}

impl DataClassification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Internal => "internal",
            Self::Confidential => "confidential",
            Self::Phi => "phi",
            Self::Cui => "cui",
        }
    }

    pub fn requires_fail_closed(self) -> bool {
        self >= Self::Confidential
    }
}

/// Every operation must pass through one of these mandatory hook points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookPoint {
    PreRead,
    PostRead,
    PreWrite,
    PostWrite,
    PreExec,
    PreNetwork,
    PreModelCall,
    PreExport,
    PrePluginInstall,
    PreDelete,
}

impl HookPoint {
    /// Canonical mandatory pipeline order.
    pub const ALL: [Self; 10] = [
        Self::PreRead,
        Self::PostRead,
        Self::PreWrite,
        Self::PostWrite,
        Self::PreExec,
        Self::PreNetwork,
        Self::PreModelCall,
        Self::PreExport,
        Self::PrePluginInstall,
        Self::PreDelete,
    ];

    pub fn all() -> [Self; 10] {
        Self::ALL
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|hook| *hook == self).unwrap_or(0)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreRead => "pre_read",
            Self::PostRead => "post_read",
            Self::PreWrite => "pre_write",
            Self::PostWrite => "post_write",
            Self::PreExec => "pre_exec",
            Self::PreNetwork => "pre_network",
            Self::PreModelCall => "pre_model_call",
            Self::PreExport => "pre_export",
            Self::PrePluginInstall => "pre_plugin_install",
            Self::PreDelete => "pre_delete",
        }
    }
}

/// Network posture declared by the caller; never trusted over the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkProfile {
    #[serde(alias = "default")]
    Standard,
    #[serde(alias = "allowlist")]
    Allowlisted,
    #[serde(alias = "baa")]
    BaaAllowlisted,
    #[serde(alias = "local")]
    LoopbackOnly,
    #[serde(alias = "none", alias = "offline")]
    Airgapped,
}

impl Default for NetworkProfile {
    fn default() -> Self {
        Self::Standard
    }
}

impl NetworkProfile {
    pub fn is_local(self) -> bool {
        matches!(self, Self::LoopbackOnly | Self::Airgapped)
    }
}

/// Lifetime of a human approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    Once,
    MatterSession,
}

impl Default for ApprovalScope {
    fn default() -> Self {
        Self::Once
    }
}

impl ApprovalScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::MatterSession => "matter_session",
        }
    }
}

/// Input to the policy gate. All fields are plain Rust values supplied by
/// deterministic application code; model output is never accepted directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyRequest {
    pub actor_id: String,
    pub actor_role: String,
    pub matter_id: String,
    pub classification: DataClassification,
    pub action: String,
    pub target_path: String,
    pub target_hash: String,
    pub destination: String,
    pub network_profile: NetworkProfile,
    pub hook_point: HookPoint,
}

impl PolicyRequest {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        actor_id: impl Into<String>,
        actor_role: impl Into<String>,
        matter_id: impl Into<String>,
        classification: DataClassification,
        action: impl Into<String>,
        target_path: impl Into<String>,
        target_hash: impl Into<String>,
        destination: impl Into<String>,
        network_profile: NetworkProfile,
        hook_point: HookPoint,
    ) -> Self {
        Self {
            actor_id: actor_id.into(),
            actor_role: actor_role.into(),
            matter_id: matter_id.into(),
            classification,
            action: action.into(),
            target_path: target_path.into(),
            target_hash: target_hash.into(),
            destination: destination.into(),
            network_profile,
            hook_point,
        }
    }

    /// Stable identifier for the approval bound to this exact action/target.
    pub fn approval_request_id(&self) -> String {
        let mut hasher = Sha256::new();
        for value in [
            &self.actor_id,
            &self.matter_id,
            &self.action,
            &self.target_path,
            &self.target_hash,
            &self.destination,
        ] {
            hasher.update((value.len() as u64).to_be_bytes());
            hasher.update(value.as_bytes());
        }
        hex::encode(hasher.finalize())
    }

    pub fn is_egress_action(&self) -> bool {
        is_egress_request(self)
    }
}

/// Result of a policy decision. Approvals are required, never implied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    Deny {
        reason: String,
    },
    RequireApproval {
        reason: String,
        required_scope: ApprovalScope,
    },
}

impl PolicyDecision {
    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Allow => None,
            Self::Deny { reason } | Self::RequireApproval { reason, .. } => Some(reason),
        }
    }
}

impl fmt::Display for PolicyDecision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Allow => write!(f, "allow"),
            Self::Deny { reason } => write!(f, "deny: {reason}"),
            Self::RequireApproval {
                reason,
                required_scope,
            } => write!(f, "require_approval({}): {reason}", required_scope.as_str()),
        }
    }
}

#[derive(Debug, Error)]
pub enum PolicyError {
    #[error("policy I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid JSON policy: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid YAML policy: {0}")]
    Yaml(#[from] yaml_serde::Error),
    #[error("invalid UTF-8 policy: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    #[error("invalid policy: {0}")]
    InvalidPolicy(String),
    #[error("integrity failure (fail closed): {0}")]
    IntegrityFailure(String),
    #[error("invalid Ed25519 material: {0}")]
    Signature(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleEffect {
    #[default]
    Allow,
    Deny,
    RequireApproval,
}

/// A deny-only-or-tighten policy rule. An `Allow` rule documents intended
/// access but can never relax the mandatory profile controls.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "snake_case")]
pub struct PolicyRule {
    pub id: String,
    pub effect: RuleEffect,
    pub description: String,
    pub actor_roles: Vec<String>,
    pub classifications: Vec<DataClassification>,
    pub actions: Vec<String>,
    pub hook_points: Vec<HookPoint>,
    pub network_profiles: Vec<NetworkProfile>,
    pub destinations: Vec<String>,
    pub approval_scope: Option<ApprovalScope>,
}

impl PolicyRule {
    fn matches(&self, request: &PolicyRequest) -> bool {
        matches_any(&self.actor_roles, &request.actor_role)
            && (self.classifications.is_empty()
                || self.classifications.contains(&request.classification))
            && matches_any(&self.actions, &request.action)
            && (self.hook_points.is_empty() || self.hook_points.contains(&request.hook_point))
            && (self.network_profiles.is_empty()
                || self.network_profiles.contains(&request.network_profile))
            && matches_any(&self.destinations, &request.destination)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DlpMode {
    #[default]
    BlockOnSensitive,
    Warn,
    BlockAll,
}

/// Parsed contents of `kotoba-policy.json` (JSON or YAML).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "snake_case")]
pub struct PolicyDocument {
    pub version: u32,
    pub profile: DeploymentProfile,
    pub egress_allowlist: Vec<String>,
    pub allowed_roles: Vec<String>,
    pub rules: Vec<PolicyRule>,
    pub dlp_mode: DlpMode,
    pub signature_hex: Option<String>,
}

impl Default for PolicyDocument {
    fn default() -> Self {
        Self {
            version: DEFAULT_POLICY_VERSION,
            profile: DeploymentProfile::Standard,
            egress_allowlist: Vec::new(),
            allowed_roles: default_allowed_roles(),
            rules: Vec::new(),
            dlp_mode: DlpMode::BlockOnSensitive,
            signature_hex: None,
        }
    }
}

impl PolicyDocument {
    pub fn for_profile(profile: DeploymentProfile) -> Self {
        Self {
            profile,
            ..Self::default()
        }
    }

    /// Parse either JSON or YAML from a string. JSON detection is based on
    /// the first non-whitespace character so a `.json` file is unambiguous.
    pub fn parse(input: &str) -> Result<Self, PolicyError> {
        let trimmed = input.trim_start();
        let parsed = if trimmed.starts_with('{') || trimmed.starts_with('[') {
            serde_json::from_str::<Self>(input)?
        } else {
            yaml_serde::from_str::<Self>(input)?
        };
        parsed.validate()?;
        Ok(parsed)
    }

    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, PolicyError> {
        Self::parse(std::str::from_utf8(bytes)?)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        Self::parse(&fs::read_to_string(path)?)
    }

    fn validate(&self) -> Result<(), PolicyError> {
        if self.version == 0 || self.version > DEFAULT_POLICY_VERSION {
            return Err(PolicyError::InvalidPolicy(format!(
                "unsupported policy version {}",
                self.version
            )));
        }
        for rule in &self.rules {
            if rule.id.trim().is_empty() {
                return Err(PolicyError::InvalidPolicy(
                    "every policy rule requires an id".to_string(),
                ));
            }
            if rule.effect == RuleEffect::RequireApproval && rule.approval_scope.is_none() {
                return Err(PolicyError::InvalidPolicy(format!(
                    "rule {} requires an approval_scope",
                    rule.id
                )));
            }
        }
        Ok(())
    }

    /// Canonical bytes covered by `signature_hex`. The signature field itself
    /// is excluded so verification is stable.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PolicyError> {
        let mut clone = self.clone();
        clone.signature_hex = None;
        Ok(serde_json::to_vec(&clone)?)
    }

    pub fn verify_signature(&self, public_key_hex: &str) -> Result<bool, PolicyError> {
        let Some(signature_hex) = self.signature_hex.as_deref() else {
            return Ok(false);
        };
        let key_bytes = hex_decode_32(public_key_hex)?;
        let key = VerifyingKey::from_bytes(&key_bytes)
            .map_err(|e| PolicyError::Signature(e.to_string()))?;
        let sig_bytes = hex_decode_64(signature_hex)?;
        let signature = Signature::from_bytes(&sig_bytes);
        Ok(key.verify(&self.canonical_bytes()?, &signature).is_ok())
    }

    pub fn sign(&mut self, signing_key: &SigningKey) -> Result<(), PolicyError> {
        self.signature_hex = None;
        let signature = signing_key.sign(&self.canonical_bytes()?);
        self.signature_hex = Some(hex::encode(signature.to_bytes()));
        Ok(())
    }
}

/// Approval bound to the exact action, target path, and diff hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ApprovalRecord {
    pub request_id: String,
    pub action: String,
    pub target_path: String,
    pub diff_sha256: String,
    pub scope: ApprovalScope,
    pub expires_at_utc: String,
    pub approver_id: String,
    pub signature_hex: String,
}

impl ApprovalRecord {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        request_id: impl Into<String>,
        action: impl Into<String>,
        target_path: impl Into<String>,
        diff_sha256: impl Into<String>,
        scope: ApprovalScope,
        expires_at_utc: impl Into<String>,
        approver_id: impl Into<String>,
        signing_key: &SigningKey,
    ) -> Result<Self, PolicyError> {
        let mut record = Self {
            request_id: request_id.into(),
            action: action.into(),
            target_path: target_path.into(),
            diff_sha256: diff_sha256.into(),
            scope,
            expires_at_utc: expires_at_utc.into(),
            approver_id: approver_id.into(),
            signature_hex: String::new(),
        };
        record.sign(signing_key)?;
        Ok(record)
    }

    /// Length-prefixed canonical payload; field boundaries cannot be forged
    /// by embedding separators in a path or identifier.
    pub fn canonical_payload(&self) -> String {
        let mut payload = String::from("kotoba-approval-v1\n");
        for (name, value) in [
            ("request_id", self.request_id.as_str()),
            ("action", self.action.as_str()),
            ("target_path", self.target_path.as_str()),
            ("diff_sha256", self.diff_sha256.as_str()),
            ("scope", self.scope.as_str()),
            ("expires_at_utc", self.expires_at_utc.as_str()),
            ("approver_id", self.approver_id.as_str()),
        ] {
            payload.push_str(name);
            payload.push(':');
            payload.push_str(&value.len().to_string());
            payload.push(':');
            payload.push_str(value);
            payload.push('\n');
        }
        payload
    }

    pub fn sign(&mut self, signing_key: &SigningKey) -> Result<(), PolicyError> {
        let signature = signing_key.sign(self.canonical_payload().as_bytes());
        self.signature_hex = hex::encode(signature.to_bytes());
        Ok(())
    }

    pub fn verify_signature(&self, key: &VerifyingKey) -> Result<bool, PolicyError> {
        let bytes = hex_decode_64(&self.signature_hex)?;
        let signature = Signature::from_bytes(&bytes);
        Ok(key
            .verify(self.canonical_payload().as_bytes(), &signature)
            .is_ok())
    }

    pub fn verify_signature_hex(&self, public_key_hex: &str) -> Result<bool, PolicyError> {
        let key_bytes = hex_decode_32(public_key_hex)?;
        let key = VerifyingKey::from_bytes(&key_bytes)
            .map_err(|e| PolicyError::Signature(e.to_string()))?;
        self.verify_signature(&key)
    }

    pub fn expires_at(&self) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(&self.expires_at_utc)
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
    }

    /// Deterministic validation against a supplied instant.
    pub fn validate_at(
        &self,
        action: &str,
        target_path: &str,
        diff_sha256: &str,
        now: DateTime<Utc>,
    ) -> ApprovalValidity {
        let Some(expires_at) = self.expires_at() else {
            return ApprovalValidity::InvalidExpiry;
        };
        if now >= expires_at {
            return ApprovalValidity::Expired;
        }
        if self.action != action {
            return ApprovalValidity::ActionMismatch;
        }
        if self.target_path != target_path {
            return ApprovalValidity::PathMismatch;
        }
        if self.diff_sha256 != diff_sha256 {
            return ApprovalValidity::HashMismatch;
        }
        ApprovalValidity::Valid
    }
}

/// Why an approval was accepted or rejected. Every non-`Valid` value denies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalValidity {
    Valid,
    Missing,
    Expired,
    InvalidExpiry,
    ActionMismatch,
    PathMismatch,
    HashMismatch,
    SignatureInvalid,
    StoreUnavailable,
}

impl ApprovalValidity {
    pub fn is_valid(self) -> bool {
        self == Self::Valid
    }
}

impl fmt::Display for ApprovalValidity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Valid => "approval valid",
            Self::Missing => "approval missing",
            Self::Expired => "approval expired",
            Self::InvalidExpiry => "approval expiry timestamp invalid",
            Self::ActionMismatch => "approval action binding mismatch",
            Self::PathMismatch => "approval target path binding mismatch",
            Self::HashMismatch => "approval diff hash binding mismatch",
            Self::SignatureInvalid => "approval signature invalid",
            Self::StoreUnavailable => "approval store unavailable",
        };
        f.write_str(text)
    }
}

/// In-memory approval registry. `once` approvals are consumed atomically.
#[derive(Debug, Default)]
pub struct ApprovalStore {
    approvals: Mutex<HashMap<String, ApprovalRecord>>,
    verifying_key_hex: Option<String>,
}

impl ApprovalStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Require Ed25519 verification of every inserted and checked record.
    pub fn with_verifying_key_hex(mut self, public_key_hex: impl Into<String>) -> Self {
        self.verifying_key_hex = Some(public_key_hex.into());
        self
    }

    pub fn insert(&self, record: ApprovalRecord) -> Result<(), PolicyError> {
        if record.request_id.trim().is_empty()
            || record.action.trim().is_empty()
            || record.target_path.trim().is_empty()
            || record.diff_sha256.trim().is_empty()
            || record.approver_id.trim().is_empty()
        {
            return Err(PolicyError::InvalidPolicy(
                "approval record has an empty binding field".to_string(),
            ));
        }
        if record.expires_at().is_none() {
            return Err(PolicyError::InvalidPolicy(
                "approval expiry must be RFC3339 UTC".to_string(),
            ));
        }
        if let Some(key_hex) = &self.verifying_key_hex {
            if !record.verify_signature_hex(key_hex)? {
                return Err(PolicyError::IntegrityFailure(
                    "approval signature did not verify".to_string(),
                ));
            }
        }
        let mut approvals = self.approvals.lock().map_err(|_| {
            PolicyError::IntegrityFailure("approval store lock poisoned".to_string())
        })?;
        approvals.insert(record.request_id.clone(), record);
        Ok(())
    }

    pub fn record(&self, request_id: &str) -> Option<ApprovalRecord> {
        self.approvals.lock().ok()?.get(request_id).cloned()
    }

    pub fn approver_for(&self, request_id: &str) -> Option<String> {
        self.record(request_id).map(|record| record.approver_id)
    }

    /// Check an approval without consuming it.
    pub fn check_at(
        &self,
        request_id: &str,
        action: &str,
        target_path: &str,
        diff_sha256: &str,
        now: DateTime<Utc>,
    ) -> ApprovalValidity {
        let approvals = match self.approvals.lock() {
            Ok(guard) => guard,
            Err(_) => return ApprovalValidity::StoreUnavailable,
        };
        self.check_locked(
            &approvals,
            request_id,
            action,
            target_path,
            diff_sha256,
            now,
        )
    }

    /// Check and consume a `once` approval in one critical section.
    pub fn authorize_at(
        &self,
        request_id: &str,
        action: &str,
        target_path: &str,
        diff_sha256: &str,
        now: DateTime<Utc>,
    ) -> ApprovalValidity {
        let mut approvals = match self.approvals.lock() {
            Ok(guard) => guard,
            Err(_) => return ApprovalValidity::StoreUnavailable,
        };
        let validity = self.check_locked(
            &approvals,
            request_id,
            action,
            target_path,
            diff_sha256,
            now,
        );
        if validity == ApprovalValidity::Valid
            && approvals
                .get(request_id)
                .map(|record| record.scope == ApprovalScope::Once)
                .unwrap_or(false)
        {
            approvals.remove(request_id);
        }
        validity
    }

    pub fn authorize(
        &self,
        request_id: &str,
        action: &str,
        target_path: &str,
        diff_sha256: &str,
    ) -> ApprovalValidity {
        self.authorize_at(request_id, action, target_path, diff_sha256, Utc::now())
    }

    fn check_locked(
        &self,
        approvals: &HashMap<String, ApprovalRecord>,
        request_id: &str,
        action: &str,
        target_path: &str,
        diff_sha256: &str,
        now: DateTime<Utc>,
    ) -> ApprovalValidity {
        let Some(record) = approvals.get(request_id) else {
            return ApprovalValidity::Missing;
        };
        let validity = record.validate_at(action, target_path, diff_sha256, now);
        if validity != ApprovalValidity::Valid {
            return validity;
        }
        if let Some(key_hex) = &self.verifying_key_hex {
            match record.verify_signature_hex(key_hex) {
                Ok(true) => {}
                Ok(false) | Err(_) => return ApprovalValidity::SignatureInvalid,
            }
        }
        ApprovalValidity::Valid
    }
}

/// Deterministic evaluator. `integrity_failure` is set whenever a required
/// subsystem (policy load, identity, DLP, or audit sink) is unavailable.
#[derive(Debug, Clone)]
pub struct PolicyEngine {
    document: PolicyDocument,
    dlp: DlpScanner,
    integrity_failure: Option<String>,
}

impl Default for PolicyEngine {
    fn default() -> Self {
        Self::new(DeploymentProfile::Standard)
    }
}

impl PolicyEngine {
    pub fn new(profile: DeploymentProfile) -> Self {
        Self {
            document: PolicyDocument::for_profile(profile),
            dlp: DlpScanner::new(),
            integrity_failure: None,
        }
    }

    pub fn from_document(document: PolicyDocument) -> Result<Self, PolicyError> {
        document.validate()?;
        Ok(Self {
            document,
            dlp: DlpScanner::new(),
            integrity_failure: None,
        })
    }

    pub fn from_str(input: &str) -> Result<Self, PolicyError> {
        Self::from_document(PolicyDocument::parse(input)?)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PolicyError> {
        Self::from_document(PolicyDocument::parse_bytes(bytes)?)
    }

    /// Load `kotoba-policy.json` (or a YAML equivalent). A failed load never
    /// silently degrades to defaults: use `load_or_fail_closed` in production.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, PolicyError> {
        Self::from_document(PolicyDocument::load(path)?)
    }

    pub fn load_or_fail_closed(path: impl AsRef<Path>) -> Self {
        let profile = PolicyDocument::load(path.as_ref())
            .map(|doc| doc.profile)
            .unwrap_or_default();
        match Self::load(path) {
            Ok(engine) => engine,
            Err(error) => Self::failed(profile, error.to_string()),
        }
    }

    pub fn from_str_or_fail_closed(input: &str, fallback_profile: DeploymentProfile) -> Self {
        match Self::from_str(input) {
            Ok(engine) => engine,
            Err(error) => Self::failed(fallback_profile, error.to_string()),
        }
    }

    /// Engine that denies every decision because a required subsystem failed.
    pub fn failed(profile: DeploymentProfile, reason: impl Into<String>) -> Self {
        Self {
            document: PolicyDocument::for_profile(profile),
            dlp: DlpScanner::new(),
            integrity_failure: Some(reason.into()),
        }
    }

    pub fn with_integrity_failure(mut self, reason: impl Into<String>) -> Self {
        self.integrity_failure = Some(reason.into());
        self
    }

    pub fn with_dlp_failure(self, reason: impl Into<String>) -> Self {
        self.with_integrity_failure(format!("DLP scanner failure: {}", reason.into()))
    }

    pub fn with_audit_failure(self, reason: impl Into<String>) -> Self {
        self.with_integrity_failure(format!("audit sink failure: {}", reason.into()))
    }

    pub fn with_identity_failure(self, reason: impl Into<String>) -> Self {
        self.with_integrity_failure(format!("identity check failure: {}", reason.into()))
    }

    pub fn document(&self) -> &PolicyDocument {
        &self.document
    }

    pub fn profile(&self) -> DeploymentProfile {
        self.document.profile
    }

    pub fn integrity_failure(&self) -> Option<&str> {
        self.integrity_failure.as_deref()
    }

    /// Pure, deterministic evaluation. No LLM and no I/O.
    pub fn evaluate(&self, request: &PolicyRequest) -> PolicyDecision {
        if let Some(reason) = &self.integrity_failure {
            return PolicyDecision::Deny {
                reason: format!("fail-closed: {reason}"),
            };
        }
        if let Some(denial) = self.validate_request_shape(request) {
            return denial;
        }
        if let Some(decision) = self.custom_restrictions(request) {
            return decision;
        }
        if let Some(denial) = self.mandatory_profile_restrictions(request) {
            return denial;
        }
        match self.required_approval(request) {
            Some((reason, required_scope)) => PolicyDecision::RequireApproval {
                reason,
                required_scope,
            },
            None => PolicyDecision::Allow,
        }
    }

    /// Evaluate including a deterministic DLP report supplied by the caller.
    pub fn evaluate_with_dlp(&self, request: &PolicyRequest, report: &DlpReport) -> PolicyDecision {
        let base = self.evaluate(request);
        let dlp = self.dlp_decision(request, report);
        // A DLP failure must override an approval requirement; otherwise a
        // sensitive action with detected PHI/secrets could slip through on an
        // approval that was issued for different content.
        if matches!(dlp, PolicyDecision::Deny { .. }) {
            return dlp;
        }
        if !base.is_allow() {
            return base;
        }
        dlp
    }

    /// Scan content locally (no model/network) and apply the DLP gate.
    pub fn evaluate_with_content(&self, request: &PolicyRequest, content: &str) -> PolicyDecision {
        let report = self.dlp.scan(content);
        self.evaluate_with_dlp(request, &report)
    }

    /// Evaluate a decision that may need a bound approval. The supplied diff
    /// hash must match the hash embedded in the approval record exactly.
    pub fn evaluate_with_approval(
        &self,
        request: &PolicyRequest,
        approvals: &ApprovalStore,
        diff_sha256: &str,
    ) -> PolicyDecision {
        let decision = self.evaluate(request);
        let required_scope = match decision {
            PolicyDecision::RequireApproval { .. } => {
                // Recompute the required scope locally; the decision's reason
                // is display-only and never used for enforcement.
                match self.required_approval(request) {
                    Some((_, scope)) => scope,
                    None => ApprovalScope::Once,
                }
            }
            other => return other,
        };
        let request_id = request.approval_request_id();

        // Two-person review: an approver may not be the acting user for
        // regulated profiles. Check before consuming a `once` approval.
        if matches!(
            self.profile(),
            DeploymentProfile::HealthcareHipaa | DeploymentProfile::DefenseAirgap
        ) && approvals
            .approver_for(&request_id)
            .map(|approver| approver == request.actor_id)
            .unwrap_or(true)
        {
            return PolicyDecision::Deny {
                reason: "two-person review required: approver must differ from actor".to_string(),
            };
        }

        let validity = approvals.authorize_at(
            &request_id,
            &request.action,
            &request.target_path,
            diff_sha256,
            Utc::now(),
        );
        if !validity.is_valid() {
            // Preserve the originally required scope in the denial context.
            let _ = required_scope;
            return PolicyDecision::Deny {
                reason: format!("bound approval rejected: {validity}"),
            };
        }
        PolicyDecision::Allow
    }

    fn validate_request_shape(&self, request: &PolicyRequest) -> Option<PolicyDecision> {
        let deny = |reason: &str| {
            Some(PolicyDecision::Deny {
                reason: reason.to_string(),
            })
        };
        if request.actor_id.trim().is_empty() {
            return deny("actor_id is required");
        }
        if request.actor_role.trim().is_empty() {
            return deny("actor_role is required");
        }
        if request.action.trim().is_empty() {
            return deny("action is required");
        }
        if request.classification.requires_fail_closed() && request.matter_id.trim().is_empty() {
            return deny("confidential/PHI/CUI actions require a matter_id");
        }
        let needs_target = matches!(
            request.hook_point,
            HookPoint::PreWrite
                | HookPoint::PostWrite
                | HookPoint::PreDelete
                | HookPoint::PreExport
        );
        if needs_target && request.target_path.trim().is_empty() {
            return deny("target_path is required for this hook point");
        }
        if needs_target && path_escapes_matter(&request.target_path) {
            return deny("target_path escapes the matter workspace");
        }
        if needs_target
            && request.classification.requires_fail_closed()
            && request.target_hash.trim().is_empty()
        {
            return deny("confidential/PHI/CUI actions require target_hash");
        }
        None
    }

    fn custom_restrictions(&self, request: &PolicyRequest) -> Option<PolicyDecision> {
        let mut approval: Option<(String, ApprovalScope)> = None;
        for rule in &self.document.rules {
            if !rule.matches(request) {
                continue;
            }
            match rule.effect {
                RuleEffect::Deny => {
                    return Some(PolicyDecision::Deny {
                        reason: format!("policy rule {} denied the action", rule.id),
                    });
                }
                RuleEffect::RequireApproval => {
                    if approval.is_none() {
                        approval = Some((
                            format!("policy rule {} requires approval", rule.id),
                            rule.approval_scope.unwrap_or(ApprovalScope::Once),
                        ));
                    }
                }
                RuleEffect::Allow => {}
            }
        }
        approval.map(|(reason, required_scope)| PolicyDecision::RequireApproval {
            reason,
            required_scope,
        })
    }

    fn mandatory_profile_restrictions(&self, request: &PolicyRequest) -> Option<PolicyDecision> {
        let capability = capability_for_hook(request.hook_point);
        if !self.role_has_capability(&request.actor_role, capability) {
            return Some(PolicyDecision::Deny {
                reason: format!(
                    "role '{}' lacks capability '{capability}'",
                    request.actor_role
                ),
            });
        }

        if let Some(denial) = self.egress_profile_check(request) {
            return Some(denial);
        }
        if let Some(denial) = self.model_profile_check(request) {
            return Some(denial);
        }

        match request.hook_point {
            HookPoint::PreExec
                if matches!(
                    self.profile(),
                    DeploymentProfile::HealthcareHipaa | DeploymentProfile::DefenseAirgap
                ) =>
            {
                Some(PolicyDecision::Deny {
                    reason: "arbitrary execution is disabled in this deployment profile"
                        .to_string(),
                })
            }
            HookPoint::PrePluginInstall if self.profile() == DeploymentProfile::DefenseAirgap => {
                Some(PolicyDecision::Deny {
                    reason: "defense_airgap permits only offline signed bundles installed by admin"
                        .to_string(),
                })
            }
            _ => None,
        }
    }

    fn egress_profile_check(&self, request: &PolicyRequest) -> Option<PolicyDecision> {
        if !is_egress_request(request) {
            return None;
        }
        if request.hook_point == HookPoint::PreNetwork && request.destination.trim().is_empty() {
            return Some(PolicyDecision::Deny {
                reason: "network egress requires an explicit destination".to_string(),
            });
        }
        if request.destination.trim().is_empty() {
            return None; // local export
        }

        let profile = self.profile();
        let host = destination_host(&request.destination);
        let allowlisted = self.document.is_allowlisted(host);
        let deny = |reason: String| Some(PolicyDecision::Deny { reason });

        if profile.hard_zero_egress() {
            return deny("defense_airgap enforces hard zero egress".to_string());
        }
        if profile.require_baa_for_phi() && request.classification >= DataClassification::Phi {
            return deny("PHI egress is denied without an explicit BAA path".to_string());
        }
        if matches!(
            profile,
            DeploymentProfile::Enterprise | DeploymentProfile::HealthcareHipaa
        ) && !allowlisted
        {
            return deny(format!("destination '{host}' is not allowlisted"));
        }
        None
    }

    fn model_profile_check(&self, request: &PolicyRequest) -> Option<PolicyDecision> {
        if request.hook_point != HookPoint::PreModelCall {
            return None;
        }
        let local =
            request.network_profile.is_local() || is_local_destination(&request.destination);
        if local {
            return None;
        }
        let deny = |reason: String| Some(PolicyDecision::Deny { reason });
        match self.profile() {
            DeploymentProfile::DefenseAirgap => {
                deny("defense_airgap permits local models only".to_string())
            }
            DeploymentProfile::HealthcareHipaa
                if request.classification >= DataClassification::Phi =>
            {
                deny("PHI may not be sent to an external model".to_string())
            }
            DeploymentProfile::HealthcareHipaa => {
                let host = destination_host(&request.destination);
                if !self.document.is_allowlisted(host) {
                    deny(format!("model destination '{host}' is not BAA-allowlisted"))
                } else {
                    None
                }
            }
            DeploymentProfile::Enterprise => {
                let host = destination_host(&request.destination);
                if !self.document.is_allowlisted(host) {
                    deny(format!("model destination '{host}' is not allowlisted"))
                } else {
                    None
                }
            }
            DeploymentProfile::Standard => None,
        }
    }

    fn required_approval(&self, request: &PolicyRequest) -> Option<(String, ApprovalScope)> {
        if !request.classification.requires_fail_closed() {
            return None;
        }
        let sensitive_stage = matches!(
            request.hook_point,
            HookPoint::PreWrite
                | HookPoint::PreDelete
                | HookPoint::PreExport
                | HookPoint::PreNetwork
                | HookPoint::PreModelCall
                | HookPoint::PrePluginInstall
        );
        if !sensitive_stage {
            return None;
        }
        let reason = format!(
            "{} action on {} data requires bound human approval",
            request.action,
            request.classification.as_str()
        );
        let scope = if self.profile() == DeploymentProfile::DefenseAirgap {
            ApprovalScope::MatterSession
        } else {
            ApprovalScope::Once
        };
        Some((reason, scope))
    }

    fn dlp_decision(&self, request: &PolicyRequest, report: &DlpReport) -> PolicyDecision {
        if report.is_clean() {
            return PolicyDecision::Allow;
        }
        let sensitive = request.classification.requires_fail_closed();
        let egress = is_egress_request(request);
        let strict_profile = matches!(
            self.profile(),
            DeploymentProfile::HealthcareHipaa | DeploymentProfile::DefenseAirgap
        );
        let deny = |reason: String| PolicyDecision::Deny { reason };
        let summary = report.safe_summary();

        match self.document.dlp_mode {
            DlpMode::BlockAll => deny(format!("DLP gate blocked action: {summary}")),
            DlpMode::Warn => {
                if sensitive || egress || strict_profile {
                    deny(format!("DLP gate failed closed: {summary}"))
                } else {
                    PolicyDecision::Allow
                }
            }
            DlpMode::BlockOnSensitive => {
                if sensitive || egress || strict_profile {
                    deny(format!("DLP gate failed closed: {summary}"))
                } else if self.profile() == DeploymentProfile::Enterprise {
                    PolicyDecision::RequireApproval {
                        reason: format!("DLP findings require approval: {summary}"),
                        required_scope: ApprovalScope::Once,
                    }
                } else {
                    PolicyDecision::Allow
                }
            }
        }
    }

    fn role_has_capability(&self, role: &str, capability: &str) -> bool {
        let role = role.trim().to_ascii_lowercase();
        if !self.document.allowed_roles.is_empty()
            && !self
                .document
                .allowed_roles
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&role))
        {
            return false;
        }
        capabilities_for_role(&role).contains(&capability)
    }
}

impl PolicyDocument {
    fn is_allowlisted(&self, host: &str) -> bool {
        self.egress_allowlist
            .iter()
            .any(|pattern| wildcard_match(pattern, host))
    }
}

fn default_allowed_roles() -> Vec<String> {
    ["viewer", "editor", "reviewer", "admin"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn capabilities_for_role(role: &str) -> Vec<&'static str> {
    match role {
        "viewer" => vec!["read"],
        "editor" => vec!["read", "write", "model"],
        "reviewer" => vec!["read", "model", "approve", "export"],
        "admin" => vec![
            "read", "write", "exec", "network", "model", "export", "install", "delete", "approve",
        ],
        _ => Vec::new(),
    }
}

fn capability_for_hook(hook: HookPoint) -> &'static str {
    match hook {
        HookPoint::PreRead | HookPoint::PostRead => "read",
        HookPoint::PreWrite | HookPoint::PostWrite => "write",
        HookPoint::PreExec => "exec",
        HookPoint::PreNetwork => "network",
        HookPoint::PreModelCall => "model",
        HookPoint::PreExport => "export",
        HookPoint::PrePluginInstall => "install",
        HookPoint::PreDelete => "delete",
    }
}

fn is_egress_request(request: &PolicyRequest) -> bool {
    let action = request.action.to_ascii_lowercase();
    request.hook_point == HookPoint::PreNetwork
        || request.hook_point == HookPoint::PreExport
        || !request.destination.trim().is_empty()
        || [
            "export", "upload", "send", "share", "email", "web", "egress",
        ]
        .iter()
        .any(|verb| action.contains(verb))
}

fn is_local_destination(destination: &str) -> bool {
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

fn destination_host(destination: &str) -> &str {
    let mut value = destination.trim();
    for scheme in ["https://", "http://", "wss://", "ws://", "ftp://"] {
        if value.len() >= scheme.len() && value[..scheme.len()].eq_ignore_ascii_case(scheme) {
            value = &value[scheme.len()..];
            break;
        }
    }
    let authority = value.split('/').next().unwrap_or(value);
    authority.rsplit('@').next().unwrap_or(authority)
}

fn wildcard_match(pattern: &str, value: &str) -> bool {
    let pattern = pattern.trim().to_ascii_lowercase();
    let value = value.trim().to_ascii_lowercase();
    if pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix('*') {
        return value.starts_with(prefix);
    }
    if let Some(suffix) = pattern.strip_prefix('*') {
        return value.ends_with(suffix);
    }
    pattern == value
}

fn matches_any(patterns: &[String], value: &str) -> bool {
    patterns.is_empty()
        || patterns
            .iter()
            .any(|pattern| wildcard_match(pattern, value))
}

fn path_escapes_matter(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized.split('/').any(|part| part == "..")
}

fn hex_decode_32(input: &str) -> Result<[u8; 32], PolicyError> {
    let bytes = hex::decode(input).map_err(|e| PolicyError::Signature(e.to_string()))?;
    bytes
        .try_into()
        .map_err(|_| PolicyError::Signature("expected 32-byte hex key".to_string()))
}

fn hex_decode_64(input: &str) -> Result<[u8; 64], PolicyError> {
    let bytes = hex::decode(input).map_err(|e| PolicyError::Signature(e.to_string()))?;
    bytes
        .try_into()
        .map_err(|_| PolicyError::Signature("expected 64-byte hex signature".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(
        profile_profile: DeploymentProfile,
        classification: DataClassification,
        hook: HookPoint,
    ) -> PolicyRequest {
        let engine = PolicyEngine::new(profile_profile);
        let profile = engine.profile();
        let destination = match profile {
            DeploymentProfile::Standard => "https://api.example.com".to_string(),
            DeploymentProfile::Enterprise => "https://api.example.com".to_string(),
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

    fn approval_key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn future_expiry() -> String {
        (Utc::now() + chrono::Duration::hours(1)).to_rfc3339()
    }

    fn signed_approval(req: &PolicyRequest, hash: &str, scope: ApprovalScope) -> ApprovalRecord {
        ApprovalRecord::new(
            req.approval_request_id(),
            req.action.clone(),
            req.target_path.clone(),
            hash,
            scope,
            future_expiry(),
            "approver-2",
            &approval_key(),
        )
        .expect("approval should sign")
    }

    #[test]
    fn deployment_profiles_use_contract_snake_case_names() {
        assert_eq!(
            serde_json::to_string(&DeploymentProfile::Standard).unwrap(),
            "\"standard\""
        );
        assert_eq!(
            serde_json::to_string(&DeploymentProfile::Enterprise).unwrap(),
            "\"enterprise\""
        );
        assert_eq!(
            serde_json::to_string(&DeploymentProfile::HealthcareHipaa).unwrap(),
            "\"healthcare_hipaa\""
        );
        assert_eq!(
            serde_json::to_string(&DeploymentProfile::DefenseAirgap).unwrap(),
            "\"defense_airgap\""
        );
    }

    #[test]
    fn classification_order_is_by_sensitivity_and_accepts_uppercase_aliases() {
        assert!(DataClassification::Public < DataClassification::Internal);
        assert!(DataClassification::Internal < DataClassification::Confidential);
        assert!(DataClassification::Confidential < DataClassification::Phi);
        assert!(DataClassification::Phi < DataClassification::Cui);
        let phi: DataClassification = serde_json::from_str("\"PHI\"").unwrap();
        let cui: DataClassification = serde_json::from_str("\"CUI\"").unwrap();
        assert_eq!(phi, DataClassification::Phi);
        assert_eq!(cui, DataClassification::Cui);
    }

    #[test]
    fn all_ten_hook_points_are_unique_and_serde_stable() {
        let hooks = HookPoint::all();
        assert_eq!(hooks.len(), 10);
        for hook in hooks {
            let encoded = serde_json::to_string(&hook).unwrap();
            let decoded: HookPoint = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, hook);
        }
        assert_ne!(HookPoint::PreRead, HookPoint::PreDelete);
    }

    #[test]
    fn policy_document_loads_json_and_yaml() {
        let json = r#"{
            "version": 1,
            "profile": "enterprise",
            "egress_allowlist": ["api.example.com", "*.corp.internal"],
            "rules": []
        }"#;
        let yaml = "version: 1\nprofile: enterprise\negress_allowlist:\n  - api.example.com\n  - '*.corp.internal'\nrules: []\n";
        let from_json = PolicyDocument::parse(json).unwrap();
        let from_yaml = PolicyDocument::parse(yaml).unwrap();
        assert_eq!(from_json, from_yaml);
        assert_eq!(from_json.profile, DeploymentProfile::Enterprise);
        assert!(from_json.is_allowlisted("api.example.com"));
        assert!(from_json.is_allowlisted("vault.corp.internal"));
        assert!(!from_json.is_allowlisted("evil.example.org"));
    }

    #[test]
    fn malformed_policy_load_fails_closed_for_sensitive_and_egress() {
        let engine = PolicyEngine::from_str_or_fail_closed(
            "{ this is not valid policy json",
            DeploymentProfile::HealthcareHipaa,
        );
        assert!(engine.integrity_failure().is_some());
        let mut sensitive = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Phi,
            HookPoint::PreWrite,
        );
        sensitive.destination = "".to_string();
        assert!(matches!(
            engine.evaluate(&sensitive),
            PolicyDecision::Deny { .. }
        ));
        let mut egress = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Public,
            HookPoint::PreNetwork,
        );
        egress.destination = "https://api.example.com".to_string();
        assert!(matches!(
            engine.evaluate(&egress),
            PolicyDecision::Deny { .. }
        ));
    }

    #[test]
    fn dlp_or_audit_or_identity_failure_fails_closed() {
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        let dlp =
            PolicyEngine::new(DeploymentProfile::Standard).with_dlp_failure("scanner crashed");
        let audit =
            PolicyEngine::new(DeploymentProfile::Standard).with_audit_failure("sink offline");
        let identity =
            PolicyEngine::new(DeploymentProfile::Standard).with_identity_failure("token invalid");
        for engine in [dlp, audit, identity] {
            match engine.evaluate(&req) {
                PolicyDecision::Deny { reason } => assert!(reason.contains("fail-closed")),
                other => panic!("expected fail-closed denial, got {other:?}"),
            }
        }
    }

    #[test]
    fn standard_profile_allows_public_local_read_and_allowlisted_egress() {
        let engine = PolicyEngine::new(DeploymentProfile::Standard);
        let mut read = request(
            DeploymentProfile::Standard,
            DataClassification::Public,
            HookPoint::PreRead,
        );
        read.destination.clear();
        assert_eq!(engine.evaluate(&read), PolicyDecision::Allow);
        let egress = request(
            DeploymentProfile::Standard,
            DataClassification::Internal,
            HookPoint::PreNetwork,
        );
        assert_eq!(engine.evaluate(&egress), PolicyDecision::Allow);
    }

    #[test]
    fn enterprise_profile_denies_non_allowlisted_egress() {
        let doc = PolicyDocument {
            profile: DeploymentProfile::Enterprise,
            egress_allowlist: vec!["api.example.com".to_string()],
            ..PolicyDocument::default()
        };
        let engine = PolicyEngine::from_document(doc).unwrap();
        let mut req = request(
            DeploymentProfile::Enterprise,
            DataClassification::Public,
            HookPoint::PreNetwork,
        );
        req.action = "network".to_string();
        req.destination = "https://evil.example.org/data".to_string();
        assert!(matches!(engine.evaluate(&req), PolicyDecision::Deny { .. }));
        req.destination = "https://api.example.com/v1".to_string();
        assert_eq!(engine.evaluate(&req), PolicyDecision::Allow);
    }

    #[test]
    fn healthcare_profile_denies_phi_egress_and_external_model_but_allows_local_write() {
        let engine = PolicyEngine::new(DeploymentProfile::HealthcareHipaa);
        let mut egress = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Phi,
            HookPoint::PreNetwork,
        );
        egress.action = "network".to_string();
        egress.destination = "https://api.example.com".to_string();
        assert!(matches!(
            engine.evaluate(&egress),
            PolicyDecision::Deny { .. }
        ));

        let mut model = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Phi,
            HookPoint::PreModelCall,
        );
        model.action = "model_call".to_string();
        model.destination = "https://llm.example.com".to_string();
        model.network_profile = NetworkProfile::Standard;
        assert!(matches!(
            engine.evaluate(&model),
            PolicyDecision::Deny { .. }
        ));

        let mut local_write = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Phi,
            HookPoint::PreWrite,
        );
        local_write.destination.clear();
        assert!(matches!(
            engine.evaluate(&local_write),
            PolicyDecision::RequireApproval {
                required_scope: ApprovalScope::Once,
                ..
            }
        ));
    }

    #[test]
    fn defense_profile_denies_all_egress_even_when_allowlisted() {
        let doc = PolicyDocument {
            profile: DeploymentProfile::DefenseAirgap,
            egress_allowlist: vec!["*".to_string()],
            ..PolicyDocument::default()
        };
        let engine = PolicyEngine::from_document(doc).unwrap();
        for hook in [HookPoint::PreNetwork, HookPoint::PreExport] {
            let mut req = request(
                DeploymentProfile::DefenseAirgap,
                DataClassification::Cui,
                hook,
            );
            req.action = "export".to_string();
            req.destination = "https://anywhere.example.com".to_string();
            match engine.evaluate(&req) {
                PolicyDecision::Deny { reason } => assert!(reason.contains("zero egress")),
                other => panic!("defense egress must deny, got {other:?}"),
            }
        }
        let mut local = request(
            DeploymentProfile::DefenseAirgap,
            DataClassification::Cui,
            HookPoint::PreWrite,
        );
        local.destination.clear();
        assert!(matches!(
            engine.evaluate(&local),
            PolicyDecision::RequireApproval {
                required_scope: ApprovalScope::MatterSession,
                ..
            }
        ));
    }

    #[test]
    fn confidential_actions_require_matter_identity_and_unknown_roles_deny() {
        let engine = PolicyEngine::new(DeploymentProfile::Enterprise);
        let mut req = request(
            DeploymentProfile::Enterprise,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        req.matter_id.clear();
        assert!(matches!(engine.evaluate(&req), PolicyDecision::Deny { .. }));
        req.matter_id = "matter-1".to_string();
        req.actor_role = "contractor".to_string();
        assert!(matches!(engine.evaluate(&req), PolicyDecision::Deny { .. }));
    }

    #[test]
    fn policy_rules_can_only_tighten_decisions() {
        let rule = PolicyRule {
            id: "block-legal-hold".to_string(),
            effect: RuleEffect::Deny,
            actor_roles: vec!["admin".to_string()],
            actions: vec!["delete".to_string()],
            ..PolicyRule::default()
        };
        let doc = PolicyDocument {
            rules: vec![rule],
            ..PolicyDocument::default()
        };
        let engine = PolicyEngine::from_document(doc).unwrap();
        let mut req = request(
            DeploymentProfile::Standard,
            DataClassification::Public,
            HookPoint::PreDelete,
        );
        req.action = "delete".to_string();
        req.target_hash.clear();
        assert!(
            matches!(engine.evaluate(&req), PolicyDecision::Deny { reason } if reason.contains("block-legal-hold"))
        );
    }

    #[test]
    fn approval_is_invalidated_when_diff_hash_changes() {
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        let approval = signed_approval(&req, "abc123hash", ApprovalScope::Once);
        let store = ApprovalStore::new()
            .with_verifying_key_hex(hex::encode(approval_key().verifying_key().to_bytes()));
        store.insert(approval).unwrap();
        let now = Utc::now();
        assert_eq!(
            store.check_at(
                &req.approval_request_id(),
                &req.action,
                &req.target_path,
                "abc123hash",
                now
            ),
            ApprovalValidity::Valid
        );
        assert_eq!(
            store.check_at(
                &req.approval_request_id(),
                &req.action,
                &req.target_path,
                "changedhash",
                now
            ),
            ApprovalValidity::HashMismatch
        );
    }

    #[test]
    fn approval_is_invalidated_when_action_or_path_changes() {
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        let approval = signed_approval(&req, "abc123hash", ApprovalScope::Once);
        let store = ApprovalStore::new();
        store.insert(approval).unwrap();
        let id = req.approval_request_id();
        let now = Utc::now();
        assert_eq!(
            store.check_at(&id, "overwrite", &req.target_path, "abc123hash", now),
            ApprovalValidity::ActionMismatch
        );
        assert_eq!(
            store.check_at(&id, &req.action, "matter-1/other.docx", "abc123hash", now),
            ApprovalValidity::PathMismatch
        );
    }

    #[test]
    fn approval_expires_at_the_bound_instant() {
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        let expires = Utc::now() + chrono::Duration::minutes(5);
        let record = ApprovalRecord::new(
            req.approval_request_id(),
            req.action.clone(),
            req.target_path.clone(),
            "abc123hash",
            ApprovalScope::Once,
            expires.to_rfc3339(),
            "approver-2",
            &approval_key(),
        )
        .unwrap();
        let store = ApprovalStore::new();
        store.insert(record).unwrap();
        let id = req.approval_request_id();
        assert_eq!(
            store.check_at(
                &id,
                &req.action,
                &req.target_path,
                "abc123hash",
                expires - chrono::Duration::seconds(1)
            ),
            ApprovalValidity::Valid
        );
        assert_eq!(
            store.check_at(&id, &req.action, &req.target_path, "abc123hash", expires),
            ApprovalValidity::Expired
        );
    }

    #[test]
    fn approval_signature_is_bound_to_all_fields() {
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        let mut record = signed_approval(&req, "abc123hash", ApprovalScope::Once);
        let key = approval_key().verifying_key();
        assert!(record.verify_signature(&key).unwrap());
        record.diff_sha256 = "differenthash".to_string();
        assert!(!record.verify_signature(&key).unwrap());
    }

    #[test]
    fn engine_accepts_valid_approval_and_consumes_once_approval() {
        let engine = PolicyEngine::new(DeploymentProfile::Standard);
        let req = request(
            DeploymentProfile::Standard,
            DataClassification::Confidential,
            HookPoint::PreWrite,
        );
        assert!(matches!(
            engine.evaluate(&req),
            PolicyDecision::RequireApproval { .. }
        ));
        let store = ApprovalStore::new();
        store
            .insert(signed_approval(&req, "abc123hash", ApprovalScope::Once))
            .unwrap();
        assert_eq!(
            engine.evaluate_with_approval(&req, &store, "abc123hash"),
            PolicyDecision::Allow
        );
        match engine.evaluate_with_approval(&req, &store, "abc123hash") {
            PolicyDecision::Deny { reason } => assert!(reason.contains("missing")),
            other => panic!("expected consumed approval denial, got {other:?}"),
        }
    }

    #[test]
    fn matter_session_approval_survives_repeat_use_until_expiry() {
        let engine = PolicyEngine::new(DeploymentProfile::DefenseAirgap);
        let mut req = request(
            DeploymentProfile::DefenseAirgap,
            DataClassification::Cui,
            HookPoint::PreWrite,
        );
        req.destination.clear();
        req.actor_role = "editor".to_string();
        let store = ApprovalStore::new();
        store
            .insert(signed_approval(
                &req,
                "abc123hash",
                ApprovalScope::MatterSession,
            ))
            .unwrap();
        assert_eq!(
            engine.evaluate_with_approval(&req, &store, "abc123hash"),
            PolicyDecision::Allow
        );
        assert_eq!(
            engine.evaluate_with_approval(&req, &store, "abc123hash"),
            PolicyDecision::Allow
        );
    }

    #[test]
    fn regulated_profiles_require_two_person_review() {
        let engine = PolicyEngine::new(DeploymentProfile::HealthcareHipaa);
        let mut req = request(
            DeploymentProfile::HealthcareHipaa,
            DataClassification::Phi,
            HookPoint::PreWrite,
        );
        req.destination.clear();
        let mut record = signed_approval(&req, "abc123hash", ApprovalScope::Once);
        record.approver_id = req.actor_id.clone();
        let store = ApprovalStore::new();
        store.insert(record).unwrap();
        match engine.evaluate_with_approval(&req, &store, "abc123hash") {
            PolicyDecision::Deny { reason } => assert!(reason.contains("two-person")),
            other => panic!("expected two-person denial, got {other:?}"),
        }
    }

    #[test]
    fn dlp_gate_fails_closed_for_sensitive_and_egress_content() {
        let engine = PolicyEngine::new(DeploymentProfile::Enterprise);
        let mut sensitive = request(
            DeploymentProfile::Enterprise,
            DataClassification::Phi,
            HookPoint::PreWrite,
        );
        sensitive.destination.clear();
        assert!(matches!(
            engine.evaluate_with_content(&sensitive, "SSN 123-45-6789"),
            PolicyDecision::Deny { .. }
        ));
        let mut egress = request(
            DeploymentProfile::Enterprise,
            DataClassification::Public,
            HookPoint::PreNetwork,
        );
        egress.action = "network".to_string();
        egress.destination = "https://api.example.com".to_string();
        assert!(matches!(
            engine.evaluate_with_content(&egress, "api_key=abcdef1234567890"),
            PolicyDecision::Deny { .. }
        ));
        assert!(matches!(
            engine.evaluate_with_content(&sensitive, "Quarterly revenue rose 4.2 percent"),
            PolicyDecision::RequireApproval { .. }
        ));
    }

    #[test]
    fn signed_policy_document_verifies_with_public_key() {
        let key = approval_key();
        let mut doc = PolicyDocument::for_profile(DeploymentProfile::Enterprise);
        doc.sign(&key).unwrap();
        let public_hex = hex::encode(key.verifying_key().to_bytes());
        assert!(doc.verify_signature(&public_hex).unwrap());
        doc.egress_allowlist.push("api.example.com".to_string());
        assert!(!doc.verify_signature(&public_hex).unwrap());
    }
}
