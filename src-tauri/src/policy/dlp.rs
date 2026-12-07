//! Deterministic, offline DLP scanning and redaction.
//!
//! No model, network call, or external service participates in this module.
//! Every detector is a compiled regular expression plus (where needed) a
//! deterministic validity check such as the Luhn checksum for payment cards.

use std::cmp::Reverse;

use regex::Regex;
use serde::{Deserialize, Serialize};

pub const REDACTED_SSN: &str = "[REDACTED_SSN]";
pub const REDACTED_MRN: &str = "[REDACTED_MRN]";
pub const REDACTED_DOB: &str = "[REDACTED_DOB]";
pub const REDACTED_PATIENT: &str = "[REDACTED_PATIENT]";
pub const REDACTED_CARD: &str = "[REDACTED_CARD]";
pub const REDACTED_SECRET: &str = "[REDACTED_SECRET]";
pub const REDACTED_CUI: &str = "[REDACTED_CUI]";
pub const REDACTED_EMAIL: &str = "[REDACTED_EMAIL]";
pub const REDACTED_PHONE: &str = "[REDACTED_PHONE]";

/// Categories recognised by the scanner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DlpFindingKind {
    Ssn,
    Mrn,
    Dob,
    PatientName,
    CreditCard,
    ApiKeyOrSecret,
    CuiMarking,
    Email,
    Phone,
}

impl DlpFindingKind {
    pub fn replacement(self) -> &'static str {
        match self {
            Self::Ssn => REDACTED_SSN,
            Self::Mrn => REDACTED_MRN,
            Self::Dob => REDACTED_DOB,
            Self::PatientName => REDACTED_PATIENT,
            Self::CreditCard => REDACTED_CARD,
            Self::ApiKeyOrSecret => REDACTED_SECRET,
            Self::CuiMarking => REDACTED_CUI,
            Self::Email => REDACTED_EMAIL,
            Self::Phone => REDACTED_PHONE,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ssn => "Social Security number",
            Self::Mrn => "medical record number",
            Self::Dob => "date of birth",
            Self::PatientName => "patient name",
            Self::CreditCard => "payment card number",
            Self::ApiKeyOrSecret => "API key or secret",
            Self::CuiMarking => "CUI marking",
            Self::Email => "email address",
            Self::Phone => "phone number",
        }
    }
}

/// Coarse severity used by policy callers to decide whether to fail closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DlpSeverity {
    None,
    Pii,
    Phi,
    Secret,
    Cui,
    Critical,
}

/// One deterministic match in the scanned text. Offsets are byte offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlpFinding {
    pub kind: DlpFindingKind,
    pub start: usize,
    pub end: usize,
    pub matched_text: String,
    pub replacement: String,
}

/// Result of [`DlpScanner::scan`] or [`DlpScanner::redact`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlpReport {
    pub findings: Vec<DlpFinding>,
}

impl DlpReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn has_findings(&self) -> bool {
        !self.is_clean()
    }

    pub fn has_kind(&self, kind: DlpFindingKind) -> bool {
        self.findings.iter().any(|f| f.kind == kind)
    }

    /// Distinct detected kinds, in first-seen order.
    pub fn kinds(&self) -> Vec<DlpFindingKind> {
        let mut kinds = Vec::new();
        for finding in &self.findings {
            if !kinds.contains(&finding.kind) {
                kinds.push(finding.kind);
            }
        }
        kinds
    }

    pub fn severity(&self) -> DlpSeverity {
        let kinds = self.kinds();
        // Mixed sensitive categories are always treated as critical: a single
        // document containing, for example, PHI plus PII must not be scored
        // down to the lower category.
        let has_high_value_category = kinds.iter().any(|kind| {
            matches!(
                kind,
                DlpFindingKind::Ssn
                    | DlpFindingKind::Mrn
                    | DlpFindingKind::Dob
                    | DlpFindingKind::PatientName
                    | DlpFindingKind::ApiKeyOrSecret
                    | DlpFindingKind::CuiMarking
            )
        });
        if kinds.len() >= 2 && has_high_value_category {
            return DlpSeverity::Critical;
        }
        let mut severity = DlpSeverity::None;
        for kind in kinds {
            let kind_severity = match kind {
                DlpFindingKind::Ssn
                | DlpFindingKind::Mrn
                | DlpFindingKind::Dob
                | DlpFindingKind::PatientName => DlpSeverity::Phi,
                DlpFindingKind::CreditCard | DlpFindingKind::Email | DlpFindingKind::Phone => {
                    DlpSeverity::Pii
                }
                DlpFindingKind::ApiKeyOrSecret => DlpSeverity::Secret,
                DlpFindingKind::CuiMarking => DlpSeverity::Cui,
            };
            severity = severity.max(kind_severity);
        }
        severity
    }

    /// Human-readable summary that never includes matched sensitive text.
    pub fn safe_summary(&self) -> String {
        if self.is_clean() {
            return "no DLP findings".to_string();
        }
        let labels: Vec<&str> = self
            .kinds()
            .into_iter()
            .map(DlpFindingKind::label)
            .collect();
        format!("DLP findings: {}", labels.join(", "))
    }
}

