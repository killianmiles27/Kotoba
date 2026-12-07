//! M6 property/invariant suite: deterministic seeded PRNG, 100+ generated
//! cases per property, plus exhaustive checks on finite state graphs.
//!
//! Vacuity fixes (audit-bugs-proptests §4):
//! - V1: the kernel transition oracle is an independent hard-coded 8x8 table
//!   instead of `can_transition_to` (which `advance_to` itself uses).
//! - V2: the classification lattice is asserted against an explicit ordered
//!   list instead of `classification_rank` acting as its own oracle.
//! - V3: the DLP test proves planted tokens are detected and that redaction is
//!   a fixed point, instead of `a || b` tautologies.
//! - V8: audit tampering covers payload/seq/timestamp/hash fields of interior
//!   events plus exhaustive hash bit flips, not one sampled hash bit.
//! - V14: air-gap fuzzing covers the profile x allowlist matrix.

use std::path::PathBuf;
use std::sync::Mutex;

use kotoba_lib::audit::{AuditEventInput, AuditLedger};
use kotoba_lib::evidence::{
    classification_allows, classification_rank, normalize_classification, ClaimBinding,
    ClaimStatus, ClaimVerifier, EvidenceStore, SourceAnchor,
};
use kotoba_lib::kernel::state_machine::KernelStateMachine;
use kotoba_lib::kernel::{
    CheckKind, DeterministicCheckResult, HarnessStage, KernelError, PlanStep, PolicyGateDecision,
    ReviewerReport, ReviewerVerdict, StagedRevision, TaskPlan, VerificationReport,
};
use kotoba_lib::policy::{DlpFindingKind, DlpScanner, DlpSeverity};
use kotoba_lib::providers::airgap::{AirGapGuard, DeploymentProfile as AirGapProfile};
use kotoba_lib::storage::encryption::MatterCipher;

/// Deterministic xorshift64* generator. No `rand` version drift and no hidden
/// entropy: a fixed seed replays the exact same 100+ cases on every machine.
struct Seeded(u64);

impl Seeded {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    fn pick<'a, T>(&mut self, values: &'a [T]) -> &'a T {
        &values[self.below(values.len() as u64) as usize]
    }
}

const CASES: u64 = 128;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("kotoba-property-{label}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create property test temp dir");
    dir
}

// ---------------------------------------------------------------------------
// (a) Exhaustive KernelStateMachine transition graph
// ---------------------------------------------------------------------------

fn task_plan() -> TaskPlan {
    TaskPlan {
        task_id: "task-1".into(),
        matter_id: "matter-1".into(),
        classification: "confidential".into(),
        steps: vec![
            PlanStep::read_only("s1", "read source", 10),
            PlanStep::write("s2", "write brief", 20),
        ],
        required_sources: vec!["source-1".into()],
        deliverables: vec!["brief.md".into()],
        invariants: vec!["every claim is anchored".into()],
        max_steps: 4,
        max_tokens: 200,
    }
}

fn staged_hash() -> String {
    kotoba_lib::kernel::sha256_hex(b"staged brief")
}

fn verification() -> VerificationReport {
    let staged = staged_hash();
    VerificationReport::new("task-1", "matter-1")
        .with_check(DeterministicCheckResult::pass(
            "schema",
            CheckKind::SchemaCompliance,
            "schema ok",
            vec![staged.clone()],
        ))
        .with_reviewer(ReviewerReport::new(
            "reviewer-1",
            Some("independent-subagent".into()),
            ReviewerVerdict::Pass,
            vec![staged],
            vec!["rev-1".into()],
            "independent review passed",
        ))
}

/// Build a fully satisfied machine parked at each stage of the contract.
fn machine_at(stage: HarnessStage) -> KernelStateMachine {
    let mut kernel = KernelStateMachine::new("task-1", "matter-1");
    match stage {
        HarnessStage::Classify => return kernel,
        HarnessStage::Aborted => {
            kernel.abort("test abort", "key-abort").unwrap();
            return kernel;
        }
        _ => {}
    }
    kernel.advance_to(HarnessStage::Plan, "key-to-plan").unwrap();
    kernel.set_plan(task_plan(), "key-plan").unwrap();
    if stage == HarnessStage::Plan {
        return kernel;
    }
    kernel
        .advance_to(HarnessStage::PolicyGate, "key-to-policy")
        .unwrap();
    kernel
        .record_policy_decision(PolicyGateDecision::Allow, "key-allow")
        .unwrap();
    if stage == HarnessStage::PolicyGate {
        return kernel;
    }
    kernel
        .advance_to(HarnessStage::Execute, "key-to-execute")
        .unwrap();
    kernel.record_step("s1", 10, "key-s1").unwrap();
    kernel.record_step("s2", 20, "key-s2").unwrap();
    let revision = StagedRevision::new(
        "rev-1",
        "task-1",
        "s2",
        "original.docx",
        "staged.docx",
        b"original",
        b"staged brief",
        "rev-key",
    )
    .unwrap();
    kernel.stage_revision(revision, "key-rev").unwrap();
    if stage == HarnessStage::Execute {
        return kernel;
    }
    kernel
        .advance_to(HarnessStage::Verify, "key-to-verify")
        .unwrap();
    kernel.set_verification(verification(), "key-report").unwrap();
    if stage == HarnessStage::Verify {
        return kernel;
    }
    kernel
        .advance_to(HarnessStage::ReviewCommit, "key-to-review")
        .unwrap();
    kernel
        .record_human_signoff("alice", &kotoba_lib::kernel::sha256_hex(b"approval"), "key-signoff")
        .unwrap();
    if stage == HarnessStage::ReviewCommit {
        return kernel;
    }
    assert_eq!(stage, HarnessStage::Completed);
    kernel
        .advance_to(HarnessStage::Completed, "key-complete")
        .unwrap();
    kernel
}

