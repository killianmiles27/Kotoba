//! Immutable source snapshots and deterministic claim verification.
//!
//! Everything in this module is intentionally free of model calls: the LLM is
//! an untrusted planner, and citations are accepted only after a deterministic
//! check against a matter-scoped, content-addressed evidence pool.

pub mod ingest;
pub mod verifier;

pub use ingest::{EvidenceStore, IngestRequest};
pub use verifier::{
    verify_factual_ledger, ClaimVerifier, LeakFinding, LeakReport, VerificationConfig,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io;

/// Stable, format-aware pointer into an immutable source snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceAnchor {
    Pdf {
        page: u32,
        paragraph_idx: u32,
        bbox: Option<[f32; 4]>,
    },
    Docx {
        paragraph_idx: u32,
        section: Option<String>,
    },
    Xlsx {
        sheet: String,
        cell_range: String,
    },
    Pptx {
        slide_idx: u32,
        shape_id: String,
    },
    Url {
        url: String,
        offset: usize,
    },
}

impl SourceAnchor {
    /// Human-readable format tag, useful in verification details and UI.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Pdf { .. } => "pdf",
            Self::Docx { .. } => "docx",
            Self::Xlsx { .. } => "xlsx",
            Self::Pptx { .. } => "pptx",
            Self::Url { .. } => "url",
        }
    }

    /// Whether a claim anchor resolves to the same source location as an
    /// indexed anchor. A less-specific claim anchor (for example, no bbox)
    /// matches a more-specific indexed anchor, never the reverse.
    pub fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Pdf {
                    page,
                    paragraph_idx,
                    bbox,
                },
                Self::Pdf {
                    page: other_page,
                    paragraph_idx: other_paragraph_idx,
                    bbox: other_bbox,
                },
            ) => {
                page == other_page
                    && paragraph_idx == other_paragraph_idx
                    && bbox_compatible(bbox.as_ref(), other_bbox.as_ref())
            }
            (
                Self::Docx {
                    paragraph_idx,
                    section,
                },
                Self::Docx {
                    paragraph_idx: other_paragraph_idx,
                    section: other_section,
                },
            ) => {
                paragraph_idx == other_paragraph_idx
                    && optional_text_matches(section.as_deref(), other_section.as_deref())
            }
            (
                Self::Xlsx { sheet, cell_range },
                Self::Xlsx {
                    sheet: other_sheet,
                    cell_range: other_cell_range,
                },
            ) => {
                sheet.trim().eq_ignore_ascii_case(other_sheet.trim())
                    && cell_ranges_overlap(cell_range, other_cell_range)
            }
            (
                Self::Pptx {
                    slide_idx,
                    shape_id,
                },
                Self::Pptx {
                    slide_idx: other_slide_idx,
                    shape_id: other_shape_id,
                },
            ) => slide_idx == other_slide_idx && shape_id.trim() == other_shape_id.trim(),
            (
                Self::Url { url, offset },
                Self::Url {
                    url: other_url,
                    offset: other_offset,
                },
            ) => urls_equal(url, other_url) && offset == other_offset,
            _ => false,
        }
    }
}

fn bbox_compatible(claim: Option<&[f32; 4]>, indexed: Option<&[f32; 4]>) -> bool {
    match (claim, indexed) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(a), Some(b)) => a
            .iter()
            .zip(b.iter())
            .all(|(left, right)| (left - right).abs() <= 0.75),
    }
}

fn optional_text_matches(claim: Option<&str>, indexed: Option<&str>) -> bool {
    match (claim, indexed) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(a), Some(b)) => a.trim() == b.trim(),
    }
}

fn urls_equal(left: &str, right: &str) -> bool {
    let trim = |value: &str| {
        value
            .trim()
            .trim_end_matches('/')
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .to_ascii_lowercase()
    };
    trim(left) == trim(right)
}

