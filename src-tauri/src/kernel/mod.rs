//! Local Orchestration Kernel: untrusted-planner, plan -> policy -> execute ->
//! verify -> review/commit state machine, ephemeral subagents, and replayable
//! JSONL trajectories.
//!
//! Trust rule: the model (and every subagent) is an untrusted planner. No type
//! in this module grants a model authority to bypass policy, mutate an
//! immutable source, or commit an artifact without deterministic verification
//! and a human sign-off.

pub mod prompts;
pub mod quality_tools;
pub mod state_machine;
pub mod subagent;
pub mod trajectory;

pub use prompts::{
    anti_ai_structure_rules, compose_independent_reviewer_prompt, extract_style_card, infer_genre,
    route_skill, route_skill_id, ComposedPrompt, Genre, Locale, PromptComposer, PromptContext,
    Register, RoutedSkill, StyleCard, CORE_KERNEL_PROMPT, CORE_PROMPT_TOKEN_CEILING,
};
pub use quality_tools::{
    audit_slide_deck_layout, lint_prose_and_structure, render_slide_archetype, DeckAudit,
    DeckIssue, EditTarget, LintFlag, ProseLintReport, SlideArchetype, SlideLayout, SlideSpec,
};
pub use state_machine::{
    IdempotencyRecord, KernelStateMachine, KernelStateSummary, PolicyGateDecision, StageTransition,
};
pub use subagent::{
    SubagentCapability, SubagentCapabilityToken, SubagentInvocation, SubagentManager, SubagentSpec,
    SubagentTag, MAX_SUBAGENT_DEPTH,
};
pub use trajectory::{
    parse_trace_jsonl, parse_trace_line, replay_trace_file, ActiveSkillRecord, TraceEvent,
    TraceEventKind, TrajectoryRecorder, TrajectoryReplay, THINKING_CLOSE, THINKING_OPEN,
};

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Explicit native thinking delimiters used in trajectory fine-tuning data.
pub const NATIVE_THINKING_OPEN: &str = "<|content_thinking|>";
pub const NATIVE_THINKING_CLOSE: &str = "<|/content_thinking|>";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum KernelError {
    #[error("invalid stage transition: {from:?} -> {to:?}")]
    InvalidTransition { from: HarnessStage, to: HarnessStage },
    #[error("stage {0:?} is terminal and cannot transition")]
    TerminalStage(HarnessStage),
    #[error("invalid plan: {0}")]
    InvalidPlan(String),
    #[error("step budget exceeded: used {used}, limit {limit}")]
    StepBudgetExceeded { used: u32, limit: u32 },
    #[error("token budget exceeded: used {used}, limit {limit}")]
    TokenBudgetExceeded { used: u64, limit: u64 },
    #[error("time budget exceeded for {subagent_id}: deadline {deadline_ms} reached at {now_ms}")]
    TimeBudgetExceeded {
        subagent_id: String,
        deadline_ms: u64,
        now_ms: u64,
    },
    #[error("idempotency key '{key}' was already used for a different {operation}")]
    IdempotencyConflict { key: String, operation: String },
    #[error("idempotency key is empty")]
    MissingIdempotencyKey,
    #[error("duplicate {kind} identifier '{id}'")]
    DuplicateId { kind: String, id: String },
    #[error("unknown step '{step_id}'")]
    UnknownStep { step_id: String },
    #[error("step '{step_id}' requires a staged revision before verification")]
    MissingStagedRevision { step_id: String },
    #[error("plan must be approved by the policy gate before execution")]
    PolicyGateNotApproved,
    #[error("policy gate denied execution: {0}")]
    PolicyGateDenied(String),
    #[error("verification is incomplete: {0}")]
    VerificationIncomplete(String),
    #[error("deterministic check(s) failed: {0:?}")]
    DeterministicChecksFailed(Vec<String>),
    #[error("independent reviewer rejected the artifact: {0:?}")]
    ReviewerRejected(Vec<String>),
    #[error("independent reviewer must not have write authority")]
    ReviewerWriteAuthority,
    #[error("human sign-off is required before commit")]
    HumanSignoffRequired,
    #[error("aborting requires abort(reason, key): advance_to cannot target the Aborted stage")]
    AbortRequiresReason,
    #[error("untrusted subagent attempted recursive fan-out (max depth {max_depth})")]
    RecursiveFanOutDenied { max_depth: u32 },
    #[error("subagent capability escalation denied: {0}")]
    CapabilityEscalationDenied(String),
    #[error("scratch path '{path}' escapes isolated root '{root}'")]
    ScratchEscape { path: String, root: String },
    #[error("unknown subagent '{0}'")]
    UnknownSubagent(String),
    #[error("subagent '{0}' is already completed or revoked")]
    SubagentClosed(String),
    #[error("invalid SHA-256 digest: {0}")]
    InvalidSha256(String),
    #[error("SHA-256 digest mismatch: expected {expected}, got {actual}")]
    Sha256Mismatch { expected: String, actual: String },
    #[error("invalid trajectory: {0}")]
    InvalidTrace(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("canonical JSON error: {0}")]
    Json(String),
}