const ALL_STAGES: [HarnessStage; 8] = [
    HarnessStage::Classify,
    HarnessStage::Plan,
    HarnessStage::PolicyGate,
    HarnessStage::Execute,
    HarnessStage::Verify,
    HarnessStage::ReviewCommit,
    HarnessStage::Completed,
    HarnessStage::Aborted,
];

/// V1: the *independent* specification of `advance_to`'s adjacency matrix.
///
/// This table is hand-written from the harness contract, not derived from
/// `HarnessStage::can_transition_to` (the predicate `advance_to` consults
/// internally), so a wrong adjacency table in the implementation can no
/// longer validate itself.
///
/// Rules encoded here:
/// 1. only the linear next stage is reachable (`to == from + 1`);
/// 2. `Completed` and `Aborted` are terminal and absorb;
/// 3. `Aborted` is **never** an `advance_to` target - aborting requires
///    `abort(reason, key)` so no transition can record `reason: None`.
const EXPECTED_ADVANCE: [[bool; 8]; 8] = [
    // to: Classify  Plan    Policy   Execute  Verify  Review   Done    Aborted
    /* Classify    */ [false, true, false, false, false, false, false, false],
    /* Plan        */ [false, false, true, false, false, false, false, false],
    /* PolicyGate  */ [false, false, false, true, false, false, false, false],
    /* Execute     */ [false, false, false, false, true, false, false, false],
    /* Verify      */ [false, false, false, false, false, true, false, false],
    /* ReviewCommit*/ [false, false, false, false, false, false, true, false],
    /* Completed   */ [false, false, false, false, false, false, false, false],
    /* Aborted     */ [false, false, false, false, false, false, false, false],
];

fn expected_advance(from: HarnessStage, to: HarnessStage) -> bool {
    let row = ALL_STAGES
        .iter()
        .position(|stage| *stage == from)
        .expect("from stage is in ALL_STAGES");
    let column = ALL_STAGES
        .iter()
        .position(|stage| *stage == to)
        .expect("to stage is in ALL_STAGES");
    EXPECTED_ADVANCE[row][column]
}

#[test]
fn kernel_transition_graph_is_exhaustively_enforced() {
    // All 64 source/target pairs, each from a fully satisfied source stage.
    for from in ALL_STAGES {
        for to in ALL_STAGES {
            let mut kernel = machine_at(from);
            let legal = expected_advance(from, to);
            let key = format!("edge-{from}-{to}");
            let history_before = kernel.history().len();
            let result = kernel.advance_to(to, &key);
            assert_eq!(
                result.is_ok(),
                legal,
                "transition {from} -> {to} violated the independent adjacency table: {result:?}"
            );
            if legal {
                assert_eq!(kernel.stage(), to, "{from} -> {to} did not land on the target");
                assert_eq!(
                    kernel.history().len(),
                    history_before + 1,
                    "{from} -> {to} must record exactly one transition"
                );
            } else {
                assert_eq!(kernel.stage(), from, "rejected transition mutated state");
                assert_eq!(
                    kernel.history().len(),
                    history_before,
                    "rejected transition wrote history"
                );
                assert!(
                    kernel.validate_transition(to).is_err(),
                    "{from} -> {to} must fail validate_transition too"
                );
            }
            // The implementation predicate must agree with the independent
            // table (this is a cross-check, never the oracle).
            assert_eq!(
                from.can_transition_to(to),
                legal,
                "can_transition_to disagrees with the independent table for {from} -> {to}"
            );
        }
    }

    // `Aborted` is not reachable through `advance_to` from any stage, and the
    // rejection is the dedicated reasonless-abort error.
    for from in ALL_STAGES {
        let mut kernel = machine_at(from);
        let result = kernel.advance_to(HarnessStage::Aborted, "abort-via-advance");
        assert!(
            matches!(result, Err(KernelError::AbortRequiresReason)),
            "{from}: advance_to(Aborted) must be rejected with AbortRequiresReason, got {result:?}"
        );
        assert_eq!(kernel.stage(), from);
        assert!(kernel.idempotency_records().is_empty() || kernel.stage() == from);
    }

    // 128 seeded attempts to skip ahead / re-enter a terminal stage.
    let mut rng = Seeded::new(0x4b_45_52_4e_45_4c_00);
    for case in 0..CASES {
        let from = ALL_STAGES[rng.below(ALL_STAGES.len() as u64) as usize];
        let to = ALL_STAGES[rng.below(ALL_STAGES.len() as u64) as usize];
        let mut kernel = machine_at(from);
        let result = kernel.advance_to(to, &format!("fuzz-{case}-{from}-{to}"));
        assert_eq!(
            result.is_ok(),
            expected_advance(from, to),
            "case {case}: {from} -> {to}"
        );
    }

    // Explicit bypass attempts from the two earliest stages.
    for from in [HarnessStage::Classify, HarnessStage::Plan] {
        let mut kernel = machine_at(from);
        let before = kernel.stage();
        assert!(kernel.advance_to(HarnessStage::Completed, "bypass-complete").is_err());
        assert_eq!(kernel.stage(), before);
        assert!(kernel.advance_to(HarnessStage::ReviewCommit, "bypass-review").is_err());
        assert_eq!(kernel.stage(), before);
    }
}

