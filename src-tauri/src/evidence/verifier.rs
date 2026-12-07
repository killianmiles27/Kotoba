//! Deterministic citation anchor, quote, numeric tie-out, and leakage checks.

use super::ingest::infer_numeric;
use super::{
    classification_allows, contains_with_bounded_edits, max_allowed_edits, normalize_text,
    ClaimBinding, ClaimStatus, ClaimVerification, EvidenceStore, FactualLedgerReport, IndexedSpan,
};

/// Tunable but conservative verification thresholds.
#[derive(Debug, Clone, PartialEq)]
pub struct VerificationConfig {
    /// Absolute float tolerance, also used as a floor for relative tolerance.
    pub absolute_numeric_tolerance: f64,
    pub relative_numeric_tolerance: f64,
    /// `None` uses the strict per-length default edit budget.
    pub max_quote_edits: Option<usize>,
    pub min_leak_snippet_chars: usize,
}

impl Default for VerificationConfig {
    fn default() -> Self {
        Self {
            absolute_numeric_tolerance: 0.005,
            relative_numeric_tolerance: 1e-6,
            max_quote_edits: None,
            min_leak_snippet_chars: 24,
        }
    }
}

/// Verifies claims against one matter's evidence pool and classification
/// ceiling. Constructing this verifier never widens access: the store is
/// cloned, and all lookups are matter-scoped.
#[derive(Debug, Clone)]
pub struct ClaimVerifier {
    pub matter_id: String,
    pub classification: String,
    store: EvidenceStore,
    config: VerificationConfig,
}

impl ClaimVerifier {
    pub fn new(
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        store: impl Into<EvidenceStore>,
    ) -> Self {
        Self {
            matter_id: matter_id.into(),
            classification: classification.into(),
            store: store.into(),
            config: VerificationConfig::default(),
        }
    }

    /// Borrow-and-clone constructor for callers that retain the store.
    pub fn from_store(
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        store: &EvidenceStore,
    ) -> Self {
        Self::new(matter_id, classification, store.clone())
    }

    pub fn with_config(mut self, config: VerificationConfig) -> Self {
        self.config = config;
        self
    }

    pub fn config(&self) -> &VerificationConfig {
        &self.config
    }

    pub fn verify(&self, claim: &ClaimBinding) -> ClaimVerification {
        let local_source = self.store.get(&self.matter_id, &claim.source_hash);
        let source = match local_source {
            Some(source) => source,
            None => {
                return match self.store.get_any(&claim.source_hash) {
                    Some(foreign) => self.verdict(
                        claim,
                        ClaimStatus::ClassificationLeak,
                        format!(
                            "source hash belongs to matter '{}', not '{}'",
                            foreign.matter_id, self.matter_id
                        ),
                    ),
                    None => self.verdict(
                        claim,
                        ClaimStatus::MissingSource,
                        format!(
                            "no ingested source with hash '{}' exists in matter '{}'",
                            claim.source_hash, self.matter_id
                        ),
                    ),
                };
            }
        };

        if !self.store.is_permitted(&self.matter_id, &claim.source_hash) {
            return self.verdict(
                claim,
                ClaimStatus::MissingSource,
                "source is ingested but excluded from this matter's permitted evidence pool"
                    .to_string(),
            );
        }

        if !classification_allows(&source.classification, &self.classification) {
            return self.verdict(
                claim,
                ClaimStatus::ClassificationLeak,
                format!(
                    "source classification '{}' exceeds authorized classification '{}'",
                    source.classification, self.classification
                ),
            );
        }

        let spans = source.spans_at(&claim.anchor);
        if spans.is_empty() {
            return self.verdict(
                claim,
                ClaimStatus::UnsupportedClaim,
                format!(
                    "anchor {:?} does not resolve to an indexed span in source {}",
                    claim.anchor, claim.source_hash
                ),
            );
        }

        if let Some(quote) = &claim.quoted_span {
            if !normalize_text(quote).is_empty() && !self.quote_matches(&spans, quote) {
                return self.verdict(
                    claim,
                    ClaimStatus::QuoteMismatch,
                    "quoted span does not appear at the cited anchor within the edit budget"
                        .to_string(),
                );
            }
        }

        if let Some(expected) = claim.numeric_value {
            let candidates = numeric_candidates(&spans);
            if candidates.is_empty() {
                return self.verdict(
                    claim,
                    ClaimStatus::NumericMismatch,
                    "claim has a numeric value but the cited anchor has no numeric source value"
                        .to_string(),
                );
            }
            // When the claim asserts a unit, prefer source values with an
            // explicit unit so an unlabelled string cannot launder a unit
            // mismatch. Unlabelled sources remain usable as a fallback.
            let claim_has_unit = claim
                .unit
                .as_deref()
                .map(|unit| !unit.trim().is_empty())
                .unwrap_or(false);
            let typed: Vec<&NumericCandidate> = candidates
                .iter()
                .filter(|candidate| {
                    candidate
                        .unit
                        .as_deref()
                        .map(|unit| !unit.trim().is_empty())
                        .unwrap_or(false)
                })
                .collect();
            let pool: Vec<&NumericCandidate> = if claim_has_unit && !typed.is_empty() {
                typed
            } else {
                candidates.iter().collect()
            };
            if !pool
                .iter()
                .any(|candidate| self.numeric_matches(claim, candidate))
            {
                return self.verdict(
                    claim,
                    ClaimStatus::NumericMismatch,
                    format!(
                        "claim value {expected} {} does not tie out to anchored source values",
                        claim.unit.as_deref().unwrap_or("(no unit)")
                    ),
                );
            }
        }

        // An anchor alone proves only that the citation points somewhere.
        // Without a verbatim quote or a numeric tie-out, the claim text must
        // itself be fully accounted for by the anchored source text before it
        // can count as Verified. Partial overlap is an amber AnchorOnly, and
        // no meaningful overlap is unsupported.
        let has_quote = claim
            .quoted_span
            .as_deref()
            .is_some_and(|quote| !normalize_text(quote).is_empty());
        let has_number = claim.numeric_value.is_some();
        if !has_quote && !has_number {
            return self.verify_anchor_only(claim, &spans);
        }

        self.verdict(
            claim,
            ClaimStatus::Verified,
            format!(
                "anchor, quote, and numeric checks passed against source {}",
                claim.source_hash
            ),
        )
    }