impl From<std::io::Error> for KernelError {
    fn from(err: std::io::Error) -> Self {
        KernelError::Io(err.to_string())
    }
}

impl From<serde_json::Error> for KernelError {
    fn from(err: serde_json::Error) -> Self {
        KernelError::Json(err.to_string())
    }
}

/// Canonical (compact, key-sorted) JSON serialization.
pub fn canonical_json<T: Serialize>(value: &T) -> Result<String, KernelError> {
    serde_json::to_string(value).map_err(KernelError::from)
}

pub fn canonical_json_sha256<T: Serialize>(value: &T) -> Result<String, KernelError> {
    Ok(sha256_hex(canonical_json(value)?.as_bytes()))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(bytes);
    hex::encode(digest.finalize())
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn now_utc() -> String {
    Utc::now().to_rfc3339()
}

/// Stages of one task. `Completed` and `Aborted` are terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessStage {
    Classify,
    Plan,
    PolicyGate,
    Execute,
    Verify,
    ReviewCommit,
    Completed,
    Aborted,
}

impl HarnessStage {
    pub const LINEAR: [HarnessStage; 7] = [
        HarnessStage::Classify,
        HarnessStage::Plan,
        HarnessStage::PolicyGate,
        HarnessStage::Execute,
        HarnessStage::Verify,
        HarnessStage::ReviewCommit,
        HarnessStage::Completed,
    ];

    pub fn index(self) -> Option<usize> {
        Self::LINEAR.iter().position(|stage| *stage == self)
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, HarnessStage::Completed | HarnessStage::Aborted)
    }

    /// Legal edges for `KernelStateMachine::advance_to`.
    ///
    /// `Aborted` is deliberately **not** an `advance_to` target even though it
    /// is reachable from every non-terminal stage: aborting must go through
    /// `KernelStateMachine::abort(reason, key)`, which requires a reason, so
    /// the audit trail can never record an abort with `reason: None` (INV-K8).
    pub fn can_transition_to(self, next: HarnessStage) -> bool {
        if self.is_terminal() || next == HarnessStage::Aborted {
            return false;
        }
        match (self.index(), next.index()) {
            (Some(from), Some(to)) => to == from + 1,
            _ => false,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            HarnessStage::Classify => "classify",
            HarnessStage::Plan => "plan",
            HarnessStage::PolicyGate => "policy_gate",
            HarnessStage::Execute => "execute",
            HarnessStage::Verify => "verify",
            HarnessStage::ReviewCommit => "review_commit",
            HarnessStage::Completed => "completed",
            HarnessStage::Aborted => "aborted",
        }
    }
}

impl std::fmt::Display for HarnessStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub step_id: String,
    pub description: String,
    pub tool: Option<String>,
    pub expected_output: Option<String>,
    pub depends_on: Vec<String>,
    pub estimated_tokens: u64,
    /// A writing step must produce an immutable staged revision, never an
    /// in-place edit of the source artifact.
    pub writes: bool,
}

impl PlanStep {
    pub fn read_only(
        step_id: impl Into<String>,
        description: impl Into<String>,
        estimated_tokens: u64,
    ) -> Self {
        Self {
            step_id: step_id.into(),
            description: description.into(),
            tool: None,
            expected_output: None,
            depends_on: Vec::new(),
            estimated_tokens,
            writes: false,
        }
    }

