//! Canonical audit events, SHA-256 hash chaining, SQLite/in-memory storage,
//! and Ed25519-signed checkpoints.
//!
//! The audit record deliberately contains hashes and opaque identifiers only:
//! there is no field that can carry a document body, prompt, or free-form PII.
//! `AuditEvent` also uses `deny_unknown_fields`, so deserialized records cannot
//! smuggle extra payload fields into an exported ledger.

use chrono::{DateTime, SecondsFormat, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use rand::RngCore;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use thiserror::Error;

/// Canonical schema marker mixed into every event hash preimage.
pub const AUDIT_EVENT_SCHEMA: &str = "kotoba.audit.event.v1";
/// Canonical schema marker mixed into every checkpoint signature payload.
pub const CHECKPOINT_SCHEMA: &str = "kotoba.audit.checkpoint.v1";
/// Hash used as the predecessor of the first event in a chain.
pub const ZERO_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const MAX_TEXT_LEN: usize = 512;
const MAX_HASHES_PER_EVENT: usize = 4096;
const ED25519_KEY_BYTES: usize = 32;

#[derive(Debug, Error)]
pub enum AuditError {
    #[error("audit database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("audit JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("audit I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid hexadecimal value: {0}")]
    Hex(#[from] hex::FromHexError),
    #[error("invalid audit event: {0}")]
    InvalidEvent(String),
    #[error("invalid Ed25519 key or signature: {0}")]
    Signature(String),
    #[error("audit chain integrity error: {0}")]
    ChainIntegrity(String),
    #[error("audit storage lock is poisoned")]
    LockPoisoned,
}

/// The canonical, hash-chained audit event schema.
///
/// Every field is deliberately structured: raw prompts, document text, and
/// PII/PHI are never valid values in this record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditEvent {
    pub seq: u64,
    pub timestamp_utc: String,
    pub prev_hash: String,
    pub event_hash: String,
    pub actor_id: String,
    pub role: String,
    pub matter_id: Option<String>,
    pub classification: String,
    pub action: String,
    pub policy_decision: String,
    pub tool_name: Option<String>,
    pub model_id: Option<String>,
    pub model_digest: Option<String>,
    pub input_hashes: Vec<String>,
    pub output_hashes: Vec<String>,
    pub approval_id: Option<String>,
    pub outcome: String,
}

/// Caller-supplied fields for a new event. The ledger assigns `seq`,
/// `prev_hash`, and `event_hash` itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditEventInput {
    /// Optional explicit RFC 3339 timestamp; the ledger supplies one when absent.
    pub timestamp_utc: Option<String>,
    pub actor_id: String,
    pub role: String,
    pub matter_id: Option<String>,
    pub classification: String,
    pub action: String,
    pub policy_decision: String,
    pub tool_name: Option<String>,
    pub model_id: Option<String>,
    pub model_digest: Option<String>,
    pub input_hashes: Vec<String>,
    pub output_hashes: Vec<String>,
    pub approval_id: Option<String>,
    pub outcome: String,
}

/// Compatibility aliases for callers that prefer draft/new-event wording.
pub type AuditEventDraft = AuditEventInput;
pub type NewAuditEvent = AuditEventInput;

impl AuditEventInput {
    /// Constructs a minimal event. All optional fields default to empty/none.
    pub fn new(
        actor_id: impl Into<String>,
        role: impl Into<String>,
        action: impl Into<String>,
        outcome: impl Into<String>,
    ) -> Self {
        Self {
            actor_id: actor_id.into(),
            role: role.into(),
            action: action.into(),
            outcome: outcome.into(),
            ..Self::default()
        }
    }

    pub fn with_classification(mut self, classification: impl Into<String>) -> Self {
        self.classification = classification.into();
        self
    }

    pub fn with_matter(mut self, matter_id: impl Into<String>) -> Self {
        self.matter_id = Some(matter_id.into());
        self
    }

    pub fn with_policy_decision(mut self, policy_decision: impl Into<String>) -> Self {
        self.policy_decision = policy_decision.into();
        self
    }

    pub fn with_tool(mut self, tool_name: impl Into<String>) -> Self {
        self.tool_name = Some(tool_name.into());
        self
    }

    pub fn with_model(
        mut self,
        model_id: impl Into<String>,
        model_digest: impl Into<String>,
    ) -> Self {
        self.model_id = Some(model_id.into());
        self.model_digest = Some(model_digest.into());
        self
    }

    pub fn with_approval(mut self, approval_id: impl Into<String>) -> Self {
        self.approval_id = Some(approval_id.into());
        self
    }

    pub fn with_timestamp(mut self, timestamp_utc: impl Into<String>) -> Self {
        self.timestamp_utc = Some(timestamp_utc.into());
        self
    }

    pub fn add_input_hash(mut self, digest: impl Into<String>) -> Self {
        self.input_hashes.push(digest.into());
        self
    }

    pub fn add_output_hash(mut self, digest: impl Into<String>) -> Self {
        self.output_hashes.push(digest.into());
        self
    }

    /// Rejects raw payloads, likely PII, malformed hashes, and malformed
    /// timestamps before anything can reach persistent storage.
    pub fn validate(&self) -> Result<(), AuditError> {
        validate_text("actor_id", &self.actor_id, true)?;
        validate_text("role", &self.role, true)?;
        validate_optional_text("matter_id", self.matter_id.as_deref())?;
        validate_text("classification", &self.classification, true)?;
        validate_text("action", &self.action, true)?;
        validate_text("policy_decision", &self.policy_decision, true)?;
        validate_optional_text("tool_name", self.tool_name.as_deref())?;
        validate_optional_text("model_id", self.model_id.as_deref())?;
        validate_optional_text("approval_id", self.approval_id.as_deref())?;
        validate_text("outcome", &self.outcome, true)?;

        if let Some(digest) = self.model_digest.as_deref() {
            validate_sha256_hex("model_digest", digest)?;
        }
        validate_hash_list("input_hashes", &self.input_hashes)?;
        validate_hash_list("output_hashes", &self.output_hashes)?;
        if let Some(timestamp) = self.timestamp_utc.as_deref() {
            normalize_timestamp(Some(timestamp))?;
        }
        Ok(())
    }
}