#[test]
fn kernel_abort_is_the_only_path_to_the_aborted_stage() {
    // Every non-terminal stage aborts with a recorded reason; terminal stages
    // refuse. This is the independent counterpart of the `advance_to(Aborted)`
    // rejection above (INV-K8).
    for from in ALL_STAGES {
        let mut kernel = machine_at(from);
        let terminal = matches!(from, HarnessStage::Completed | HarnessStage::Aborted);
        let history_before = kernel.history().len();
        let result = kernel.abort("operator cancelled", "abort-key");
        if terminal {
            assert!(
                matches!(result, Err(KernelError::TerminalStage(_))),
                "{from}: abort from a terminal stage must fail, got {result:?}"
            );
            assert_eq!(kernel.stage(), from);
            assert_eq!(kernel.history().len(), history_before);
            continue;
        }
        assert!(result.expect("abort from a live stage succeeds"), "{from}");
        assert_eq!(kernel.stage(), HarnessStage::Aborted);
        let last = kernel.history().last().expect("abort recorded a transition");
        assert_eq!(last.from, from);
        assert_eq!(last.to, HarnessStage::Aborted);
        assert_eq!(
            last.reason.as_deref(),
            Some("operator cancelled"),
            "{from}: an abort transition must carry its reason"
        );
        // Replay of the same key/reason is a no-op; a different reason with the
        // same key is a conflict.
        assert!(!kernel.abort("operator cancelled", "abort-key").unwrap());
        assert!(matches!(
            kernel.abort("different reason", "abort-key"),
            Err(KernelError::IdempotencyConflict { .. })
        ));
    }
}

// ---------------------------------------------------------------------------
// (b) AuditLedger hash-chain integrity under tampering
// ---------------------------------------------------------------------------

/// Flip exactly one bit of the hex digit at `index` (`bit` in 0..4).
fn flip_hex_bit(value: &str, index: usize, bit: u32) -> String {
    let bytes = value.as_bytes();
    let digit = bytes[index] as char;
    let nibble = digit.to_digit(16).expect("hex digest");
    let flipped = nibble ^ (1 << bit);
    format!(
        "{}{}{}",
        &value[..index],
        char::from_digit(flipped, 16).unwrap(),
        &value[index + 1..]
    )
}

fn audit_input(seq: usize) -> AuditEventInput {
    AuditEventInput::new(format!("actor-{seq}"), "editor", "write", "ok")
        .with_matter("matter-1")
        .with_classification("internal")
        .with_policy_decision("allow")
        .with_tool("docx_redline")
        .with_model("inkling-2-mini", &kotoba_lib::kernel::sha256_hex(b"model-v1"))
        .with_approval("approval-9")
        .add_input_hash(&kotoba_lib::kernel::sha256_hex(
            format!("input-{seq}").as_bytes(),
        ))
        .add_output_hash(&kotoba_lib::kernel::sha256_hex(
            format!("output-{seq}").as_bytes(),
        ))
}

const AUDIT_KEY_SEED: [u8; 32] = [0x5a; 32];