    pub fn write(
        step_id: impl Into<String>,
        description: impl Into<String>,
        estimated_tokens: u64,
    ) -> Self {
        Self {
            writes: true,
            ..Self::read_only(step_id, description, estimated_tokens)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPlan {
    pub task_id: String,
    pub matter_id: String,
    pub classification: String,
    pub steps: Vec<PlanStep>,
    pub required_sources: Vec<String>,
    pub deliverables: Vec<String>,
    pub invariants: Vec<String>,
    pub max_steps: u32,
    pub max_tokens: u64,
}

impl TaskPlan {
    pub fn validate(&self) -> Result<(), KernelError> {
        if self.task_id.is_empty() || self.matter_id.is_empty() || self.classification.is_empty() {
            return Err(KernelError::InvalidPlan(
                "task_id, matter_id and classification are required".into(),
            ));
        }
        if self.max_steps == 0 || self.max_tokens == 0 {
            return Err(KernelError::InvalidPlan(
                "max_steps and max_tokens must be positive".into(),
            ));
        }
        if self.steps.is_empty() {
            return Err(KernelError::InvalidPlan("steps must not be empty".into()));
        }
        if self.steps.len() > self.max_steps as usize {
            return Err(KernelError::StepBudgetExceeded {
                used: self.steps.len() as u32,
                limit: self.max_steps,
            });
        }
        if self.required_sources.is_empty()
            || self.required_sources.iter().any(|source| source.is_empty())
        {
            return Err(KernelError::InvalidPlan(
                "required_sources must be non-empty without blank entries".into(),
            ));
        }
        if self.deliverables.is_empty() || self.deliverables.iter().any(|item| item.is_empty()) {
            return Err(KernelError::InvalidPlan(
                "deliverables must be non-empty without blank entries".into(),
            ));
        }
        if self.invariants.is_empty() || self.invariants.iter().any(|item| item.is_empty()) {
            return Err(KernelError::InvalidPlan(
                "invariants must be non-empty without blank entries".into(),
            ));
        }

        let mut ids = BTreeSet::new();
        for step in &self.steps {
            if step.step_id.is_empty() || step.description.is_empty() {
                return Err(KernelError::InvalidPlan(
                    "each step requires an id and description".into(),
                ));
            }
            if !ids.insert(step.step_id.clone()) {
                return Err(KernelError::DuplicateId {
                    kind: "plan_step".into(),
                    id: step.step_id.clone(),
                });
            }
        }
        for step in &self.steps {
            for dep in &step.depends_on {
                if dep == &step.step_id {
                    return Err(KernelError::InvalidPlan(format!(
                        "step '{}' cannot depend on itself",
                        step.step_id
                    )));
                }
                if !ids.contains(dep) {
                    return Err(KernelError::InvalidPlan(format!(
                        "step '{}' depends on unknown step '{}'",
                        step.step_id, dep
                    )));
                }
            }
        }
        self.validate_acyclic()?;

        let mut total = 0u64;
        for step in &self.steps {
            total = total
                .checked_add(step.estimated_tokens)
                .ok_or_else(|| KernelError::InvalidPlan("token estimate overflow".into()))?;
        }
        if total > self.max_tokens {
            return Err(KernelError::TokenBudgetExceeded {
                used: total,
                limit: self.max_tokens,
            });
        }
        Ok(())
    }

    pub fn estimated_tokens(&self) -> u64 {
        self.steps
            .iter()
            .fold(0u64, |total, step| total.saturating_add(step.estimated_tokens))
    }

    pub fn digest(&self) -> Result<String, KernelError> {
        canonical_json_sha256(self)
    }

    fn validate_acyclic(&self) -> Result<(), KernelError> {
        // Kahn's algorithm; deterministic because step order is fixed.
        let mut indegree: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for step in &self.steps {
            indegree.insert(&step.step_id, 0);
        }
        for step in &self.steps {
            if let Some(count) = indegree.get_mut(step.step_id.as_str()) {
                *count += step.depends_on.len();
            }
        }
        let mut ready: Vec<String> = indegree
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(id, _)| (*id).to_string())
            .collect();
        let mut visited = 0usize;
        while let Some(id) = ready.pop() {
            visited += 1;
            for step in &self.steps {
                if step.depends_on.contains(&id) {
                    if let Some(count) = indegree.get_mut(step.step_id.as_str()) {
                        *count -= 1;
                        if *count == 0 {
                            ready.push(step.step_id.clone());
                        }
                    }
                }
            }
        }
        if visited != self.steps.len() {
            Err(KernelError::InvalidPlan(
                "step dependency graph contains a cycle".into(),
            ))
        } else {
            Ok(())
        }
    }
}

/// A write proposal. The original bytes are only represented by their digest;
/// no code path in the kernel mutates the immutable original.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedRevision {
    pub revision_id: String,
    pub task_id: String,
    pub step_id: String,
    pub original_path: PathBuf,
    pub staged_path: PathBuf,
    pub original_sha256: String,
    pub staged_sha256: String,
    pub created_at_utc: String,
    pub idempotency_key: String,
}

impl StagedRevision {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        revision_id: impl Into<String>,
        task_id: impl Into<String>,
        step_id: impl Into<String>,
        original_path: impl AsRef<Path>,
        staged_path: impl AsRef<Path>,
        original_bytes: &[u8],
        staged_bytes: &[u8],
        idempotency_key: impl Into<String>,
    ) -> Result<Self, KernelError> {
        let revision = Self {
            revision_id: revision_id.into(),
            task_id: task_id.into(),
            step_id: step_id.into(),
            original_path: original_path.as_ref().to_path_buf(),
            staged_path: staged_path.as_ref().to_path_buf(),
            original_sha256: sha256_hex(original_bytes),
            staged_sha256: sha256_hex(staged_bytes),
            created_at_utc: now_utc(),
            idempotency_key: idempotency_key.into(),
        };
        revision.validate()?;
        Ok(revision)
    }