/// Parse an Excel-style cell reference such as `B12`.
fn parse_cell_ref(value: &str) -> Option<(u32, u32)> {
    let value = value.trim().replace('$', "");
    let split = value.find(|c: char| c.is_ascii_digit())?;
    let (columns, row) = value.split_at(split);
    if columns.is_empty() || row.is_empty() || !columns.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut column = 0_u32;
    for byte in columns.bytes() {
        column = column
            .checked_mul(26)?
            .checked_add((byte.to_ascii_uppercase() - b'A') as u32 + 1)?;
    }
    Some((column, row.parse().ok()?))
}

fn parse_cell_range(value: &str) -> Option<(u32, u32, u32, u32)> {
    let value = value.trim().replace('$', "");
    let mut parts = value.split(':');
    let first = parse_cell_ref(parts.next()?)?;
    let second = match parts.next() {
        Some(part) => parse_cell_ref(part)?,
        None => first,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((
        first.0.min(second.0),
        first.1.min(second.1),
        first.0.max(second.0),
        first.1.max(second.1),
    ))
}

fn cell_ranges_overlap(claim: &str, indexed: &str) -> bool {
    if claim.trim().eq_ignore_ascii_case(indexed.trim()) {
        return true;
    }
    match (parse_cell_range(claim), parse_cell_range(indexed)) {
        (Some((a_min_col, a_min_row, a_max_col, a_max_row)), Some((b_min_col, b_min_row, b_max_col, b_max_row))) => {
            a_min_col <= b_max_col
                && a_max_col >= b_min_col
                && a_min_row <= b_max_row
                && a_max_row >= b_min_row
        }
        _ => false,
    }
}

/// One searchable, anchored slice of an immutable source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexedSpan {
    pub anchor: SourceAnchor,
    pub text: String,
    /// Byte offsets into [`ImmutableSource::content_text`].
    pub start_byte: usize,
    pub end_byte: usize,
    /// Precomputed numeric value for spreadsheet/table cells, when present.
    pub numeric_value: Option<f64>,
    pub unit: Option<String>,
}

impl IndexedSpan {
    pub fn new(anchor: SourceAnchor, text: String, start_byte: usize, end_byte: usize) -> Self {
        Self {
            anchor,
            text,
            start_byte,
            end_byte,
            numeric_value: None,
            unit: None,
        }
    }
}

/// A source snapshot that never changes after ingestion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImmutableSource {
    /// SHA-256 of the original bytes, lowercase hex.
    pub source_hash: String,
    pub matter_id: String,
    /// Normalized classification: `public`, `internal`, `confidential`,
    /// `phi`, or `cui`.
    pub classification: String,
    pub filename: String,
    pub mime_type: String,
    pub ingested_at_utc: String,
    pub content_text: String,
    pub anchors: Vec<IndexedSpan>,
}

impl ImmutableSource {
    /// All indexed spans resolving to `anchor`.
    pub fn spans_at(&self, anchor: &SourceAnchor) -> Vec<&IndexedSpan> {
        self.anchors
            .iter()
            .filter(|span| {
                if let SourceAnchor::Url { url, offset } = anchor {
                    if let SourceAnchor::Url {
                        url: span_url, ..
                    } = &span.anchor
                    {
                        return urls_equal(url, span_url)
                            && *offset >= span.start_byte
                            && *offset <= span.end_byte;
                    }
                    return false;
                }
                anchor.matches(&span.anchor)
            })
            .collect()
    }
}

/// A structured material assertion emitted while drafting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimBinding {
    pub claim_id: String,
    pub claim_text: String,
    pub source_hash: String,
    pub anchor: SourceAnchor,
    pub quoted_span: Option<String>,
    pub numeric_value: Option<f64>,
    pub unit: Option<String>,
}

