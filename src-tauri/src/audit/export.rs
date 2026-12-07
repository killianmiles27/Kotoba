//! SIEM/WORM JSONL bundle export and standalone verification.
//!
//! A bundle is a newline-delimited sequence of canonical JSON records:
//!
//! 1. one `header` record with counts, chain tip, and signing public key;
//! 2. one `event` record per canonical audit event;
//! 3. one `checkpoint` record per Ed25519 checkpoint;
//! 4. one `trailer` record containing a SHA-256 digest of all prior lines.
//!
//! The event records are flat (the event fields sit next to `record_type`) so
//! the same file can be ingested by a SIEM, while the header/trailer and signed
//! checkpoints make it suitable as a WORM export artifact.

use crate::audit::chain::{
    canonical_json, validate_public_key_hex, verify_event_chain, AuditError, AuditEvent,
    AuditLedger, AuditVerificationReport, SignedCheckpoint, ZERO_HASH,
};
use serde::de::Error as DeError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

pub const BUNDLE_VERSION: u32 = 1;
pub const BUNDLE_KIND: &str = "kotoba_siem_worm_jsonl";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleHeader {
    pub bundle_version: u32,
    pub bundle_kind: String,
    pub exported_at_utc: String,
    pub event_count: usize,
    pub checkpoint_count: usize,
    pub event_tip_hash: String,
    pub signing_public_key_hex: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleTrailer {
    pub bundle_digest: String,
    pub event_count: usize,
    pub checkpoint_count: usize,
}

const HEADER_FIELDS: &[&str] = &[
    "record_type",
    "bundle_version",
    "bundle_kind",
    "exported_at_utc",
    "event_count",
    "checkpoint_count",
    "event_tip_hash",
    "signing_public_key_hex",
];
const EVENT_FIELDS: &[&str] = &[
    "record_type",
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
    "input_hashes",
    "output_hashes",
    "approval_id",
    "outcome",
];
const CHECKPOINT_FIELDS: &[&str] = &[
    "record_type",
    "up_to_seq",
    "tip_hash",
    "timestamp_utc",
    "public_key_hex",
    "signature_hex",
];
const TRAILER_FIELDS: &[&str] =
    &["record_type", "bundle_digest", "event_count", "checkpoint_count"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "record_type", rename_all = "snake_case")]
pub enum JsonlRecord {
    Header {
        #[serde(flatten)]
        header: BundleHeader,
    },
    Event {
        #[serde(flatten)]
        event: AuditEvent,
    },
    Checkpoint {
        #[serde(flatten)]
        checkpoint: SignedCheckpoint,
    },
    Trailer {
        #[serde(flatten)]
        trailer: BundleTrailer,
    },
}

/// Internal wire type. The public `JsonlRecord` has a custom deserializer that
/// rejects unknown fields; serde's `flatten` alone would silently discard raw
/// payload fields such as `document_body`.
#[derive(Deserialize)]
#[serde(tag = "record_type", rename_all = "snake_case")]
enum JsonlRecordWire {
    Header {
        #[serde(flatten)]
        header: BundleHeader,
    },
    Event {
        #[serde(flatten)]
        event: AuditEvent,
    },
    Checkpoint {
        #[serde(flatten)]
        checkpoint: SignedCheckpoint,
    },
    Trailer {
        #[serde(flatten)]
        trailer: BundleTrailer,
    },
}