    pub fn verify_all(&self, claims: &[ClaimBinding]) -> Vec<ClaimVerification> {
        claims.iter().map(|claim| self.verify(claim)).collect()
    }

    pub fn verify_claims(&self, claims: &[ClaimBinding]) -> Vec<ClaimVerification> {
        self.verify_all(claims)
    }

    /// Verify a factual deliverable as a whole. This is the fail-closed entry
    /// point callers should use instead of `.all()` on an empty verdict list.
    pub fn verify_factual_ledger(
        &self,
        claims: &[ClaimBinding],
        require_non_empty: bool,
    ) -> FactualLedgerReport {
        let verdicts = self.verify_all(claims);
        factual_ledger_report(
            &self.matter_id,
            &self.classification,
            claims,
            verdicts,
            require_non_empty,
        )
    }

    /// A citation with no quote and no number is only as strong as the words
    /// it shares with the anchored span. Full claim-token coverage is an
    /// explicit textual entailment; partial coverage stays amber.
    fn verify_anchor_only(
        &self,
        claim: &ClaimBinding,
        spans: &[&IndexedSpan],
    ) -> ClaimVerification {
        let source_text = joined_span_text(spans);
        let overlap = claim_token_overlap(&claim.claim_text, &source_text);
        if overlap.fully_covered() {
            return self.verdict(
                claim,
                ClaimStatus::Verified,
                format!(
                    "anchor resolves and all {} claim tokens are present in the anchored source text ({})",
                    overlap.claim_tokens, claim.source_hash
                ),
            );
        }
        if overlap.meaningful() {
            return self.verdict(
                claim,
                ClaimStatus::AnchorOnly,
                format!(
                    "anchor resolves but only {}/{} claim tokens overlap the anchored text; add a quoted span or numeric tie-out for full verification",
                    overlap.matched_tokens, overlap.claim_tokens
                ),
            );
        }
        self.verdict(
            claim,
            ClaimStatus::UnsupportedClaim,
            format!(
                "anchor resolves but claim text has insufficient overlap with the anchored text ({}/{} claim tokens); the citation alone does not support the assertion",
                overlap.matched_tokens, overlap.claim_tokens
            ),
        )
    }

