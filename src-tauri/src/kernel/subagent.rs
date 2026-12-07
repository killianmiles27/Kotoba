//! Ephemeral, least-privilege subagents.
//!
//! Hard rules enforced here: depth is at most one (a subagent can never spawn
//! another subagent), every invocation has step/time/token ceilings, each
//! subagent gets its own canonicalized scratch directory, and every output is
//! tagged `UntrustedSubagentOutput` until the kernel's verifiers accept it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::kernel::{
    canonical_json_sha256, is_sha256_hex, now_utc, sha256_hex, KernelError, OutputTrust,
    UntrustedSubagentOutput,
};

/// Mandatory fan-out ceiling. A subagent is depth 1 and has no spawn ability.
pub const MAX_SUBAGENT_DEPTH: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentTag {
    IndependentReviewer,
    ScopedResearch,
    SingleArtifactDraft,
}

impl SubagentTag {
    pub fn as_str(self) -> &'static str {
        match self {
            SubagentTag::IndependentReviewer => "independent_reviewer",
            SubagentTag::ScopedResearch => "scoped_research",
            SubagentTag::SingleArtifactDraft => "single_artifact_draft",
        }
    }
}

/// Finite capability set. There is deliberately no spawn, network, or
/// unrestricted-write capability: those cannot be represented or escalated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentCapability {
    ReadArtifact { artifact_sha256: String },
    ReadEvidenceLedger { matter_id: String },
    VerifyOnly,
    DraftSingleArtifact { artifact_id: String },
}

impl SubagentCapability {
    pub fn is_write(&self) -> bool {
        matches!(self, SubagentCapability::DraftSingleArtifact { .. })
    }