impl<'de> Deserialize<'de> for JsonlRecord {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let object = value
            .as_object()
            .ok_or_else(|| D::Error::custom("JSONL record must be a JSON object"))?;
        let record_type = object
            .get("record_type")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| D::Error::custom("JSONL record is missing record_type"))?;
        let allowed: &[&str] = match record_type {
            "header" => HEADER_FIELDS,
            "event" => EVENT_FIELDS,
            "checkpoint" => CHECKPOINT_FIELDS,
            "trailer" => TRAILER_FIELDS,
            other => return Err(D::Error::custom(format!("unknown record_type: {other}"))),
        };
        if let Some(unknown) = object
            .keys()
            .find(|key| !allowed.contains(&key.as_str()))
        {
            return Err(D::Error::custom(format!(
                "unknown field '{unknown}' in {record_type} record; raw payloads are not permitted"
            )));
        }

        let wire: JsonlRecordWire =
            serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(match wire {
            JsonlRecordWire::Header { header } => Self::Header { header },
            JsonlRecordWire::Event { event } => Self::Event { event },
            JsonlRecordWire::Checkpoint { checkpoint } => Self::Checkpoint { checkpoint },
            JsonlRecordWire::Trailer { trailer } => Self::Trailer { trailer },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleSummary {
    pub path: std::path::PathBuf,
    pub event_count: usize,
    pub checkpoint_count: usize,
    pub bundle_digest: String,
}

fn canonical_line<T: Serialize>(record: &T) -> Result<String, AuditError> {
    let bytes = canonical_json(record)?;
    Ok(String::from_utf8(bytes)
        .map_err(|_| AuditError::InvalidEvent("canonical JSON must be UTF-8".to_string()))?)
}

fn bundle_digest(lines: &[String]) -> String {
    let mut hasher = Sha256::new();
    for line in lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

/// Exports the current ledger as a self-verifying SIEM/WORM JSONL bundle.
pub fn export_jsonl_bundle(
    ledger: &AuditLedger,
    path: impl AsRef<Path>,
) -> Result<BundleSummary, AuditError> {
    let path = path.as_ref().to_path_buf();
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let events = ledger.events()?;
    let checkpoints = ledger.checkpoints()?;
    let event_count = events.len();
    let checkpoint_count = checkpoints.len();
    let event_tip_hash = events
        .last()
        .map(|event| event.event_hash.clone())
        .unwrap_or_else(|| ZERO_HASH.to_string());

    let header = JsonlRecord::Header {
        header: BundleHeader {
            bundle_version: BUNDLE_VERSION,
            bundle_kind: BUNDLE_KIND.to_string(),
            exported_at_utc: chrono::Utc::now().to_rfc3339_opts(
                chrono::SecondsFormat::Millis,
                true,
            ),
            event_count,
            checkpoint_count,
            event_tip_hash,
            signing_public_key_hex: ledger.public_key_hex().to_string(),
        },
    };

    let mut lines = vec![canonical_line(&header)?];
    for event in &events {
        lines.push(canonical_line(&JsonlRecord::Event {
            event: event.clone(),
        })?);
    }
    for checkpoint in &checkpoints {
        lines.push(canonical_line(&JsonlRecord::Checkpoint {
            checkpoint: checkpoint.clone(),
        })?);
    }

    let digest = bundle_digest(&lines);
    let trailer = JsonlRecord::Trailer {
        trailer: BundleTrailer {
            bundle_digest: digest.clone(),
            event_count,
            checkpoint_count,
        },
    };
    lines.push(canonical_line(&trailer)?);

    let file = File::create(&path)?;
    let mut writer = BufWriter::new(file);
    for line in &lines {
        writer.write_all(line.as_bytes())?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;

    Ok(BundleSummary {
        path,
        event_count,
        checkpoint_count,
        bundle_digest: digest,
    })
}

/// SIEM-oriented alias for [`export_jsonl_bundle`].
pub fn export_siem_jsonl(
    ledger: &AuditLedger,
    path: impl AsRef<Path>,
) -> Result<BundleSummary, AuditError> {
    export_jsonl_bundle(ledger, path)
}

/// WORM-oriented alias for [`export_jsonl_bundle`].
pub fn export_worm_bundle(
    ledger: &AuditLedger,
    path: impl AsRef<Path>,
) -> Result<BundleSummary, AuditError> {
    export_jsonl_bundle(ledger, path)
}

/// Standalone verifier: no live database or private key is needed. The caller
/// supplies the trusted Ed25519 checkpoint public key in lowercase hex.
///
/// Structural tampering, bundle digest changes, hash-chain breaks, and invalid
/// checkpoint signatures are returned as `Ok(report)` with `valid == false`.
/// Only I/O failures and an invalid caller key produce `Err`.
pub fn verify_jsonl_bundle(
    path: impl AsRef<Path>,
    pubkey_hex: &str,
) -> Result<AuditVerificationReport, AuditError> {
    let trusted_key = validate_public_key_hex(pubkey_hex)?;
    let contents = fs::read_to_string(path.as_ref())?;
    let raw_lines: Vec<&str> = contents
        .split_terminator('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut report = AuditVerificationReport {
        valid: true,
        ..AuditVerificationReport::default()
    };

    if raw_lines.is_empty() {
        report.valid = false;
        report.errors.push("bundle is empty".to_string());
        return Ok(report);
    }

    let mut records: Vec<JsonlRecord> = Vec::with_capacity(raw_lines.len());
    for (index, line) in raw_lines.iter().enumerate() {
        match serde_json::from_str::<JsonlRecord>(line) {
            Ok(record) => records.push(record),
            Err(error) => {
                report.valid = false;
                report.errors.push(format!(
                    "invalid JSONL record at line {}: {error}",
                    index + 1
                ));
            }
        }
    }

    let header = records.first().and_then(|record| match record {
        JsonlRecord::Header { header } => Some(header),
        _ => None,
    });
    if header.is_none() {
        report.valid = false;
        report.errors.push("bundle must start with a header record".to_string());
    }

    let trailer = records.last().and_then(|record| match record {
        JsonlRecord::Trailer { trailer } => Some(trailer),
        _ => None,
    });
    if trailer.is_none() {
        report.valid = false;
        report.errors.push("bundle must end with a trailer record".to_string());
    }

    let mut events = Vec::new();
    let mut checkpoints = Vec::new();
    for (index, record) in records.iter().enumerate() {
        match record {
            JsonlRecord::Header { .. } if index != 0 => {
                report.valid = false;
                report.errors.push(format!("unexpected header at line {}", index + 1));
            }
            JsonlRecord::Trailer { .. } if index + 1 != records.len() => {
                report.valid = false;
                report.errors.push(format!("unexpected trailer at line {}", index + 1));
            }
            JsonlRecord::Event { event } => events.push(event.clone()),
            JsonlRecord::Checkpoint { checkpoint } => checkpoints.push(checkpoint.clone()),
            _ => {}
        }
    }

    if let Some(header) = header {
        if header.bundle_version != BUNDLE_VERSION {
            report.valid = false;
            report
                .errors
                .push(format!("unsupported bundle version {}", header.bundle_version));
        }
        if header.bundle_kind != BUNDLE_KIND {
            report.valid = false;
            report
                .errors
                .push(format!("unexpected bundle kind {}", header.bundle_kind));
        }
        if header.event_count != events.len() {
            report.valid = false;
            report.errors.push(format!(
                "header event count {} does not match {} event records",
                header.event_count,
                events.len()
            ));
        }
        if header.checkpoint_count != checkpoints.len() {
            report.valid = false;
            report.errors.push(format!(
                "header checkpoint count {} does not match {} checkpoint records",
                header.checkpoint_count,
                checkpoints.len()
            ));
        }
        if header.signing_public_key_hex.to_ascii_lowercase() != trusted_key {
            report.valid = false;
            report.errors.push(
                "bundle signing key does not match the caller-supplied trusted key".to_string(),
            );
        }
    }

    if let Some(trailer) = trailer {
        if trailer.event_count != events.len() || trailer.checkpoint_count != checkpoints.len() {
            report.valid = false;
            report.errors.push("trailer counts do not match bundle records".to_string());
        }
        // The digest covers every line before the trailer, exactly as written.
        let content_lines: Vec<String> = raw_lines
            .iter()
            .take(raw_lines.len().saturating_sub(1))
            .map(|line| (*line).to_string())
            .collect();
        let computed = bundle_digest(&content_lines);
        if trailer.bundle_digest.to_ascii_lowercase() != computed {
            report.valid = false;
            report
                .errors
                .push("bundle digest mismatch: WORM export was modified".to_string());
        }
    }

    let chain_report = verify_event_chain(&events, &checkpoints, Some(&trusted_key));
    report.events_verified = chain_report.events_verified;
    report.checkpoints_verified = chain_report.checkpoints_verified;
    if report.first_invalid_seq.is_none() {
        report.first_invalid_seq = chain_report.first_invalid_seq;
    }
    report.errors.extend(chain_report.errors);
    if !chain_report.valid {
        report.valid = false;
    }

    Ok(report)
}

/// Alias for integrations that describe the bundle as a SIEM export.
pub fn verify_siem_bundle(
    path: impl AsRef<Path>,
    pubkey_hex: &str,
) -> Result<AuditVerificationReport, AuditError> {
    verify_jsonl_bundle(path, pubkey_hex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::chain::test_support::{sha256_hex, test_input, TEST_KEY_HEX};
    use crate::audit::chain::{AuditEvent, AuditLedger};
    use std::fs;
    use std::path::PathBuf;

    fn temp_jsonl_path() -> PathBuf {
        std::env::temp_dir().join(format!(
            "kotoba-audit-export-{}.jsonl",
            uuid::Uuid::new_v4().simple()
        ))
    }

    struct TempFile(PathBuf);

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    #[test]
    fn jsonl_bundle_round_trip_verifies() {
        let path = TempFile(temp_jsonl_path());
        let ledger =
            AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        for label in ["alpha", "beta", "gamma"] {
            ledger.append(test_input(label)).expect("append");
        }
        ledger.checkpoint().expect("checkpoint");

        let summary = export_jsonl_bundle(&ledger, &path.0).expect("export");
        assert_eq!(3, summary.event_count);
        assert_eq!(1, summary.checkpoint_count);
        assert_eq!(64, summary.bundle_digest.len());

        let raw = fs::read_to_string(&path.0).expect("read bundle");
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(6, lines.len(), "header + 3 events + checkpoint + trailer");
        assert!(lines[0].contains("\"record_type\":\"header\""));
        assert!(lines[1].contains("\"record_type\":\"event\""));
        assert!(lines[1].contains("\"actor_id\":\"user-42\""));
        assert!(lines[4].contains("\"record_type\":\"checkpoint\""));
        assert!(lines[5].contains("\"record_type\":\"trailer\""));

        let report = verify_jsonl_bundle(&path.0, ledger.public_key_hex()).expect("verify");
        assert!(report.valid, "errors: {:?}", report.errors);
        assert_eq!(3, report.events_verified);
        assert_eq!(1, report.checkpoints_verified);
    }

    #[test]
    fn tampered_jsonl_bundle_is_detected() {
        let path = TempFile(temp_jsonl_path());
        let ledger =
            AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        for label in ["alpha", "beta"] {
            ledger.append(test_input(label)).expect("append");
        }
        ledger.checkpoint().expect("checkpoint");
        export_jsonl_bundle(&ledger, &path.0).expect("export");

        let raw = fs::read_to_string(&path.0).expect("read bundle");
        let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
        let event_line: serde_json::Value =
            serde_json::from_str(&lines[2]).expect("parse second event");
        assert!(event_line["record_type"] == "event");
        let mut event = event_line;
        event["action"] = serde_json::Value::String("action.tampered".to_string());
        lines[2] = serde_json::to_string(&event).expect("serialize tampered event");
        fs::write(&path.0, format!("{}\n", lines.join("\n"))).expect("write tampered bundle");

        let report = verify_jsonl_bundle(&path.0, ledger.public_key_hex()).expect("verify");
        assert!(!report.valid, "tampered bundle must fail verification");
        assert_eq!(Some(2), report.first_invalid_seq);
        assert!(
            report
                .errors
                .iter()
                .any(|error| error.contains("bundle digest mismatch"))
        );
        assert!(
            report
                .errors
                .iter()
                .any(|error| error.contains("event_hash mismatch"))
        );
    }

    #[test]
    fn forged_checkpoint_in_bundle_is_detected() {
        let path = TempFile(temp_jsonl_path());
        let ledger =
            AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        ledger.append(test_input("alpha")).expect("append");
        ledger.checkpoint().expect("checkpoint");
        export_jsonl_bundle(&ledger, &path.0).expect("export");

        let raw = fs::read_to_string(&path.0).expect("read bundle");
        let mut lines: Vec<String> = raw.lines().map(str::to_string).collect();
        let mut checkpoint: serde_json::Value =
            serde_json::from_str(&lines[2]).expect("parse checkpoint");
        checkpoint["tip_hash"] = serde_json::Value::String(sha256_hex("forged"));
        lines[2] = serde_json::to_string(&checkpoint).expect("serialize forged checkpoint");
        fs::write(&path.0, format!("{}\n", lines.join("\n"))).expect("write forged bundle");

        let report = verify_jsonl_bundle(&path.0, ledger.public_key_hex()).expect("verify");
        assert!(!report.valid);
        assert_eq!(0, report.checkpoints_verified);
        assert!(
            report
                .errors
                .iter()
                .any(|error| error.contains("invalid Ed25519"))
        );
    }

    #[test]
    fn bundle_requires_the_trusted_public_key() {
        let path = TempFile(temp_jsonl_path());
        let ledger =
            AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        ledger.append(test_input("alpha")).expect("append");
        ledger.checkpoint().expect("checkpoint");
        export_jsonl_bundle(&ledger, &path.0).expect("export");

        let wrong_key = "201f1e1d1c1b1a191817161514131211100f0e0d0c0b0a090807060504030201";
        let report = verify_jsonl_bundle(&path.0, wrong_key).expect("verify");
        assert!(!report.valid);
        assert!(
            report
                .errors
                .iter()
                .any(|error| error.contains("trusted key"))
        );
    }

    #[test]
    fn canonical_event_records_are_reparseable() {
        let ledger =
            AuditLedger::in_memory_with_signing_key_hex(TEST_KEY_HEX).expect("ledger");
        let event = ledger.append(test_input("alpha")).expect("append");
        let line = canonical_line(&JsonlRecord::Event {
            event: event.clone(),
        })
        .expect("canonical line");
        let parsed: JsonlRecord = serde_json::from_str(&line).expect("parse record");
        match parsed {
            JsonlRecord::Event { event: parsed_event } => {
                assert_eq!(event, parsed_event);
            }
            _ => panic!("expected event record"),
        }
        let raw_payload = serde_json::json!({
            "record_type": "event",
            "seq": 1,
            "timestamp_utc": "2025-01-01T00:00:00Z",
            "prev_hash": "0",
            "event_hash": "0",
            "actor_id": "user-42",
            "role": "reviewer",
            "matter_id": null,
            "classification": "internal",
            "action": "read",
            "policy_decision": "allow",
            "tool_name": null,
            "model_id": null,
            "model_digest": null,
            "input_hashes": [],
            "output_hashes": [],
            "approval_id": null,
            "outcome": "success",
            "document_body": "raw PII must not be accepted"
        });
        assert!(serde_json::from_value::<JsonlRecord>(raw_payload).is_err());
        let _: &AuditEvent = &event;
    }

    #[test]
    fn malformed_bundle_is_reported_invalid() {
        let path = TempFile(temp_jsonl_path());
        fs::write(&path.0, "not json\n").expect("write invalid bundle");
        let report =
            verify_jsonl_bundle(&path.0, TEST_KEY_HEX).expect("verifier handles malformed bundles");
        assert!(!report.valid);
        assert!(report.errors.iter().any(|error| error.contains("invalid JSONL")));
    }
}