impl ClaimBinding {
    pub fn new(
        claim_id: impl Into<String>,
        claim_text: impl Into<String>,
        source_hash: impl Into<String>,
        anchor: SourceAnchor,
    ) -> Self {
        Self {
            claim_id: claim_id.into(),
            claim_text: claim_text.into(),
            source_hash: source_hash.into(),
            anchor,
            quoted_span: None,
            numeric_value: None,
            unit: None,
        }
    }

    pub fn with_quote(mut self, quote: impl Into<String>) -> Self {
        self.quoted_span = Some(quote.into());
        self
    }

    pub fn with_number(mut self, value: f64, unit: Option<impl Into<String>>) -> Self {
        self.numeric_value = Some(value);
        self.unit = unit.map(Into::into);
        self
    }
}

/// Deterministic claim verdict. Kept as unit variants so callers can exhaustively
/// match on the ledger status without payload surprises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    /// A quote, numeric tie-out, or full claim-text entailment was verified.
    Verified,
    /// The anchor resolves, but the claim text is only partially supported by
    /// the anchored span. This is deliberately blocking: it is not a full
    /// verification and must be surfaced before export.
    AnchorOnly,
    UnsupportedClaim,
    MissingSource,
    QuoteMismatch,
    NumericMismatch,
    ClassificationLeak,
}

impl ClaimStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::AnchorOnly => "anchor_only",
            Self::UnsupportedClaim => "unsupported_claim",
            Self::MissingSource => "missing_source",
            Self::QuoteMismatch => "quote_mismatch",
            Self::NumericMismatch => "numeric_mismatch",
            Self::ClassificationLeak => "classification_leak",
        }
    }

    /// Amber UI states that must be surfaced before export.
    pub fn is_blocking(&self) -> bool {
        !matches!(self, Self::Verified)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimVerification {
    pub claim_id: String,
    pub status: ClaimStatus,
    pub detail: String,
    pub source_hash: String,
    pub anchor: SourceAnchor,
}

impl ClaimVerification {
    pub fn is_verified(&self) -> bool {
        self.status == ClaimStatus::Verified
    }
}

/// Fail-closed aggregate for a factual deliverable. Unlike a bare
/// `verdicts.iter().all(...)`, an empty ledger can never pass when
/// `require_non_empty` is set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactualLedgerReport {
    pub matter_id: String,
    pub classification: String,
    pub claim_count: usize,
    pub verified: usize,
    pub blocking: usize,
    pub verdicts: Vec<ClaimVerification>,
    pub require_non_empty: bool,
    pub empty_ledger: bool,
    pub all_verified: bool,
    pub detail: String,
}

impl FactualLedgerReport {
    pub fn is_passed(&self) -> bool {
        self.all_verified
    }

    pub fn failed_closed(&self) -> bool {
        self.empty_ledger && self.require_non_empty && !self.all_verified
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EvidenceError {
    #[error("matter id is empty")]
    EmptyMatterId,
    #[error("source hash is empty")]
    EmptySourceHash,
    #[error("duplicate source {0} already ingested in matter {1}")]
    DuplicateSource(String, String),
    #[error("invalid evidence source: {0}")]
    Invalid(String),
    #[error("unsupported evidence source: {0}")]
    Unsupported(String),
    #[error("archive error: {0}")]
    Archive(String),
    #[error("I/O error: {0}")]
    Io(String),
}

impl From<zip::result::ZipError> for EvidenceError {
    fn from(error: zip::result::ZipError) -> Self {
        Self::Archive(error.to_string())
    }
}

impl From<io::Error> for EvidenceError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// Lowercase hex SHA-256 digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Canonicalize whitespace and typographic punctuation before quote matching.
/// Letter case is preserved so a quote remains substantively verbatim.
pub fn normalize_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut pending_space = false;
    for character in value.chars() {
        let character = match character {
            '\u{2018}' | '\u{2019}' | '\u{02bc}' => '\'',
            '\u{201c}' | '\u{201d}' => '"',
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}' => '-',
            '\u{00a0}' => ' ',
            _ => character,
        };
        if character.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(character);
    }
    out
}