#[derive(Debug, Clone)]
struct Detector {
    kind: DlpFindingKind,
    regex: Regex,
}

/// Offline scanner for PII, PHI, secrets, and CUI markings.
#[derive(Debug, Clone)]
pub struct DlpScanner {
    detectors: Vec<Detector>,
}

impl Default for DlpScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl DlpScanner {
    /// Builds all compiled detectors. This is pure computation: no I/O, no
    /// model invocation, and no network access.
    pub fn new() -> Self {
        let definitions: &[(DlpFindingKind, &str)] = &[
            (DlpFindingKind::Ssn, r"\b\d{3}-\d{2}-\d{4}\b"),
            (
                DlpFindingKind::Mrn,
                r"(?i)\b(?:mrn|medical\s+record(?:\s*(?:no\.?|number|#))?|patient\s*id)\s*[:#=]?\s*[A-Z0-9][A-Z0-9-]{3,}\b",
            ),
            (
                DlpFindingKind::Dob,
                r"(?i)\b(?:dob|d\.o\.b\.?|date\s+of\s+birth|birth\s*date|birthdate|born(?:\s+on)?)\s*[:=]?\s*(?:\d{1,2}[/-]\d{1,2}[/-]\d{2,4}|\d{4}-\d{2}-\d{2}|(?:jan|feb|mar|apr|may|jun|jul|aug|sep|sept|oct|nov|dec)[a-z]*\.?\s+\d{1,2},?\s+\d{4})\b",
            ),
            (
                DlpFindingKind::PatientName,
                r"(?i)\b(?:patient(?:\s+name)?|pt\.?)\s*[:=]\s*[A-Z][a-z]+(?:\s+[A-Z][a-z]+){1,2}\b",
            ),
            (DlpFindingKind::CreditCard, r"\b\d(?:[ -]?\d){12,18}\b"),
            (
                DlpFindingKind::ApiKeyOrSecret,
                r#"(?i)\b(?:api[_-]?key|apikey|secret|client[_-]?secret|access[_-]?token|auth[_-]?token|password|passwd|pwd)\s*[:=]\s*["']?[A-Za-z0-9_\-/.+=]{8,}["']?"#,
            ),
            (DlpFindingKind::ApiKeyOrSecret, r"\bsk-[A-Za-z0-9_-]{16,}\b"),
            (DlpFindingKind::ApiKeyOrSecret, r"\bAKIA[0-9A-Z]{16}\b"),
            (
                DlpFindingKind::ApiKeyOrSecret,
                r"\bgh[pousr]_[A-Za-z0-9]{20,}\b",
            ),
            (
                DlpFindingKind::ApiKeyOrSecret,
                r"(?i)\bBearer\s+[A-Za-z0-9._\-+/=]{16,}\b",
            ),
            (
                DlpFindingKind::CuiMarking,
                r"(?i)\b(?:cui(?:\s*//\s*[A-Z0-9/_-]+)?|controlled\s+unclassified\s+information)\b",
            ),
            (
                DlpFindingKind::Email,
                r"(?i)\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b",
            ),
            (
                DlpFindingKind::Phone,
                r"(?:\+?1[-.\s]?)?(?:\(\d{3}\)|\b\d{3})[-.\s]\d{3}[-.\s]\d{4}\b",
            ),
            (
                DlpFindingKind::Phone,
                r"\+\d{1,3}[-\s]?\d{2,4}[-\s]?\d{3,4}[-\s]?\d{3,4}\b",
            ),
        ];

        let detectors = definitions
            .iter()
            .map(|(kind, pattern)| Detector {
                kind: *kind,
                regex: Regex::new(pattern).expect("built-in DLP regex must compile"),
            })
            .collect();

        Self { detectors }
    }