#[test]
fn audit_hash_chain_detects_every_single_bit_flip() {
    // V8: exhaustive rather than sampled. A two-event chain, every bit of both
    // hash columns of both events (2 fields x 2 events x 64 nibbles x 4 bits).
    let dir = temp_dir("audit-bits");
    let path = dir.join("chain.sqlite");
    let ledger =
        AuditLedger::sqlite_with_signing_key_seed(&path, AUDIT_KEY_SEED).expect("create ledger");
    for seq in 0..2 {
        ledger.append(audit_input(seq)).expect("append event");
    }
    assert!(ledger.verify_chain().unwrap().is_valid(), "pre-tamper chain");
    let events = ledger.events().unwrap();
    assert_eq!(events.len(), 2);
    drop(ledger);

    let connection = rusqlite::Connection::open(&path).unwrap();
    for (target, event) in events.iter().enumerate() {
        for field in ["event_hash", "prev_hash"] {
            let original = if field == "event_hash" {
                event.event_hash.clone()
            } else {
                event.prev_hash.clone()
            };
            for index in 0..original.len() {
                for bit in 0..4u32 {
                    let tampered = flip_hex_bit(&original, index, bit);
                    connection
                        .execute(
                            &format!("UPDATE audit_events SET {field} = ?1 WHERE seq = ?2"),
                            rusqlite::params![tampered, event.seq as i64],
                        )
                        .unwrap();
                    let reopened = AuditLedger::sqlite_with_signing_key_seed(&path, AUDIT_KEY_SEED)
                        .expect("reopen ledger");
                    let report = reopened.verify_chain().expect("verify chain");
                    assert!(
                        !report.is_valid(),
                        "event {target} {field} nibble {index} bit {bit}: flip went undetected"
                    );
                    assert_eq!(
                        report.first_invalid_seq,
                        Some(event.seq),
                        "event {target} {field} nibble {index} bit {bit}: wrong first_invalid_seq"
                    );
                    assert!(!report.errors.is_empty());
                    drop(reopened);
                    // restore
                    connection
                        .execute(
                            &format!("UPDATE audit_events SET {field} = ?1 WHERE seq = ?2"),
                            rusqlite::params![original, event.seq as i64],
                        )
                        .unwrap();
                }
            }
        }
    }
    drop(connection);

    let reopened =
        AuditLedger::sqlite_with_signing_key_seed(&path, AUDIT_KEY_SEED).expect("reopen ledger");
    assert!(
        reopened.verify_chain().unwrap().is_valid(),
        "restored chain must verify again"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Every mutable column of `audit_events`, with the mutation applied to one
/// interior event at a time (V8).
const AUDIT_COLUMNS: [&str; 17] = [
    "seq",
    "timestamp_utc",
    "prev_hash",
    "event_hash",
    "actor_id",
    "role",
    "matter_id",
    "classification",
    "action",
    "policy_decision",
    "tool_name",
    "model_id",
    "model_digest",
    "input_hashes_json",
    "output_hashes_json",
    "approval_id",
    "outcome",
];

fn mutated_value(column: &str, event: &kotoba_lib::audit::AuditEvent) -> String {
    match column {
        "seq" => format!("{}", event.seq + 1000),
        "timestamp_utc" => "1999-01-01T00:00:00.000Z".to_string(),
        "prev_hash" => flip_hex_bit(&event.prev_hash, 0, 0),
        "event_hash" => flip_hex_bit(&event.event_hash, 0, 0),
        "actor_id" => "actor-tampered".to_string(),
        "role" => "owner".to_string(),
        "matter_id" => "matter-tampered".to_string(),
        "classification" => "cui".to_string(),
        "action" => "delete".to_string(),
        "policy_decision" => "deny".to_string(),
        "tool_name" => "tampered_tool".to_string(),
        "model_id" => "tampered-model".to_string(),
        "model_digest" => kotoba_lib::kernel::sha256_hex(b"tampered-model-digest"),
        "input_hashes_json" => {
            serde_json::to_string(&vec![kotoba_lib::kernel::sha256_hex(b"tampered-input")])
                .unwrap()
        }
        "output_hashes_json" => {
            serde_json::to_string(&vec![kotoba_lib::kernel::sha256_hex(b"tampered-output")])
                .unwrap()
        }
        "approval_id" => "approval-tampered".to_string(),
        "outcome" => "tampered".to_string(),
        other => panic!("unhandled audit column {other}"),
    }
}

#[test]
fn audit_chain_detects_interior_payload_tampering() {
    // V8: mutate payload / seq / timestamp / hash fields of interior events,
    // not only hash bytes.
    let mut rng = Seeded::new(0x41_55_44_49_54_00_02);
    for case in 0..CASES {
        let dir = temp_dir(&format!("audit-fields-{case}"));
        let path = dir.join("chain.sqlite");
        let ledger = AuditLedger::sqlite_with_signing_key_seed(&path, AUDIT_KEY_SEED)
            .expect("create ledger");
        let count = 3 + rng.below(8) as usize;
        for seq in 0..count {
            ledger.append(audit_input(seq)).expect("append event");
        }
        assert!(
            ledger.verify_chain().unwrap().is_valid(),
            "pre-tamper case {case}"
        );
        let events = ledger.events().unwrap();
        drop(ledger);

        // Interior event: any event that is not the chain tip.
        let target = rng.below((events.len() - 1) as u64) as usize;
        let column = *rng.pick(&AUDIT_COLUMNS);
        let event = &events[target];
        let tampered = mutated_value(column, event);

        let connection = rusqlite::Connection::open(&path).unwrap();
        // A mutated `seq` moves the row, so the post-mutation read uses the
        // new primary key.
        let lookup_seq: i64 = if column == "seq" {
            event.seq as i64 + 1000
        } else {
            event.seq as i64
        };
        let read_column = |conn: &rusqlite::Connection, seq: i64| -> String {
            conn.query_row(
                &format!("SELECT {column} FROM audit_events WHERE seq = ?1"),
                rusqlite::params![seq],
                |row| Ok(format!("{:?}", row.get::<_, rusqlite::types::Value>(0)?)),
            )
            .expect("read tampered column")
        };
        let before = read_column(&connection, event.seq as i64);
        connection
            .execute(
                &format!("UPDATE audit_events SET {column} = ?1 WHERE seq = ?2"),
                rusqlite::params![tampered, event.seq as i64],
            )
            .unwrap();
        let after = read_column(&connection, lookup_seq);
        assert_ne!(
            before, after,
            "case {case}: mutation of {column} was a no-op (the test would be vacuous)"
        );
        drop(connection);

        let reopened = AuditLedger::sqlite_with_signing_key_seed(&path, AUDIT_KEY_SEED)
            .expect("reopen ledger");
        let report = reopened.verify_chain().expect("verify chain");
        assert!(
            !report.is_valid(),
            "case {case}: interior {column} tamper at seq {} went undetected",
            event.seq
        );
        assert!(report.first_invalid_seq.is_some(), "case {case}: no invalid seq");
        assert!(!report.errors.is_empty(), "case {case}: no diagnostic errors");
        if column != "seq" {
            assert_eq!(
                report.first_invalid_seq,
                Some(event.seq),
                "case {case}: {column} tamper must be reported at the mutated event"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}

// ---------------------------------------------------------------------------
// (c) DlpScanner redaction idempotency
// ---------------------------------------------------------------------------

/// Planted tokens paired with the finding kind the scanner must report.
/// The expectation is written here, never read back from the scanner.
const PLANTED_TOKENS: &[(&str, Option<DlpFindingKind>)] = &[
    ("SSN 123-45-6789", Some(DlpFindingKind::Ssn)),
    ("MRN A9342219", Some(DlpFindingKind::Mrn)),
    ("DOB 1984-02-17", Some(DlpFindingKind::Dob)),
    ("patient: Jane Doe", Some(DlpFindingKind::PatientName)),
    ("card 4111111111111111", Some(DlpFindingKind::CreditCard)),
    ("api_key=SuperSecretKeyValue123", Some(DlpFindingKind::ApiKeyOrSecret)),
    ("CUI//SP-PRVCY", Some(DlpFindingKind::CuiMarking)),
    ("ordinary paragraph text", None),
];

fn critical_kinds(report: &kotoba_lib::policy::DlpReport) -> Vec<DlpFindingKind> {
    // CUI is a marking token that reappears inside its own [REDACTED_CUI]
    // placeholder; it is not a raw sensitive value. Every other category is
    // critical: a second pass must find none of them.
    report
        .kinds()
        .into_iter()
        .filter(|kind| *kind != DlpFindingKind::CuiMarking)
        .collect()
}

#[test]
fn dlp_redaction_is_idempotent_for_critical_findings() {
    let scanner = DlpScanner::new();
    let mut rng = Seeded::new(0x44_4c_50_00_00_00_02);
    let sensitive: Vec<(&str, Option<DlpFindingKind>)> = PLANTED_TOKENS
        .iter()
        .filter(|(_, kind)| kind.is_some())
        .copied()
        .collect();
    assert!(!sensitive.is_empty(), "the planted corpus must contain sensitive tokens");

    for case in 0..CASES {
        let count = 1 + rng.below(5) as usize;
        let mut planted: Vec<(&str, Option<DlpFindingKind>)> = Vec::new();
        for index in 0..count {
            // Part 0 is always sensitive, so every case exercises detection
            // (V3: a clean-only case made the old assertion vacuous).
            let token = if index == 0 {
                sensitive[rng.below(sensitive.len() as u64) as usize]
            } else {
                *rng.pick(PLANTED_TOKENS)
            };
            planted.push(token);
        }
        let original = planted
            .iter()
            .enumerate()
            .map(|(index, (token, _))| format!("case-{case}-part-{index}: {token}"))
            .collect::<Vec<_>>()
            .join(" | ");

        let (redacted_first, first_report) = scanner.redact(&original);
        let (redacted_second, second_report) = scanner.redact(&redacted_first);

        // (1) detection: the planted sensitive tokens are actually found.
        assert!(
            first_report.has_findings(),
            "case {case}: planted tokens produced no findings"
        );
        for (token, kind) in &planted {
            if let Some(kind) = kind {
                assert!(
                    first_report.has_kind(*kind),
                    "case {case}: planted token {token:?} was not reported as {kind:?} (kinds: {:?})",
                    first_report.kinds()
                );
            }
        }
        // (2) redaction removes every planted raw value.
        for (token, kind) in &planted {
            if kind.is_none() {
                continue;
            }
            let raw = token.split(": ").last().unwrap_or(token);
            assert!(
                !redacted_first.contains(raw),
                "case {case}: raw sensitive token survived the first pass: {raw}"
            );
        }
        // (3) redaction is a fixed point.
        assert_eq!(
            critical_kinds(&second_report),
            Vec::new(),
            "case {case}: critical finding survived redaction"
        );
        assert_eq!(
            redacted_second, redacted_first,
            "case {case}: second redaction changed the text"
        );
        assert_ne!(second_report.severity(), DlpSeverity::Critical, "case {case}");
    }

    // Clean input is a genuine no-op (not a vacuous pass).
    let clean = "ordinary paragraph text with no sensitive markers";
    let (redacted, report) = scanner.redact(clean);
    assert!(report.is_clean(), "clean text produced findings: {:?}", report.kinds());
    assert!(!report.has_findings());
    assert_eq!(redacted, clean);
}

// ---------------------------------------------------------------------------
// (d) AirGapGuard URL fuzzing
// ---------------------------------------------------------------------------

static AIRGAP_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn airgap_fuzzing_never_admits_an_external_destination() {
    let _guard = AIRGAP_LOCK.lock().unwrap();
    AirGapGuard::configure(AirGapProfile::DefenseAirgap, Vec::<String>::new());
    let mut rng = Seeded::new(0x41_49_52_47_41_50_00);
    let labels = ["evil", "attacker", "cdn", "proxy", "mail", "external", "relay"];
    let tlds = ["com", "net", "org", "test", "internal"];
    let first_octets = [8u32, 10, 172, 192, 198, 203];

    for case in 0..CASES {
        let (host, dns_host) = match rng.below(4) {
            0 => {
                let h = format!("{}.{}.{}", rng.pick(&labels), rng.pick(&labels), rng.pick(&tlds));
                (h.clone(), h)
            }
            1 => {
                let h = format!(
                    "{}.{}.{}.{}",
                    rng.pick(&first_octets),
                    rng.below(255),
                    rng.below(255),
                    1 + rng.below(254)
                );
                (h.clone(), h)
            }
            2 => {
                let h = format!("[2001:db8:{}::{}]", rng.below(0xffff), 1 + rng.below(0xfffe));
                (h.clone(), h.trim_start_matches('[').trim_end_matches(']').to_string())
            }
            _ => {
                let h = format!("127.0.0.1.{}.{}.test", rng.pick(&labels), case);
                (h.clone(), h)
            }
        };
        let port = 1 + rng.below(65535);
        let scheme = if rng.below(2) == 0 { "http" } else { "https" };
        let url = format!("{scheme}://{host}:{port}/path?case={case}");

        assert!(
            AirGapGuard::check_egress_allowed(&url).is_err(),
            "case {case}: external URL admitted: {url}"
        );
        assert!(
            AirGapGuard::check_dns_allowed(&dns_host).is_err(),
            "case {case}: external DNS admitted: {dns_host}"
        );
        assert!(
            !AirGapGuard::is_loopback_url(&url),
            "case {case}: external host misclassified as loopback: {url}"
        );

        if case % 16 == 0 {
            assert!(AirGapGuard::check_egress_allowed("http://127.0.0.1:8080/health").is_ok());
            assert!(AirGapGuard::check_egress_allowed("http://localhost:3000").is_ok());
        }
    }

    AirGapGuard::reset();
}

#[test]
fn airgap_profile_allowlist_matrix_is_closed() {
    // V14: the old fuzz only covered `defense_airgap` with an empty allowlist.
    // Every profile x allowlist combination must behave as specified.
    let _guard = AIRGAP_LOCK.lock().unwrap();
    let profiles = [
        AirGapProfile::Standard,
        AirGapProfile::Enterprise,
        AirGapProfile::HealthcareHipaa,
        AirGapProfile::DefenseAirgap,
    ];
    let allowlists: [&[&str]; 3] = [
        &[],
        &["api.acme.test"],
        &["api.acme.test", ".internal.acme.test"],
    ];

    let mut rng = Seeded::new(0x41_49_52_47_41_50_01);
    let labels = ["evil", "attacker", "cdn", "proxy", "mail", "external", "relay"];
    let tlds = ["com", "net", "org", "test", "internal"];

    for profile in profiles {
        for allowlist in allowlists {
            AirGapGuard::configure(profile, allowlist.iter().copied());
            assert_eq!(AirGapGuard::profile(), profile);
            assert_eq!(
                AirGapGuard::allowlist().len(),
                allowlist.len(),
                "{profile}: allowlist not applied"
            );

            // Deterministic matrix assertions for the two canonical hosts.
            let allowed_host = "api.acme.test";
            let subdomain_host = "model.internal.acme.test";
            let lookalike_host = "evil-api.acme.test";
            let unrelated_host = "api.openai.test";
            let loopback = "http://127.0.0.1:11434/v1";

            match profile {
                AirGapProfile::Standard => {
                    for host in [allowed_host, subdomain_host, lookalike_host, unrelated_host] {
                        let url = format!("https://{host}/v1");
                        assert!(
                            AirGapGuard::check_egress_allowed(&url).is_ok(),
                            "standard must admit {url}"
                        );
                        assert!(AirGapGuard::check_dns_allowed(host).is_ok());
                    }
                    assert!(AirGapGuard::check_egress_allowed(loopback).is_ok());
                }
                AirGapProfile::Enterprise | AirGapProfile::HealthcareHipaa => {
                    // An allowlisted host is admitted only when it is listed.
                    assert_eq!(
                        AirGapGuard::check_egress_allowed(format!("https://{allowed_host}/v1")).is_ok(),
                        allowlist.contains(&allowed_host),
                        "{profile}: allowlisted host handling wrong"
                    );
                    assert_eq!(
                        AirGapGuard::check_egress_allowed(format!("https://{subdomain_host}/v1")).is_ok(),
                        allowlist.contains(&".internal.acme.test"),
                        "{profile}: suffix allowlist handling wrong"
                    );
                    // Look-alike and unrelated hosts are always denied, and
                    // loopback is *not* implicitly allowed in these profiles.
                    for url in [
                        format!("https://{lookalike_host}/v1"),
                        format!("https://{unrelated_host}/v1"),
                        loopback.to_string(),
                    ] {
                        assert!(
                            AirGapGuard::check_egress_allowed(&url).is_err(),
                            "{profile}: {url} must be denied"
                        );
                    }
                    assert!(AirGapGuard::check_dns_allowed(lookalike_host).is_err());
                    assert!(AirGapGuard::check_dns_allowed(loopback).is_err());
                }
                AirGapProfile::DefenseAirgap => {
                    // Hard zero egress: the allowlist can never widen it.
                    for host in [allowed_host, subdomain_host, lookalike_host, unrelated_host] {
                        let url = format!("https://{host}/v1");
                        assert!(
                            AirGapGuard::check_egress_allowed(&url).is_err(),
                            "defense_airgap admitted {url}"
                        );
                        assert!(AirGapGuard::check_dns_allowed(host).is_err());
                    }
                    assert!(AirGapGuard::check_egress_allowed(loopback).is_ok());
                    assert!(AirGapGuard::check_egress_allowed("http://localhost:8080").is_ok());
                }
            }

            // Randomized hosts over the same matrix.
            for case in 0..32 {
                let host = format!(
                    "{}.{}.{}",
                    rng.pick(&labels),
                    rng.pick(&labels),
                    rng.pick(&tlds)
                );
                let url = format!("https://{host}/case-{case}");
                let expected_ok = match profile {
                    AirGapProfile::Standard => true,
                    AirGapProfile::DefenseAirgap => false,
                    AirGapProfile::Enterprise | AirGapProfile::HealthcareHipaa => {
                        allowlist.iter().any(|rule| {
                            let rule = rule.trim_start_matches('.');
                            host == rule || host.ends_with(&format!(".{rule}"))
                        })
                    }
                };
                assert_eq!(
                    AirGapGuard::check_egress_allowed(&url).is_ok(),
                    expected_ok,
                    "{profile} allowlist {allowlist:?}: {url}"
                );
                assert_eq!(
                    AirGapGuard::check_dns_allowed(&host).is_ok(),
                    expected_ok,
                    "{profile} allowlist {allowlist:?}: dns {host}"
                );
                assert!(
                    !AirGapGuard::is_loopback_url(&url),
                    "{profile}: {url} misclassified as loopback"
                );
            }
        }
    }

    // Fail-closed default: an empty allowlist denies everything in the
    // allowlist-enforcing profiles.
    AirGapGuard::configure(AirGapProfile::Enterprise, Vec::<String>::new());
    assert!(AirGapGuard::check_egress_allowed("https://api.acme.test/v1").is_err());
    AirGapGuard::reset();
}

// ---------------------------------------------------------------------------
// (e) MatterCipher cross-matter isolation
// ---------------------------------------------------------------------------

#[test]
fn matter_cipher_never_decrypts_another_matters_ciphertext() {
    let mut rng = Seeded::new(0x4d_41_54_54_45_52_00);
    for case in 0..CASES {
        let seed = (case as u8).wrapping_add(17);
        let cipher = MatterCipher::new([seed; 32]);
        let matter_a = format!("matter-a-{case}");
        let matter_b = format!("matter-b-{case}");
        assert_ne!(cipher.derive_matter_key(&matter_a), cipher.derive_matter_key(&matter_b));

        let len = rng.below(256) as usize;
        let plaintext: Vec<u8> = (0..len).map(|_| rng.below(256) as u8).collect();
        let envelope = cipher.encrypt_bytes(&matter_a, &plaintext).unwrap();

        assert_eq!(
            cipher.decrypt_bytes(&matter_a, &envelope).unwrap(),
            plaintext,
            "case {case}: own-matter decryption failed"
        );
        assert!(
            cipher.decrypt_bytes(&matter_b, &envelope).is_err(),
            "case {case}: foreign matter decrypted ciphertext"
        );
        assert!(
            cipher.decrypt_bytes("unrelated-matter", &envelope).is_err(),
            "case {case}: unrelated matter decrypted ciphertext"
        );

        let mut flipped = envelope.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        assert!(cipher.decrypt_bytes(&matter_a, &flipped).is_err(), "case {case}: tamper accepted");

        let other_cipher = MatterCipher::new([seed.wrapping_add(1); 32]);
        assert!(
            other_cipher.decrypt_bytes(&matter_a, &envelope).is_err(),
            "case {case}: foreign master key decrypted ciphertext"
        );
    }
}

// ---------------------------------------------------------------------------
// (f) EvidenceStore / ClaimVerifier classification lattice monotonicity
// ---------------------------------------------------------------------------

/// V2: the independent, hand-written sensitivity order. `classification_rank`
/// is never used as its own oracle below.
const ORDERED_CLASSES: [&str; 5] = ["public", "internal", "confidential", "phi", "cui"];
const UNKNOWN_CLASSES: [&str; 3] = ["restricted", "unclassified", "mystery"];

fn independent_rank(value: &str) -> Option<usize> {
    ORDERED_CLASSES.iter().position(|known| *known == value)
}

fn expected_allows(source: &str, ceiling: &str) -> bool {
    match (independent_rank(source), independent_rank(ceiling)) {
        (Some(source_rank), Some(ceiling_rank)) => source_rank <= ceiling_rank,
        // Unknown labels require an exact match and fail closed otherwise.
        _ => source == ceiling,
    }
}

#[test]
fn evidence_classification_lattice_is_monotonic_and_fail_closed() {
    // Exhaustive 5x5 lattice against the independent order.
    for source_class in ORDERED_CLASSES {
        assert_eq!(
            classification_rank(source_class) as usize,
            independent_rank(source_class).expect("known class"),
            "implementation rank disagrees with the independent order for {source_class}"
        );
        for ceiling in ORDERED_CLASSES {
            let expected = expected_allows(source_class, ceiling);
            assert_eq!(
                classification_allows(source_class, ceiling),
                expected,
                "{source_class} -> {ceiling}"
            );
            // Raising the ceiling can never remove an existing permission.
            for higher in ORDERED_CLASSES {
                if independent_rank(higher) >= independent_rank(ceiling) && expected {
                    assert!(
                        classification_allows(source_class, higher),
                        "monotonicity broken: {source_class} <= {ceiling} <= {higher}"
                    );
                }
            }
        }
    }
    // The extremes are pinned explicitly.
    assert!(classification_allows("public", "cui"));
    assert!(!classification_allows("cui", "public"));
    assert!(classification_allows("phi", "phi"));
    assert!(!classification_allows("phi", "confidential"));

    // Verifier behaviour over the same matrix.
    for (case, source_class) in ORDERED_CLASSES.iter().enumerate() {
        for ceiling in ORDERED_CLASSES {
            let mut store = EvidenceStore::new();
            let source = store
                .ingest_text(
                    format!("matter-{case}"),
                    *source_class,
                    "memo.txt",
                    "The reconciled total is 42 units.",
                )
                .unwrap();
            assert_eq!(source.classification, normalize_classification(source_class));
            let anchor = match &source.anchors[0].anchor {
                SourceAnchor::Url { url, offset } => SourceAnchor::Url {
                    url: url.clone(),
                    offset: *offset,
                },
                other => panic!("unexpected anchor {other:?}"),
            };
            let claim =
                ClaimBinding::new("claim", "reconciled total", source.source_hash.clone(), anchor);
            let verifier = ClaimVerifier::from_store(format!("matter-{case}"), ceiling, &store);
            let verdict = verifier.verify(&claim);
            let expected = expected_allows(source_class, ceiling);
            assert_eq!(
                verdict.status,
                if expected {
                    ClaimStatus::Verified
                } else {
                    ClaimStatus::ClassificationLeak
                },
                "{source_class} -> {ceiling}: {}",
                verdict.detail
            );
        }
    }

    // Unknown labels fail closed unless they match exactly.
    let mut rng = Seeded::new(0x45_56_49_44_45_4e_43_45);
    for case in 0..CASES {
        let unknown = rng.pick(&UNKNOWN_CLASSES);
        let other = rng.pick(&UNKNOWN_CLASSES);
        assert!(classification_allows(unknown, unknown));
        assert_eq!(classification_allows(unknown, other), unknown == other);
        assert!(!classification_allows(unknown, "cui"));
        assert!(!classification_allows("cui", unknown));
        // An unknown label can never be assumed to be low sensitivity.
        assert!(
            classification_rank(unknown) as usize >= independent_rank("confidential").unwrap(),
            "case {case}: unknown label {unknown} ranked below confidential"
        );
    }
}