impl From<&AuditEvent> for AuditEventInput {
    fn from(event: &AuditEvent) -> Self {
        Self {
            timestamp_utc: Some(event.timestamp_utc.clone()),
            actor_id: event.actor_id.clone(),
            role: event.role.clone(),
            matter_id: event.matter_id.clone(),
            classification: event.classification.clone(),
            action: event.action.clone(),
            policy_decision: event.policy_decision.clone(),
            tool_name: event.tool_name.clone(),
            model_id: event.model_id.clone(),
            model_digest: event.model_digest.clone(),
            input_hashes: event.input_hashes.clone(),
            output_hashes: event.output_hashes.clone(),
            approval_id: event.approval_id.clone(),
            outcome: event.outcome.clone(),
        }
    }
}

impl From<AuditEvent> for AuditEventInput {
    fn from(event: AuditEvent) -> Self {
        Self::from(&event)
    }
}

impl From<&AuditEventInput> for AuditEventInput {
    fn from(input: &AuditEventInput) -> Self {
        input.clone()
    }
}

impl AuditEvent {
    /// Canonical JSON preimage for this event's SHA-256 hash. `event_hash`
    /// itself is intentionally excluded.
    pub fn hash_preimage(&self) -> Result<Vec<u8>, AuditError> {
        let payload = serde_json::json!({
            "schema": AUDIT_EVENT_SCHEMA,
            "seq": self.seq,
            "timestamp_utc": self.timestamp_utc,
            "prev_hash": self.prev_hash,
            "actor_id": self.actor_id,
            "role": self.role,
            "matter_id": self.matter_id,
            "classification": self.classification,
            "action": self.action,
            "policy_decision": self.policy_decision,
            "tool_name": self.tool_name,
            "model_id": self.model_id,
            "model_digest": self.model_digest,
            "input_hashes": self.input_hashes,
            "output_hashes": self.output_hashes,
            "approval_id": self.approval_id,
            "outcome": self.outcome,
        });
        canonical_json(&payload)
    }

    /// Deterministic lowercase SHA-256 of the canonical preimage.
    pub fn compute_event_hash(&self) -> Result<String, AuditError> {
        let preimage = self.hash_preimage()?;
        let digest = Sha256::digest(&preimage);
        Ok(hex::encode(digest))
    }

    pub fn verify_event_hash(&self) -> Result<bool, AuditError> {
        Ok(self.compute_event_hash()? == self.event_hash)
    }
}

/// An Ed25519-signed checkpoint anchoring a hash-chain tip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedCheckpoint {
    pub up_to_seq: u64,
    pub tip_hash: String,
    pub timestamp_utc: String,
    pub public_key_hex: String,
    pub signature_hex: String,
}

impl SignedCheckpoint {
    /// Signs a chain tip. `timestamp_utc` may be supplied for deterministic tests.
    pub fn create(
        up_to_seq: u64,
        tip_hash: impl Into<String>,
        timestamp_utc: impl Into<String>,
        signing_key: &SigningKey,
    ) -> Result<Self, AuditError> {
        let mut checkpoint = Self {
            up_to_seq,
            tip_hash: tip_hash.into(),
            timestamp_utc: timestamp_utc.into(),
            public_key_hex: hex::encode(signing_key.verifying_key().to_bytes()),
            signature_hex: String::new(),
        };
        checkpoint.validate()?;
        let payload = checkpoint.canonical_payload()?;
        let signature = signing_key.sign(&payload);
        checkpoint.signature_hex = hex::encode(signature.to_bytes());
        Ok(checkpoint)
    }

    /// Canonical signed bytes. The public key and signature are excluded so a
    /// standalone verifier can supply its trusted key and verify the payload.
    pub fn canonical_payload(&self) -> Result<Vec<u8>, AuditError> {
        let payload = serde_json::json!({
            "schema": CHECKPOINT_SCHEMA,
            "up_to_seq": self.up_to_seq,
            "tip_hash": self.tip_hash,
            "timestamp_utc": self.timestamp_utc,
        });
        canonical_json(&payload)
    }

    pub fn validate(&self) -> Result<(), AuditError> {
        validate_sha256_hex("tip_hash", &self.tip_hash)?;
        normalize_timestamp(Some(&self.timestamp_utc))?;
        validate_public_key_hex(&self.public_key_hex)?;
        Ok(())
    }

    /// Verifies the signature against the key embedded in the checkpoint.
    pub fn verify_signature(&self) -> Result<bool, AuditError> {
        let key_hex = self.public_key_hex.clone();
        self.verify_signature_with_public_key(&key_hex)
    }

    /// Verifies against a trusted key supplied by the caller. A mismatch with
    /// the embedded key is reported as `false`, not as a malformed key error.
    pub fn verify_signature_with_public_key(&self, pubkey_hex: &str) -> Result<bool, AuditError> {
        let expected_hex = validate_public_key_hex(pubkey_hex)?;
        let embedded_hex = validate_public_key_hex(&self.public_key_hex)?;
        if expected_hex != embedded_hex {
            return Ok(false);
        }
        let expected_bytes = hex::decode(&expected_hex)?;
        let expected_array: [u8; ED25519_KEY_BYTES] = expected_bytes
            .try_into()
            .map_err(|_| AuditError::Signature("public key must be 32 bytes".to_string()))?;
        let verifying_key = VerifyingKey::from_bytes(&expected_array)
            .map_err(|e| AuditError::Signature(e.to_string()))?;
        let signature_bytes = hex::decode(&self.signature_hex)?;
        let signature = Signature::from_slice(&signature_bytes)
            .map_err(|e| AuditError::Signature(e.to_string()))?;
        Ok(verifying_key
            .verify_strict(&self.canonical_payload()?, &signature)
            .is_ok())
    }
}