    /// Scans text and returns every non-overlapping finding.
    pub fn scan(&self, text: &str) -> DlpReport {
        let mut findings = Vec::new();

        for detector in &self.detectors {
            for matched in detector.regex.find_iter(text) {
                if !detector_accepts(detector.kind, matched.as_str()) {
                    continue;
                }
                let start = matched.start();
                let end = matched.end();
                if findings
                    .iter()
                    .any(|existing: &DlpFinding| start < existing.end && end > existing.start)
                {
                    continue;
                }
                findings.push(DlpFinding {
                    kind: detector.kind,
                    start,
                    end,
                    matched_text: matched.as_str().to_string(),
                    replacement: detector.kind.replacement().to_string(),
                });
            }
        }

        findings.sort_by_key(|finding| (finding.start, Reverse(finding.end)));
        DlpReport { findings }
    }

    /// Returns redacted text together with the report that produced it.
    pub fn redact(&self, text: &str) -> (String, DlpReport) {
        let report = self.scan(text);
        if report.is_clean() {
            return (text.to_string(), report);
        }

        let mut redacted = String::with_capacity(text.len() + 64);
        let mut cursor = 0usize;
        for finding in &report.findings {
            if finding.start < cursor || finding.end > text.len() {
                continue;
            }
            redacted.push_str(&text[cursor..finding.start]);
            redacted.push_str(&finding.replacement);
            cursor = finding.end;
        }
        redacted.push_str(&text[cursor..]);
        (redacted, report)
    }
}

fn detector_accepts(kind: DlpFindingKind, matched: &str) -> bool {
    match kind {
        DlpFindingKind::CreditCard => {
            let digits: String = matched.chars().filter(|c| c.is_ascii_digit()).collect();
            luhn_valid(&digits)
        }
        // A bare CUI marking in ordinary prose is still a marking that must
        // be gated; all other detectors are already specific enough.
        _ => true,
    }
}