    pub fn validate(&self) -> Result<(), KernelError> {
        match self {
            SubagentCapability::ReadArtifact { artifact_sha256 } => {
                if is_sha256_hex(artifact_sha256) {
                    Ok(())
                } else {
                    Err(KernelError::InvalidSha256(artifact_sha256.clone()))
                }
            }
            SubagentCapability::ReadEvidenceLedger { matter_id } => {
                if matter_id.is_empty() {
                    Err(KernelError::CapabilityEscalationDenied(
                        "evidence ledger capability requires a matter_id".into(),
                    ))
                } else {
                    Ok(())
                }
            }
            SubagentCapability::VerifyOnly => Ok(()),
            SubagentCapability::DraftSingleArtifact { artifact_id } => {
                if artifact_id.is_empty() {
                    Err(KernelError::CapabilityEscalationDenied(
                        "single-artifact capability requires an artifact_id".into(),
                    ))
                } else {
                    Ok(())
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentSpec {
    pub subagent_id: String,
    pub parent_task_id: String,
    pub matter_id: String,
    pub brief: String,
    pub tag: SubagentTag,
    pub capabilities: Vec<SubagentCapability>,
    pub input_artifact_sha256: Vec<String>,
    pub max_steps: u32,
    pub max_tokens: u64,
    pub timeout_ms: u64,
    pub write_authority: bool,
    /// Declarations above `MAX_SUBAGENT_DEPTH` are rejected by the manager.
    pub max_depth: u32,
}

impl SubagentSpec {
    #[allow(clippy::too_many_arguments)]
    pub fn reviewer(
        subagent_id: impl Into<String>,
        parent_task_id: impl Into<String>,
        matter_id: impl Into<String>,
        brief: impl Into<String>,
        input_artifact_sha256: Vec<String>,
        max_steps: u32,
        max_tokens: u64,
        timeout_ms: u64,
    ) -> Self {
        let matter_id = matter_id.into();
        Self {
            subagent_id: subagent_id.into(),
            parent_task_id: parent_task_id.into(),
            matter_id: matter_id.clone(),
            brief: brief.into(),
            tag: SubagentTag::IndependentReviewer,
            capabilities: vec![
                SubagentCapability::ReadEvidenceLedger { matter_id },
                SubagentCapability::VerifyOnly,
            ],
            input_artifact_sha256,
            max_steps,
            max_tokens,
            timeout_ms,
            write_authority: false,
            max_depth: MAX_SUBAGENT_DEPTH,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn drafter(
        subagent_id: impl Into<String>,
        parent_task_id: impl Into<String>,
        matter_id: impl Into<String>,
        artifact_id: impl Into<String>,
        brief: impl Into<String>,
        input_artifact_sha256: Vec<String>,
        max_steps: u32,
        max_tokens: u64,
        timeout_ms: u64,
    ) -> Self {
        Self {
            subagent_id: subagent_id.into(),
            parent_task_id: parent_task_id.into(),
            matter_id: matter_id.into(),
            brief: brief.into(),
            tag: SubagentTag::SingleArtifactDraft,
            capabilities: vec![SubagentCapability::DraftSingleArtifact {
                artifact_id: artifact_id.into(),
            }],
            input_artifact_sha256,
            max_steps,
            max_tokens,
            timeout_ms,
            write_authority: true,
            max_depth: MAX_SUBAGENT_DEPTH,
        }
    }

    pub fn validate(&self) -> Result<(), KernelError> {
        if safe_component(&self.subagent_id).is_none()
            || self.parent_task_id.is_empty()
            || self.matter_id.is_empty()
            || self.brief.is_empty()
        {
            return Err(KernelError::InvalidPlan(
                "subagent_id, parent_task_id, matter_id and brief are required".into(),
            ));
        }
        if self.max_depth > MAX_SUBAGENT_DEPTH || self.max_depth == 0 {
            return Err(KernelError::RecursiveFanOutDenied {
                max_depth: MAX_SUBAGENT_DEPTH,
            });
        }
        if self.max_steps == 0 || self.max_tokens == 0 || self.timeout_ms == 0 {
            return Err(KernelError::InvalidPlan(
                "subagent step, token and time ceilings must be positive".into(),
            ));
        }
        if self.capabilities.is_empty() {
            return Err(KernelError::CapabilityEscalationDenied(
                "subagent needs at least one explicit capability".into(),
            ));
        }
        for capability in &self.capabilities {
            capability.validate()?;
        }
        for hash in &self.input_artifact_sha256 {
            if !is_sha256_hex(hash) {
                return Err(KernelError::InvalidSha256(hash.clone()));
            }
        }
        let writes: Vec<&SubagentCapability> = self
            .capabilities
            .iter()
            .filter(|capability| capability.is_write())
            .collect();
        if writes.len() > 1 {
            return Err(KernelError::CapabilityEscalationDenied(
                "subagent may draft at most one artifact".into(),
            ));
        }
        if self.write_authority != !writes.is_empty() {
            return Err(KernelError::CapabilityEscalationDenied(
                "write authority must match exactly one DraftSingleArtifact capability".into(),
            ));
        }
        if self.tag == SubagentTag::IndependentReviewer && self.write_authority {
            return Err(KernelError::CapabilityEscalationDenied(
                "independent reviewer has zero write authority".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentCapabilityToken {
    pub token_id: String,
    pub subagent_id: String,
    pub parent_task_id: String,
    pub matter_id: String,
    pub depth: u32,
    pub max_depth: u32,
    pub capabilities: Vec<SubagentCapability>,
    pub max_steps: u32,
    pub max_tokens: u64,
    pub deadline_ms: u64,
    pub issued_at_ms: u64,
    pub scratch_path: PathBuf,
    /// Always false. This token cannot authorize a child spawn.
    pub can_spawn_children: bool,
    pub write_authority: bool,
}

impl SubagentCapabilityToken {
    pub fn validate(&self) -> Result<(), KernelError> {
        if self.depth == 0
            || self.depth > MAX_SUBAGENT_DEPTH
            || self.max_depth != MAX_SUBAGENT_DEPTH
        {
            return Err(KernelError::RecursiveFanOutDenied {
                max_depth: MAX_SUBAGENT_DEPTH,
            });
        }
        if self.can_spawn_children {
            return Err(KernelError::RecursiveFanOutDenied {
                max_depth: MAX_SUBAGENT_DEPTH,
            });
        }
        if self.capabilities.is_empty()
            || self.token_id.is_empty()
            || self.scratch_path.as_os_str().is_empty()
            || self.deadline_ms <= self.issued_at_ms
        {
            return Err(KernelError::CapabilityEscalationDenied(
                "malformed capability token".into(),
            ));
        }
        for capability in &self.capabilities {
            capability.validate()?;
        }
        Ok(())
    }

    /// Always false; depth 1 is a hard ceiling, not a policy preference.
    pub fn can_spawn(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvocationStatus {
    Active,
    Completed,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentInvocation {
    pub subagent_id: String,
    pub parent_task_id: String,
    pub matter_id: String,
    pub token_id: String,
    pub tag: SubagentTag,
    pub started_at_ms: u64,
    pub deadline_ms: u64,
    pub max_steps: u32,
    pub max_tokens: u64,
    pub steps_used: u32,
    pub tokens_used: u64,
    pub status: InvocationStatus,
}

pub struct SubagentManager {
    scratch_root: PathBuf,
    max_concurrent: usize,
    tokens: BTreeMap<String, SubagentCapabilityToken>,
    invocations: BTreeMap<String, SubagentInvocation>,
    outputs: BTreeMap<String, UntrustedSubagentOutput>,
    idempotency: BTreeMap<String, (String, String)>,
    revoked: BTreeSet<String>,
}

impl SubagentManager {
    pub fn new(scratch_root: impl AsRef<Path>) -> Result<Self, KernelError> {
        std::fs::create_dir_all(scratch_root.as_ref())?;
        let root = std::fs::canonicalize(scratch_root.as_ref())?;
        Ok(Self {
            scratch_root: root,
            max_concurrent: 4,
            tokens: BTreeMap::new(),
            invocations: BTreeMap::new(),
            outputs: BTreeMap::new(),
            idempotency: BTreeMap::new(),
            revoked: BTreeSet::new(),
        })
    }

    pub fn with_max_concurrent(mut self, limit: usize) -> Self {
        self.max_concurrent = limit;
        self
    }

    pub fn scratch_root(&self) -> &Path {
        &self.scratch_root
    }

    pub fn active_count(&self) -> usize {
        self.invocations
            .values()
            .filter(|invocation| invocation.status == InvocationStatus::Active)
            .count()
    }

    pub fn token(&self, subagent_id: &str) -> Option<&SubagentCapabilityToken> {
        self.tokens.get(subagent_id)
    }

    pub fn invocation(&self, subagent_id: &str) -> Option<&SubagentInvocation> {
        self.invocations.get(subagent_id)
    }

    pub fn output(&self, subagent_id: &str) -> Option<&UntrustedSubagentOutput> {
        self.outputs.get(subagent_id)
    }

    /// Spawn a depth-1 subagent. Passing a parent token (from a subagent) is
    /// always denied: recursive fan-out is impossible by construction.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &mut self,
        spec: SubagentSpec,
        parent_token: Option<&SubagentCapabilityToken>,
        idempotency_key: &str,
        now_ms: u64,
    ) -> Result<SubagentCapabilityToken, KernelError> {
        spec.validate()?;
        let parent_id = parent_token.map(|token| token.subagent_id.as_str());
        let payload = (&spec, parent_id);
        if !self.check_idempotency(idempotency_key, "spawn", &payload)? {
            return self
                .tokens
                .get(&spec.subagent_id)
                .cloned()
                .ok_or_else(|| KernelError::UnknownSubagent(spec.subagent_id.clone()));
        }
        if let Some(parent) = parent_token {
            // Even a forged parent token with can_spawn_children = true is
            // rejected: the kernel ceiling is independent of token contents.
            if parent.depth >= MAX_SUBAGENT_DEPTH
                || !parent.can_spawn_children
                || parent.max_depth > MAX_SUBAGENT_DEPTH
            {
                return Err(KernelError::RecursiveFanOutDenied {
                    max_depth: MAX_SUBAGENT_DEPTH,
                });
            }
            if parent.matter_id != spec.matter_id || parent.parent_task_id != spec.parent_task_id {
                return Err(KernelError::CapabilityEscalationDenied(
                    "subagent lineage must stay within the same matter and task".into(),
                ));
            }
        }
        if self.revoked.contains(&spec.subagent_id) {
            return Err(KernelError::SubagentClosed(spec.subagent_id.clone()));
        }
        if self.tokens.contains_key(&spec.subagent_id) {
            return Err(KernelError::DuplicateId {
                kind: "subagent".into(),
                id: spec.subagent_id.clone(),
            });
        }
        if self.active_count() >= self.max_concurrent {
            return Err(KernelError::CapabilityEscalationDenied(
                "subagent concurrency ceiling reached".into(),
            ));
        }
        let scratch_path = self.isolated_scratch_path(&spec)?;
        let deadline_ms = now_ms
            .checked_add(spec.timeout_ms)
            .ok_or_else(|| KernelError::TimeBudgetExceeded {
                subagent_id: spec.subagent_id.clone(),
                deadline_ms: u64::MAX,
                now_ms,
            })?;
        let token_id = sha256_hex(
            format!(
                "{}|{}|{}",
                spec.parent_task_id, spec.matter_id, spec.subagent_id
            )
            .as_bytes(),
        );
        let token = SubagentCapabilityToken {
            token_id,
            subagent_id: spec.subagent_id.clone(),
            parent_task_id: spec.parent_task_id.clone(),
            matter_id: spec.matter_id.clone(),
            depth: 1,
            max_depth: MAX_SUBAGENT_DEPTH,
            capabilities: spec.capabilities.clone(),
            max_steps: spec.max_steps,
            max_tokens: spec.max_tokens,
            deadline_ms,
            issued_at_ms: now_ms,
            scratch_path,
            can_spawn_children: false,
            write_authority: spec.write_authority,
        };
        token.validate()?;
        let invocation = SubagentInvocation {
            subagent_id: spec.subagent_id.clone(),
            parent_task_id: spec.parent_task_id.clone(),
            matter_id: spec.matter_id.clone(),
            token_id: token.token_id.clone(),
            tag: spec.tag,
            started_at_ms: now_ms,
            deadline_ms,
            max_steps: spec.max_steps,
            max_tokens: spec.max_tokens,
            steps_used: 0,
            tokens_used: 0,
            status: InvocationStatus::Active,
        };
        self.commit_idempotency(idempotency_key, "spawn", &payload)?;
        self.tokens.insert(spec.subagent_id.clone(), token.clone());
        self.invocations.insert(spec.subagent_id, invocation);
        Ok(token)
    }

    /// Charge steps/tokens to one live subagent. Duplicate keys do not double
    /// count; exceeding any ceiling or deadline is an error.
    pub fn consume(
        &mut self,
        subagent_id: &str,
        steps: u32,
        tokens: u64,
        idempotency_key: &str,
        now_ms: u64,
    ) -> Result<bool, KernelError> {
        let payload = (subagent_id, steps, tokens);
        if !self.check_idempotency(idempotency_key, "consume", &payload)? {
            return Ok(false);
        }
        let invocation = self.active_invocation(subagent_id)?;
        self.check_deadline(invocation, now_ms)?;
        if steps == 0 && tokens == 0 {
            return Err(KernelError::InvalidPlan(
                "subagent consumption must include steps or tokens".into(),
            ));
        }
        let used_steps = invocation.steps_used.saturating_add(steps);
        let used_tokens = invocation.tokens_used.saturating_add(tokens);
        if used_steps > invocation.max_steps {
            return Err(KernelError::StepBudgetExceeded {
                used: used_steps,
                limit: invocation.max_steps,
            });
        }
        if used_tokens > invocation.max_tokens {
            return Err(KernelError::TokenBudgetExceeded {
                used: used_tokens,
                limit: invocation.max_tokens,
            });
        }
        self.commit_idempotency(idempotency_key, "consume", &payload)?;
        let invocation = self
            .invocations
            .get_mut(subagent_id)
            .expect("checked above");
        invocation.steps_used = used_steps;
        invocation.tokens_used = used_tokens;
        Ok(true)
    }

    /// Finish an invocation. The returned value is *always* an
    /// `UntrustedSubagentOutput`, even for a reviewer with a clean verdict.
    pub fn complete(
        &mut self,
        subagent_id: &str,
        content: impl Into<String>,
        artifact_sha256: Vec<String>,
        idempotency_key: &str,
        now_ms: u64,
    ) -> Result<UntrustedSubagentOutput, KernelError> {
        let content = content.into();
        for hash in &artifact_sha256 {
            if !is_sha256_hex(hash) {
                return Err(KernelError::InvalidSha256(hash.clone()));
            }
        }
        let payload = (subagent_id.to_string(), content.clone(), artifact_sha256.clone());
        if !self.check_idempotency(idempotency_key, "complete", &payload)? {
            if let Some(output) = self.outputs.get(subagent_id) {
                return Ok(output.clone());
            }
        }
        let invocation = self.active_invocation(subagent_id)?;
        self.check_deadline(invocation, now_ms)?;
        if invocation.steps_used == 0 {
            return Err(KernelError::VerificationIncomplete(
                "subagent produced output without consuming a step".into(),
            ));
        }
        let token = self.tokens.get(subagent_id).expect("token exists for invocation");
        if token.write_authority && artifact_sha256.len() > 1 {
            return Err(KernelError::CapabilityEscalationDenied(
                "single-artifact subagent cannot emit multiple artifacts".into(),
            ));
        }
        let output = UntrustedSubagentOutput {
            subagent_id: subagent_id.to_string(),
            parent_task_id: invocation.parent_task_id.clone(),
            matter_id: invocation.matter_id.clone(),
            content,
            artifact_sha256,
            trust: OutputTrust::UntrustedSubagentOutput,
            steps_used: invocation.steps_used,
            tokens_used: invocation.tokens_used,
            produced_at_utc: now_utc(),
        };
        output.validate()?;
        self.commit_idempotency(idempotency_key, "complete", &payload)?;
        self.outputs.insert(subagent_id.to_string(), output.clone());
        self.invocations
            .get_mut(subagent_id)
            .expect("checked above")
            .status = InvocationStatus::Completed;
        Ok(output)
    }

    pub fn revoke(
        &mut self,
        subagent_id: &str,
        reason: impl Into<String>,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        let reason = reason.into();
        let payload = (subagent_id, &reason);
        if !self.check_idempotency(idempotency_key, "revoke", &payload)? {
            return Ok(false);
        }
        self.active_invocation(subagent_id)?;
        if reason.is_empty() {
            return Err(KernelError::VerificationIncomplete(
                "revoke reason is required".into(),
            ));
        }
        self.commit_idempotency(idempotency_key, "revoke", &payload)?;
        self.invocations
            .get_mut(subagent_id)
            .expect("checked above")
            .status = InvocationStatus::Revoked;
        self.revoked.insert(subagent_id.to_string());
        Ok(true)
    }

    fn active_invocation(&self, subagent_id: &str) -> Result<&SubagentInvocation, KernelError> {
        let invocation = self
            .invocations
            .get(subagent_id)
            .ok_or_else(|| KernelError::UnknownSubagent(subagent_id.to_string()))?;
        if invocation.status != InvocationStatus::Active {
            return Err(KernelError::SubagentClosed(subagent_id.to_string()));
        }
        Ok(invocation)
    }

    fn check_deadline(
        &self,
        invocation: &SubagentInvocation,
        now_ms: u64,
    ) -> Result<(), KernelError> {
        if now_ms >= invocation.deadline_ms {
            return Err(KernelError::TimeBudgetExceeded {
                subagent_id: invocation.subagent_id.clone(),
                deadline_ms: invocation.deadline_ms,
                now_ms,
            });
        }
        Ok(())
    }

    fn isolated_scratch_path(&self, spec: &SubagentSpec) -> Result<PathBuf, KernelError> {
        let component = safe_component(&spec.subagent_id).ok_or_else(|| {
            KernelError::ScratchEscape {
                path: spec.subagent_id.clone(),
                root: self.scratch_root.to_string_lossy().into_owned(),
            }
        })?;
        let task = safe_component(&spec.parent_task_id).unwrap_or_else(|| "task".to_string());
        let matter = safe_component(&spec.matter_id).unwrap_or_else(|| "matter".to_string());
        let candidate = self
            .scratch_root
            .join(format!("{task}__{matter}__{component}"));
        std::fs::create_dir_all(&candidate)?;
        let canonical = std::fs::canonicalize(&candidate)?;
        if !canonical.starts_with(&self.scratch_root) {
            return Err(KernelError::ScratchEscape {
                path: canonical.to_string_lossy().into_owned(),
                root: self.scratch_root.to_string_lossy().into_owned(),
            });
        }
        Ok(canonical)
    }

    fn check_idempotency<T: Serialize>(
        &self,
        key: &str,
        operation: &str,
        payload: &T,
    ) -> Result<bool, KernelError> {
        if key.is_empty() {
            return Err(KernelError::MissingIdempotencyKey);
        }
        let fingerprint = canonical_json_sha256(&(operation, payload))?;
        if let Some((existing_operation, existing_fingerprint)) = self.idempotency.get(key) {
            if existing_operation == operation && existing_fingerprint == &fingerprint {
                return Ok(false);
            }
            return Err(KernelError::IdempotencyConflict {
                key: key.to_string(),
                operation: operation.to_string(),
            });
        }
        Ok(true)
    }

    fn commit_idempotency<T: Serialize>(
        &mut self,
        key: &str,
        operation: &str,
        payload: &T,
    ) -> Result<(), KernelError> {
        if !self.check_idempotency(key, operation, payload)? {
            return Ok(());
        }
        let fingerprint = canonical_json_sha256(&(operation, payload))?;
        self.idempotency
            .insert(key.to_string(), (operation.to_string(), fingerprint));
        Ok(())
    }
}

/// Reject path separators, traversal markers and blank identifiers before they
/// can reach `Path::join`.
fn safe_component(value: &str) -> Option<String> {
    if value.is_empty() || value == "." || value == ".." || value.contains("..") {
        return None;
    }
    if value.contains('/') || value.contains('\\') || value.contains('\0') {
        return None;
    }
    let sanitized: String = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        None
    } else {
        Some(sanitized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{HarnessStage, OutputTrust};

    fn scratch_root(label: &str) -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("kernel-tests")
            .join(label);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn reviewer(id: &str, hash: &str) -> SubagentSpec {
        SubagentSpec::reviewer(
            id,
            "task-1",
            "matter-1",
            "Check factual entailment only; no edits.",
            vec![hash.to_string()],
            4,
            500,
            10_000,
        )
    }

    #[test]
    fn reviewer_is_depth_one_with_zero_write_authority() {
        let mut manager = SubagentManager::new(scratch_root("reviewer-depth")).unwrap();
        let hash = sha256_hex(b"artifact");
        let spec = reviewer("review-1", &hash);
        let token = manager.spawn(spec, None, "spawn-1", 100).unwrap();
        token.validate().unwrap();
        assert_eq!(token.depth, 1);
        assert_eq!(token.max_depth, MAX_SUBAGENT_DEPTH);
        assert!(!token.can_spawn_children);
        assert!(!token.can_spawn());
        assert!(!token.write_authority);
        assert!(token.scratch_path.starts_with(manager.scratch_root()));
        assert!(manager.token("review-1").unwrap().scratch_path.is_dir());
        assert_eq!(OutputTrust::UntrustedSubagentOutput.as_str(), "UntrustedSubagentOutput");
    }

    #[test]
    fn recursive_fan_out_is_blocked_even_with_forged_parent_token() {
        let mut manager = SubagentManager::new(scratch_root("recursive")).unwrap();
        let hash = sha256_hex(b"artifact");
        let parent = manager
            .spawn(reviewer("parent", &hash), None, "spawn-parent", 0)
            .unwrap();
        let mut forged = parent.clone();
        forged.can_spawn_children = true; // token tampering must not help
        assert!(matches!(
            manager.spawn(reviewer("child", &hash), Some(&parent), "spawn-child", 1),
            Err(KernelError::RecursiveFanOutDenied { .. })
        ));
        assert!(matches!(
            manager.spawn(reviewer("child", &hash), Some(&forged), "spawn-child-forged", 1),
            Err(KernelError::RecursiveFanOutDenied { .. })
        ));
        let mut deep_spec = reviewer("deep", &hash);
        deep_spec.max_depth = 2;
        assert!(matches!(
            manager.spawn(deep_spec, None, "spawn-deep", 1),
            Err(KernelError::RecursiveFanOutDenied { .. })
        ));
        assert_eq!(manager.active_count(), 1);
    }

    #[test]
    fn capability_escalation_is_rejected() {
        let mut manager = SubagentManager::new(scratch_root("escalation")).unwrap();
        let hash = sha256_hex(b"artifact");
        let mut reviewer_spec = reviewer("review-escalate", &hash);
        reviewer_spec.write_authority = true;
        assert!(matches!(
            manager.spawn(reviewer_spec, None, "escalate-write", 0),
            Err(KernelError::CapabilityEscalationDenied(_))
        ));

        let mut drafter = SubagentSpec::drafter(
            "draft-1",
            "task-1",
            "matter-1",
            "brief.md",
            "Draft one brief",
            vec![hash.clone()],
            4,
            500,
            10_000,
        );
        drafter.capabilities.push(SubagentCapability::DraftSingleArtifact {
            artifact_id: "second.md".into(),
        });
        assert!(matches!(
            manager.spawn(drafter, None, "escalate-two-artifacts", 0),
            Err(KernelError::CapabilityEscalationDenied(_))
        ));
        assert!(manager.token("draft-1").is_none());

        let mut escaped = reviewer("evil-matter", &hash);
        escaped.matter_id = "matter-2".into();
        let parent = manager
            .spawn(reviewer("review-parent", &hash), None, "spawn-review-parent", 0)
            .unwrap();
        assert!(matches!(
            manager.spawn(escaped, Some(&parent), "cross-matter", 1),
            Err(KernelError::RecursiveFanOutDenied { .. })
        ));
        let mut no_caps = reviewer("no-caps", &hash);
        no_caps.capabilities.clear();
        assert!(no_caps.validate().is_err());
        assert_eq!(
            serde_json::to_string(&SubagentCapability::VerifyOnly).unwrap(),
            "\"verify_only\""
        );
    }

    #[test]
    fn scratch_paths_are_isolated_and_traversal_ids_rejected() {
        let mut manager = SubagentManager::new(scratch_root("scratch")).unwrap();
        let hash = sha256_hex(b"artifact");
        let first = manager
            .spawn(reviewer("scratch-one", &hash), None, "s1", 0)
            .unwrap();
        let second = manager
            .spawn(reviewer("scratch-two", &hash), None, "s2", 0)
            .unwrap();
        assert_ne!(first.scratch_path, second.scratch_path);
        assert!(first.scratch_path.is_dir());
        assert!(second.scratch_path.is_dir());
        for bad in ["../escape", "sub/child", "sub\\child", ".."] {
            assert!(matches!(
                manager.spawn(reviewer(bad, &hash), None, &format!("bad-{bad}"), 0),
                Err(KernelError::ScratchEscape { .. })
                    | Err(KernelError::InvalidPlan(_))
            ));
        }
    }

    #[test]
    fn step_token_and_time_caps_are_hard_and_idempotent() {
        let mut manager = SubagentManager::new(scratch_root("caps")).unwrap();
        let hash = sha256_hex(b"artifact");
        manager
            .spawn(reviewer("caps-1", &hash), None, "spawn-caps", 100)
            .unwrap();
        assert!(manager.consume("caps-1", 2, 100, "use-1", 200).unwrap());
        assert!(!manager.consume("caps-1", 2, 100, "use-1", 201).unwrap());
        assert_eq!(manager.invocation("caps-1").unwrap().steps_used, 2);
        assert!(matches!(
            manager.consume("caps-1", 3, 1, "over-steps", 202),
            Err(KernelError::StepBudgetExceeded { .. })
        ));
        assert!(matches!(
            manager.consume("caps-1", 1, 401, "over-tokens", 203),
            Err(KernelError::TokenBudgetExceeded { .. })
        ));
        assert!(matches!(
            manager.consume("caps-1", 1, 1, "expired", 10_100),
            Err(KernelError::TimeBudgetExceeded { .. })
        ));
        assert!(matches!(
            manager.complete("caps-1", "late", vec![hash], "late-output", 10_100),
            Err(KernelError::TimeBudgetExceeded { .. })
        ));
    }

    #[test]
    fn every_output_is_tagged_untrusted_and_replay_is_idempotent() {
        let mut manager = SubagentManager::new(scratch_root("output")).unwrap();
        let hash = sha256_hex(b"artifact");
        manager
            .spawn(reviewer("review-output", &hash), None, "spawn-output", 0)
            .unwrap();
        assert!(matches!(
            manager.complete("review-output", "facts check out", vec![hash.clone()], "no-step", 1),
            Err(KernelError::VerificationIncomplete(_))
        ));
        assert!(matches!(
            manager.complete("review-output", "bad hash", vec!["nope".into()], "bad-hash", 1),
            Err(KernelError::InvalidSha256(_))
        ));
        manager.consume("review-output", 1, 10, "use-output", 1).unwrap();
        let output = manager
            .complete(
                "review-output",
                "facts check out",
                vec![hash.clone()],
                "output-key",
                2,
            )
            .unwrap();
        output.validate().unwrap();
        assert_eq!(output.trust, OutputTrust::UntrustedSubagentOutput);
        assert_eq!(output.steps_used, 1);
        assert_eq!(output.tokens_used, 10);
        let serialized = serde_json::to_string(&output).unwrap();
        assert!(serialized.contains("\"UntrustedSubagentOutput\""));
        let replay = manager
            .complete(
                "review-output",
                "facts check out",
                vec![hash],
                "output-key",
                3,
            )
            .unwrap();
        assert_eq!(output, replay);
        assert_eq!(
            manager.invocation("review-output").unwrap().status,
            InvocationStatus::Completed
        );
        assert!(matches!(
            manager.consume("review-output", 1, 1, "after-complete", 3),
            Err(KernelError::SubagentClosed(_))
        ));
    }

    #[test]
    fn revoke_closes_invocation_and_idempotency_prevents_reuse() {
        let mut manager = SubagentManager::new(scratch_root("revoke")).unwrap();
        let hash = sha256_hex(b"artifact");
        manager
            .spawn(reviewer("revoke-1", &hash), None, "spawn-revoke", 0)
            .unwrap();
        assert!(manager.revoke("revoke-1", "policy denied", "revoke-key").unwrap());
        assert!(!manager.revoke("revoke-1", "policy denied", "revoke-key").unwrap());
        assert!(matches!(
            manager.spawn(reviewer("revoke-1", &hash), None, "respawn", 1),
            Err(KernelError::SubagentClosed(_))
        ));
        assert_eq!(manager.active_count(), 0);
        assert_eq!(
            manager.invocation("revoke-1").unwrap().status,
            InvocationStatus::Revoked
        );
    }

    #[test]
    fn trace_schema_uses_stage_names_as_strings() {
        assert_eq!(HarnessStage::ReviewCommit.as_str(), "review_commit");
    }
}
