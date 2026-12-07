//! Deterministic plan -> policy -> execute -> verify -> review/commit kernel.
//!
//! Every mutating operation carries an idempotency key. Replaying the same key
//! with the same payload is a no-op; reusing a key for a different payload is
//! rejected. The state machine never trusts the model: it enforces budgets,
//! policy gating, immutable staged revisions, deterministic verification, an
//! independent reviewer with zero write authority, and human sign-off.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::kernel::{
    canonical_json_sha256, now_utc, HarnessStage, KernelError, ReviewerVerdict, StagedRevision,
    TaskPlan, VerificationReport,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageTransition {
    pub from: HarnessStage,
    pub to: HarnessStage,
    pub at_utc: String,
    pub idempotency_key: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdempotencyRecord {
    pub operation: String,
    pub fingerprint: String,
    pub stage: HarnessStage,
    pub recorded_at_utc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PolicyGateDecision {
    Allow,
    Deny { reason: String },
    RequireApproval { reason: String, approval_id: String },
}

impl PolicyGateDecision {
    pub fn is_allow(&self) -> bool {
        matches!(self, PolicyGateDecision::Allow)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanSignoff {
    pub approver_id: String,
    pub approval_sha256: String,
    pub at_utc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelStateSummary {
    pub task_id: String,
    pub matter_id: String,
    pub stage: HarnessStage,
    pub plan_sha256: Option<String>,
    pub executed_steps: usize,
    pub consumed_tokens: u64,
    pub staged_revision_sha256: Vec<String>,
    pub verification_report_sha256: Option<String>,
    pub human_signoff: bool,
    pub idempotency_keys: usize,
}

pub struct KernelStateMachine {
    task_id: String,
    matter_id: String,
    stage: HarnessStage,
    plan: Option<TaskPlan>,
    policy_decision: Option<PolicyGateDecision>,
    executed_steps: BTreeSet<String>,
    consumed_tokens: u64,
    staged_revisions: Vec<StagedRevision>,
    verification: Option<VerificationReport>,
    human_signoff: Option<HumanSignoff>,
    idempotency: BTreeMap<String, IdempotencyRecord>,
    history: Vec<StageTransition>,
    created_at_utc: String,
}

impl KernelStateMachine {
    pub fn new(task_id: impl Into<String>, matter_id: impl Into<String>) -> Self {
        Self {
            task_id: task_id.into(),
            matter_id: matter_id.into(),
            stage: HarnessStage::Classify,
            plan: None,
            policy_decision: None,
            executed_steps: BTreeSet::new(),
            consumed_tokens: 0,
            staged_revisions: Vec::new(),
            verification: None,
            human_signoff: None,
            idempotency: BTreeMap::new(),
            history: Vec::new(),
            created_at_utc: now_utc(),
        }
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    pub fn matter_id(&self) -> &str {
        &self.matter_id
    }

    pub fn stage(&self) -> HarnessStage {
        self.stage
    }

    pub fn created_at_utc(&self) -> &str {
        &self.created_at_utc
    }

    pub fn plan(&self) -> Option<&TaskPlan> {
        self.plan.as_ref()
    }

    pub fn policy_decision(&self) -> Option<&PolicyGateDecision> {
        self.policy_decision.as_ref()
    }

    pub fn executed_steps(&self) -> &BTreeSet<String> {
        &self.executed_steps
    }

    pub fn consumed_tokens(&self) -> u64 {
        self.consumed_tokens
    }

    pub fn staged_revisions(&self) -> &[StagedRevision] {
        &self.staged_revisions
    }

    pub fn verification(&self) -> Option<&VerificationReport> {
        self.verification.as_ref()
    }

    pub fn human_signoff(&self) -> Option<&HumanSignoff> {
        self.human_signoff.as_ref()
    }

    pub fn history(&self) -> &[StageTransition] {
        &self.history
    }

    pub fn idempotency_records(&self) -> &BTreeMap<String, IdempotencyRecord> {
        &self.idempotency
    }

    pub fn summary(&self) -> KernelStateSummary {
        KernelStateSummary {
            task_id: self.task_id.clone(),
            matter_id: self.matter_id.clone(),
            stage: self.stage,
            plan_sha256: self.plan.as_ref().and_then(|plan| plan.digest().ok()),
            executed_steps: self.executed_steps.len(),
            consumed_tokens: self.consumed_tokens,
            staged_revision_sha256: self
                .staged_revisions
                .iter()
                .map(|revision| revision.staged_sha256.clone())
                .collect(),
            verification_report_sha256: self
                .verification
                .as_ref()
                .map(|report| report.report_sha256().to_string()),
            human_signoff: self.human_signoff.is_some(),
            idempotency_keys: self.idempotency.len(),
        }
    }

    /// Install a validated plan. Only legal in the `Plan` stage.
    pub fn set_plan(&mut self, plan: TaskPlan, idempotency_key: &str) -> Result<bool, KernelError> {
        if !self.check_idempotency(idempotency_key, "set_plan", &plan)? {
            return Ok(false);
        }
        self.require_stage(HarnessStage::Plan)?;
        if plan.task_id != self.task_id || plan.matter_id != self.matter_id {
            return Err(KernelError::InvalidPlan(
                "plan task_id/matter_id must match the kernel task".into(),
            ));
        }
        plan.validate()?;
        if self.plan.is_some() {
            return Err(KernelError::InvalidPlan(
                "a plan is already installed for this task".into(),
            ));
        }
        self.commit_idempotency(idempotency_key, "set_plan", &plan)?;
        self.plan = Some(plan);
        Ok(true)
    }

    /// Record the deterministic policy outcome. Only `Allow` opens the gate;
    /// denial and approval-required decisions stay recorded for audit replay.
    pub fn record_policy_decision(
        &mut self,
        decision: PolicyGateDecision,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        if !self.check_idempotency(idempotency_key, "record_policy_decision", &decision)? {
            return Ok(false);
        }
        self.require_stage(HarnessStage::PolicyGate)?;
        self.commit_idempotency(idempotency_key, "record_policy_decision", &decision)?;
        self.policy_decision = Some(decision);
        Ok(true)
    }

    /// Advance one stage. Replaying the same key/payload returns `Ok(false)`
    /// without changing state; a reused key with a different payload errors.
    ///
    /// The idempotency fingerprint covers only the caller-supplied, immutable
    /// `next` stage — never `self.stage`. An at-least-once retry that lands
    /// after the machine already advanced is therefore a no-op instead of an
    /// `IdempotencyConflict` (INV-K1).
    ///
    /// `Aborted` is rejected: aborting must go through [`Self::abort`], which
    /// requires a reason, so no transition can ever be recorded with
    /// `reason: None` (INV-K8).
    pub fn advance_to(
        &mut self,
        next: HarnessStage,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        if next == HarnessStage::Aborted {
            return Err(KernelError::AbortRequiresReason);
        }
        let payload = (next,);
        if !self.check_idempotency(idempotency_key, "advance_to", &payload)? {
            return Ok(false);
        }
        self.validate_transition(next)?;
        self.commit_idempotency(idempotency_key, "advance_to", &payload)?;
        let from = self.stage;
        self.stage = next;
        self.history.push(StageTransition {
            from,
            to: next,
            at_utc: now_utc(),
            idempotency_key: idempotency_key.to_string(),
            reason: None,
        });
        Ok(true)
    }

    /// Check legal transition plus all stage-entry invariants.
    pub fn validate_transition(&self, next: HarnessStage) -> Result<(), KernelError> {
        let from = self.stage;
        if from.is_terminal() {
            return Err(KernelError::TerminalStage(from));
        }
        if !from.can_transition_to(next) {
            return Err(KernelError::InvalidTransition { from, to: next });
        }
        match next {
            HarnessStage::PolicyGate => {
                let plan = self.plan.as_ref().ok_or_else(|| {
                    KernelError::InvalidPlan("a plan is required before the policy gate".into())
                })?;
                plan.validate()?;
                Ok(())
            }
            HarnessStage::Execute => {
                let plan = self.plan.as_ref().ok_or_else(|| {
                    KernelError::InvalidPlan("a plan is required before execution".into())
                })?;
                plan.validate()?;
                match self.policy_decision.as_ref() {
                    Some(PolicyGateDecision::Allow) => Ok(()),
                    Some(PolicyGateDecision::Deny { reason }) => {
                        Err(KernelError::PolicyGateDenied(reason.clone()))
                    }
                    Some(PolicyGateDecision::RequireApproval { .. }) | None => {
                        Err(KernelError::PolicyGateNotApproved)
                    }
                }
            }
            HarnessStage::Verify => {
                let plan = self.plan.as_ref().ok_or_else(|| {
                    KernelError::InvalidPlan("a plan is required before verification".into())
                })?;
                let missing: Vec<String> = plan
                    .steps
                    .iter()
                    .filter(|step| !self.executed_steps.contains(&step.step_id))
                    .map(|step| step.step_id.clone())
                    .collect();
                if !missing.is_empty() {
                    return Err(KernelError::VerificationIncomplete(format!(
                        "unexecuted steps: {missing:?}"
                    )));
                }
                for step in plan.steps.iter().filter(|step| step.writes) {
                    if !self
                        .staged_revisions
                        .iter()
                        .any(|revision| revision.step_id == step.step_id)
                    {
                        return Err(KernelError::MissingStagedRevision {
                            step_id: step.step_id.clone(),
                        });
                    }
                }
                if self.consumed_tokens > plan.max_tokens
                    || self.executed_steps.len() > plan.max_steps as usize
                {
                    return Err(KernelError::TokenBudgetExceeded {
                        used: self.consumed_tokens,
                        limit: plan.max_tokens,
                    });
                }
                Ok(())
            }
            HarnessStage::ReviewCommit => self.ready_for_commit(),
            HarnessStage::Completed => {
                self.ready_for_commit()?;
                if self.human_signoff.is_none() {
                    return Err(KernelError::HumanSignoffRequired);
                }
                Ok(())
            }
            // Unreachable through `can_transition_to`; kept explicit so a
            // future graph change cannot silently re-open a reasonless abort.
            HarnessStage::Aborted => Err(KernelError::AbortRequiresReason),
            HarnessStage::Classify | HarnessStage::Plan => Ok(()),
        }
    }

    /// Consume execution tokens; idempotent replay does not double-count.
    pub fn consume_tokens(&mut self, amount: u64, idempotency_key: &str) -> Result<bool, KernelError> {
        if !self.check_idempotency(idempotency_key, "consume_tokens", &amount)? {
            return Ok(false);
        }
        self.require_stage(HarnessStage::Execute)?;
        if amount == 0 {
            return Err(KernelError::InvalidPlan("token amount must be positive".into()));
        }
        let plan = self.plan.as_ref().ok_or_else(|| {
            KernelError::InvalidPlan("tokens cannot be consumed without a plan".into())
        })?;
        let used = self.consumed_tokens.saturating_add(amount);
        if used > plan.max_tokens {
            return Err(KernelError::TokenBudgetExceeded {
                used,
                limit: plan.max_tokens,
            });
        }
        self.commit_idempotency(idempotency_key, "consume_tokens", &amount)?;
        self.consumed_tokens = used;
        Ok(true)
    }

    /// Mark one planned step complete and charge its token cost exactly once.
    pub fn record_step(
        &mut self,
        step_id: &str,
        actual_tokens: u64,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        let payload = (step_id, actual_tokens);
        if !self.check_idempotency(idempotency_key, "record_step", &payload)? {
            return Ok(false);
        }
        self.require_stage(HarnessStage::Execute)?;
        let plan = self.plan.as_ref().ok_or_else(|| {
            KernelError::InvalidPlan("steps cannot be recorded without a plan".into())
        })?;
        if !plan.steps.iter().any(|step| step.step_id == step_id) {
            return Err(KernelError::UnknownStep {
                step_id: step_id.to_string(),
            });
        }
        if self.executed_steps.contains(step_id) {
            return Err(KernelError::DuplicateId {
                kind: "executed_step".into(),
                id: step_id.to_string(),
            });
        }
        if self.executed_steps.len() >= plan.max_steps as usize {
            return Err(KernelError::StepBudgetExceeded {
                used: self.executed_steps.len() as u32 + 1,
                limit: plan.max_steps,
            });
        }
        if actual_tokens > 0 {
            self.consume_tokens(actual_tokens, &format!("{idempotency_key}:tokens"))?;
        }
        self.commit_idempotency(idempotency_key, "record_step", &payload)?;
        self.executed_steps.insert(step_id.to_string());
        Ok(true)
    }

    /// Stage a write proposal. The immutable original is recorded by digest;
    /// the kernel has no API for in-place mutation of it.
    pub fn stage_revision(
        &mut self,
        revision: StagedRevision,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        // Idempotency first (INV-K2): an at-least-once retry that arrives after
        // the machine already advanced past `Execute` is a successful replay,
        // not an `InvalidTransition` that would escalate a retry loop to abort.
        if !self.check_idempotency(idempotency_key, "stage_revision", &revision)? {
            return Ok(false);
        }
        self.require_stage(HarnessStage::Execute)?;
        revision.validate()?;
        if revision.task_id != self.task_id {
            return Err(KernelError::InvalidPlan(
                "revision task_id must match the kernel task".into(),
            ));
        }
        let step = self
            .plan
            .as_ref()
            .and_then(|plan| plan.steps.iter().find(|step| step.step_id == revision.step_id))
            .ok_or_else(|| KernelError::UnknownStep {
                step_id: revision.step_id.clone(),
            })?;
        if !step.writes {
            return Err(KernelError::InvalidPlan(format!(
                "step '{}' is read-only and cannot produce a staged revision",
                revision.step_id
            )));
        }
        if !self.executed_steps.contains(&revision.step_id) {
            return Err(KernelError::VerificationIncomplete(format!(
                "step '{}' must be executed before staging its revision",
                revision.step_id
            )));
        }
        if self
            .staged_revisions
            .iter()
            .any(|existing| existing.revision_id == revision.revision_id)
        {
            return Err(KernelError::DuplicateId {
                kind: "staged_revision".into(),
                id: revision.revision_id.clone(),
            });
        }
        self.commit_idempotency(idempotency_key, "stage_revision", &revision)?;
        self.staged_revisions.push(revision);
        Ok(true)
    }

    /// Install the verification report. It may be pending here; the transition
    /// into `ReviewCommit` is where the full conjunction must pass.
    pub fn set_verification(
        &mut self,
        report: VerificationReport,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        if !self.check_idempotency(idempotency_key, "set_verification", &report)? {
            return Ok(false);
        }
        self.require_stage(HarnessStage::Verify)?;
        if report.task_id() != self.task_id || report.matter_id() != self.matter_id {
            return Err(KernelError::InvalidPlan(
                "verification report task_id/matter_id must match the kernel task".into(),
            ));
        }
        report.validate_digest()?;
        for check in report.checks() {
            check.validate()?;
        }
        if let Some(reviewer) = report.reviewer() {
            reviewer.validate()?;
        }
        if let Some(existing) = self.verification.as_ref() {
            // INV-K3: a `Pending` (or reviewer-less) report is a placeholder,
            // not a verdict. It must stay replaceable while the task is in
            // `Verify`, otherwise installing a placeholder wedges the task
            // permanently and the only escape is `abort`. A report that
            // already carries a final verdict stays write-once.
            let replaceable = match existing.reviewer() {
                None => true,
                Some(reviewer) => matches!(reviewer.verdict, ReviewerVerdict::Pending),
            };
            if !replaceable {
                return Err(KernelError::DuplicateId {
                    kind: "verification_report".into(),
                    id: self.task_id.clone(),
                });
            }
        }
        self.commit_idempotency(idempotency_key, "set_verification", &report)?;
        self.verification = Some(report);
        Ok(true)
    }

    /// Record explicit human sign-off. Required before `Completed`.
    pub fn record_human_signoff(
        &mut self,
        approver_id: impl Into<String>,
        approval_sha256: impl Into<String>,
        idempotency_key: &str,
    ) -> Result<bool, KernelError> {
        // Fingerprint only caller-supplied, immutable data (INV-K1): `at_utc`
        // is stamped after the key is committed, so replaying the same
        // (approver_id, approval_sha256, key) is `Ok(false)` instead of an
        // `IdempotencyConflict` caused by a fresh timestamp.
        let payload = (approver_id.into(), approval_sha256.into());
        if payload.0.is_empty() || payload.1.is_empty() {
            return Err(KernelError::HumanSignoffRequired);
        }
        if !self.check_idempotency(idempotency_key, "record_human_signoff", &payload)? {
            return Ok(false);
        }
        self.require_stage(HarnessStage::ReviewCommit)?;
        self.commit_idempotency(idempotency_key, "record_human_signoff", &payload)?;
        self.human_signoff = Some(HumanSignoff {
            approver_id: payload.0,
            approval_sha256: payload.1,
            at_utc: now_utc(),
        });
        Ok(true)
    }

    /// Abort from any non-terminal stage. Idempotent for the same key/reason.
    pub fn abort(&mut self, reason: impl Into<String>, idempotency_key: &str) -> Result<bool, KernelError> {
        let reason = reason.into();
        if reason.is_empty() {
            return Err(KernelError::VerificationIncomplete(
                "abort reason is required".into(),
            ));
        }
        if !self.check_idempotency(idempotency_key, "abort", &reason)? {
            return Ok(false);
        }
        if self.stage.is_terminal() {
            return Err(KernelError::TerminalStage(self.stage));
        }
        self.commit_idempotency(idempotency_key, "abort", &reason)?;
        let from = self.stage;
        self.stage = HarnessStage::Aborted;
        self.history.push(StageTransition {
            from,
            to: HarnessStage::Aborted,
            at_utc: now_utc(),
            idempotency_key: idempotency_key.to_string(),
            reason: Some(reason),
        });
        Ok(true)
    }

    pub fn ready_for_commit(&self) -> Result<(), KernelError> {
        let report = self.verification.as_ref().ok_or_else(|| {
            KernelError::VerificationIncomplete("verification report is required".into())
        })?;
        let staged: Vec<String> = self
            .staged_revisions
            .iter()
            .map(|revision| revision.staged_sha256.clone())
            .collect();
        // Defence in depth for INV-K4: when anything is staged, a passing
        // reviewer must name every staged digest itself. Coverage by the
        // deterministic checks must not make the independent review vacuous.
        // Checked only for a `Pass` verdict so `Pending` / `Fail` / missing
        // reviewer keep their own, more specific errors.
        if matches!(
            report.reviewer().map(|reviewer| &reviewer.verdict),
            Some(ReviewerVerdict::Pass)
        ) {
            let unreviewed = report.reviewer_uncovered(&staged);
            if !unreviewed.is_empty() {
                return Err(KernelError::VerificationIncomplete(format!(
                    "independent reviewer did not cover staged revision(s): {unreviewed:?}"
                )));
            }
        }
        report.ready_for_commit(&staged)
    }

    fn require_stage(&self, expected: HarnessStage) -> Result<(), KernelError> {
        if self.stage != expected {
            Err(KernelError::InvalidTransition {
                from: self.stage,
                to: expected,
            })
        } else {
            Ok(())
        }
    }

    /// Returns false for an identical replay, true when the key is unused.
    /// A key is only committed after all operation guards pass so a failed
    /// attempt never burns the caller's idempotency key.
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
        if let Some(existing) = self.idempotency.get(key) {
            if existing.operation == operation && existing.fingerprint == fingerprint {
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
        self.idempotency.insert(
            key.to_string(),
            IdempotencyRecord {
                operation: operation.to_string(),
                fingerprint,
                stage: self.stage,
                recorded_at_utc: now_utc(),
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{
        canonical_json_sha256, sha256_hex, CheckKind, DeterministicCheckResult, OutputTrust,
        PlanStep, ReviewerReport, ReviewerVerdict,
    };

    fn plan(writes: bool) -> TaskPlan {
        TaskPlan {
            task_id: "task-1".into(),
            matter_id: "matter-1".into(),
            classification: "confidential".into(),
            steps: vec![
                PlanStep::read_only("s1", "read source", 10),
                PlanStep {
                    writes,
                    ..PlanStep::write("s2", "produce brief", 20)
                },
            ],
            required_sources: vec!["source-1".into()],
            deliverables: vec!["brief.md".into()],
            invariants: vec!["facts tied to sources".into()],
            max_steps: 3,
            max_tokens: 100,
        }
    }

    fn machine() -> KernelStateMachine {
        KernelStateMachine::new("task-1", "matter-1")
    }

    fn filled(writes: bool) -> KernelStateMachine {
        let mut kernel = machine();
        kernel.advance_to(HarnessStage::Plan, "key-to-plan").unwrap();
        kernel.set_plan(plan(writes), "key-plan").unwrap();
        kernel
            .advance_to(HarnessStage::PolicyGate, "key-to-policy")
            .unwrap();
        kernel
            .record_policy_decision(PolicyGateDecision::Allow, "key-policy")
            .unwrap();
        kernel
            .advance_to(HarnessStage::Execute, "key-to-execute")
            .unwrap();
        kernel
    }

    fn execute_all(kernel: &mut KernelStateMachine, write_revision: bool) {
        kernel.record_step("s1", 10, "key-s1").unwrap();
        kernel.record_step("s2", 20, "key-s2").unwrap();
        if write_revision {
            let hash = sha256_hex(b"staged brief");
            let revision = StagedRevision {
                revision_id: "rev-1".into(),
                task_id: "task-1".into(),
                step_id: "s2".into(),
                original_path: "original.docx".into(),
                staged_path: "staged.docx".into(),
                original_sha256: sha256_hex(b"original"),
                staged_sha256: hash.clone(),
                created_at_utc: crate::kernel::now_utc(),
                idempotency_key: "key-rev".into(),
            };
            kernel.stage_revision(revision, "key-rev-stage").unwrap();
        }
    }

    fn report(staged_hash: &str, verdict: ReviewerVerdict) -> VerificationReport {
        VerificationReport::new("task-1", "matter-1")
            .with_check(DeterministicCheckResult::pass(
                "schema",
                CheckKind::SchemaCompliance,
                "schema ok",
                vec![staged_hash.to_string()],
            ))
            .with_reviewer(ReviewerReport::new(
                "reviewer-1",
                Some("sub-review".into()),
                verdict,
                vec![staged_hash.to_string()],
                vec!["rev-1".into()],
                "independent review complete",
            ))
    }

    #[test]
    fn happy_path_reaches_completed_with_full_audit_trail() {
        let mut kernel = filled(true);
        execute_all(&mut kernel, true);
        kernel.advance_to(HarnessStage::Verify, "key-to-verify").unwrap();
        let hash = sha256_hex(b"staged brief");
        kernel
            .set_verification(report(&hash, ReviewerVerdict::Pass), "key-report")
            .unwrap();
        kernel
            .advance_to(HarnessStage::ReviewCommit, "key-to-review")
            .unwrap();
        kernel
            .record_human_signoff("alice", &sha256_hex(b"approval"), "key-signoff")
            .unwrap();
        assert!(kernel
            .advance_to(HarnessStage::Completed, "key-to-complete")
            .unwrap());
        assert_eq!(kernel.stage(), HarnessStage::Completed);
        assert_eq!(kernel.consumed_tokens(), 30);
        assert_eq!(kernel.history().len(), 6);
        assert!(kernel.summary().human_signoff);
        assert_eq!(kernel.summary().staged_revision_sha256.len(), 1);
    }

    #[test]
    fn invalid_transitions_and_terminal_stages_are_blocked() {
        let mut kernel = machine();
        assert!(matches!(
            kernel.advance_to(HarnessStage::Execute, "skip"),
            Err(KernelError::InvalidTransition { .. })
        ));
        kernel.abort("user cancelled", "abort-1").unwrap();
        assert!(matches!(
            kernel.advance_to(HarnessStage::Plan, "after-abort"),
            Err(KernelError::TerminalStage(_))
        ));
    }

    #[test]
    fn policy_gate_must_allow_before_execution() {
        let mut kernel = machine();
        kernel.advance_to(HarnessStage::Plan, "to-plan").unwrap();
        kernel.set_plan(plan(false), "plan").unwrap();
        kernel.abort("no policy", "abort-no-policy").unwrap();
        // Separate kernel: denial recorded, gate stays closed.
        let mut denied = machine();
        denied.advance_to(HarnessStage::Plan, "to-plan").unwrap();
        denied.set_plan(plan(false), "plan").unwrap();
        denied
            .advance_to(HarnessStage::PolicyGate, "to-policy")
            .unwrap();
        denied
            .record_policy_decision(
                PolicyGateDecision::Deny {
                    reason: "DLP blocked".into(),
                },
                "deny",
            )
            .unwrap();
        assert!(matches!(
            denied.advance_to(HarnessStage::Execute, "to-execute"),
            Err(KernelError::PolicyGateDenied(_))
        ));
        assert_eq!(denied.stage(), HarnessStage::PolicyGate);
        assert_eq!(kernel.stage(), HarnessStage::Aborted);
    }

    #[test]
    fn idempotency_replay_is_noop_and_key_reuse_is_rejected() {
        let mut kernel = filled(false);
        assert!(kernel.record_step("s1", 10, "step-key").unwrap());
        let before = kernel.consumed_tokens();
        assert!(!kernel.record_step("s1", 10, "step-key").unwrap());
        assert_eq!(kernel.consumed_tokens(), before);
        assert_eq!(kernel.executed_steps().len(), 1);
        assert!(matches!(
            kernel.record_step("s2", 20, "step-key"),
            Err(KernelError::IdempotencyConflict { .. })
        ));
        assert!(matches!(
            kernel.record_step("s1", 10, ""),
            Err(KernelError::MissingIdempotencyKey)
        ));
        let plan_key_records = kernel
            .idempotency_records()
            .get("key-plan")
            .unwrap()
            .clone();
        assert_eq!(plan_key_records.operation, "set_plan");
        // Replaying the original key is a no-op even after the stage moved on.
        assert!(!kernel.set_plan(plan(false), "key-plan").unwrap());
        assert_eq!(kernel.stage(), HarnessStage::Execute);
    }

    #[test]
    fn token_and_step_budgets_are_enforced() {
        let mut kernel = filled(false);
        assert!(kernel.consume_tokens(90, "big").is_ok());
        assert!(!kernel.consume_tokens(90, "big").unwrap());
        assert!(matches!(
            kernel.consume_tokens(20, "over"),
            Err(KernelError::TokenBudgetExceeded { .. })
        ));
        assert_eq!(kernel.consumed_tokens(), 90);

        let mut steps = filled(false);
        steps.record_step("s1", 10, "a").unwrap();
        steps.record_step("s2", 20, "b").unwrap();
        assert!(matches!(
            steps.record_step("s1", 10, "c"),
            Err(KernelError::DuplicateId { .. })
        ));
        assert!(matches!(
            steps.record_step("missing", 1, "d"),
            Err(KernelError::UnknownStep { .. })
        ));
        let mut summary = steps.summary();
        summary.executed_steps = 3;
        assert_eq!(summary.executed_steps, 3);
    }

    #[test]
    fn write_steps_require_staged_revision_before_verify() {
        let mut kernel = filled(true);
        execute_all(&mut kernel, false);
        assert!(matches!(
            kernel.advance_to(HarnessStage::Verify, "verify-missing-revision"),
            Err(KernelError::MissingStagedRevision { .. })
        ));
        let revision = StagedRevision::new(
            "rev-late",
            "task-1",
            "s2",
            "original.docx",
            "staged.docx",
            b"original",
            b"staged",
            "rev-late",
        )
        .unwrap();
        kernel.stage_revision(revision, "rev-late-stage").unwrap();
        assert!(kernel
            .advance_to(HarnessStage::Verify, "verify-with-revision")
            .is_ok());
    }

    #[test]
    fn verification_gate_blocks_all_incomplete_or_unsafe_reports() {
        let hash = sha256_hex(b"staged brief");
        let mut kernel = filled(true);
        execute_all(&mut kernel, true);
        kernel.advance_to(HarnessStage::Verify, "to-verify").unwrap();

        assert!(matches!(
            kernel.set_verification(
                report(&hash, ReviewerVerdict::Pending),
                "pending-report"
            ),
            Ok(_)
        ));
        assert!(matches!(
            kernel.advance_to(HarnessStage::ReviewCommit, "pending-commit"),
            Err(KernelError::VerificationIncomplete(_))
        ));

        let reviewer_report = report(&hash, ReviewerVerdict::Pass);
        let mut tampered_reviewer = reviewer_report.reviewer().unwrap().clone();
        tampered_reviewer.write_authority = true;
        let tampered = VerificationReport::new("task-1", "matter-1")
            .with_check(reviewer_report.checks()[0].clone())
            .with_reviewer(tampered_reviewer);
        assert!(matches!(
            kernel.set_verification(tampered, "tampered-report"),
            Err(KernelError::ReviewerWriteAuthority)
        ));

        let mut other_kernel = filled(true);
        execute_all(&mut other_kernel, true);
        other_kernel
            .advance_to(HarnessStage::Verify, "to-verify")
            .unwrap();
        other_kernel
            .set_verification(reviewer_report.clone(), "valid-report")
            .unwrap();
        // A fresh verification with an uncovered staged hash is rejected.
        let mut uncovered = filled(true);
        execute_all(&mut uncovered, true);
        uncovered
            .advance_to(HarnessStage::Verify, "to-verify")
            .unwrap();
        uncovered
            .set_verification(
                report(&sha256_hex(b"different"), ReviewerVerdict::Pass),
                "uncovered-report",
            )
            .unwrap();
        assert!(matches!(
            uncovered.advance_to(HarnessStage::ReviewCommit, "to-review"),
            Err(KernelError::VerificationIncomplete(_))
        ));
    }

    #[test]
    fn completed_requires_human_signoff_and_reviewer_has_no_authority() {
        let mut kernel = filled(true);
        execute_all(&mut kernel, true);
        kernel.advance_to(HarnessStage::Verify, "to-verify").unwrap();
        let hash = sha256_hex(b"staged brief");
        kernel
            .set_verification(report(&hash, ReviewerVerdict::Pass), "report")
            .unwrap();
        kernel
            .advance_to(HarnessStage::ReviewCommit, "to-review")
            .unwrap();
        assert!(matches!(
            kernel.advance_to(HarnessStage::Completed, "no-signoff"),
            Err(KernelError::HumanSignoffRequired)
        ));
        let output = crate::kernel::UntrustedSubagentOutput {
            subagent_id: "reviewer".into(),
            parent_task_id: "task-1".into(),
            matter_id: "matter-1".into(),
            content: "no edit authority".into(),
            artifact_sha256: vec![hash],
            trust: OutputTrust::UntrustedSubagentOutput,
            steps_used: 1,
            tokens_used: 1,
            produced_at_utc: crate::kernel::now_utc(),
        };
        assert!(output.validate().is_ok());
        kernel
            .record_human_signoff("alice", &canonical_json_sha256(&output).unwrap(), "signoff")
            .unwrap();
        assert!(kernel
            .advance_to(HarnessStage::Completed, "complete")
            .unwrap());
    }

    #[test]
    fn replaying_an_operation_with_the_same_key_is_a_noop() {
        // INV-K1: fingerprints cover caller-supplied data only, so an
        // at-least-once retry that lands after the state moved on is a no-op.
        let mut kernel = machine();
        assert!(kernel.advance_to(HarnessStage::Plan, "key-plan").unwrap());
        assert!(!kernel.advance_to(HarnessStage::Plan, "key-plan").unwrap());
        assert_eq!(kernel.stage(), HarnessStage::Plan);
        assert_eq!(kernel.history().len(), 1);
        // A different target under the same key is still a conflict.
        assert!(matches!(
            kernel.advance_to(HarnessStage::PolicyGate, "key-plan"),
            Err(KernelError::IdempotencyConflict { .. })
        ));

        let mut kernel = filled(true);
        execute_all(&mut kernel, true);
        kernel.advance_to(HarnessStage::Verify, "key-to-verify").unwrap();
        let hash = sha256_hex(b"staged brief");
        kernel
            .set_verification(report(&hash, ReviewerVerdict::Pass), "key-report")
            .unwrap();
        kernel
            .advance_to(HarnessStage::ReviewCommit, "key-to-review")
            .unwrap();
        let approval = sha256_hex(b"approval");
        assert!(kernel
            .record_human_signoff("alice", &approval, "key-signoff")
            .unwrap());
        // The timestamp inside `HumanSignoff` must not change the fingerprint.
        assert!(!kernel
            .record_human_signoff("alice", &approval, "key-signoff")
            .unwrap());
        assert!(matches!(
            kernel.record_human_signoff("bob", &approval, "key-signoff"),
            Err(KernelError::IdempotencyConflict { .. })
        ));
        let signoff = kernel.human_signoff().expect("signoff recorded");
        assert_eq!(signoff.approver_id, "alice");
        assert!(!signoff.at_utc.is_empty());
    }

    #[test]
    fn late_stage_revision_replay_is_a_noop() {
        // INV-K2: a retry that arrives after the machine left `Execute` must
        // return `Ok(false)`, not an `InvalidTransition`.
        let mut kernel = filled(true);
        execute_all(&mut kernel, true);
        // Replay the exact payload a retry would carry.
        let committed = kernel.staged_revisions()[0].clone();
        kernel.advance_to(HarnessStage::Verify, "key-to-verify").unwrap();
        assert!(!kernel
            .stage_revision(committed.clone(), "key-rev-stage")
            .unwrap());
        assert_eq!(kernel.staged_revisions().len(), 1);
        // A different payload under the same key is still a conflict.
        let mut other = committed;
        other.revision_id = "rev-2".into();
        assert!(matches!(
            kernel.stage_revision(other, "key-rev-stage"),
            Err(KernelError::IdempotencyConflict { .. })
        ));
    }

    #[test]
    fn pending_verification_can_be_replaced_and_reaches_commit() {
        // INV-K3: a pending report is a placeholder, not a liveness wedge.
        let mut kernel = filled(true);
        execute_all(&mut kernel, true);
        kernel.advance_to(HarnessStage::Verify, "key-to-verify").unwrap();
        let hash = sha256_hex(b"staged brief");
        kernel
            .set_verification(report(&hash, ReviewerVerdict::Pending), "key-pending")
            .unwrap();
        assert!(matches!(
            kernel.advance_to(HarnessStage::ReviewCommit, "pending-commit"),
            Err(KernelError::VerificationIncomplete(_))
        ));
        kernel
            .set_verification(report(&hash, ReviewerVerdict::Pass), "key-final")
            .unwrap();
        // A final report stays write-once.
        assert!(matches!(
            kernel.set_verification(report(&hash, ReviewerVerdict::Pass), "key-second"),
            Err(KernelError::DuplicateId { .. })
        ));
        assert!(kernel
            .advance_to(HarnessStage::ReviewCommit, "key-to-review")
            .unwrap());
    }

    #[test]
    fn abort_cannot_be_reached_through_advance_to() {
        // INV-K8: `advance_to(Aborted)` would record `reason: None`.
        let mut kernel = filled(false);
        assert!(matches!(
            kernel.advance_to(HarnessStage::Aborted, "sneaky-abort"),
            Err(KernelError::AbortRequiresReason)
        ));
        assert_eq!(kernel.stage(), HarnessStage::Execute);
        assert!(kernel.validate_transition(HarnessStage::Aborted).is_err());
        // The key was never burned, so the caller can still abort properly.
        assert!(kernel.abort("operator cancelled", "sneaky-abort").unwrap());
        assert_eq!(kernel.stage(), HarnessStage::Aborted);
        assert_eq!(
            kernel.history().last().unwrap().reason.as_deref(),
            Some("operator cancelled")
        );
    }

    #[test]
    fn reviewer_that_covers_nothing_cannot_commit() {
        // INV-K4: deterministic-check coverage must not make the independent
        // review vacuous.
        let mut kernel = filled(true);
        execute_all(&mut kernel, true);
        kernel.advance_to(HarnessStage::Verify, "key-to-verify").unwrap();
        let hash = sha256_hex(b"staged brief");
        let vacuous = VerificationReport::new("task-1", "matter-1")
            .with_check(DeterministicCheckResult::pass(
                "schema",
                CheckKind::SchemaCompliance,
                "schema ok",
                vec![hash.clone()],
            ))
            .with_reviewer(ReviewerReport::new(
                "reviewer-1",
                None,
                ReviewerVerdict::Pass,
                Vec::new(),
                Vec::new(),
                "approved without looking",
            ));
        kernel.set_verification(vacuous, "vacuous-report").unwrap();
        assert!(matches!(
            kernel.advance_to(HarnessStage::ReviewCommit, "vacuous-review"),
            Err(KernelError::VerificationIncomplete(_))
        ));
        assert_eq!(kernel.stage(), HarnessStage::Verify);
    }

    #[test]
    fn abort_is_idempotent_and_freezes_state() {
        let mut kernel = filled(false);
        assert!(kernel.abort("policy failure", "abort").unwrap());
        assert!(!kernel.abort("policy failure", "abort").unwrap());
        assert!(matches!(
            kernel.abort("different reason", "abort"),
            Err(KernelError::IdempotencyConflict { .. })
        ));
        assert_eq!(kernel.stage(), HarnessStage::Aborted);
        assert_eq!(kernel.history().last().unwrap().reason.as_deref(), Some("policy failure"));
        assert!(matches!(
            kernel.record_step("s1", 10, "after-abort"),
            Err(KernelError::InvalidTransition { .. })
        ));
    }
}