/// Result of a full ledger verification. Tampering is reported as
/// `valid: false` rather than an error; errors are reserved for an inability
/// to read or interpret the ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditVerificationReport {
    pub valid: bool,
    pub events_verified: usize,
    pub checkpoints_verified: usize,
    pub first_invalid_seq: Option<u64>,
    pub errors: Vec<String>,
}

impl AuditVerificationReport {
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    fn fail(&mut self, seq: Option<u64>, message: impl Into<String>) {
        if self.first_invalid_seq.is_none() {
            self.first_invalid_seq = seq;
        }
        self.errors.push(message.into());
        self.valid = false;
    }
}

/// Verifies an event chain and its signed checkpoints without requiring a
/// live ledger. This is also used by the standalone JSONL bundle verifier.
pub fn verify_event_chain(
    events: &[AuditEvent],
    checkpoints: &[SignedCheckpoint],
    expected_pubkey_hex: Option<&str>,
) -> AuditVerificationReport {
    let mut report = AuditVerificationReport {
        valid: true,
        ..AuditVerificationReport::default()
    };

    for (index, event) in events.iter().enumerate() {
        let expected_seq = (index as u64).saturating_add(1);
        let mut event_valid = true;

        if event.seq != expected_seq {
            report.fail(
                Some(event.seq),
                format!(
                    "sequence gap: expected seq {expected_seq}, found {}",
                    event.seq
                ),
            );
            event_valid = false;
        }

        let expected_prev = if index == 0 {
            ZERO_HASH.to_string()
        } else {
            events[index - 1].event_hash.clone()
        };
        if event.prev_hash != expected_prev {
            report.fail(
                Some(event.seq),
                format!(
                    "prev_hash mismatch at seq {}: expected {expected_prev}, found {}",
                    event.seq, event.prev_hash
                ),
            );
            event_valid = false;
        }

        match event.verify_event_hash() {
            Ok(true) => {}
            Ok(false) => {
                report.fail(
                    Some(event.seq),
                    format!("event_hash mismatch at seq {}", event.seq),
                );
                event_valid = false;
            }
            Err(error) => {
                report.fail(Some(event.seq), format!("event hash error: {error}"));
                event_valid = false;
            }
        }

        if event_valid {
            report.events_verified = report.events_verified.saturating_add(1);
        }
    }

    for checkpoint in checkpoints {
        let mut checkpoint_valid = true;
        if checkpoint.up_to_seq > events.len() as u64 {
            report.fail(
                Some(checkpoint.up_to_seq),
                format!(
                    "checkpoint seq {} exceeds chain length {}",
                    checkpoint.up_to_seq,
                    events.len()
                ),
            );
            checkpoint_valid = false;
        } else {
            let expected_tip = if checkpoint.up_to_seq == 0 {
                ZERO_HASH.to_string()
            } else {
                events[checkpoint.up_to_seq as usize - 1].event_hash.clone()
            };
            if checkpoint.tip_hash != expected_tip {
                report.fail(
                    Some(checkpoint.up_to_seq),
                    format!(
                        "checkpoint tip mismatch at seq {}: expected {expected_tip}, found {}",
                        checkpoint.up_to_seq, checkpoint.tip_hash
                    ),
                );
                checkpoint_valid = false;
            }
        }

        let key_to_use = expected_pubkey_hex.unwrap_or(&checkpoint.public_key_hex);
        match checkpoint.verify_signature_with_public_key(key_to_use) {
            Ok(true) => {}
            Ok(false) => {
                report.fail(
                    Some(checkpoint.up_to_seq),
                    format!(
                        "invalid Ed25519 checkpoint signature at seq {}",
                        checkpoint.up_to_seq
                    ),
                );
                checkpoint_valid = false;
            }
            Err(error) => {
                report.fail(
                    Some(checkpoint.up_to_seq),
                    format!("checkpoint signature error: {error}"),
                );
                checkpoint_valid = false;
            }
        }

        if checkpoint_valid {
            report.checkpoints_verified = report.checkpoints_verified.saturating_add(1);
        }
    }

    report
}

/// Deterministic, key-sorted JSON bytes. Used for both hashes and signatures.
pub fn canonical_json<T: Serialize>(value: &T) -> Result<Vec<u8>, AuditError> {
    let mut json = serde_json::to_value(value)?;
    sort_json_value(&mut json);
    Ok(serde_json::to_vec(&json)?)
}

fn sort_json_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            for key in keys {
                if let Some(mut nested) = map.remove(&key) {
                    sort_json_value(&mut nested);
                    map.insert(key, nested);
                }
            }
            // serde_json::Map is a BTreeMap by default, but sorting explicitly
            // keeps this correct even when the preserve_order feature is used.
            let mut sorted = serde_json::Map::new();
            let mut keys: Vec<String> = map.keys().cloned().collect();
            keys.sort_unstable();
            for key in keys {
                if let Some(nested) = map.remove(&key) {
                    sorted.insert(key, nested);
                }
            }
            *map = sorted;
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                sort_json_value(item);
            }
        }
        _ => {}
    }
}

/// Validates and lowercases a 32-byte Ed25519 public key.
pub fn validate_public_key_hex(pubkey_hex: &str) -> Result<String, AuditError> {
    let normalized = pubkey_hex.trim().to_ascii_lowercase();
    let bytes = hex::decode(&normalized)?;
    if bytes.len() != ED25519_KEY_BYTES {
        return Err(AuditError::Signature(format!(
            "public key must be {ED25519_KEY_BYTES} bytes, found {}",
            bytes.len()
        )));
    }
    Ok(normalized)
}

fn decode_signing_key(seed_hex: &str) -> Result<[u8; ED25519_KEY_BYTES], AuditError> {
    let normalized = seed_hex.trim().to_ascii_lowercase();
    let bytes = hex::decode(&normalized)?;
    bytes
        .try_into()
        .map_err(|_| AuditError::Signature("signing key seed must be 32 bytes".to_string()))
}

fn generate_signing_key_seed() -> Result<[u8; ED25519_KEY_BYTES], AuditError> {
    let mut seed = [0u8; ED25519_KEY_BYTES];
    OsRng.fill_bytes(&mut seed);
    Ok(seed)
}