    pub fn validate(&self) -> Result<(), KernelError> {
        if self.revision_id.is_empty() || self.step_id.is_empty() || self.task_id.is_empty() {
            return Err(KernelError::InvalidPlan(
                "revision_id, task_id and step_id are required".into(),
            ));
        }
        if !is_sha256_hex(&self.original_sha256) || !is_sha256_hex(&self.staged_sha256) {
            return Err(KernelError::InvalidSha256(format!(
                "revision '{}' has a malformed digest",
                self.revision_id
            )));
        }
        if self.original_sha256 == self.staged_sha256 {
            return Err(KernelError::InvalidPlan(format!(
                "revision '{}' is a no-op: staged bytes equal the immutable original",
                self.revision_id
            )));
        }
        Ok(())
    }

    pub fn original_preserved(&self, original_bytes: &[u8]) -> Result<(), KernelError> {
        let actual = sha256_hex(original_bytes);
        if actual == self.original_sha256 {
            Ok(())
        } else {
            Err(KernelError::Sha256Mismatch {
                expected: self.original_sha256.clone(),
                actual,
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    FormulaRecalc,
    SchemaCompliance,
    RenderOverflow,
    CitationAnchor,
    NumericTieOut,
    AntiSlop,
    Dlp,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeterministicCheckResult {
    pub check_id: String,
    pub kind: CheckKind,
    pub passed: bool,
    pub detail: String,
    pub artifact_sha256: Vec<String>,
    pub checked_at_utc: String,
}

impl DeterministicCheckResult {
    pub fn pass(
        check_id: impl Into<String>,
        kind: CheckKind,
        detail: impl Into<String>,
        artifact_sha256: Vec<String>,
    ) -> Self {
        Self {
            check_id: check_id.into(),
            kind,
            passed: true,
            detail: detail.into(),
            artifact_sha256,
            checked_at_utc: now_utc(),
        }
    }

    pub fn fail(
        check_id: impl Into<String>,
        kind: CheckKind,
        detail: impl Into<String>,
        artifact_sha256: Vec<String>,
    ) -> Self {
        Self {
            passed: false,
            ..Self::pass(check_id, kind, detail, artifact_sha256)
        }
    }

    pub fn validate(&self) -> Result<(), KernelError> {
        if self.check_id.is_empty() || self.detail.is_empty() {
            return Err(KernelError::VerificationIncomplete(
                "check_id and detail are required".into(),
            ));
        }
        for hash in &self.artifact_sha256 {
            if !is_sha256_hex(hash) {
                return Err(KernelError::InvalidSha256(hash.clone()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewerVerdict {
    Pending,
    Pass,
    Fail { reasons: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewerReport {
    pub reviewer_id: String,
    pub subagent_id: Option<String>,
    pub verdict: ReviewerVerdict,
    pub reviewed_artifact_sha256: Vec<String>,
    pub reviewed_revision_ids: Vec<String>,
    pub notes: String,
    pub reviewed_at_utc: String,
    /// Always false. A reviewer reads a fresh context and has no write/commit
    /// authority; deserialized reports with `true` are rejected.
    pub write_authority: bool,
}

impl ReviewerReport {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        reviewer_id: impl Into<String>,
        subagent_id: Option<String>,
        verdict: ReviewerVerdict,
        reviewed_artifact_sha256: Vec<String>,
        reviewed_revision_ids: Vec<String>,
        notes: impl Into<String>,
    ) -> Self {
        Self {
            reviewer_id: reviewer_id.into(),
            subagent_id,
            verdict,
            reviewed_artifact_sha256,
            reviewed_revision_ids,
            notes: notes.into(),
            reviewed_at_utc: now_utc(),
            write_authority: false,
        }
    }

    pub fn validate(&self) -> Result<(), KernelError> {
        if self.reviewer_id.is_empty() {
            return Err(KernelError::VerificationIncomplete(
                "reviewer_id is required".into(),
            ));
        }
        if self.write_authority {
            return Err(KernelError::ReviewerWriteAuthority);
        }
        for hash in &self.reviewed_artifact_sha256 {
            if !is_sha256_hex(hash) {
                return Err(KernelError::InvalidSha256(hash.clone()));
            }
        }
        if matches!(&self.verdict, ReviewerVerdict::Fail { reasons } if reasons.is_empty()) {
            return Err(KernelError::VerificationIncomplete(
                "a failed review must provide reasons".into(),
            ));
        }
        Ok(())
    }
}

/// Verification is a conjunction: deterministic checks AND an independent
/// reviewer with zero write authority. Neither alone is sufficient to commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    task_id: String,
    matter_id: String,
    checks: Vec<DeterministicCheckResult>,
    reviewer: Option<ReviewerReport>,
    report_sha256: String,
}

impl VerificationReport {
    pub fn new(task_id: impl Into<String>, matter_id: impl Into<String>) -> Self {
        let mut report = Self {
            task_id: task_id.into(),
            matter_id: matter_id.into(),
            checks: Vec::new(),
            reviewer: None,
            report_sha256: String::new(),
        };
        report.recompute_digest();
        report
    }

    pub fn with_check(mut self, check: DeterministicCheckResult) -> Self {
        self.checks.push(check);
        self.recompute_digest();
        self
    }

    pub fn with_reviewer(mut self, reviewer: ReviewerReport) -> Self {
        self.reviewer = Some(reviewer);
        self.recompute_digest();
        self
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    pub fn matter_id(&self) -> &str {
        &self.matter_id
    }

    pub fn checks(&self) -> &[DeterministicCheckResult] {
        &self.checks
    }

    pub fn reviewer(&self) -> Option<&ReviewerReport> {
        self.reviewer.as_ref()
    }

    pub fn report_sha256(&self) -> &str {
        &self.report_sha256
    }

    pub fn failed_check_ids(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|check| !check.passed)
            .map(|check| check.check_id.clone())
            .collect()
    }

    pub fn deterministic_passed(&self) -> bool {
        !self.checks.is_empty() && self.failed_check_ids().is_empty()
    }

    pub fn review_passed(&self) -> bool {
        self.reviewer
            .as_ref()
            .map(|reviewer| {
                reviewer.validate().is_ok() && matches!(reviewer.verdict, ReviewerVerdict::Pass)
            })
            .unwrap_or(false)
    }

    pub fn validate_digest(&self) -> Result<(), KernelError> {
        let mut candidate = self.clone();
        candidate.recompute_digest();
        if candidate.report_sha256 == self.report_sha256 {
            Ok(())
        } else {
            Err(KernelError::Sha256Mismatch {
                expected: self.report_sha256.clone(),
                actual: candidate.report_sha256.clone(),
            })
        }
    }

    /// Staged digests the independent reviewer never actually reviewed.
    ///
    /// The deterministic checks and the independent reviewer are separate
    /// gates. Coverage by a check alone must not make the reviewer's own
    /// coverage vacuous (INV-K4): when staged revisions exist, the reviewer
    /// has to name every staged digest itself. Returns an empty vector when
    /// there is nothing staged (read-only plans) and the full list when the
    /// report carries no reviewer at all.
    pub fn reviewer_uncovered(&self, staged_sha256: &[String]) -> Vec<String> {
        let Some(reviewer) = self.reviewer.as_ref() else {
            return staged_sha256.to_vec();
        };
        let reviewed: BTreeSet<&str> = reviewer
            .reviewed_artifact_sha256
            .iter()
            .map(String::as_str)
            .collect();
        staged_sha256
            .iter()
            .filter(|hash| !reviewed.contains(hash.as_str()))
            .cloned()
            .collect()
    }

    /// Verify report integrity, deterministic gate, independent review and a
    /// complete coverage of every staged revision digest — by the deterministic
    /// checks *and* by the independent reviewer.
    pub fn ready_for_commit(&self, staged_sha256: &[String]) -> Result<(), KernelError> {
        self.validate_digest()?;
        if self.checks.is_empty() {
            return Err(KernelError::VerificationIncomplete(
                "at least one deterministic check is required".into(),
            ));
        }
        for check in &self.checks {
            check.validate()?;
        }
        if !self.deterministic_passed() {
            return Err(KernelError::DeterministicChecksFailed(
                self.failed_check_ids(),
            ));
        }
        match self.reviewer.as_ref() {
            None => Err(KernelError::VerificationIncomplete(
                "independent reviewer verdict is required".into(),
            )),
            Some(reviewer) => {
                reviewer.validate()?;
                match &reviewer.verdict {
                    ReviewerVerdict::Pending => Err(KernelError::VerificationIncomplete(
                        "independent reviewer verdict is pending".into(),
                    )),
                    ReviewerVerdict::Fail { reasons } => {
                        Err(KernelError::ReviewerRejected(reasons.clone()))
                    }
                    ReviewerVerdict::Pass => {
                        // The reviewer must cover every staged digest itself;
                        // deterministic-check coverage is not a substitute.
                        let unreviewed = self.reviewer_uncovered(staged_sha256);
                        if !unreviewed.is_empty() {
                            return Err(KernelError::VerificationIncomplete(format!(
                                "independent reviewer did not cover staged revision(s): {unreviewed:?}"
                            )));
                        }
                        let covered: BTreeSet<String> = self
                            .checks
                            .iter()
                            .flat_map(|check| check.artifact_sha256.iter())
                            .chain(reviewer.reviewed_artifact_sha256.iter())
                            .cloned()
                            .collect();
                        let missing: Vec<String> = staged_sha256
                            .iter()
                            .filter(|hash| !covered.contains(hash.as_str()))
                            .cloned()
                            .collect();
                        if missing.is_empty() {
                            Ok(())
                        } else {
                            Err(KernelError::VerificationIncomplete(format!(
                                "staged revision(s) not covered by verification: {missing:?}"
                            )))
                        }
                    }
                }
            }
        }
    }

    fn recompute_digest(&mut self) {
        self.report_sha256 = canonical_json_sha256(&(
            &self.task_id,
            &self.matter_id,
            &self.checks,
            &self.reviewer,
        ))
        .unwrap_or_default();
    }
}

/// Trust label attached to every tool/subagent output. Only deterministic
/// harness outputs may be trusted; subagent output is always untrusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputTrust {
    #[serde(rename = "UntrustedSubagentOutput")]
    UntrustedSubagentOutput,
    #[serde(rename = "TrustedDeterministicTool")]
    TrustedDeterministicTool,
}

impl OutputTrust {
    pub fn as_str(self) -> &'static str {
        match self {
            OutputTrust::UntrustedSubagentOutput => "UntrustedSubagentOutput",
            OutputTrust::TrustedDeterministicTool => "TrustedDeterministicTool",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UntrustedSubagentOutput {
    pub subagent_id: String,
    pub parent_task_id: String,
    pub matter_id: String,
    pub content: String,
    pub artifact_sha256: Vec<String>,
    pub trust: OutputTrust,
    pub steps_used: u32,
    pub tokens_used: u64,
    pub produced_at_utc: String,
}

impl UntrustedSubagentOutput {
    pub fn validate(&self) -> Result<(), KernelError> {
        if self.trust != OutputTrust::UntrustedSubagentOutput {
            return Err(KernelError::CapabilityEscalationDenied(
                "subagent output was not tagged UntrustedSubagentOutput".into(),
            ));
        }
        if self.subagent_id.is_empty()
            || self.parent_task_id.is_empty()
            || self.matter_id.is_empty()
            || self.content.is_empty()
        {
            return Err(KernelError::VerificationIncomplete(
                "subagent output is missing required metadata".into(),
            ));
        }
        for hash in &self.artifact_sha256 {
            if !is_sha256_hex(hash) {
                return Err(KernelError::InvalidSha256(hash.clone()));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactHash {
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
}

impl ArtifactHash {
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, KernelError> {
        let path_ref = path.as_ref();
        let bytes = std::fs::read(path_ref)?;
        let sha256 = sha256_hex(&bytes);
        Ok(Self {
            path: path_ref.to_string_lossy().into_owned(),
            sha256,
            size_bytes: bytes.len() as u64,
        })
    }

    pub fn validate(&self) -> Result<(), KernelError> {
        if !is_sha256_hex(&self.sha256) {
            return Err(KernelError::InvalidSha256(self.sha256.clone()));
        }
        if self.path.is_empty() {
            return Err(KernelError::InvalidTrace(
                "artifact path must not be empty".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> TaskPlan {
        TaskPlan {
            task_id: "task-1".into(),
            matter_id: "matter-1".into(),
            classification: "confidential".into(),
            steps: vec![PlanStep::read_only("s1", "read source", 100)],
            required_sources: vec!["source-1".into()],
            deliverables: vec!["brief.md".into()],
            invariants: vec!["no cross-matter leakage".into()],
            max_steps: 4,
            max_tokens: 1_000,
        }
    }

    #[test]
    fn stage_transitions_are_linear_with_abort_escape() {
        assert!(HarnessStage::Classify.can_transition_to(HarnessStage::Plan));
        assert!(!HarnessStage::Classify.can_transition_to(HarnessStage::Execute));
        // Aborting is not an `advance_to` edge: `abort(reason, key)` is the
        // only path, so an abort can never be recorded without its reason.
        assert!(!HarnessStage::Execute.can_transition_to(HarnessStage::Aborted));
        assert!(!HarnessStage::Aborted.can_transition_to(HarnessStage::Aborted));
        assert!(!HarnessStage::Aborted.can_transition_to(HarnessStage::Completed));
        assert!(!HarnessStage::Completed.can_transition_to(HarnessStage::Aborted));
        assert_eq!(
            serde_json::to_string(&HarnessStage::PolicyGate).unwrap(),
            "\"policy_gate\""
        );
    }

    #[test]
    fn plan_validation_rejects_budget_cycle_and_duplicate_steps() {
        let mut valid = plan();
        assert!(valid.validate().is_ok());
        assert_eq!(valid.estimated_tokens(), 100);

        valid.steps[0].depends_on.push("missing".into());
        assert!(matches!(valid.validate(), Err(KernelError::InvalidPlan(_))));

        let mut cyclic = plan();
        cyclic.steps.push(PlanStep::read_only("s2", "second", 10));
        cyclic.steps[0].depends_on.push("s2".into());
        cyclic.steps[1].depends_on.push("s1".into());
        assert!(matches!(cyclic.validate(), Err(KernelError::InvalidPlan(_))));

        let mut duplicate = plan();
        duplicate.steps.push(PlanStep::read_only("s1", "dup", 10));
        assert!(matches!(
            duplicate.validate(),
            Err(KernelError::DuplicateId { .. })
        ));

        let mut over_budget = plan();
        over_budget.max_tokens = 10;
        assert!(matches!(
            over_budget.validate(),
            Err(KernelError::TokenBudgetExceeded { .. })
        ));
    }

    #[test]
    fn staged_revision_preserves_original_hash_and_rejects_noop() {
        let original = b"immutable original";
        let staged = b"staged proposal";
        let revision = StagedRevision::new(
            "rev-1",
            "task-1",
            "s1",
            "original.docx",
            "staged.docx",
            original,
            staged,
            "key-1",
        )
        .unwrap();
        assert!(revision.original_preserved(original).is_ok());
        assert!(revision
            .original_preserved(b"tampered original")
            .is_err());
        assert_eq!(revision.original_sha256, sha256_hex(original));
        assert_ne!(revision.original_sha256, revision.staged_sha256);
        assert!(StagedRevision::new(
            "rev-2",
            "task-1",
            "s1",
            "original.docx",
            "staged.docx",
            original,
            original,
            "key-2"
        )
        .is_err());
    }

    #[test]
    fn verification_requires_deterministic_and_reviewer_gates() {
        let hash = sha256_hex(b"staged");
        let report = VerificationReport::new("task-1", "matter-1")
            .with_check(DeterministicCheckResult::pass(
                "c1",
                CheckKind::SchemaCompliance,
                "schema ok",
                vec![hash.clone()],
            ))
            .with_reviewer(ReviewerReport::new(
                "reviewer-1",
                None,
                ReviewerVerdict::Pass,
                vec![hash.clone()],
                vec!["rev-1".into()],
                "facts entail",
            ));
        assert!(report.ready_for_commit(&[hash.clone()]).is_ok());
        assert!(report.validate_digest().is_ok());

        let failed = VerificationReport::new("task-1", "matter-1")
            .with_check(DeterministicCheckResult::fail(
                "c1",
                CheckKind::FormulaRecalc,
                "#REF! found",
                vec![hash.clone()],
            ))
            .with_reviewer(ReviewerReport::new(
                "reviewer-1",
                None,
                ReviewerVerdict::Pass,
                vec![hash.clone()],
                vec![],
                "ok",
            ));
        assert!(matches!(
            failed.ready_for_commit(&[hash.clone()]),
            Err(KernelError::DeterministicChecksFailed(_))
        ));

        let mut tampered_reviewer = report.reviewer().unwrap().clone();
        tampered_reviewer.write_authority = true;
        let write_reviewer = VerificationReport::new("task-1", "matter-1")
            .with_check(report.checks()[0].clone())
            .with_reviewer(tampered_reviewer);
        assert!(matches!(
            write_reviewer.ready_for_commit(&[hash]),
            Err(KernelError::ReviewerWriteAuthority)
        ));
    }

    #[test]
    fn reviewer_must_cover_every_staged_digest_itself() {
        let hash = sha256_hex(b"staged");
        let check = DeterministicCheckResult::pass(
            "c1",
            CheckKind::SchemaCompliance,
            "schema ok",
            vec![hash.clone()],
        );
        // Deterministic checks cover the artifact, but the reviewer reviewed
        // nothing: the independent-review gate must not be satisfiable by the
        // checks' coverage alone.
        let vacuous = VerificationReport::new("task-1", "matter-1")
            .with_check(check.clone())
            .with_reviewer(ReviewerReport::new(
                "reviewer-1",
                None,
                ReviewerVerdict::Pass,
                Vec::new(),
                vec!["rev-1".into()],
                "looks fine",
            ));
        assert_eq!(vacuous.reviewer_uncovered(&[hash.clone()]), vec![hash.clone()]);
        assert!(matches!(
            vacuous.ready_for_commit(&[hash.clone()]),
            Err(KernelError::VerificationIncomplete(_))
        ));

        // A reviewer that names the digest itself passes.
        let covered = VerificationReport::new("task-1", "matter-1")
            .with_check(check)
            .with_reviewer(ReviewerReport::new(
                "reviewer-1",
                None,
                ReviewerVerdict::Pass,
                vec![hash.clone()],
                vec!["rev-1".into()],
                "reviewed the staged artifact",
            ));
        assert!(covered.reviewer_uncovered(&[hash.clone()]).is_empty());
        assert!(covered.ready_for_commit(&[hash]).is_ok());

        // Read-only plans stage nothing, so there is nothing to cover.
        assert!(vacuous.reviewer_uncovered(&[]).is_empty());
    }

    #[test]
    fn trust_tag_is_exact_and_subagent_output_must_be_untrusted() {
        assert_eq!(
            serde_json::to_string(&OutputTrust::UntrustedSubagentOutput).unwrap(),
            "\"UntrustedSubagentOutput\""
        );
        let mut output = UntrustedSubagentOutput {
            subagent_id: "sub-1".into(),
            parent_task_id: "task-1".into(),
            matter_id: "matter-1".into(),
            content: "draft".into(),
            artifact_sha256: vec![sha256_hex(b"draft")],
            trust: OutputTrust::UntrustedSubagentOutput,
            steps_used: 1,
            tokens_used: 10,
            produced_at_utc: now_utc(),
        };
        assert!(output.validate().is_ok());
        output.trust = OutputTrust::TrustedDeterministicTool;
        assert!(matches!(
            output.validate(),
            Err(KernelError::CapabilityEscalationDenied(_))
        ));
    }

    #[test]
    fn canonical_digests_are_stable() {
        assert_eq!(canonical_json_sha256(&BTreeSet::from(["b", "a"])).unwrap(), canonical_json_sha256(&BTreeSet::from(["a", "b"])).unwrap());
        assert!(is_sha256_hex(&sha256_hex(b"x")));
        assert!(!is_sha256_hex("not-a-hash"));
    }
}