/// Full Levenshtein distance over Unicode scalar values.
pub fn levenshtein(left: &str, right: &str) -> usize {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0_usize; right.len() + 1];
    for (left_index, left_char) in left.iter().enumerate() {
        current[0] = left_index + 1;
        for (right_index, right_char) in right.iter().enumerate() {
            let substitution = previous[right_index] + usize::from(left_char != right_char);
            current[right_index + 1] = (current[right_index] + 1)
                .min(previous[right_index + 1] + 1)
                .min(substitution);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[right.len()]
}

/// Levenshtein distance with an early cutoff at `max`.
pub fn bounded_edit_distance(left: &str, right: &str, max: usize) -> Option<usize> {
    let left: Vec<char> = left.chars().collect();
    let right: Vec<char> = right.chars().collect();
    if left.len().abs_diff(right.len()) > max {
        return None;
    }
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0_usize; right.len() + 1];
    for (left_index, left_char) in left.iter().enumerate() {
        current[0] = left_index + 1;
        let row_min = current[0].saturating_sub(max);
        for (right_index, right_char) in right.iter().enumerate() {
            let substitution = previous[right_index] + usize::from(left_char != right_char);
            current[right_index + 1] = (current[right_index] + 1)
                .min(previous[right_index + 1] + 1)
                .min(substitution);
        }
        if current[row_min..].iter().min().copied().unwrap_or(0) > max {
            return None;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    let distance = previous[right.len()];
    (distance <= max).then_some(distance)
}

/// Strict, bounded edit budget: one edit per 40 quoted characters, floor one
/// and ceiling three. Exact matches are always preferred by the caller.
pub fn max_allowed_edits(quote_len_chars: usize) -> usize {
    if quote_len_chars == 0 {
        0
    } else {
        (quote_len_chars / 40).clamp(1, 3)
    }
}

/// Whether `needle` occurs verbatim or within the bounded edit budget anywhere
/// in `haystack`. Both strings are canonicalized first.
pub fn contains_with_bounded_edits(haystack: &str, needle: &str, max_edits: usize) -> bool {
    let haystack = normalize_text(haystack);
    let needle = normalize_text(needle);
    if needle.is_empty() {
        return true;
    }
    if haystack.contains(&needle) {
        return true;
    }
    let haystack_chars: Vec<char> = haystack.chars().collect();
    let needle_chars: Vec<char> = needle.chars().collect();
    let shortest = needle_chars.len().saturating_sub(max_edits);
    let longest = needle_chars.len() + max_edits;
    for start in 0..haystack_chars.len() {
        if haystack_chars.len() - start < shortest {
            break;
        }
        let end = (start + longest).min(haystack_chars.len());
        let window: String = haystack_chars[start..end].iter().collect();
        if bounded_edit_distance(&window, &needle, max_edits).is_some() {
            return true;
        }
    }
    false
}

/// Canonical classification token. Unknown values are preserved (lowercased)
/// and treated as fail-closed by [`classification_allows`].
pub fn normalize_classification(value: &str) -> String {
    let normalized = value
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-'], "_");
    match normalized.as_str() {
        "phi" | "protected_health_information" | "protected_health_info" => "phi".into(),
        "cui" | "controlled_unclassified_information" => "cui".into(),
        "confidential" => "confidential".into(),
        "internal" => "internal".into(),
        "public" => "public".into(),
        _ => normalized,
    }
}

/// Sensitivity ordering from the work-harness specification.
pub fn classification_rank(value: &str) -> u8 {
    match normalize_classification(value).as_str() {
        "public" => 0,
        "internal" => 1,
        "confidential" => 2,
        "phi" => 3,
        "cui" => 4,
        // Unknown classifications can never be assumed to be low sensitivity.
        _ => 3,
    }
}

/// Whether a source at `source_classification` may be consumed under the
/// caller's `authorized_classification`. Equal sensitivity is allowed;
/// unknown labels require an exact match and fail closed otherwise.
pub fn classification_allows(source_classification: &str, authorized_classification: &str) -> bool {
    let source = normalize_classification(source_classification);
    let authorized = normalize_classification(authorized_classification);
    if source == authorized {
        return true;
    }
    let known = |value: &str| {
        matches!(
            value,
            "public" | "internal" | "confidential" | "phi" | "cui"
        )
    };
    if !known(&source) || !known(&authorized) {
        return false;
    }
    classification_rank(&source) <= classification_rank(&authorized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_is_standard_hex_digest() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn anchor_matching_covers_each_format() {
        let pdf = SourceAnchor::Pdf {
            page: 3,
            paragraph_idx: 2,
            bbox: Some([10.0, 20.0, 100.0, 40.0]),
        };
        let less_specific_pdf = SourceAnchor::Pdf {
            page: 3,
            paragraph_idx: 2,
            bbox: None,
        };
        assert!(less_specific_pdf.matches(&pdf));
        assert!(!pdf.matches(&less_specific_pdf));
        assert!(SourceAnchor::Docx {
            paragraph_idx: 1,
            section: None,
        }
        .matches(&SourceAnchor::Docx {
            paragraph_idx: 1,
            section: Some("Introduction".into()),
        }));
        assert!(SourceAnchor::Xlsx {
            sheet: "Budget".into(),
            cell_range: "B2:B4".into(),
        }
        .matches(&SourceAnchor::Xlsx {
            sheet: "budget".into(),
            cell_range: "B3".into(),
        }));
        assert!(!SourceAnchor::Xlsx {
            sheet: "Budget".into(),
            cell_range: "B2:B4".into(),
        }
        .matches(&SourceAnchor::Xlsx {
            sheet: "Budget".into(),
            cell_range: "C2".into(),
        }));
        assert!(SourceAnchor::Pptx {
            slide_idx: 0,
            shape_id: "5".into(),
        }
        .matches(&SourceAnchor::Pptx {
            slide_idx: 0,
            shape_id: "5".into(),
        }));
        assert!(SourceAnchor::Url {
            url: "https://example.com/a".into(),
            offset: 12,
        }
        .matches(&SourceAnchor::Url {
            url: "http://example.com/a/".into(),
            offset: 12,
        }));
        assert!(!pdf.matches(&SourceAnchor::Url {
            url: "https://example.com".into(),
            offset: 0,
        }));
    }

    #[test]
    fn edit_distance_and_quote_budget_are_bounded() {
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(bounded_edit_distance("kitten", "sitting", 2), None);
        assert_eq!(bounded_edit_distance("kitten", "sitting", 3), Some(3));
        assert_eq!(max_allowed_edits(19), 1);
        assert_eq!(max_allowed_edits(39), 1);
        assert_eq!(max_allowed_edits(100), 2);
        assert_eq!(max_allowed_edits(1_000), 3);
        assert!(contains_with_bounded_edits(
            "Revenue increased to 42 percent in Q3.",
            "Revenue increased to 42 percint in Q3.",
            1
        ));
        assert!(!contains_with_bounded_edits(
            "Revenue increased to 42 percent in Q3.",
            "Revenue decreased to 42 percent in Q3.",
            1
        ));
    }

    #[test]
    fn classification_boundaries_fail_closed() {
        assert_eq!(normalize_classification(" Protected Health Information "), "phi");
        assert!(classification_allows("public", "confidential"));
        assert!(classification_allows("confidential", "confidential"));
        assert!(!classification_allows("phi", "confidential"));
        assert!(!classification_allows("cui", "phi"));
        assert!(classification_allows("phi", "cui"));
        assert!(!classification_allows("mystery", "cui"));
        assert!(classification_allows("mystery", "mystery"));
    }
}