fn normalize_timestamp(timestamp: Option<&str>) -> Result<String, AuditError> {
    let raw = match timestamp {
        Some(value) if !value.trim().is_empty() => value.to_string(),
        _ => Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    };
    let parsed = DateTime::parse_from_rfc3339(&raw)
        .map_err(|e| AuditError::InvalidEvent(format!("timestamp_utc must be RFC 3339: {e}")))?;
    Ok(parsed
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Millis, true))
}

fn validate_hash_list(field: &str, hashes: &[String]) -> Result<(), AuditError> {
    if hashes.len() > MAX_HASHES_PER_EVENT {
        return Err(AuditError::InvalidEvent(format!(
            "{field} exceeds {MAX_HASHES_PER_EVENT} entries"
        )));
    }
    for digest in hashes {
        validate_sha256_hex(field, digest)?;
    }
    Ok(())
}

fn validate_sha256_hex(field: &str, value: &str) -> Result<(), AuditError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(AuditError::InvalidEvent(format!(
            "{field} must be a lowercase 64-character SHA-256 hex digest (hashes only, no raw content)"
        )));
    }
    Ok(())
}

fn validate_optional_text(field: &str, value: Option<&str>) -> Result<(), AuditError> {
    if let Some(value) = value {
        validate_text(field, value, false)?;
    }
    Ok(())
}

fn validate_text(field: &str, value: &str, required: bool) -> Result<(), AuditError> {
    if required && value.trim().is_empty() {
        return Err(AuditError::InvalidEvent(format!(
            "{field} must not be empty"
        )));
    }
    if value.chars().count() > MAX_TEXT_LEN {
        return Err(AuditError::InvalidEvent(format!(
            "{field} exceeds {MAX_TEXT_LEN} characters; audit records must not contain raw documents or prompts"
        )));
    }
    if value.chars().any(|character| character.is_control()) {
        return Err(AuditError::InvalidEvent(format!(
            "{field} contains control characters or newlines"
        )));
    }
    if contains_likely_pii(value) {
        return Err(AuditError::InvalidEvent(format!(
            "{field} contains likely PII/PHI; use an opaque identifier and hashes only"
        )));
    }
    Ok(())
}

/// Conservative pattern gate. It is intentionally not a complete DLP engine;
/// the canonical schema is the primary guarantee, because there is no raw-text
/// field in which a document body or prompt could be stored.
fn contains_likely_pii(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();

    // Email address.
    if let Some(at) = lower.find('@') {
        if lower[at + 1..].contains('.') {
            return true;
        }
    }

    // Literal SSN or date-of-birth shape.
    if contains_digit_pattern(value, &[3, 2, 4], &['-', '-'])
        || contains_digit_pattern(value, &[2, 2, 4], &['/', '/'])
        || contains_digit_pattern(value, &[1, 2, 4], &['/', '/'])
    {
        return true;
    }

    let mut digit_run = String::new();
    for character in value.chars().chain(std::iter::once(' ')) {
        if character.is_ascii_digit() {
            digit_run.push(character);
            continue;
        }
        if digit_run.len() >= 13 && digit_run.len() <= 19 && luhn_valid(&digit_run) {
            return true;
        }
        if digit_run.len() == 10 {
            return true;
        }
        digit_run.clear();
    }

    // Labeled numeric identifiers (MRN, patient number, DOB, and similar).
    let digit_count: usize = lower.chars().filter(|c| c.is_ascii_digit()).count();
    let has_identifier_label = [
        "ssn",
        "mrn",
        "patient",
        "dob",
        "birth",
        "diagnosis",
        "license",
    ]
    .iter()
    .any(|label| lower.contains(label));
    has_identifier_label && digit_count >= 6
}

fn contains_digit_pattern(value: &str, groups: &[usize], separators: &[char]) -> bool {
    let bytes = value.as_bytes();
    if groups.is_empty() {
        return false;
    }
    let total: usize = groups.iter().sum::<usize>() + separators.len();
    if bytes.len() < total {
        return false;
    }
    for start in 0..=bytes.len() - total {
        let mut offset = start;
        let mut matched = true;
        for (index, group) in groups.iter().enumerate() {
            for _ in 0..*group {
                if !bytes.get(offset).is_some_and(|byte| byte.is_ascii_digit()) {
                    matched = false;
                    break;
                }
                offset += 1;
            }
            if !matched {
                break;
            }
            if let Some(separator) = separators.get(index) {
                if bytes.get(offset) != Some(&(*separator as u8)) {
                    matched = false;
                    break;
                }
                offset += 1;
            }
        }
        if matched {
            return true;
        }
    }
    false
}

fn luhn_valid(digits: &str) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for byte in digits.bytes().rev() {
        let mut digit = (byte - b'0') as u32;
        if double {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
        double = !double;
    }
    sum % 10 == 0
}

/// Backend selection for an `AuditLedger`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditBackend {
    /// Volatile storage, useful for tests and short-lived headless runs.
    Memory,
    /// Durable SQLite ledger. The database is created if it does not exist.
    Sqlite(PathBuf),
}

enum AuditStorage {
    Memory {
        events: Vec<AuditEvent>,
        checkpoints: Vec<SignedCheckpoint>,
    },
    Sqlite(Connection),
}

impl AuditStorage {
    fn events(&self) -> Result<Vec<AuditEvent>, AuditError> {
        match self {
            Self::Memory { events, .. } => Ok(events.clone()),
            Self::Sqlite(connection) => {
                let mut statement = connection.prepare(
                    "SELECT seq, timestamp_utc, prev_hash, event_hash, actor_id, role, \
                     matter_id, classification, action, policy_decision, tool_name, model_id, \
                     model_digest, input_hashes_json, output_hashes_json, approval_id, outcome \
                     FROM audit_events ORDER BY seq ASC",
                )?;
                let rows = statement.query_map([], row_to_event)?;
                let mut events = Vec::new();
                for row in rows {
                    events.push(row?);
                }
                Ok(events)
            }
        }
    }