fn luhn_valid(digits: &str) -> bool {
    if digits.len() < 13 || digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut sum = 0u32;
    let mut double = false;
    for byte in digits.bytes().rev() {
        let mut value = (byte - b'0') as u32;
        if double {
            value *= 2;
            if value > 9 {
                value -= 9;
            }
        }
        sum += value;
        double = !double;
    }
    sum % 10 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_redacts_ssn() {
        let text = "Patient record: 123-45-6789 was reviewed.";
        let (redacted, report) = DlpScanner::new().redact(text);
        assert!(report.has_kind(DlpFindingKind::Ssn));
        assert!(redacted.contains(REDACTED_SSN));
        assert!(!redacted.contains("123-45-6789"));
        assert_eq!(report.severity(), DlpSeverity::Phi);
    }

    #[test]
    fn detects_mrn_and_patient_id() {
        let scanner = DlpScanner::new();
        let report = scanner.scan("MRN: A123456 and Patient ID 998877 are linked.");
        assert_eq!(
            report
                .findings
                .iter()
                .filter(|f| f.kind == DlpFindingKind::Mrn)
                .count(),
            2
        );
        assert!(scanner.redact("MRN: A123456").0.contains(REDACTED_MRN));
    }

    #[test]
    fn detects_dob_formats_and_patient_name() {
        let scanner = DlpScanner::new();
        let report = scanner.scan(
            "DOB: 01/23/1970; date of birth 1985-04-12; Patient: Jane Doe; born March 3, 1990.",
        );
        assert!(
            report
                .findings
                .iter()
                .filter(|f| f.kind == DlpFindingKind::Dob)
                .count()
                >= 3
        );
        assert!(report.has_kind(DlpFindingKind::PatientName));
        let (redacted, _) = scanner.redact("Patient: Jane Doe, DOB: 01/23/1970");
        assert!(redacted.contains(REDACTED_PATIENT));
        assert!(redacted.contains(REDACTED_DOB));
    }

    #[test]
    fn detects_luhn_valid_credit_card_and_redacts_it() {
        let scanner = DlpScanner::new();
        let report = scanner.scan("Card 4111 1111 1111 1111 expires soon.");
        assert!(report.has_kind(DlpFindingKind::CreditCard));
        assert!(!scanner
            .scan("Card 4111 1111 1111 1112")
            .has_kind(DlpFindingKind::CreditCard));
        let (redacted, _) = scanner.redact("Card 4111-1111-1111-1111");
        assert!(redacted.contains(REDACTED_CARD));
        assert!(!redacted.contains("4111-1111-1111-1111"));
    }

    #[test]
    fn detects_api_keys_secrets_and_bearer_tokens() {
        let scanner = DlpScanner::new();
        let report = scanner.scan(
            "api_key = \"abcdef1234567890\"\nsk-abcdefghijklmnopqrstuvwxyz012345\nAKIAABCDEFGHIJKLMNOP\nghp_abcdefghijklmnopqrstuvwxyz0123456789\nAuthorization: Bearer abcdefghijklmnop123456\npassword: hunter2secret",
        );
        assert_eq!(
            report
                .findings
                .iter()
                .filter(|f| f.kind == DlpFindingKind::ApiKeyOrSecret)
                .count(),
            6
        );
        let (redacted, _) = scanner.redact("api_key=abcdef1234567890");
        assert!(redacted.contains(REDACTED_SECRET));
        assert!(!redacted.contains("abcdef1234567890"));
    }

    #[test]
    fn detects_cui_markings() {
        let scanner = DlpScanner::new();
        let report = scanner.scan("//CUI//SP-EXPT Controlled Unclassified Information");
        assert!(
            report
                .findings
                .iter()
                .filter(|f| f.kind == DlpFindingKind::CuiMarking)
                .count()
                >= 2
        );
        let (redacted, _) = scanner.redact("Document marking: CUI//SP-EXPT");
        assert!(redacted.contains(REDACTED_CUI));
    }

    #[test]
    fn detects_email_and_phone_pii() {
        let scanner = DlpScanner::new();
        let report = scanner.scan("Contact jane.doe@example.com or (415) 555-0134 today.");
        assert!(report.has_kind(DlpFindingKind::Email));
        assert!(report.has_kind(DlpFindingKind::Phone));
        let (redacted, _) = scanner.redact("jane.doe@example.com (415) 555-0134");
        assert!(redacted.contains(REDACTED_EMAIL));
        assert!(redacted.contains(REDACTED_PHONE));
    }

    #[test]
    fn redacts_multiple_findings_without_overlap_or_raw_leakage() {
        let scanner = DlpScanner::new();
        let input = "SSN 123-45-6789, email jane@example.com, card 4111111111111111.";
        let (redacted, report) = scanner.redact(input);
        assert_eq!(report.findings.len(), 3);
        for finding in &report.findings {
            assert!(!redacted.contains(&finding.matched_text));
        }
        assert!(redacted.contains(REDACTED_SSN));
        assert!(redacted.contains(REDACTED_EMAIL));
        assert!(redacted.contains(REDACTED_CARD));
        assert_eq!(report.severity(), DlpSeverity::Critical);
    }

    #[test]
    fn clean_text_is_unchanged() {
        let scanner = DlpScanner::new();
        let text = "Quarterly revenue increased by 4.2 percent.";
        let (redacted, report) = scanner.redact(text);
        assert!(report.is_clean());
        assert_eq!(redacted, text);
        assert_eq!(report.severity(), DlpSeverity::None);
        assert_eq!(report.safe_summary(), "no DLP findings");
    }

    #[test]
    fn findings_are_sorted_and_non_overlapping() {
        let report = DlpScanner::new().scan("123-45-6789 jane@example.com 4111111111111111");
        assert_eq!(report.findings.len(), 3);
        for pair in report.findings.windows(2) {
            assert!(pair[0].end <= pair[1].start);
        }
    }
}
