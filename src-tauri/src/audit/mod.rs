//! Tamper-evident cryptographic audit ledger.
//!
//! `chain` owns the canonical event schema, SHA-256 hash chain, SQLite and
//! in-memory storage, and Ed25519 checkpoints. `export` owns SIEM/WORM JSONL
//! bundle export and standalone verification.

pub mod chain;
pub mod export;

pub use chain::{
    verify_event_chain, AuditBackend, AuditError, AuditEvent, AuditEventDraft, AuditEventInput,
    AuditLedger, AuditVerificationReport, NewAuditEvent, SignedCheckpoint, AUDIT_EVENT_SCHEMA,
    CHECKPOINT_SCHEMA, ZERO_HASH,
};
pub use export::{
    export_jsonl_bundle, export_siem_jsonl, export_worm_bundle, verify_jsonl_bundle,
    verify_siem_bundle, BundleHeader, BundleSummary, BundleTrailer, JsonlRecord, BUNDLE_KIND,
    BUNDLE_VERSION,
};