    fn checkpoints(&self) -> Result<Vec<SignedCheckpoint>, AuditError> {
        match self {
            Self::Memory { checkpoints, .. } => Ok(checkpoints.clone()),
            Self::Sqlite(connection) => {
                let mut statement = connection.prepare(
                    "SELECT up_to_seq, tip_hash, timestamp_utc, public_key_hex, signature_hex \
                     FROM audit_checkpoints ORDER BY up_to_seq ASC",
                )?;
                let rows = statement.query_map([], row_to_checkpoint)?;
                let mut checkpoints = Vec::new();
                for row in rows {
                    checkpoints.push(row?);
                }
                Ok(checkpoints)
            }
        }
    }

    fn append_event(&mut self, event: &AuditEvent) -> Result<(), AuditError> {
        match self {
            Self::Memory { events, .. } => {
                events.push(event.clone());
                Ok(())
            }
            Self::Sqlite(connection) => {
                connection.execute(
                    "INSERT INTO audit_events (seq, timestamp_utc, prev_hash, event_hash, \
                     actor_id, role, matter_id, classification, action, policy_decision, \
                     tool_name, model_id, model_digest, input_hashes_json, output_hashes_json, \
                     approval_id, outcome) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
                     ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                    params![
                        event.seq as i64,
                        event.timestamp_utc,
                        event.prev_hash,
                        event.event_hash,
                        event.actor_id,
                        event.role,
                        event.matter_id,
                        event.classification,
                        event.action,
                        event.policy_decision,
                        event.tool_name,
                        event.model_id,
                        event.model_digest,
                        serde_json::to_string(&event.input_hashes)?,
                        serde_json::to_string(&event.output_hashes)?,
                        event.approval_id,
                        event.outcome,
                    ],
                )?;
                Ok(())
            }
        }
    }

    fn append_checkpoint(&mut self, checkpoint: &SignedCheckpoint) -> Result<(), AuditError> {
        match self {
            Self::Memory { checkpoints, .. } => {
                checkpoints.push(checkpoint.clone());
                Ok(())
            }
            Self::Sqlite(connection) => {
                connection.execute(
                    "INSERT INTO audit_checkpoints (up_to_seq, tip_hash, timestamp_utc, \
                     public_key_hex, signature_hex) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        checkpoint.up_to_seq as i64,
                        checkpoint.tip_hash,
                        checkpoint.timestamp_utc,
                        checkpoint.public_key_hex,
                        checkpoint.signature_hex,
                    ],
                )?;
                Ok(())
            }
        }
    }
}

fn row_to_event(row: &rusqlite::Row<'_>) -> Result<AuditEvent, rusqlite::Error> {
    let input_hashes_json: String = row.get(13)?;
    let output_hashes_json: String = row.get(14)?;
    // JSON was produced by this crate; a malformed row is a tampered ledger.
    let input_hashes = serde_json::from_str(&input_hashes_json).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            13,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid input_hashes_json in audit ledger",
            )),
        )
    })?;
    let output_hashes = serde_json::from_str(&output_hashes_json).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            14,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid output_hashes_json in audit ledger",
            )),
        )
    })?;
    Ok(AuditEvent {
        seq: row.get::<_, i64>(0)? as u64,
        timestamp_utc: row.get(1)?,
        prev_hash: row.get(2)?,
        event_hash: row.get(3)?,
        actor_id: row.get(4)?,
        role: row.get(5)?,
        matter_id: row.get(6)?,
        classification: row.get(7)?,
        action: row.get(8)?,
        policy_decision: row.get(9)?,
        tool_name: row.get(10)?,
        model_id: row.get(11)?,
        model_digest: row.get(12)?,
        input_hashes,
        output_hashes,
        approval_id: row.get(15)?,
        outcome: row.get(16)?,
    })
}

fn row_to_checkpoint(row: &rusqlite::Row<'_>) -> Result<SignedCheckpoint, rusqlite::Error> {
    Ok(SignedCheckpoint {
        up_to_seq: row.get::<_, i64>(0)? as u64,
        tip_hash: row.get(1)?,
        timestamp_utc: row.get(2)?,
        public_key_hex: row.get(3)?,
        signature_hex: row.get(4)?,
    })
}

fn init_sqlite(path: &Path) -> Result<Connection, AuditError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let connection = Connection::open(path)?;
    connection.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         CREATE TABLE IF NOT EXISTS audit_events (
             seq INTEGER PRIMARY KEY,
             timestamp_utc TEXT NOT NULL,
             prev_hash TEXT NOT NULL,
             event_hash TEXT NOT NULL,
             actor_id TEXT NOT NULL,
             role TEXT NOT NULL,
             matter_id TEXT,
             classification TEXT NOT NULL,
             action TEXT NOT NULL,
             policy_decision TEXT NOT NULL,
             tool_name TEXT,
             model_id TEXT,
             model_digest TEXT,
             input_hashes_json TEXT NOT NULL,
             output_hashes_json TEXT NOT NULL,
             approval_id TEXT,
             outcome TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS audit_checkpoints (
             up_to_seq INTEGER PRIMARY KEY,
             tip_hash TEXT NOT NULL,
             timestamp_utc TEXT NOT NULL,
             public_key_hex TEXT NOT NULL,
             signature_hex TEXT NOT NULL
         );",
    )?;
    Ok(connection)
}

/// Tamper-evident audit ledger. Cloning shares one synchronized backend.
#[derive(Clone)]
pub struct AuditLedger {
    storage: Arc<Mutex<AuditStorage>>,
    signing_key_seed: [u8; ED25519_KEY_BYTES],
    public_key_hex: String,
}

impl fmt::Debug for AuditLedger {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuditLedger")
            .field("public_key_hex", &self.public_key_hex)
            .field("backend", &self.backend_kind())
            .finish_non_exhaustive()
    }
}

impl AuditLedger {
    /// Creates a volatile in-memory ledger with a fresh random signing key.
    pub fn in_memory() -> Result<Self, AuditError> {
        let seed = generate_signing_key_seed()?;
        Self::in_memory_with_signing_key_seed(seed)
    }