    /// Scan finished prose for verbatim snippets belonging to another matter
    /// or to a source above the authorized classification ceiling.
    pub fn verify_output_text(&self, output_text: &str) -> LeakReport {
        let normalized_output = normalize_text(output_text);
        let mut findings = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for source in self.store.all_sources() {
            let cross_matter = source.matter_id.trim() != self.matter_id.trim();
            let over_classified =
                !classification_allows(&source.classification, &self.classification);
            if !cross_matter && !over_classified {
                continue;
            }
            let reason = if cross_matter {
                format!(
                    "snippet from matter '{}' in output scoped to '{}'",
                    source.matter_id, self.matter_id
                )
            } else {
                format!(
                    "snippet classified '{}' exceeds authorized '{}'",
                    source.classification, self.classification
                )
            };
            for span in &source.anchors {
                for snippet in leak_snippets(&span.text, self.config.min_leak_snippet_chars) {
                    if !normalized_output.contains(&snippet) {
                        continue;
                    }
                    let key = (source.source_hash.clone(), snippet.clone());
                    if !seen.insert(key) {
                        continue;
                    }
                    findings.push(LeakFinding {
                        source_hash: source.source_hash.clone(),
                        matter_id: source.matter_id.clone(),
                        classification: source.classification.clone(),
                        snippet,
                        reason: reason.clone(),
                    });
                }
            }
        }
        findings.sort_by(|left, right| {
            left.source_hash
                .cmp(&right.source_hash)
                .then_with(|| left.snippet.cmp(&right.snippet))
        });
        LeakReport {
            clean: findings.is_empty(),
            findings,
        }
    }

    pub fn verify_output(&self, output_text: &str) -> LeakReport {
        self.verify_output_text(output_text)
    }

    fn verdict(&self, claim: &ClaimBinding, status: ClaimStatus, detail: impl Into<String>) -> ClaimVerification {
        ClaimVerification {
            claim_id: claim.claim_id.clone(),
            status,
            detail: detail.into(),
            source_hash: claim.source_hash.clone(),
            anchor: claim.anchor.clone(),
        }
    }