    pub fn in_memory_with_signing_key(seed: [u8; ED25519_KEY_BYTES]) -> Result<Self, AuditError> {
        Self::with_backend_and_key(AuditBackend::Memory, seed)
    }

    pub fn in_memory_with_signing_key_seed(
        seed: [u8; ED25519_KEY_BYTES],
    ) -> Result<Self, AuditError> {
        Self::in_memory_with_signing_key(seed)
    }

    pub fn in_memory_with_signing_key_hex(seed_hex: &str) -> Result<Self, AuditError> {
        let seed = decode_signing_key(seed_hex)?;
        Self::in_memory_with_signing_key(seed)
    }

    /// Opens or creates a durable SQLite ledger with a fresh random signing key.
    pub fn sqlite(path: impl AsRef<Path>) -> Result<Self, AuditError> {
        let seed = generate_signing_key_seed()?;
        Self::sqlite_with_signing_key(path, seed)
    }

    /// Alias for [`AuditLedger::sqlite`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AuditError> {
        Self::sqlite(path)
    }

    /// Creates a ledger on the chosen backend with a fresh random signing key.
    pub fn new(backend: AuditBackend) -> Result<Self, AuditError> {
        let seed = generate_signing_key_seed()?;
        Self::with_backend_and_key(backend, seed)
    }

    pub fn sqlite_with_signing_key(
        path: impl AsRef<Path>,
        seed: [u8; ED25519_KEY_BYTES],
    ) -> Result<Self, AuditError> {
        Self::with_backend_and_key(AuditBackend::Sqlite(path.as_ref().to_path_buf()), seed)
    }

    pub fn sqlite_with_signing_key_seed(
        path: impl AsRef<Path>,
        seed: [u8; ED25519_KEY_BYTES],
    ) -> Result<Self, AuditError> {
        Self::sqlite_with_signing_key(path, seed)
    }

    pub fn sqlite_with_signing_key_hex(
        path: impl AsRef<Path>,
        seed_hex: &str,
    ) -> Result<Self, AuditError> {
        let seed = decode_signing_key(seed_hex)?;
        Self::sqlite_with_signing_key(path, seed)
    }

    /// Opens the selected backend with a caller-owned signing key. Reusing the
    /// key is required when reopening a SQLite ledger for an existing chain.
    pub fn with_backend_and_key(
        backend: AuditBackend,
        signing_key_seed: [u8; ED25519_KEY_BYTES],
    ) -> Result<Self, AuditError> {
        let storage = match backend {
            AuditBackend::Memory => AuditStorage::Memory {
                events: Vec::new(),
                checkpoints: Vec::new(),
            },
            AuditBackend::Sqlite(path) => AuditStorage::Sqlite(init_sqlite(&path)?),
        };
        let signing_key = SigningKey::from_bytes(&signing_key_seed);
        let public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());
        Ok(Self {
            storage: Arc::new(Mutex::new(storage)),
            signing_key_seed,
            public_key_hex,
        })
    }

    /// Convenience constructor using a hex-encoded 32-byte signing key seed.
    pub fn with_signing_key_hex(backend: AuditBackend, seed_hex: &str) -> Result<Self, AuditError> {
        let seed = decode_signing_key(seed_hex)?;
        Self::with_backend_and_key(backend, seed)
    }

    /// sha256 hex of the signing seed, for callers that need to persist or
    /// wrap the key in the application secret store. Never logged by this crate.
    pub fn signing_key_seed_hex(&self) -> String {
        hex::encode(self.signing_key_seed)
    }

    pub fn public_key_hex(&self) -> &str {
        &self.public_key_hex
    }

    fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&self.signing_key_seed)
    }

    fn backend_kind(&self) -> &'static str {
        // A poisoned audit mutex must not panic the caller: `backend_kind` only
        // reads a variant tag, and sibling `lock_storage` already maps poison
        // to `AuditError::LockPoisoned`, so recover the guard here too.
        let storage = self
            .storage
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match &*storage {
            AuditStorage::Memory { .. } => "memory",
            AuditStorage::Sqlite(_) => "sqlite",
        }
    }

    fn lock_storage(&self) -> Result<MutexGuard<'_, AuditStorage>, AuditError> {
        self.storage.lock().map_err(|_| AuditError::LockPoisoned)
    }

    /// Appends a validated event and returns the fully chained record.
    pub fn append(&self, event: impl Into<AuditEventInput>) -> Result<AuditEvent, AuditError> {
        let input: AuditEventInput = event.into();
        input.validate()?;

        let storage = &mut *self.lock_storage()?;
        let events = storage.events()?;
        let seq = events
            .last()
            .map(|event| event.seq.saturating_add(1))
            .unwrap_or(1);
        let prev_hash = events
            .last()
            .map(|event| event.event_hash.clone())
            .unwrap_or_else(|| ZERO_HASH.to_string());
        let timestamp_utc = normalize_timestamp(input.timestamp_utc.as_deref())?;

        let mut record = AuditEvent {
            seq,
            timestamp_utc,
            prev_hash,
            event_hash: ZERO_HASH.to_string(),
            actor_id: input.actor_id,
            role: input.role,
            matter_id: input.matter_id,
            classification: input.classification,
            action: input.action,
            policy_decision: input.policy_decision,
            tool_name: input.tool_name,
            model_id: input.model_id,
            model_digest: input.model_digest,
            input_hashes: input.input_hashes,
            output_hashes: input.output_hashes,
            approval_id: input.approval_id,
            outcome: input.outcome,
        };
        record.event_hash = record.compute_event_hash()?;
        storage.append_event(&record)?;
        Ok(record)
    }

    /// Alias for [`AuditLedger::append`], useful at call sites that read better
    /// as `append_event(...)`.
    pub fn append_event(
        &self,
        event: impl Into<AuditEventInput>,
    ) -> Result<AuditEvent, AuditError> {
        self.append(event)
    }

    /// Appends an event from a canonical JSON object. Extra/raw fields are
    /// rejected by `AuditEventInput`'s `deny_unknown_fields` policy.
    pub fn append_json(&self, json: &str) -> Result<AuditEvent, AuditError> {
        let input: AuditEventInput = serde_json::from_str(json)?;
        self.append(input)
    }

    pub fn events(&self) -> Result<Vec<AuditEvent>, AuditError> {
        self.lock_storage()?.events()
    }

    pub fn checkpoints(&self) -> Result<Vec<SignedCheckpoint>, AuditError> {
        self.lock_storage()?.checkpoints()
    }

    pub fn len(&self) -> Result<usize, AuditError> {
        Ok(self.events()?.len())
    }

    pub fn is_empty(&self) -> Result<bool, AuditError> {
        Ok(self.events()?.is_empty())
    }

    pub fn tip_hash(&self) -> Result<String, AuditError> {
        Ok(self
            .events()?
            .last()
            .map(|event| event.event_hash.clone())
            .unwrap_or_else(|| ZERO_HASH.to_string()))
    }

    /// Alias for [`AuditLedger::append`].
    pub fn record_event(
        &self,
        event: impl Into<AuditEventInput>,
    ) -> Result<AuditEvent, AuditError> {
        self.append(event)
    }

    /// Signs the current chain tip.
    pub fn checkpoint(&self) -> Result<SignedCheckpoint, AuditError> {
        let events = self.events()?;
        let up_to_seq = events.len() as u64;
        self.checkpoint_up_to(up_to_seq)
    }

    /// Alias for [`AuditLedger::checkpoint`].
    pub fn sign_checkpoint(&self) -> Result<SignedCheckpoint, AuditError> {
        self.checkpoint()
    }

    /// Signs a specific chain tip. Useful for periodic WORM anchors.
    pub fn checkpoint_up_to(&self, up_to_seq: u64) -> Result<SignedCheckpoint, AuditError> {
        let storage = &mut *self.lock_storage()?;
        let events = storage.events()?;
        if up_to_seq > events.len() as u64 {
            return Err(AuditError::InvalidEvent(format!(
                "cannot checkpoint seq {up_to_seq}: chain has {} events",
                events.len()
            )));
        }
        if storage
            .checkpoints()?
            .iter()
            .any(|checkpoint| checkpoint.up_to_seq == up_to_seq)
        {
            return Err(AuditError::ChainIntegrity(format!(
                "checkpoint for seq {up_to_seq} already exists"
            )));
        }
        let tip_hash = if up_to_seq == 0 {
            ZERO_HASH.to_string()
        } else {
            events[up_to_seq as usize - 1].event_hash.clone()
        };
        let timestamp_utc = normalize_timestamp(None)?;
        let checkpoint =
            SignedCheckpoint::create(up_to_seq, tip_hash, timestamp_utc, &self.signing_key())?;
        storage.append_checkpoint(&checkpoint)?;
        Ok(checkpoint)
    }

    /// Verifies hashes, predecessor links, sequence continuity, and all signed
    /// checkpoints against this ledger's public key.
    pub fn verify_chain(&self) -> Result<AuditVerificationReport, AuditError> {
        let storage = &*self.lock_storage()?;
        let events = storage.events()?;
        let checkpoints = storage.checkpoints()?;
        Ok(verify_event_chain(
            &events,
            &checkpoints,
            Some(&self.public_key_hex),
        ))
    }

    /// Alias for [`AuditLedger::verify_chain`].
    pub fn verify(&self) -> Result<AuditVerificationReport, AuditError> {
        self.verify_chain()
    }
}

/// Deterministic fixtures shared by the chain and export test modules.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) const TEST_KEY_HEX: &str =
        "0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f20";
    pub(crate) const OTHER_KEY_HEX: &str =
        "201f1e1d1c1b1a191817161514131211100f0e0d0c0b0a090807060504030201";

    pub(crate) fn sha256_hex(value: &str) -> String {
        hex::encode(Sha256::digest(value.as_bytes()))
    }

    pub(crate) fn test_input(label: &str) -> AuditEventInput {
        AuditEventInput::new("user-42", "reviewer", "office.write", "success")
            .with_timestamp("2025-01-01T00:00:00Z")
            .with_matter("matter-7")
            .with_classification("confidential")
            .with_policy_decision("allow")
            .with_tool("docx_redline")
            .with_model("inkling-2-mini", &sha256_hex("model-v1"))
            .with_approval("approval-9")
            .add_input_hash(&sha256_hex(&format!("{label}-input")))
            .add_output_hash(&sha256_hex(&format!("{label}-output")))
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn unique_path(extension: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "kotoba-audit-{}.{}",
            uuid::Uuid::new_v4().simple(),
            extension
        ))
    }

    struct TempPath(PathBuf);

    impl TempPath {
        fn new(extension: &str) -> Self {
            Self(unique_path(extension))
        }
    }

    impl Drop for TempPath {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_file(format!("{}-wal", self.0.display()));
            let _ = fs::remove_file(format!("{}-shm", self.0.display()));
        }
    }

    #[test]
    fn valid_chain_verifies_and_hashes_are_deterministic() {
        let ledger = AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        for label in ["alpha", "beta", "gamma"] {
            ledger.append(test_input(label)).expect("append");
        }
        let checkpoint = ledger.checkpoint().expect("checkpoint");

        let report = ledger.verify_chain().expect("verify");
        assert!(report.valid, "errors: {:?}", report.errors);
        assert_eq!(3, report.events_verified);
        assert_eq!(1, report.checkpoints_verified);
        assert_eq!(None, report.first_invalid_seq);

        let events = ledger.events().expect("events");
        assert_eq!(
            vec![1, 2, 3],
            events.iter().map(|e| e.seq).collect::<Vec<_>>()
        );
        assert_eq!(ZERO_HASH, events[0].prev_hash);
        assert_eq!(events[0].event_hash, events[1].prev_hash);
        assert_eq!(events[1].event_hash, events[2].prev_hash);
        assert_ne!(events[0].event_hash, events[1].event_hash);
        assert_ne!(events[1].event_hash, events[2].event_hash);
        for event in &events {
            assert_eq!(64, event.event_hash.len());
            assert!(event.verify_event_hash().expect("hash check"));
        }

        // Same inputs + same explicit timestamps produce byte-identical hashes.
        let replica = AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("replica");
        for label in ["alpha", "beta", "gamma"] {
            replica.append(test_input(label)).expect("replica append");
        }
        assert_eq!(
            ledger.events().expect("events"),
            replica.events().expect("replica events")
        );
        assert_eq!(checkpoint.tip_hash, events[2].event_hash);
    }

    #[test]
    fn tampered_sqlite_event_is_detected() {
        let path = TempPath::new("sqlite");
        let ledger =
            AuditLedger::sqlite_with_signing_key_hex(&path.0, TEST_KEY_HEX).expect("sqlite ledger");
        for label in ["alpha", "beta", "gamma"] {
            ledger.append(test_input(label)).expect("append");
        }
        ledger.checkpoint().expect("checkpoint");

        assert!(ledger.verify_chain().expect("pre-tamper verify").valid);

        let raw = Connection::open(&path.0).expect("open raw db");
        raw.execute(
            "UPDATE audit_events SET action = 'action.tampered' WHERE seq = 2",
            [],
        )
        .expect("tamper event");
        drop(raw);

        let report = ledger.verify_chain().expect("post-tamper verify");
        assert!(!report.valid, "tampering must be detected");
        assert_eq!(Some(2), report.first_invalid_seq);
        assert!(
            report
                .errors
                .iter()
                .any(|error| error.contains("event_hash mismatch")),
            "errors: {:?}",
            report.errors
        );
        assert_eq!(2, report.events_verified);
    }

    #[test]
    fn sequence_gap_is_detected() {
        let path = TempPath::new("sqlite");
        let ledger =
            AuditLedger::sqlite_with_signing_key_hex(&path.0, TEST_KEY_HEX).expect("sqlite ledger");
        for label in ["alpha", "beta", "gamma"] {
            ledger.append(test_input(label)).expect("append");
        }
        let raw = Connection::open(&path.0).expect("open raw db");
        raw.execute("UPDATE audit_events SET seq = 9 WHERE seq = 2", [])
            .expect("create gap");
        drop(raw);

        let report = ledger.verify_chain().expect("verify");
        assert!(!report.valid);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("sequence gap")));
    }

    #[test]
    fn ed25519_checkpoint_signature_verifies_and_rejects_tampering() {
        let ledger = AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        ledger.append(test_input("alpha")).expect("append");
        ledger.append(test_input("beta")).expect("append");
        let checkpoint = ledger.checkpoint().expect("checkpoint");

        assert!(checkpoint.verify_signature().expect("signature"));
        assert!(checkpoint
            .verify_signature_with_public_key(ledger.public_key_hex())
            .expect("trusted key verification"));
        let other_key = SigningKey::from_bytes(&decode_signing_key(OTHER_KEY_HEX).expect("key"));
        let other_public = hex::encode(other_key.verifying_key().to_bytes());
        assert!(!checkpoint
            .verify_signature_with_public_key(&other_public)
            .expect("wrong key verification"));

        let mut tampered = checkpoint.clone();
        tampered.tip_hash = sha256_hex("forged-tip");
        assert!(!tampered
            .verify_signature_with_public_key(ledger.public_key_hex())
            .expect("tampered signature verification"));

        let events = ledger.events().expect("events");
        let report = verify_event_chain(&events, &[tampered], Some(ledger.public_key_hex()));
        assert!(!report.valid);
        assert_eq!(0, report.checkpoints_verified);
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("checkpoint tip mismatch")));
        assert!(report
            .errors
            .iter()
            .any(|error| error.contains("invalid Ed25519")));
    }

    #[test]
    fn sqlite_ledger_reopens_with_the_same_key() {
        let path = TempPath::new("sqlite");
        {
            let ledger = AuditLedger::sqlite_with_signing_key_hex(&path.0, TEST_KEY_HEX)
                .expect("sqlite ledger");
            ledger.append(test_input("alpha")).expect("append");
            ledger.append(test_input("beta")).expect("append");
        }
        let reopened =
            AuditLedger::sqlite_with_signing_key_hex(&path.0, TEST_KEY_HEX).expect("reopen ledger");
        assert_eq!(2, reopened.len().expect("len"));
        reopened
            .append(test_input("gamma"))
            .expect("append after reopen");
        let report = reopened.verify_chain().expect("verify");
        assert!(report.valid, "errors: {:?}", report.errors);
        assert_eq!(3, report.events_verified);
    }

    #[test]
    fn raw_payloads_and_pii_are_rejected() {
        let ledger = AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");

        let mut email_actor = test_input("alpha");
        email_actor.actor_id = "alice@example.com".to_string();
        assert!(ledger.append(email_actor).is_err());

        let mut ssn = test_input("alpha");
        ssn.role = "clinician 123-45-6789".to_string();
        assert!(ledger.append(ssn).is_err());

        let mut raw_body = test_input("alpha");
        raw_body.input_hashes = vec!["Patient's entire document body".to_string()];
        assert!(ledger.append(raw_body).is_err());

        let mut long_prompt = test_input("alpha");
        long_prompt.action = "x".repeat(MAX_TEXT_LEN + 1);
        assert!(ledger.append(long_prompt).is_err());

        let extra_field = serde_json::json!({
            "actor_id": "user-42",
            "role": "reviewer",
            "classification": "internal",
            "action": "read",
            "policy_decision": "allow",
            "input_hashes": [],
            "output_hashes": [],
            "outcome": "success",
            "raw_prompt": "this must never be accepted"
        });
        assert!(serde_json::from_value::<AuditEventInput>(extra_field).is_err());
        assert!(ledger.is_empty().expect("is_empty"));
    }

    #[test]
    fn invalid_timestamps_are_rejected() {
        let mut input = test_input("alpha");
        input.timestamp_utc = Some("not-a-timestamp".to_string());
        assert!(input.validate().is_err());
    }

    #[test]
    fn empty_chain_verifies() {
        let ledger = AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        let report = ledger.verify_chain().expect("verify");
        assert!(report.valid);
        assert_eq!(0, report.events_verified);
    }
}