    fn quote_matches(&self, spans: &[&IndexedSpan], quote: &str) -> bool {
        let max_edits = self
            .config
            .max_quote_edits
            .unwrap_or_else(|| max_allowed_edits(normalize_text(quote).chars().count()));
        if spans
            .iter()
            .any(|span| contains_with_bounded_edits(&span.text, quote, max_edits))
        {
            return true;
        }
        // A quote can cross adjacent paragraphs at the same anchor.
        let mut ordered: Vec<&IndexedSpan> = spans.to_vec();
        ordered.sort_by_key(|span| (span.start_byte, span.end_byte));
        ordered.dedup_by_key(|span| (span.start_byte, span.end_byte));
        let joined = ordered
            .iter()
            .map(|span| span.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        contains_with_bounded_edits(&joined, quote, max_edits)
    }

    fn numeric_matches(&self, claim: &ClaimBinding, candidate: &NumericCandidate) -> bool {
        let expected = claim.numeric_value.unwrap_or(f64::NAN);
        if !expected.is_finite() || !candidate.value.is_finite() {
            return false;
        }
        let claim_unit = claim.unit.as_deref().unwrap_or("");
        let (claim_base, claim_scale) = unit_parts(claim_unit);
        let (candidate_base, candidate_scale) = unit_parts(candidate.unit.as_deref().unwrap_or(""));
        if !bases_compatible(&claim_base, &candidate_base) {
            return false;
        }
        let expected_scaled = expected * claim_scale;
        let candidate_scaled = candidate.value * candidate_scale;
        let tolerance = self
            .config
            .absolute_numeric_tolerance
            .max(expected_scaled.abs().max(candidate_scaled.abs()).max(1.0)
                * self.config.relative_numeric_tolerance);
        if (expected_scaled - candidate_scaled).abs() <= tolerance {
            return true;
        }
        // Sign tolerance: a source delta of -5 can support the prose
        // "a decrease of 5", but only when direction language is present.
        (expected_scaled.abs() - candidate_scaled.abs()).abs() <= tolerance
            && (directional(&claim.claim_text)
                || claim
                    .quoted_span
                    .as_deref()
                    .map(directional)
                    .unwrap_or(false)
                || directional(&candidate.text))
    }
}

/// Verify a factual ledger against one matter's evidence pool.
///
/// The `EvidenceStore::verify_factual_ledger` method exposes the same four
/// explicit arguments as this helper with the store as the receiver. The free
/// function takes the store first so it can also be used without a method call.
pub fn verify_factual_ledger(
    store: &EvidenceStore,
    claims: &[ClaimBinding],
    matter_id: impl Into<String>,
    classification: impl Into<String>,
    require_non_empty: bool,
) -> FactualLedgerReport {
    ClaimVerifier::new(matter_id, classification, store.clone())
        .verify_factual_ledger(claims, require_non_empty)
}

impl EvidenceStore {
    /// Fail-closed factual-deliverable gate. With `require_non_empty` set, a
    /// ledger with zero bindings reports `all_verified: false` instead of
    /// vacuously passing.
    pub fn verify_factual_ledger(
        &self,
        claims: &[ClaimBinding],
        matter_id: impl Into<String>,
        classification: impl Into<String>,
        require_non_empty: bool,
    ) -> FactualLedgerReport {
        verify_factual_ledger(self, claims, matter_id, classification, require_non_empty)
    }
}

fn factual_ledger_report(
    matter_id: &str,
    classification: &str,
    claims: &[ClaimBinding],
    verdicts: Vec<ClaimVerification>,
    require_non_empty: bool,
) -> FactualLedgerReport {
    let verified = verdicts.iter().filter(|verdict| verdict.is_verified()).count();
    let blocking = verdicts.iter().filter(|verdict| verdict.status.is_blocking()).count();
    let empty_ledger = claims.is_empty();
    let all_verified = !(empty_ledger && require_non_empty)
        && verified == claims.len()
        && blocking == 0;
    let detail = if empty_ledger && require_non_empty {
        "factual deliverable has zero claim bindings; verification failed closed".to_string()
    } else if empty_ledger {
        "factual ledger is empty and non-empty bindings were not required".to_string()
    } else {
        format!(
            "{verified}/{} claims fully verified; {blocking} blocking verdict(s)",
            claims.len()
        )
    };
    FactualLedgerReport {
        matter_id: matter_id.to_string(),
        classification: classification.to_string(),
        claim_count: claims.len(),
        verified,
        blocking,
        verdicts,
        require_non_empty,
        empty_ledger,
        all_verified,
        detail,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TokenOverlap {
    claim_tokens: usize,
    matched_tokens: usize,
}

impl TokenOverlap {
    fn fully_covered(&self) -> bool {
        self.claim_tokens >= 2 && self.matched_tokens == self.claim_tokens
    }

    fn meaningful(&self) -> bool {
        self.matched_tokens >= 2 && self.matched_tokens * 2 >= self.claim_tokens
    }
}

/// Conservative lexical entailment check. Stopwords are ignored so a claim
/// cannot pass on function words, and at least two distinct content tokens
/// are required before an anchor-only claim can be considered meaningful.
fn claim_token_overlap(claim_text: &str, source_text: &str) -> TokenOverlap {
    let claim_tokens = content_tokens(claim_text);
    let source_tokens = content_tokens(source_text);
    let matched_tokens = claim_tokens
        .iter()
        .filter(|token| source_tokens.contains(*token))
        .count();
    TokenOverlap {
        claim_tokens: claim_tokens.len(),
        matched_tokens,
    }
}

fn content_tokens(value: &str) -> std::collections::HashSet<String> {
    const STOPWORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "been", "being", "by", "did",
        "do", "does", "for", "from", "had", "has", "have", "in", "into", "is", "it",
        "its", "of", "on", "or", "that", "the", "their", "these", "this", "those",
        "to", "was", "were", "will", "with", "would",
    ];
    let normalized = normalize_text(&value.to_lowercase()).replace([',', '_'], "");
    normalized
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| {
            token.len() >= 2
                || token.bytes().any(|byte| byte.is_ascii_digit())
        })
        .filter(|token| !STOPWORDS.contains(&token))
        .map(str::to_string)
        .collect()
}

fn joined_span_text(spans: &[&IndexedSpan]) -> String {
    let mut ordered: Vec<&IndexedSpan> = spans.to_vec();
    ordered.sort_by_key(|span| (span.start_byte, span.end_byte));
    ordered.dedup_by_key(|span| (span.start_byte, span.end_byte));
    ordered
        .iter()
        .map(|span| span.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// One finding from [`ClaimVerifier::verify_output_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeakFinding {
    pub source_hash: String,
    pub matter_id: String,
    pub classification: String,
    pub snippet: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeakReport {
    pub clean: bool,
    pub findings: Vec<LeakFinding>,
}

impl LeakReport {
    pub fn has_leaks(&self) -> bool {
        !self.clean
    }

    pub fn len(&self) -> usize {
        self.findings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.findings.is_empty()
    }
}

#[derive(Debug, Clone)]
struct NumericCandidate {
    value: f64,
    unit: Option<String>,
    text: String,
}

fn numeric_candidates(spans: &[&IndexedSpan]) -> Vec<NumericCandidate> {
    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for span in spans {
        if let Some(value) = span.numeric_value.filter(|value| value.is_finite()) {
            let unit = span
                .unit
                .as_deref()
                .filter(|unit| !unit.trim().is_empty())
                .map(str::to_string);
            let key = (value.to_bits(), unit.clone());
            if seen.insert(key) {
                candidates.push(NumericCandidate {
                    value,
                    unit,
                    text: span.text.clone(),
                });
            }
        }
        if let (Some(value), unit) = infer_numeric(&span.text) {
            if !value.is_finite() {
                continue;
            }
            let key = (value.to_bits(), unit.clone());
            if seen.insert(key) {
                candidates.push(NumericCandidate {
                    value,
                    unit,
                    text: span.text.clone(),
                });
            }
        }
    }
    candidates
}

/// Canonical unit family and scale multiplier to a base unit.
fn unit_parts(unit: &str) -> (String, f64) {
    let lower = unit.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return ("unitless".into(), 1.0);
    }
    let mut base = String::new();
    let mut scale = 1.0_f64;
    for raw_token in lower.split(|character: char| {
        character.is_whitespace() || matches!(character, ',' | '/' | '(' | ')')
    }) {
        let token = raw_token.trim_matches(|character| matches!(character, '.' | ';'));
        if token.is_empty() {
            continue;
        }
        match token {
            "%" | "pct" | "percent" | "percentage" => base = "percent".into(),
            "$" | "usd" | "dollar" | "dollars" => base = "usd".into(),
            "€" | "eur" | "euro" | "euros" => base = "eur".into(),
            "£" | "gbp" | "pound" | "pounds" => base = "gbp".into(),
            "¥" | "jpy" | "yen" => base = "jpy".into(),
            "k" | "thousand" | "thousands" => scale *= 1_000.0,
            "m" | "mn" | "million" | "millions" => scale *= 1_000_000.0,
            "b" | "bn" | "billion" | "billions" => scale *= 1_000_000_000.0,
            "year" | "years" | "yr" | "yrs" => base = "year".into(),
            "month" | "months" => base = "month".into(),
            "day" | "days" => base = "day".into(),
            "count" | "unit" | "units" | "people" | "items" | "fte" => {
                if base.is_empty() {
                    base = "count".into();
                }
            }
            "date" => base = "date".into(),
            _ if token.contains('%') => base = "percent".into(),
            _ if token.contains('$') || token.contains("usd") => base = "usd".into(),
            _ if token.contains('€') || token.contains("eur") => base = "eur".into(),
            _ if token.contains('£') || token.contains("gbp") => base = "gbp".into(),
            _ => {}
        }
        // Combined tokens such as `$m`, `usdm`, or `EURbn` carry both a
        // currency family and a magnitude suffix.
        let exact_scale = matches!(
            token,
            "k" | "thousand" | "thousands" | "m" | "mn" | "million" | "millions" | "b" | "bn"
                | "billion" | "billions"
        );
        if !exact_scale {
            if token.contains("thousand") || token.ends_with('k') {
                scale *= 1_000.0;
            }
            if token.contains("million") || token.ends_with('m') || token.ends_with("mn") {
                scale *= 1_000_000.0;
            }
            if token.contains("billion") || token.ends_with("bn") {
                scale *= 1_000_000_000.0;
            }
        }
    }
    (
        if base.is_empty() {
            "unitless".into()
        } else {
            base
        },
        scale,
    )
}

fn bases_compatible(claim: &str, candidate: &str) -> bool {
    claim == candidate
        || claim == "unitless"
        || candidate == "unitless"
        || claim == "count" && candidate == "unitless"
}

fn directional(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    lower.contains('(')
        || ["decreas", "declin", "loss", "drop", "reduc", "negative", "contract", "down"]
            .iter()
            .any(|token| lower.contains(token))
}

fn leak_snippets(text: &str, minimum_chars: usize) -> Vec<String> {
    let canonical = normalize_text(text);
    let characters: Vec<char> = canonical.chars().collect();
    if characters.len() < minimum_chars {
        return Vec::new();
    }
    if characters.len() <= 96 {
        return vec![canonical];
    }
    let window = minimum_chars.max(48);
    let mut snippets = Vec::new();
    let mut start = 0_usize;
    while start < characters.len() {
        let end = (start + window).min(characters.len());
        if end - start >= minimum_chars {
            snippets.push(characters[start..end].iter().collect());
        }
        if end == characters.len() {
            break;
        }
        start += window / 2;
    }
    snippets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::{EvidenceError, ImmutableSource, SourceAnchor};

    fn store_with(
        matter: &str,
        classification: &str,
        hash: &str,
        anchor: SourceAnchor,
        text: &str,
        numeric: Option<f64>,
        unit: Option<&str>,
    ) -> EvidenceStore {
        let mut span = IndexedSpan::new(anchor.clone(), text.to_string(), 0, text.len());
        span.numeric_value = numeric;
        span.unit = unit.map(str::to_string);
        let source = ImmutableSource {
            source_hash: hash.to_string(),
            matter_id: matter.to_string(),
            classification: classification.to_string(),
            filename: "fixture.txt".into(),
            mime_type: "text/plain".into(),
            ingested_at_utc: "2026-01-01T00:00:00Z".into(),
            content_text: text.to_string(),
            anchors: vec![span],
        };
        let mut store = EvidenceStore::new();
        store.insert(source).expect("fixture source");
        store
    }

    fn docx_anchor() -> SourceAnchor {
        SourceAnchor::Docx {
            paragraph_idx: 0,
            section: None,
        }
    }

    #[test]
    fn verified_claim_requires_exact_anchor_and_quote() {
        let quote = "The contract term is 24 months.";
        let store = store_with("m", "internal", "hash-1", docx_anchor(), quote, Some(24.0), None);
        let verifier = ClaimVerifier::new("m", "confidential", store);
        let claim = ClaimBinding::new("c1", quote, "hash-1", docx_anchor())
            .with_quote(quote)
            .with_number(24.0, None::<String>);
        let result = verifier.verify(&claim);
        assert_eq!(result.status, ClaimStatus::Verified);
        assert!(result.is_verified());
    }

    #[test]
    fn hallucinated_source_is_missing_not_verified() {
        let store = store_with(
            "m",
            "internal",
            "real-hash",
            docx_anchor(),
            "A real source sentence.",
            None,
            None,
        );
        let verifier = ClaimVerifier::new("m", "internal", store);
        let claim = ClaimBinding::new("hallucinated", "Fake DOI 10.9999/fake", "fake-doi", docx_anchor());
        let result = verifier.verify(&claim);
        assert_eq!(result.status, ClaimStatus::MissingSource);
        assert!(result.detail.contains("fake-doi"));
    }

    #[test]
    fn cross_matter_source_reference_is_blocked() {
        let mut store = store_with(
            "other-matter",
            "internal",
            "foreign-hash",
            docx_anchor(),
            "Privileged litigation strategy for the other matter.",
            None,
            None,
        );
        // Add an innocent local source so the verifier has a valid pool too.
        let local = ImmutableSource {
            source_hash: "local-hash".into(),
            matter_id: "this-matter".into(),
            classification: "public".into(),
            filename: "local.txt".into(),
            mime_type: "text/plain".into(),
            ingested_at_utc: "2026-01-01T00:00:00Z".into(),
            content_text: "Local permitted text.".into(),
            anchors: vec![IndexedSpan::new(docx_anchor(), "Local permitted text.".into(), 0, 21)],
        };
        store.insert(local).unwrap();
        let verifier = ClaimVerifier::new("this-matter", "confidential", store);
        let claim = ClaimBinding::new("c1", "Cross-matter assertion", "foreign-hash", docx_anchor());
        let result = verifier.verify(&claim);
        assert_eq!(result.status, ClaimStatus::ClassificationLeak);

        let output = "Privileged litigation strategy for the other matter.";
        let report = verifier.verify_output_text(output);
        assert!(report.has_leaks());
        assert_eq!(report.findings[0].source_hash, "foreign-hash");
        assert!(verifier.verify_output_text("A wholly original sentence about revenue.").clean);
    }

    #[test]
    fn quote_mismatch_is_detected_within_strict_edit_budget() {
        let quote = "Net revenue increased by twelve percent in fiscal year twenty twenty five.";
        let store = store_with("m", "internal", "hash-q", docx_anchor(), quote, None, None);
        let verifier = ClaimVerifier::new("m", "internal", store);
        let typo = "Net revenue increased by twelve percint in fiscal year twenty twenty five.";
        let claim = ClaimBinding::new("c1", typo, "hash-q", docx_anchor()).with_quote(typo);
        assert_eq!(verifier.verify(&claim).status, ClaimStatus::Verified);

        let changed = "Net revenue decreased by twelve percent in fiscal year twenty twenty five.";
        let claim = ClaimBinding::new("c2", changed, "hash-q", docx_anchor()).with_quote(changed);
        let result = verifier.verify(&claim);
        assert_eq!(result.status, ClaimStatus::QuoteMismatch);
    }

    #[test]
    fn numeric_tie_out_accepts_units_scales_and_directional_signs() {
        let anchor = SourceAnchor::Xlsx {
            sheet: "Budget".into(),
            cell_range: "B2".into(),
        };
        let store = store_with(
            "m",
            "confidential",
            "hash-num",
            anchor.clone(),
            "($1,250,000.00)",
            Some(-1_250_000.0),
            Some("usd".into()),
        );
        let verifier = ClaimVerifier::from_store("m", "confidential", &store);
        let claim = ClaimBinding::new(
            "c1",
            "A loss of $1.25 million was recorded.",
            "hash-num",
            anchor.clone(),
        )
        .with_number(-1_250_000.0, Some("$"));
        assert_eq!(verifier.verify(&claim).status, ClaimStatus::Verified);

        let positive_direction = ClaimBinding::new(
            "c2",
            "A loss of 1,250,000 USD was recorded.",
            "hash-num",
            anchor.clone(),
        )
        .with_number(1_250_000.0, Some("USD"));
        assert_eq!(verifier.verify(&positive_direction).status, ClaimStatus::Verified);

        let scaled_unit = ClaimBinding::new("c2b", "A loss of $1.25m", "hash-num", anchor.clone())
            .with_number(-1.25, Some("$m"));
        assert_eq!(verifier.verify(&scaled_unit).status, ClaimStatus::Verified);

        let wrong_amount = ClaimBinding::new("c3", "A loss of $1.2m", "hash-num", anchor.clone())
            .with_number(-1_200_000.0, Some("$m"));
        assert_eq!(verifier.verify(&wrong_amount).status, ClaimStatus::NumericMismatch);

        let wrong_unit = ClaimBinding::new("c4", "A loss of 1.25m EUR", "hash-num", anchor.clone())
            .with_number(-1_250_000.0, Some("EUR"));
        assert_eq!(verifier.verify(&wrong_unit).status, ClaimStatus::NumericMismatch);

        // A missing value at the cited anchor cannot support a number.
        let no_numeric = store_with(
            "m",
            "confidential",
            "hash-num",
            anchor,
            "No numeric cell here.",
            None,
            None,
        );
        let verifier = ClaimVerifier::new("m", "confidential", no_numeric);
        assert_eq!(verifier.verify(&claim).status, ClaimStatus::NumericMismatch);
    }

    #[test]
    fn higher_classification_source_is_blocked_even_in_same_matter() {
        let leaked = "Patient MRN 998877 is stable after the procedure.";
        let store = store_with("m", "phi", "phi-hash", docx_anchor(), leaked, None, None);
        let verifier = ClaimVerifier::from_store("m", "internal", &store);
        let claim = ClaimBinding::new("c1", "Clinical assertion", "phi-hash", docx_anchor());
        assert_eq!(verifier.verify(&claim).status, ClaimStatus::ClassificationLeak);
        assert!(verifier.verify_output_text(leaked).has_leaks());
        assert!(verifier
            .verify_output_text("The quarterly revenue statement is attached.")
            .clean);
    }

    #[test]
    fn nonexistent_anchor_is_unsupported_and_batch_marks_amber() {
        let store = store_with(
            "m",
            "public",
            "hash-a",
            docx_anchor(),
            "A permitted source sentence.",
            None,
            None,
        );
        let verifier = ClaimVerifier::new("m", "internal", store);
        let wrong_anchor = ClaimBinding::new(
            "c1",
            "unsupported",
            "hash-a",
            SourceAnchor::Docx {
                paragraph_idx: 9,
                section: None,
            },
        );
        assert_eq!(verifier.verify(&wrong_anchor).status, ClaimStatus::UnsupportedClaim);
        let results = verifier.verify_all(&[wrong_anchor]);
        assert_eq!(results.len(), 1);
        assert!(results[0].status.is_blocking());
    }

    #[test]
    fn anchor_only_claims_are_never_silently_verified() {
        let source = "Revenue grew to 42 million dollars in fiscal year 2024.";
        let store = store_with("m", "internal", "anchor-hash", docx_anchor(), source, None, None);
        let verifier = ClaimVerifier::new("m", "internal", store);

        let unsupported = ClaimBinding::new(
            "unsupported",
            "The board approved a new office lease.",
            "anchor-hash",
            docx_anchor(),
        );
        let unsupported_verdict = verifier.verify(&unsupported);
        assert_eq!(unsupported_verdict.status, ClaimStatus::UnsupportedClaim);
        assert!(unsupported_verdict.status.is_blocking());

        let partial = ClaimBinding::new(
            "partial",
            "Revenue grew rapidly.",
            "anchor-hash",
            docx_anchor(),
        );
        let partial_verdict = verifier.verify(&partial);
        assert_eq!(partial_verdict.status, ClaimStatus::AnchorOnly);
        assert!(partial_verdict.status.is_blocking());
        assert!(!partial_verdict.is_verified());
        assert_eq!(ClaimStatus::AnchorOnly.as_str(), "anchor_only");

        let entailed = ClaimBinding::new(
            "entailed",
            "Revenue grew.",
            "anchor-hash",
            docx_anchor(),
        );
        assert_eq!(verifier.verify(&entailed).status, ClaimStatus::Verified);
    }

    #[test]
    fn empty_and_unsupported_factual_ledgers_fail_closed() {
        let store = store_with(
            "m",
            "internal",
            "ledger-hash",
            docx_anchor(),
            "Revenue grew to 42 million dollars.",
            None,
            None,
        );

        let empty = store.verify_factual_ledger(&[], "m", "internal", true);
        assert!(empty.empty_ledger);
        assert!(!empty.all_verified);
        assert!(empty.failed_closed());
        assert!(empty.detail.contains("zero claim bindings"));
        assert_eq!(empty.claim_count, 0);

        let optional = verify_factual_ledger(&store, &[], "m", "internal", false);
        assert!(optional.empty_ledger);
        assert!(optional.all_verified);
        assert!(!optional.failed_closed());

        let unsupported = ClaimBinding::new(
            "c1",
            "The board approved a new office lease.",
            "ledger-hash",
            docx_anchor(),
        );
        let ledger = store.verify_factual_ledger(&[unsupported], "m", "internal", true);
        assert!(!ledger.all_verified);
        assert_eq!(ledger.blocking, 1);
        assert_eq!(ledger.verified, 0);
        assert_eq!(ledger.verdicts[0].status, ClaimStatus::UnsupportedClaim);

        let partial = ClaimBinding::new(
            "c2",
            "Revenue grew rapidly.",
            "ledger-hash",
            docx_anchor(),
        );
        let ledger = ClaimVerifier::from_store("m", "internal", &store)
            .verify_factual_ledger(&[partial], true);
        assert!(!ledger.all_verified);
        assert_eq!(ledger.verdicts[0].status, ClaimStatus::AnchorOnly);
    }

    #[test]
    fn bounded_edit_budget_config_is_honored() {
        let quote = "The device passed the thermal chamber test.";
        let store = store_with("m", "internal", "hash-e", docx_anchor(), quote, None, None);
        let claim = ClaimBinding::new(
            "c1",
            "The device paszed the thermal chamber test.",
            "hash-e",
            docx_anchor(),
        )
        .with_quote("The device paszed the thermal chamber test.");
        let strict = ClaimVerifier::new("m", "internal", store.clone());
        assert_eq!(strict.verify(&claim).status, ClaimStatus::Verified);
        let zero_edits = ClaimVerifier::new("m", "internal", store)
            .with_config(VerificationConfig {
                max_quote_edits: Some(0),
                ..VerificationConfig::default()
            });
        assert_eq!(zero_edits.verify(&claim).status, ClaimStatus::QuoteMismatch);
    }

    #[test]
    fn store_rejects_empty_hash_and_duplicate() {
        let mut store = EvidenceStore::new();
        let source = ImmutableSource {
            source_hash: String::new(),
            matter_id: "m".into(),
            classification: "public".into(),
            filename: "x.txt".into(),
            mime_type: "text/plain".into(),
            ingested_at_utc: "2026-01-01T00:00:00Z".into(),
            content_text: "x".into(),
            anchors: Vec::new(),
        };
        assert!(matches!(store.insert(source.clone()), Err(EvidenceError::EmptySourceHash)));
        store.restrict_pool("m", ["hash-1"]);
        assert!(store.get("m", "hash-1").is_none());
    }
}
