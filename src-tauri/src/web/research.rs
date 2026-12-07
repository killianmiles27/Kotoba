//! Multi-hop, evidence-first web research.
//!
//! This module is deliberately transport-agnostic: [`ResearchSession`] talks
//! to three small traits ([`ResearchSearch`], [`ResearchFetch`],
//! [`IdentifierResolver`]) so the full pipeline can be exercised offline with
//! in-memory fixtures. [`ResearchSession::live`] wires the real keyless
//! search, DNS-pinned extraction and identifier-resolution endpoints.
//!
//! Pipeline: query decomposition → parallel search batch → parallel fetch →
//! immutable (content-hashed) span ingestion → evidence-gap detection →
//! targeted follow-up hop / DOI citation chasing → contradiction detection →
//! citation-anchored [`ResearchDossier`]. No claim in the dossier is ever
//! emitted without a `[Sn]` anchor to a stored source span.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use url::Url;

use crate::web::cache::{canonical_url_key, WebCache};
use crate::web::extract::{
    chunk_markdown_by_headings, extract_meta, extract_title, fetch_and_extract,
    retry_after_from_headers, strip_tags,
};
use crate::web::search::{
    parse_arxiv_atom, primary_source_intents, relevance_content_tokens, SearchHit, SearchKeys,
    SearchOptions,
};

/// Default options for a multi-hop run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchOptions {
    /// Maximum number of search/fetch hops (1 = no follow-up).
    pub max_hops: usize,
    /// Sources fetched per hop.
    pub max_sources_per_query: usize,
    /// Immutable evidence spans kept in the ledger.
    pub max_spans: usize,
    /// Follow-up queries / identifiers chased per hop.
    pub max_followups: usize,
    /// Findings in the final dossier.
    pub max_findings: usize,
}

impl Default for ResearchOptions {
    fn default() -> Self {
        Self {
            max_hops: 3,
            max_sources_per_query: 6,
            max_spans: 48,
            max_followups: 4,
            max_findings: 8,
        }
    }
}

impl ResearchOptions {
    fn sane(&self) -> Self {
        Self {
            max_hops: self.max_hops.clamp(1, 8),
            max_sources_per_query: self.max_sources_per_query.clamp(1, 12),
            max_spans: self.max_spans.clamp(4, 200),
            max_followups: self.max_followups.clamp(0, 8),
            max_findings: self.max_findings.clamp(1, 30),
        }
    }
}

/// A search result reduced to the fields the research loop needs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchSource {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub date: String,
    pub source: String,
    pub content: Option<String>,
}

impl From<SearchHit> for ResearchSource {
    fn from(hit: SearchHit) -> Self {
        Self {
            title: hit.title,
            url: hit.url,
            snippet: hit.snippet,
            date: hit.date,
            source: hit.source,
            content: hit.content,
        }
    }
}

/// An extracted document from the fetch stage. `status` mirrors
/// `ExtractedPage::status`; only `ok` documents are ingested as evidence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchDocument {
    pub url: String,
    pub title: String,
    pub markdown: String,
    pub source: String,
    pub date: String,
    pub status: String,
}

/// One immutable evidence span. `sha256` covers canonical URL + heading +
/// text, so the same bytes can never be ingested twice under a new id and a
/// silently altered span is detectable by re-hashing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvidenceSpan {
    pub id: String,
    pub source_url: String,
    pub title: String,
    pub heading: String,
    pub text: String,
    pub source: String,
    pub date: String,
    pub sha256: String,
}

impl EvidenceSpan {
    pub fn new(
        source_url: &str,
        title: &str,
        heading: &str,
        text: &str,
        source: &str,
        date: &str,
    ) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(canonical_url_key(source_url).as_bytes());
        hasher.update(b"\0");
        hasher.update(heading.as_bytes());
        hasher.update(b"\0");
        hasher.update(text.as_bytes());
        let digest: String = hasher.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
        Self {
            id: format!("sp-{digest}"),
            source_url: source_url.to_string(),
            title: title.to_string(),
            heading: heading.to_string(),
            text: text.to_string(),
            source: source.to_string(),
            date: date.to_string(),
            sha256: digest,
        }
    }

    /// Reject an ingestion whose bytes no longer match its recorded digest.
    pub fn is_intact(&self) -> bool {
        let rebuilt = Self::new(
            &self.source_url,
            &self.title,
            &self.heading,
            &self.text,
            &self.source,
            &self.date,
        );
        rebuilt.sha256 == self.sha256 && rebuilt.id == self.id
    }
}

/// Append-only ledger. There is deliberately no `mutate` API: spans are
/// inserted once, keyed by their content digest, and only read thereafter.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvidenceLedger {
    spans: Vec<EvidenceSpan>,
}

impl EvidenceLedger {
    /// Insert a span. Returns `false` for duplicate or corrupted input.
    pub fn insert(&mut self, span: EvidenceSpan) -> bool {
        if !span.is_intact() || self.spans.iter().any(|s| s.sha256 == span.sha256) {
            return false;
        }
        self.spans.push(span);
        true
    }

    pub fn spans(&self) -> &[EvidenceSpan] {
        &self.spans
    }

    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }
}

#[async_trait]
pub trait ResearchSearch: Send + Sync {
    async fn search(&self, query: &str) -> Result<Vec<ResearchSource>, String>;
}

#[async_trait]
pub trait ResearchFetch: Send + Sync {
    async fn fetch(&self, url: &str, focus: &str) -> Result<ResearchDocument, String>;
}

#[async_trait]
pub trait IdentifierResolver: Send + Sync {
    async fn resolve(&self, identifier: &str) -> Result<ResolvedIdentifier, String>;
}

/// A citation found in the final dossier. Every `claim` is a verbatim span
/// quote and `span_id` points into the immutable ledger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Citation {
    pub label: String,
    pub claim: String,
    pub span_id: String,
    pub url: String,
    pub title: String,
    pub source: String,
    pub date: String,
}

/// Two evidence spans that make incompatible assertions about the same topic.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contradiction {
    pub topic: String,
    pub left_span_id: String,
    pub right_span_id: String,
    pub left_claim: String,
    pub right_claim: String,
    pub reason: String,
}

/// Citation-anchored research output.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchDossier {
    pub query: String,
    pub summary: String,
    pub findings: Vec<Citation>,
    pub contradictions: Vec<Contradiction>,
    pub gaps: Vec<String>,
    pub sources: Vec<ResearchSource>,
    pub notes: Vec<String>,
    pub hops: usize,
    pub evidence_count: usize,
}

impl ResearchDossier {
    fn new(query: &str) -> Self {
        Self {
            query: query.to_string(),
            summary: String::new(),
            findings: Vec::new(),
            contradictions: Vec::new(),
            gaps: Vec::new(),
            sources: Vec::new(),
            notes: Vec::new(),
            hops: 0,
            evidence_count: 0,
        }
    }

    /// Human-readable Markdown with inline `[S1]` anchors.
    pub fn markdown(&self) -> String {
        let mut out = format!("# Research dossier: {}\n\n{}\n", self.query, self.summary);
        out.push_str("\n## Findings\n");
        for c in &self.findings {
            out.push_str(&format!(
                "- {claim} [{label}] — {title} <{url}>\n",
                claim = c.claim,
                label = c.label,
                title = c.title,
                url = c.url
            ));
        }
        if !self.contradictions.is_empty() {
            out.push_str("\n## Contradictions\n");
            for c in &self.contradictions {
                out.push_str(&format!(
                    "- {} ({} vs {}): \"{}\" / \"{}\"\n",
                    c.topic, c.left_span_id, c.right_span_id, c.left_claim, c.right_claim
                ));
            }
        }
        if !self.gaps.is_empty() {
            out.push_str("\n## Remaining evidence gaps\n");
            for gap in &self.gaps {
                out.push_str(&format!("- {gap}\n"));
            }
        }
        out.push_str(&format!(
            "\n{} evidence spans from {} sources across {} hop(s).\n",
            self.evidence_count,
            self.sources.len(),
            self.hops
        ));
        out
    }
}

pub struct ResearchSession {
    search: Arc<dyn ResearchSearch>,
    fetch: Arc<dyn ResearchFetch>,
    resolver: Arc<dyn IdentifierResolver>,
    options: ResearchOptions,
}

impl ResearchSession {
    pub fn new(
        search: Arc<dyn ResearchSearch>,
        fetch: Arc<dyn ResearchFetch>,
        resolver: Arc<dyn IdentifierResolver>,
    ) -> Self {
        Self { search, fetch, resolver, options: ResearchOptions::default() }
    }

    pub fn with_options(mut self, options: ResearchOptions) -> Self {
        self.options = options.sane();
        self
    }

    /// Build a session backed by real keyless search, DNS-pinned extraction
    /// and the live identifier resolver.
    pub fn live() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .user_agent("Kotoba-Research/1.0 (research@kotoba.invalid)")
            .build()
            .map_err(|e| format!("could not build research client: {e}"))?;
        let cache = Arc::new(tokio::sync::Mutex::new(
            WebCache::open_in_memory().map_err(|e| format!("could not open research cache: {e}"))?,
        ));
        Ok(Self::new(
            Arc::new(LiveResearchSearch { client: client.clone(), cache: cache.clone(), keys: SearchKeys::default() }),
            Arc::new(LiveResearchFetch { client: client.clone(), cache }),
            Arc::new(LiveIdentifierResolver { client }),
        ))
    }

    /// Full multi-hop run. Never returns unanchored claims: if no evidence
    /// survives ingestion, the dossier reports gaps and empty findings.
    pub async fn run(&self, query: &str) -> Result<ResearchDossier, String> {
        let query = query.trim();
        if query.is_empty() {
            return Err("research query is empty".to_string());
        }
        let options = self.options.sane();
        let mut dossier = ResearchDossier::new(query);
        let mut ledger = EvidenceLedger::default();
        let mut seen_sources: HashSet<String> = HashSet::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut round_queries = decompose_query(query);
        let mut completed_hops = 0usize;

        for _hop in 0..options.max_hops {
            completed_hops += 1;
            // 1. Parallel search batch over the decomposed queries.
            let search_futures: Vec<_> = round_queries
                .iter()
                .map(|q| {
                    let search = self.search.clone();
                    let q = q.clone();
                    async move { search.search(&q).await }
                })
                .collect();
            let search_results = join_all(search_futures).await;
            let mut sources: Vec<ResearchSource> = Vec::new();
            for (q, result) in round_queries.iter().zip(search_results) {
                match result {
                    Ok(list) => {
                        for source in list {
                            let key = canonical_url_key(&source.url);
                            if key.is_empty() || !seen_sources.insert(key) {
                                continue;
                            }
                            sources.push(source);
                        }
                    }
                    Err(e) => dossier.notes.push(format!("search '{q}': {e}")),
                }
            }
            sources.sort_by(|a, b| {
                relevance_score(query, &a.title, &a.snippet, a.content.as_deref().unwrap_or(""))
                    .partial_cmp(&relevance_score(query, &b.title, &b.snippet, b.content.as_deref().unwrap_or("")))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .reverse()
            });
            sources.truncate(options.max_sources_per_query);
            dossier.sources.extend(sources.iter().cloned());

            // 2. Parallel immutable batch fetch.
            let fetch_futures: Vec<_> = sources
                .iter()
                .map(|source| {
                    let fetch = self.fetch.clone();
                    let url = source.url.clone();
                    let focus = query.to_string();
                    async move { fetch.fetch(&url, &focus).await }
                })
                .collect();
            let fetched = join_all(fetch_futures).await;
            for (result, source) in fetched.into_iter().zip(sources.iter()) {
                match result {
                    Ok(doc) if doc.status == "ok" => {
                        for (heading, body) in chunk_markdown_by_headings(&doc.markdown, 900) {
                            if body.trim().chars().count() < 40 {
                                continue;
                            }
                            let title = if doc.title.trim().is_empty() {
                                source.title.clone()
                            } else {
                                doc.title.clone()
                            };
                            let span = EvidenceSpan::new(
                                &doc.url,
                                &title,
                                &heading,
                                &body,
                                &doc.source,
                                &doc.date,
                            );
                            if ledger.len() >= options.max_spans {
                                break;
                            }
                            ledger.insert(span);
                        }
                    }
                    Ok(doc) => dossier.notes.push(format!("{}: status {}", doc.url, doc.status)),
                    Err(e) => dossier.notes.push(format!("{}: {e}", source.url)),
                }
            }

            // 3. DOI / academic / regulatory identifier chasing. Metadata is
            // ingested as an evidence span like any fetched page.
            let all_text = ledger
                .spans()
                .iter()
                .map(|s| format!("{} {}", s.title, s.text))
                .collect::<Vec<_>>()
                .join("\n");
            let mut chase_ids: Vec<String> = Vec::new();
            for id in identifier_candidates(&all_text) {
                if chase_ids.len() >= options.max_followups {
                    break;
                }
                if seen_ids.insert(id.to_ascii_lowercase()) {
                    chase_ids.push(id);
                }
            }
            let resolve_futures: Vec<_> = chase_ids
                .iter()
                .map(|id| {
                    let resolver = self.resolver.clone();
                    let id = id.clone();
                    async move { resolver.resolve(&id).await }
                })
                .collect();
            let resolved = join_all(resolve_futures).await;
            for (result, id) in resolved.into_iter().zip(chase_ids.iter()) {
                match result {
                    Ok(value) => {
                        let source = ResearchSource::from(value.clone());
                        dossier.sources.push(source);
                        let span = EvidenceSpan::new(
                            &value.url,
                            &value.title,
                            &format!("Resolved {}", value.kind.as_str()),
                            if value.summary.trim().is_empty() {
                                &value.title
                            } else {
                                &value.summary
                            },
                            &format!("resolved-{}", value.kind.as_str()),
                            &value.issued,
                        );
                        ledger.insert(span);
                    }
                    Err(e) => dossier.notes.push(format!("identifier '{id}': {e}")),
                }
            }

            // 4. Evidence-gap detection drives the next hop; DOI citation
            // queries are appended so the hop actually chases references.
            let gaps = evidence_gaps(query, ledger.spans(), options.max_followups);
            dossier.gaps = gaps.clone();
            if gaps.is_empty() || ledger.len() >= options.max_spans {
                break;
            }
            let mut next = gaps;
            for citation_query in citation_followup_queries(ledger.spans()) {
                if next.len() >= options.max_followups + 1 {
                    break;
                }
                next.push(citation_query);
            }
            let mut dedup = HashSet::new();
            round_queries = next
                .into_iter()
                .filter(|q| dedup.insert(q.to_ascii_lowercase()))
                .take(options.max_followups + 1)
                .collect();
        }

        // 5. Contradiction detection and citation anchoring.
        dossier.contradictions = detect_contradictions(ledger.spans());
        dossier.findings = anchor_findings(query, ledger.spans(), options.max_findings);
        dossier.summary = build_summary(query, &dossier.findings, &dossier.contradictions);
        dossier.hops = completed_hops;
        dossier.evidence_count = ledger.len();
        Ok(dossier)
    }
}

// ---------------------------------------------------------------------------
// Live adapters
// ---------------------------------------------------------------------------

struct LiveResearchSearch {
    client: reqwest::Client,
    cache: Arc<tokio::sync::Mutex<WebCache>>,
    keys: SearchKeys,
}

#[async_trait]
impl ResearchSearch for LiveResearchSearch {
    async fn search(&self, query: &str) -> Result<Vec<ResearchSource>, String> {
        let options = SearchOptions {
            query: query.to_string(),
            max_results: 8,
            fresh: None,
            site: None,
        };
        let cache = self.cache.lock().await;
        let output = crate::web::search::search(&self.client, &cache, &options, &self.keys).await?;
        Ok(output.results.into_iter().map(ResearchSource::from).collect())
    }
}

struct LiveResearchFetch {
    client: reqwest::Client,
    cache: Arc<tokio::sync::Mutex<WebCache>>,
}

#[async_trait]
impl ResearchFetch for LiveResearchFetch {
    async fn fetch(&self, url: &str, focus: &str) -> Result<ResearchDocument, String> {
        let cache = self.cache.lock().await;
        let page = fetch_and_extract(&self.client, &cache, url, focus, 8000)
            .await
            .map_err(|e| e.to_string())?;
        Ok(ResearchDocument {
            url: page.url,
            title: page.title,
            markdown: page.markdown,
            source: crate::web::cache::host_of(url).unwrap_or_else(|| "web".to_string()),
            date: page.published,
            status: page.status,
        })
    }
}

struct LiveIdentifierResolver {
    client: reqwest::Client,
}

#[async_trait]
impl IdentifierResolver for LiveIdentifierResolver {
    async fn resolve(&self, identifier: &str) -> Result<ResolvedIdentifier, String> {
        resolve_academic_and_regulatory_ids(&self.client, identifier).await
    }
}

// ---------------------------------------------------------------------------
// Query decomposition, gap detection, citation chasing
// ---------------------------------------------------------------------------

/// Split a broad topic into a small set of orthogonal subqueries and add
/// primary-source variants for obvious regulatory/academic topics.
pub fn decompose_query(query: &str) -> Vec<String> {
    let base = query.trim();
    if base.is_empty() {
        return Vec::new();
    }
    let mut out = vec![base.to_string()];
    for clause in base.split(|c: char| matches!(c, ';' | '?')) {
        let clause = clause.trim().trim_start_matches(|c: char| c == '-' || c == '*').trim();
        if clause.chars().count() >= 12 && clause.to_ascii_lowercase() != base.to_ascii_lowercase() {
            out.push(clause.to_string());
        }
    }
    for clause in base.split(" and ") {
        let clause = clause.trim();
        if clause.chars().count() >= 12 && clause.to_ascii_lowercase() != base.to_ascii_lowercase() {
            out.push(clause.to_string());
        }
    }
    let lower = base.to_ascii_lowercase();
    let intents = primary_source_intents(base);
    if intents.sec_edgar {
        out.push(format!("{base} SEC EDGAR official filing"));
    }
    if intents.eurlex {
        out.push(format!("{base} EUR-Lex CELEX official text"));
    }
    if intents.uk_legislation {
        out.push(format!("{base} legislation.gov.uk official act"));
    }
    if intents.openalex && !lower.contains("doi") {
        out.push(format!("{base} DOI original paper"));
    }
    let mut seen = HashSet::new();
    out.into_iter()
        .filter(|q| seen.insert(q.to_ascii_lowercase()))
        .take(6)
        .collect()
}

fn contains_token(text: &str, token: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let needle = token.to_ascii_lowercase();
    if needle.is_empty() {
        return false;
    }
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&needle) {
        let start = pos + rel;
        let end = start + needle.len();
        let before_ok = start == 0 || !lower.as_bytes()[start - 1].is_ascii_alphanumeric();
        let after_ok = end >= lower.len() || !lower.as_bytes()[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        pos = start + 1;
    }
    false
}

/// Tokens from the brief that no ingested span covers become targeted
/// follow-up queries. A single-source run also asks for corroboration.
pub fn evidence_gaps(query: &str, spans: &[EvidenceSpan], max: usize) -> Vec<String> {
    if max == 0 {
        return Vec::new();
    }
    let all_text = spans
        .iter()
        .map(|s| format!("{} {} {}", s.title, s.heading, s.text))
        .collect::<Vec<_>>()
        .join("\n");
    let mut gaps: Vec<String> = relevance_content_tokens(query)
        .into_iter()
        .filter(|t| t.chars().count() >= 4 && !contains_token(&all_text, t))
        .take(max)
        .map(|token| format!("{query} {token} official source"))
        .collect();
    if gaps.is_empty() {
        let hosts: HashSet<String> = spans
            .iter()
            .filter_map(|s| crate::web::cache::host_of(&s.source_url))
            .map(|h| h.to_ascii_lowercase())
            .collect();
        if hosts.len() < 2 {
            gaps.push(format!("{query} independent primary source corroboration"));
        }
    }
    gaps
}

/// DOI-bearing evidence becomes citation-chasing queries for the next hop.
pub fn citation_followup_queries(spans: &[EvidenceSpan]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for span in spans {
        for doi in extract_dois(&format!("{} {}", span.title, span.text)) {
            if seen.insert(doi.to_ascii_lowercase()) {
                out.push(format!("papers citing DOI {doi}"));
            }
            if out.len() >= 4 {
                return out;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Contradiction detection and anchored findings
// ---------------------------------------------------------------------------

const CONTRADICTION_STOPWORDS: &[&str] = &[
    "this", "that", "with", "from", "study", "results", "were", "their", "which", "there",
    "about", "after", "before", "these", "those", "review", "paper", "based",
];

fn content_tokens(text: &str) -> HashSet<String> {
    relevance_content_tokens(text)
        .into_iter()
        .filter(|t| t.chars().count() >= 4 && !CONTRADICTION_STOPWORDS.contains(&t.as_str()))
        .collect()
}

fn polarity(text: &str) -> i8 {
    let l = text.to_ascii_lowercase();
    let positive = ["increased", "increase", "improved", "higher", "rose", "benefit", "reduced risk"];
    let negative = ["decreased", "decrease", "reduced", "lower", "declined", "worsened", "no effect", "not associated", "does not"];
    let p = positive.iter().filter(|w| l.contains(*w)).count() as i8;
    let n = negative.iter().filter(|w| l.contains(*w)).count() as i8;
    p - n
}

/// Numeric values that look like measurements (percent, currency or a unit
/// suffix), not years or citation numbers.
fn measured_values(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut values = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let number = &text[start..i];
            let prefix_currency = start > 0 && bytes[start - 1] == b'$';
            let suffix = text[i..].trim_start();
            let suffix_unit = ["%", "mg", "kg", "million", "billion", "pts", "percentage points"]
                .iter()
                .any(|u| suffix.to_ascii_lowercase().starts_with(u));
            if prefix_currency || suffix_unit {
                values.push(format!(
                    "{}{}{}",
                    if prefix_currency { "$" } else { "" },
                    number,
                    suffix.chars().take(2).collect::<String>()
                ));
            }
        }
        i += 1;
    }
    values
}

fn short_claim(text: &str) -> String {
    let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= 220 {
        return t;
    }
    format!("{}...", t.chars().take(217).collect::<String>())
}

/// Flag spans that assert opposing directions or incompatible measured
/// values about the same topic (at least two shared content tokens).
pub fn detect_contradictions(spans: &[EvidenceSpan]) -> Vec<Contradiction> {
    let limit = spans.len().min(80);
    let tokens: Vec<HashSet<String>> = spans[..limit].iter().map(|s| content_tokens(&s.text)).collect();
    let mut out = Vec::new();
    for i in 0..limit {
        for j in i + 1..limit {
            let shared = tokens[i].intersection(&tokens[j]).count();
            if shared < 2 {
                continue;
            }
            let p1 = polarity(&spans[i].text);
            let p2 = polarity(&spans[j].text);
            let v1 = measured_values(&spans[i].text);
            let v2 = measured_values(&spans[j].text);
            let opposite_direction = (p1 > 0 && p2 < 0) || (p1 < 0 && p2 > 0);
            let different_values = shared >= 3
                && !v1.is_empty()
                && !v2.is_empty()
                && v1[0] != v2[0]
                && p1 == p2;
            if !opposite_direction && !different_values {
                continue;
            }
            let mut shared_tokens: Vec<String> = tokens[i]
                .intersection(&tokens[j])
                .into_iter()
                .cloned()
                .collect();
            shared_tokens.sort();
            let topic = shared_tokens.first().cloned().unwrap_or_else(|| "shared claim".to_string());
            out.push(Contradiction {
                topic,
                left_span_id: spans[i].id.clone(),
                right_span_id: spans[j].id.clone(),
                left_claim: short_claim(&spans[i].text),
                right_claim: short_claim(&spans[j].text),
                reason: if opposite_direction {
                    "opposing directional claims".to_string()
                } else {
                    format!("conflicting measured values ({} vs {})", v1[0], v2[0])
                },
            });
            if out.len() >= 12 {
                return out;
            }
        }
    }
    out
}

fn relevance_score(query: &str, title: &str, snippet: &str, content: &str) -> f64 {
    let tokens = relevance_content_tokens(query);
    if tokens.is_empty() {
        return 0.0;
    }
    let haystack = format!("{title} {snippet} {content}").to_ascii_lowercase();
    let matched = tokens.iter().filter(|t| contains_token(&haystack, t)).count();
    matched as f64 / tokens.len() as f64
}

/// Convert the highest-scoring spans into `[S1]`-labelled citations. The
/// `claim` is always a literal excerpt, never generated prose.
pub fn anchor_findings(query: &str, spans: &[EvidenceSpan], max: usize) -> Vec<Citation> {
    let mut scored: Vec<(f64, usize)> = spans
        .iter()
        .enumerate()
        .map(|(idx, span)| {
            let authority = match span.source.as_str() {
                s if s.starts_with("resolved-") => 0.20,
                "pubmed" | "pmc" | "crossref" | "openalex" | "sec-edgar" | "eurlex" => 0.18,
                "arxiv" | "legislation.gov.uk" | "wikipedia" | "wikidata" => 0.12,
                _ => 0.0,
            };
            let score = relevance_score(query, &span.title, &span.heading, &span.text) + authority;
            (score, idx)
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(max)
        .enumerate()
        .map(|(rank, (_, idx))| {
            let span = &spans[idx];
            Citation {
                label: format!("S{}", rank + 1),
                claim: short_claim(&span.text),
                span_id: span.id.clone(),
                url: span.source_url.clone(),
                title: if span.title.trim().is_empty() { span.heading.clone() } else { span.title.clone() },
                source: span.source.clone(),
                date: span.date.clone(),
            }
        })
        .collect()
}

fn build_summary(query: &str, findings: &[Citation], contradictions: &[Contradiction]) -> String {
    if findings.is_empty() {
        return format!(
            "No evidence spans were ingested for '{query}'. The gaps below are the targeted follow-ups needed before any claim can be made."
        );
    }
    let mut out = format!(
        "Evidence for '{query}' rests on {} inspected span(s) from {} source(s).",
        findings.len(),
        findings.iter().map(|f| &f.url).collect::<HashSet<_>>().len()
    );
    if !contradictions.is_empty() {
        out.push_str(&format!(
            " {} contradiction(s) are preserved rather than silently averaged.",
            contradictions.len()
        ));
    }
    out.push_str(" Key anchored findings follow; verify the excerpt against each cited span before quoting it.");
    out
}

// ---------------------------------------------------------------------------
// Academic / regulatory identifier resolution
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierKind {
    Doi,
    Arxiv,
    Pubmed,
    Cik,
    Celex,
    UkStatute,
    Unknown,
}

impl IdentifierKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Doi => "doi",
            Self::Arxiv => "arxiv",
            Self::Pubmed => "pubmed",
            Self::Cik => "cik",
            Self::Celex => "celex",
            Self::UkStatute => "uk_statute",
            Self::Unknown => "unknown",
        }
    }
}

/// Verified bibliographic / regulatory metadata for one identifier.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedIdentifier {
    pub kind: IdentifierKind,
    pub input: String,
    pub canonical_id: String,
    pub title: String,
    pub url: String,
    pub issued: String,
    pub authors: Vec<String>,
    pub summary: String,
    pub doi: String,
    pub extra: Value,
}

impl ResolvedIdentifier {
    fn new(kind: IdentifierKind, input: &str, id: &str) -> Self {
        Self {
            kind,
            input: input.to_string(),
            canonical_id: id.to_string(),
            title: String::new(),
            url: String::new(),
            issued: String::new(),
            authors: Vec::new(),
            summary: String::new(),
            doi: String::new(),
            extra: json!({}),
        }
    }
}

impl From<ResolvedIdentifier> for ResearchSource {
    fn from(value: ResolvedIdentifier) -> Self {
        Self {
            title: if value.title.is_empty() { value.canonical_id.clone() } else { value.title },
            url: value.url,
            snippet: value.summary.chars().take(360).collect(),
            date: value.issued,
            source: format!("resolved-{}", value.kind.as_str()),
            content: Some(value.summary),
        }
    }
}

/// Recognise an identifier without any network access.
pub fn classify_identifier(identifier: &str) -> IdentifierKind {
    let raw = identifier.trim();
    let l = raw.to_ascii_lowercase();
    if l.starts_with("doi:") || l.starts_with("https://doi.org/") || l.starts_with("http://doi.org/") || raw_doi_shape(&l) {
        return IdentifierKind::Doi;
    }
    if l.starts_with("arxiv:") || l.starts_with("arxiv.") || l.contains("arxiv.org/abs/") {
        return IdentifierKind::Arxiv;
    }
    if l.starts_with("pmid:") || l.starts_with("pubmed:")
        || (l.chars().all(|c| c.is_ascii_digit()) && (1..=8).contains(&l.len()))
    {
        return IdentifierKind::Pubmed;
    }
    if l.starts_with("cik:") || l.starts_with("cik ")
        || (l.chars().all(|c| c.is_ascii_digit()) && l.len() == 10)
    {
        return IdentifierKind::Cik;
    }
    if l.contains("celex") || celex_shape(&l) {
        return IdentifierKind::Celex;
    }
    if l.contains("legislation.gov.uk") || l.starts_with("ukpga/") || l.starts_with("uksi/")
        || (l.contains(" act ") && l.chars().any(|c| c.is_ascii_digit()))
        || l.starts_with("uk statute")
    {
        return IdentifierKind::UkStatute;
    }
    IdentifierKind::Unknown
}

fn raw_doi_shape(lower: &str) -> bool {
    let Some(rest) = lower.strip_prefix("10.") else { return false };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (4..=9).contains(&digits.len()) && rest[digits.len()..].starts_with('/')
}

fn celex_shape(lower: &str) -> bool {
    // CELEX identifiers: 1-2 digit sector + 4 digit year + type letter + number.
    let b = lower.as_bytes();
    if b.len() < 8 || !b.iter().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let year_start = if b[1].is_ascii_digit() && b[2].is_ascii_digit() { 2 } else { 1 };
    b.get(year_start..year_start + 4).map(|s| s.iter().all(u8::is_ascii_digit)).unwrap_or(false)
        && b.get(year_start + 4).map(u8::is_ascii_alphabetic).unwrap_or(false)
}

/// Strip human prefixes and normalise the canonical form used by each API.
pub fn normalize_identifier(identifier: &str) -> String {
    let mut s = identifier.trim().to_string();
    let lower = s.to_ascii_lowercase();
    for prefix in [
        "https://doi.org/", "http://doi.org/", "doi:", "arxiv:", "arxiv.",
        "pmid:", "pubmed:", "cik:", "celex:", "uk statute:",
    ] {
        if lower.starts_with(prefix) {
            s = s[prefix.len()..].trim().to_string();
            break;
        }
    }
    match classify_identifier(identifier) {
        IdentifierKind::Cik => {
            let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() <= 10 {
                format!("{:0>10}", digits)
            } else {
                digits
            }
        }
        IdentifierKind::Celex => s.to_ascii_uppercase().replace(' ', ""),
        IdentifierKind::UkStatute => s.trim_end_matches('.').to_string(),
        _ => s,
    }
}

/// Extract DOI strings from free text (no regex crate needed).
pub fn extract_dois(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = text[pos..].find("10.") {
        let start = pos + rel;
        let after = &text[start + 3..];
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if (4..=9).contains(&digits.len()) && after[digits.len()..].starts_with('/') {
            let tail_start = start + 3 + digits.len();
            let mut end = tail_start;
            for c in text[tail_start..].chars() {
                if c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | ',' | ';' | ')' | ']') {
                    break;
                }
                end += c.len_utf8();
            }
            let doi = text[start..end].trim_end_matches('.').to_string();
            if !out.iter().any(|d: &String| d.eq_ignore_ascii_case(&doi)) {
                out.push(doi);
            }
            pos = end;
        } else {
            pos = start + 3;
        }
    }
    out
}

/// Pull chaseable identifiers out of fetched text: DOIs plus prefixed
/// arXiv / PMID / CIK / CELEX identifiers.
pub fn identifier_candidates(text: &str) -> Vec<String> {
    let mut out = extract_dois(text);
    let lower = text.to_ascii_lowercase();
    for (prefix, kind) in [
        ("arxiv:", IdentifierKind::Arxiv),
        ("pmid:", IdentifierKind::Pubmed),
        ("cik:", IdentifierKind::Cik),
        ("celex:", IdentifierKind::Celex),
    ] {
        let mut pos = 0;
        while pos < lower.len() {
            let Some(rel) = lower[pos..].find(prefix) else { break };
            let start = pos + rel + prefix.len();
            let tail = &text[start..];
            let id: String = tail
                .chars()
                .take_while(|c| match kind {
                    IdentifierKind::Arxiv => c.is_ascii_alphanumeric() || matches!(c, '.' | '/'),
                    IdentifierKind::Celex => c.is_ascii_alphanumeric(),
                    _ => c.is_ascii_digit(),
                })
                .collect();
            let id = id.trim_end_matches('.').to_string();
            if !id.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                out.push(id);
            }
            pos = start.max(pos + 1);
        }
    }
    out
}

async fn get_response(
    client: &reqwest::Client,
    url: Url,
    accept: &str,
) -> Result<reqwest::Response, String> {
    let host = url.host_str().unwrap_or("unknown").to_ascii_lowercase();
    for attempt in 0..3u32 {
        let response = client
            .get(url.clone())
            .header("Accept", accept)
            .header("User-Agent", "Kotoba-Research/1.0 (research@kotoba.invalid)")
            .timeout(std::time::Duration::from_secs(12))
            .send()
            .await
            .map_err(|e| format!("request failed for {url}: {e}"))?;
        if response.status().as_u16() == 429 {
            let header = retry_after_from_headers(response.headers());
            let delay = if header.is_zero() {
                std::time::Duration::from_secs(1u64 << attempt)
            } else {
                header
            };
            crate::web::extract::note_host_rate_limit(&host, delay);
            tokio::time::sleep(delay).await;
            continue;
        }
        if !response.status().is_success() {
            return Err(format!("HTTP {} for {url}", response.status()));
        }
        return Ok(response);
    }
    Err(format!("rate limited after 3 attempts for {url}"))
}

async fn get_json_value(client: &reqwest::Client, url: Url) -> Result<Value, String> {
    let response = get_response(client, url, "application/json").await?;
    response.json::<Value>().await.map_err(|e| format!("bad JSON: {e}"))
}

async fn get_text_body(client: &reqwest::Client, url: Url) -> Result<String, String> {
    let response = get_response(client, url, "text/html,application/xhtml+xml").await?;
    Ok(response.text().await.unwrap_or_default())
}

/// Resolve a DOI/arXiv/PMID/CIK/CELEX/UK-statute identifier to verified
/// metadata and an official full-text URL. Unknown identifiers return an
/// error rather than a guessed citation.
pub async fn resolve_academic_and_regulatory_ids(
    client: &reqwest::Client,
    identifier: &str,
) -> Result<ResolvedIdentifier, String> {
    let kind = classify_identifier(identifier);
    let id = normalize_identifier(identifier);
    if id.is_empty() || kind == IdentifierKind::Unknown {
        return Err(format!("unrecognised academic/regulatory identifier: '{identifier}'"));
    }
    match kind {
        IdentifierKind::Doi => {
            let url = Url::parse(&format!("https://api.crossref.org/works/{id}"))
                .map_err(|e| format!("bad DOI URL: {e}"))?;
            let value = get_json_value(client, url).await?;
            let mut resolved = parse_crossref_work(&value, identifier);
            resolved.canonical_id = id;
            Ok(resolved)
        }
        IdentifierKind::Arxiv => {
            let mut url = Url::parse("https://export.arxiv.org/api/query")
                .map_err(|e| format!("bad arXiv endpoint: {e}"))?;
            url.query_pairs_mut().append_pair("id_list", &id);
            let xml = get_text_body(client, url).await?;
            let hit = parse_arxiv_atom(&xml, 1).into_iter().next().ok_or_else(|| {
                format!("arXiv returned no metadata for {id}")
            })?;
            let mut resolved = ResolvedIdentifier::new(kind, identifier, &id);
            resolved.title = hit.title;
            resolved.url = hit.url;
            resolved.issued = hit.date;
            resolved.summary = hit.content.unwrap_or(hit.snippet);
            Ok(resolved)
        }
        IdentifierKind::Pubmed => {
            let mut url = Url::parse("https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi")
                .map_err(|e| format!("bad PubMed endpoint: {e}"))?;
            {
                let mut qp = url.query_pairs_mut();
                qp.append_pair("db", "pubmed");
                qp.append_pair("id", &id);
                qp.append_pair("retmode", "json");
                qp.append_pair("tool", "kotoba");
                qp.append_pair("email", "research@kotoba.invalid");
            }
            let value = get_json_value(client, url).await?;
            let mut resolved = parse_pmid_summary(&value, &id);
            resolved.canonical_id = id;
            Ok(resolved)
        }
        IdentifierKind::Cik => {
            let padded = format!("{:0>10}", id.chars().filter(|c| c.is_ascii_digit()).collect::<String>());
            let url = Url::parse(&format!("https://data.sec.gov/submissions/{padded}.json"))
                .map_err(|e| format!("bad SEC endpoint: {e}"))?;
            let value = get_json_value(client, url).await?;
            let mut resolved = parse_sec_submissions(&value, &padded);
            resolved.canonical_id = padded;
            Ok(resolved)
        }
        IdentifierKind::Celex => {
            let url = Url::parse(&format!(
                "https://eur-lex.europa.eu/legal-content/EN/TXT/?uri=CELEX:{id}"
            ))
            .map_err(|e| format!("bad CELEX URL: {e}"))?;
            let text = get_text_body(client, url.clone()).await?;
            let mut resolved = ResolvedIdentifier::new(kind, identifier, &id);
            resolved.title = extract_title(&text)
                .or_else(|| extract_meta(&text, &["og:title", "description"]))
                .unwrap_or_else(|| format!("CELEX {id}"));
            resolved.url = url.to_string();
            resolved.summary = extract_meta(&text, &["description", "og:description"])
                .map(|s| strip_tags(&s))
                .unwrap_or_default();
            Ok(resolved)
        }
        IdentifierKind::UkStatute => {
            let (year, chapter) = uk_statute_parts(&id);
            let url = if let (Some(year), Some(chapter)) = (year, chapter) {
                format!("https://www.legislation.gov.uk/ukpga/{year}/{chapter}/contents")
            } else {
                let mut search = Url::parse("https://www.legislation.gov.uk/search")
                    .map_err(|e| format!("bad UK legislation endpoint: {e}"))?;
                search.query_pairs_mut().append_pair("query", &id);
                search.to_string()
            };
            let url = Url::parse(&url).map_err(|e| format!("bad UK statute URL: {e}"))?;
            let text = get_text_body(client, url.clone()).await?;
            let mut resolved = ResolvedIdentifier::new(kind, identifier, &id);
            resolved.title = extract_title(&text).unwrap_or_else(|| id.clone());
            resolved.url = url.to_string();
            resolved.issued = year.map(|y| y.to_string()).unwrap_or_default();
            Ok(resolved)
        }
        IdentifierKind::Unknown => Err(format!("unrecognised identifier: '{identifier}'")),
    }
}

/// Extract a four-digit year and optional chapter number from a UK statute
/// citation such as `Data Protection Act 2018 c. 12`.
pub fn uk_statute_parts(identifier: &str) -> (Option<u32>, Option<u32>) {
    let bytes = identifier.as_bytes();
    let mut year = None;
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if bytes[i..i + 4].iter().all(u8::is_ascii_digit) {
            let candidate: u32 = identifier[i..i + 4].parse().unwrap_or(0);
            if (1800..=2100).contains(&candidate) {
                year = Some(candidate);
                break;
            }
        }
        i += 1;
    }
    let lower = identifier.to_ascii_lowercase();
    let chapter = ["c.", "ch.", "chapter "]
        .iter()
        .find_map(|prefix| {
            let at = lower.find(prefix)? + prefix.len();
            let digits: String = identifier[at..].chars().skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u32>().ok()
        });
    (year, chapter)
}

/// Parse a Crossref `/works/{doi}` response.
pub fn parse_crossref_work(value: &Value, input: &str) -> ResolvedIdentifier {
    let msg = value.get("message").unwrap_or(value);
    let doi = msg.get("DOI").and_then(Value::as_str).unwrap_or_default().to_string();
    let mut resolved = ResolvedIdentifier::new(IdentifierKind::Doi, input, &doi);
    resolved.title = match msg.get("title") {
        Some(Value::Array(t)) => t.first().and_then(Value::as_str).unwrap_or("").to_string(),
        Some(Value::String(t)) => t.clone(),
        _ => String::new(),
    };
    resolved.doi = doi.clone();
    resolved.url = msg
        .get("URL")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("https://doi.org/{doi}"));
    resolved.issued = crossref_date(msg);
    resolved.authors = msg
        .get("author")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| {
            match a.get("name").and_then(Value::as_str) {
                Some(n) => Some(n.to_string()),
                None => {
                    let given = a.get("given").and_then(Value::as_str).unwrap_or("");
                    let family = a.get("family").and_then(Value::as_str).unwrap_or("");
                    let joined = format!("{given} {family}").trim().to_string();
                    if joined.is_empty() { None } else { Some(joined) }
                }
            }
        })
        .take(12)
        .collect();
    let abstract_text = msg.get("abstract").and_then(Value::as_str).unwrap_or("");
    resolved.summary = strip_tags(&crate::web::extract::decode_entities(abstract_text));
    resolved.extra = json!({
        "journal": msg.get("container-title").and_then(Value::as_array).and_then(|a| a.first()).and_then(Value::as_str).unwrap_or(""),
        "type": msg.get("type").and_then(Value::as_str).unwrap_or(""),
        "cited_by": msg.get("is-referenced-by-count").and_then(Value::as_u64).unwrap_or(0),
    });
    resolved
}

fn crossref_date(value: &Value) -> String {
    for field in ["published", "published-print", "published-online", "created"] {
        let Some(node) = value.get(field) else { continue };
        if let Some(dt) = node.get("date-time").and_then(Value::as_str) {
            return dt.chars().take(10).collect();
        }
        if let Some(parts) = node.get("date-parts").and_then(Value::as_array) {
            if let Some(day) = parts.first().and_then(Value::as_array) {
                return day.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("-");
            }
        }
    }
    String::new()
}

/// Parse an NCBI ESummary response into verified PubMed metadata.
pub fn parse_pmid_summary(value: &Value, pmid: &str) -> ResolvedIdentifier {
    let mut resolved = ResolvedIdentifier::new(IdentifierKind::Pubmed, pmid, pmid);
    let Some(item) = value.get("result").and_then(|r| r.get(pmid)) else { return resolved };
    resolved.title = item.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    resolved.url = format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/");
    resolved.issued = item
        .get("pubdate")
        .and_then(Value::as_str)
        .map(|d| d.chars().take(4).collect())
        .unwrap_or_default();
    resolved.authors = item
        .get("authors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| a.get("name").and_then(Value::as_str).map(str::to_string))
        .take(12)
        .collect();
    let journal = item
        .get("fulljournalname")
        .and_then(Value::as_str)
        .or_else(|| item.get("source").and_then(Value::as_str))
        .unwrap_or("");
    resolved.doi = item
        .get("articleids")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|id| id.get("idtype").and_then(Value::as_str) == Some("doi"))
        .and_then(|id| id.get("value").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    resolved.summary = if journal.is_empty() {
        format!("PubMed record {pmid}")
    } else {
        format!("{journal}; PMID {pmid}")
    };
    resolved.extra = json!({ "journal": journal, "pmid": pmid });
    resolved
}

/// Parse a SEC `submissions/CIK##########.json` response and select the most
/// recent 10-K (or other major form) for a canonical filing URL.
pub fn parse_sec_submissions(value: &Value, cik: &str) -> ResolvedIdentifier {
    let mut resolved = ResolvedIdentifier::new(IdentifierKind::Cik, cik, cik);
    resolved.title = value.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let recent = value.get("filings").and_then(|f| f.get("recent"));
    let Some(recent) = recent else { return resolved };
    let forms = recent.get("form").and_then(Value::as_array);
    let dates = recent.get("filingDate").and_then(Value::as_array);
    let accessions = recent.get("accessionNumber").and_then(Value::as_array);
    let documents = recent.get("primaryDocument").and_then(Value::as_array);
    let index = forms
        .and_then(|forms| {
            ["10-K", "10-Q", "8-K"]
                .iter()
                .find_map(|want| forms.iter().position(|f| f.as_str() == Some(*want)))
        })
        .unwrap_or(0);
    let field = |v: Option<&Vec<Value>>| -> String {
        v.and_then(|a| a.get(index)).and_then(Value::as_str).unwrap_or("").to_string()
    };
    let form = field(forms);
    let accession = field(accessions);
    let document = field(documents);
    resolved.issued = field(dates);
    resolved.url = if !accession.is_empty() && !document.is_empty() {
        format!(
            "https://www.sec.gov/Archives/edgar/data/{}/{}/{}",
            cik.trim_start_matches('0'),
            accession.replace('-', ""),
            document
        )
    } else {
        format!("https://www.sec.gov/cgi-bin/browse-edgar?action=getcompany&CIK={cik}")
    };
    resolved.summary = format!(
        "{} filed {} on {} (CIK {cik}).",
        if form.is_empty() { "SEC filing".to_string() } else { form.clone() },
        resolved.issued,
        resolved.title
    )
    .replace(" on  (", " (");
    resolved.extra = json!({
        "form": form,
        "accession_number": accession,
        "cik": cik,
    });
    resolved
}

// ---------------------------------------------------------------------------
// Tests — all offline, zero live network calls
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct MockSearch {
        calls: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl ResearchSearch for MockSearch {
        async fn search(&self, query: &str) -> Result<Vec<ResearchSource>, String> {
            self.calls.lock().unwrap().push(query.to_string());
            if query.contains("semaglutide") {
                Ok(vec![
                    ResearchSource {
                        title: "SELECT trial primary result".into(),
                        url: "https://pubmed.ncbi.nlm.nih.gov/37952131/".into(),
                        snippet: "semaglutide cardiovascular outcomes".into(),
                        date: "2023".into(),
                        source: "pubmed".into(),
                        content: None,
                    },
                    ResearchSource {
                        title: "Crossref record".into(),
                        url: "https://doi.org/10.1056/NEJMoa2307563".into(),
                        snippet: "original trial report".into(),
                        date: "2023".into(),
                        source: "crossref".into(),
                        content: None,
                    },
                ])
            } else {
                Ok(vec![ResearchSource {
                    title: "Follow-up official source".into(),
                    url: "https://www.nejm.org/doi/full/10.1056/NEJMoa2307563".into(),
                    snippet: query.to_string(),
                    date: "2024".into(),
                    source: "nejm".into(),
                    content: None,
                }])
            }
        }
    }

    struct MockFetch;

    #[async_trait]
    impl ResearchFetch for MockFetch {
        async fn fetch(&self, url: &str, _focus: &str) -> Result<ResearchDocument, String> {
            let markdown = if url.contains("pubmed") {
                "# Outcomes\n\nSemaglutide reduced cardiovascular outcomes by 20% in the SELECT trial. This is the primary result from the trial investigators."
            } else if url.contains("nejm") {
                "# Contradiction\n\nSemaglutide increased cardiovascular outcomes by 20% in the SELECT trial. An editorial disputes the primary result. DOI: 10.1056/NEJMoa2307563"
            } else {
                "# Metadata\n\nCrossref record DOI 10.1056/NEJMoa2307563 for the semaglutide cardiovascular outcomes report."
            };
            Ok(ResearchDocument {
                url: url.to_string(),
                title: "Mock source".into(),
                markdown: markdown.to_string(),
                source: crate::web::cache::host_of(url).unwrap_or_else(|| "mock".to_string()),
                date: "2024-01-01".into(),
                status: "ok".into(),
            })
        }
    }

    struct MockResolver {
        calls: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl IdentifierResolver for MockResolver {
        async fn resolve(&self, identifier: &str) -> Result<ResolvedIdentifier, String> {
            self.calls.lock().unwrap().push(identifier.to_string());
            let mut value = ResolvedIdentifier::new(IdentifierKind::Doi, identifier, identifier);
            value.title = "Verified trial record".into();
            value.url = format!("https://doi.org/{identifier}");
            value.summary = "Crossref confirms the semaglutide cardiovascular outcomes report.".into();
            value.issued = "2023-11-11".into();
            Ok(value)
        }
    }

    #[test]
    fn decomposition_adds_primary_source_variants_and_dedups() {
        let q = decompose_query("semaglutide cardiovascular outcomes paper and kidney outcomes");
        assert_eq!(q[0], "semaglutide cardiovascular outcomes paper and kidney outcomes");
        assert!(q.iter().any(|s| s.contains("kidney outcomes")));
        assert!(q.iter().any(|s| s.contains("DOI")));
        assert!(decompose_query("  ").is_empty());
        let sec = decompose_query("Apple 10-K SEC EDGAR revenue");
        assert!(sec.iter().any(|s| s.contains("SEC EDGAR official filing")));
        let mut seen = HashSet::new();
        assert!(sec.iter().all(|s| seen.insert(s.to_ascii_lowercase())));
    }

    #[test]
    fn identifier_classification_and_normalisation_are_deterministic() {
        assert_eq!(classify_identifier("doi:10.1056/NEJMoa2307563"), IdentifierKind::Doi);
        assert_eq!(classify_identifier("https://doi.org/10.1038/s41586-021-03819-2"), IdentifierKind::Doi);
        assert_eq!(classify_identifier("arXiv:2401.12345v2"), IdentifierKind::Arxiv);
        assert_eq!(classify_identifier("PMID:37952131"), IdentifierKind::Pubmed);
        assert_eq!(classify_identifier("37952131"), IdentifierKind::Pubmed);
        assert_eq!(classify_identifier("CIK:320193"), IdentifierKind::Cik);
        assert_eq!(classify_identifier("CELEX:32016R0679"), IdentifierKind::Celex);
        assert_eq!(classify_identifier("Data Protection Act 2018 c. 12"), IdentifierKind::UkStatute);
        assert_eq!(classify_identifier("how to bake bread"), IdentifierKind::Unknown);
        assert_eq!(normalize_identifier("CIK:320193"), "0000320193");
        assert_eq!(normalize_identifier("celex:32016r0679"), "32016R0679");
        assert_eq!(normalize_identifier("doi:10.1056/NEJMoa2307563"), "10.1056/NEJMoa2307563");
        assert_eq!(uk_statute_parts("Data Protection Act 2018 c. 12"), (Some(2018), Some(12)));
    }

    #[test]
    fn identifier_candidates_find_dois_and_prefixed_ids() {
        let text = "See 10.1056/NEJMoa2307563 and PMID:37952131 plus arXiv:2401.12345v2 and CIK:320193.";
        let ids = identifier_candidates(text);
        assert!(ids.iter().any(|i| i.starts_with("10.1056/NEJMoa")), "ids: {ids:?}");
        assert!(ids.contains(&"37952131".to_string()), "ids: {ids:?}");
        assert!(ids.contains(&"2401.12345v2".to_string()), "ids: {ids:?}");
        assert!(ids.contains(&"320193".to_string()), "ids: {ids:?}");
        assert_eq!(extract_dois("10.1056/NEJMoa2307563, 10.1038/s41586-021-03819-2.").len(), 2);
    }

    #[test]
    fn offline_parsers_cover_crossref_pmid_sec_and_uk_statutes() {
        let cr = parse_crossref_work(
            &json!({"message":{
                "DOI":"10.1056/NEJMoa2307563",
                "title":["Semaglutide and Cardiovascular Outcomes"],
                "author":[{"given":"Andrew","family":"Lincoff"}],
                "published":{"date-parts":[[2023,11,11]]},
                "abstract":"Background: <i>trial</i> outcomes.",
                "container-title":["N Engl J Med"],
                "is-referenced-by-count":42,
                "type":"journal-article"
            }}),
            "10.1056/NEJMoa2307563",
        );
        assert_eq!(cr.kind, IdentifierKind::Doi);
        assert_eq!(cr.title, "Semaglutide and Cardiovascular Outcomes");
        assert_eq!(cr.issued, "2023-11-11");
        assert_eq!(cr.authors, vec!["Andrew Lincoff"]);
        assert!(cr.summary.contains("trial outcomes"));
        assert_eq!(cr.extra["cited_by"], 42);

        let pm = parse_pmid_summary(
            &json!({"result":{"37952131":{
                "title":"SELECT trial report","pubdate":"2023 Nov",
                "fulljournalname":"N Engl J Med",
                "authors":[{"name":"Lincoff AM"}],
                "articleids":[{"idtype":"doi","value":"10.1056/NEJMoa2307563"}]
            }}}),
            "37952131",
        );
        assert_eq!(pm.url, "https://pubmed.ncbi.nlm.nih.gov/37952131/");
        assert_eq!(pm.doi, "10.1056/NEJMoa2307563");

        let sec = parse_sec_submissions(
            &json!({
                "cik":"0000320193","name":"Apple Inc.",
                "filings":{"recent":{
                    "form":["10-Q","10-K","8-K"],
                    "filingDate":["2025-06-01","2024-10-31","2024-08-01"],
                    "accessionNumber":["0000320193-25-000070","0000320193-24-000081","0000320193-24-000060"],
                    "primaryDocument":["aapl-20250601.htm","aapl-20240928.htm","aapl-20240801.htm"]
                }}
            }),
            "0000320193",
        );
        assert_eq!(sec.title, "Apple Inc.");
        assert_eq!(sec.issued, "2024-10-31");
        assert!(sec.url.contains("000032019324000081/aapl-20240928.htm"));
    }

    #[test]
    fn evidence_ledger_is_append_only_and_content_addressed() {
        let span = EvidenceSpan::new("https://example.com/a", "T", "H", "enough evidence text here", "web", "2024");
        assert!(span.is_intact());
        let mut ledger = EvidenceLedger::default();
        assert!(ledger.insert(span.clone()));
        assert!(!ledger.insert(span.clone()), "duplicate digest rejected");
        assert_eq!(ledger.len(), 1);
        let mut tampered = span.clone();
        tampered.text.push('!');
        assert!(!tampered.is_intact());
        assert!(!ledger.insert(tampered));
        assert_eq!(ledger.len(), 1, "ledger unchanged");
    }

    #[test]
    fn gaps_and_citation_chasing_are_driven_by_evidence() {
        let span = EvidenceSpan::new("https://example.com/a", "T", "H", "semaglutide outcomes reduce events", "web", "2024");
        let gaps = evidence_gaps("semaglutide outcomes reduce events", &[span.clone()], 4);
        assert_eq!(gaps.len(), 1, "single source asks for corroboration: {gaps:?}");
        assert!(gaps[0].contains("corroboration"));
        let missing = evidence_gaps("semaglutide outcomes nephropathy", &[span.clone()], 4);
        assert!(missing.iter().any(|q| q.contains("nephropathy")), "gaps: {missing:?}");
        assert!(evidence_gaps("anything", &[span], 0).is_empty());

        let doi_span = EvidenceSpan::new(
            "https://doi.org/10.1056/NEJMoa2307563", "T", "H",
            "Report DOI 10.1056/NEJMoa2307563 confirms outcomes.", "crossref", "2023",
        );
        let followups = citation_followup_queries(&[doi_span]);
        assert_eq!(followups, vec!["papers citing DOI 10.1056/NEJMoa2307563"]);
    }

    #[test]
    fn contradiction_detector_flags_opposing_claims_with_shared_topic() {
        let a = EvidenceSpan::new("https://a.example", "A", "", "Semaglutide reduced cardiovascular outcomes by 20% in the SELECT trial participants.", "web", "2024");
        let b = EvidenceSpan::new("https://b.example", "B", "", "Semaglutide increased cardiovascular outcomes by 20% in the SELECT trial participants.", "web", "2024");
        let found = detect_contradictions(&[a, b]);
        assert_eq!(found.len(), 1, "contradiction: {found:?}");
        assert!(found[0].reason.contains("opposing"));
        assert!(found[0].topic.contains("semaglutide") || found[0].topic.contains("cardiovascular"));

        let unrelated = EvidenceSpan::new("https://c.example", "C", "", "Basil prefers sunny windows and regular watering indoors.", "web", "2024");
        assert!(detect_contradictions(&[a_for_unrelated(), unrelated]).is_empty());
    }

    fn a_for_unrelated() -> EvidenceSpan {
        EvidenceSpan::new("https://a.example", "A", "", "Semaglutide reduced cardiovascular outcomes by 20% in the SELECT trial participants.", "web", "2024")
    }

    #[tokio::test]
    async fn research_session_runs_multi_hop_and_anchors_every_finding() {
        let search = Arc::new(MockSearch { calls: Mutex::new(Vec::new()) });
        let resolver = Arc::new(MockResolver { calls: Mutex::new(Vec::new()) });
        let session = ResearchSession::new(search.clone(), Arc::new(MockFetch), resolver.clone())
            .with_options(ResearchOptions {
                max_hops: 3,
                max_sources_per_query: 3,
                max_spans: 20,
                max_followups: 3,
                max_findings: 3,
            });
        let dossier = session
            .run("semaglutide cardiovascular outcomes nephropathy")
            .await
            .expect("dossier");

        assert!(dossier.hops >= 2, "follow-up hop must run: hops={}", dossier.hops);
        assert!(dossier.evidence_count >= 3, "evidence count: {}", dossier.evidence_count);
        assert!(!dossier.findings.is_empty());
        assert!(dossier.findings.iter().all(|f| {
            !f.span_id.is_empty() && !f.url.is_empty() && !f.claim.is_empty() && !f.label.is_empty()
        }), "every finding is anchored: {:?}", dossier.findings);
        let labels: Vec<String> = dossier.findings.iter().map(|f| f.label.clone()).collect();
        assert_eq!(
            labels,
            ["S1", "S2", "S3"][..dossier.findings.len().min(3)]
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
        );
        assert!(!resolver.calls.lock().unwrap().is_empty(), "DOI chasing called resolver");
        let calls = search.calls.lock().unwrap();
        assert!(calls.len() >= 2, "decomposition produced parallel searches: {calls:?}");
        assert!(calls.iter().any(|q| q.contains("nephropathy")), "gap-driven follow-up: {calls:?}");
        let md = dossier.markdown();
        assert!(md.contains("[S1]"), "markdown includes anchors: {md}");
        assert!(md.contains("evidence spans"), "markdown includes provenance count");
        assert!(dossier.notes.iter().all(|n| !n.is_empty()));
    }

    #[tokio::test]
    async fn empty_query_is_rejected_and_failed_sources_yield_empty_dossier() {
        struct FailingSearch;
        #[async_trait]
        impl ResearchSearch for FailingSearch {
            async fn search(&self, _query: &str) -> Result<Vec<ResearchSource>, String> {
                Err("offline failure".to_string())
            }
        }
        let session = ResearchSession::new(
            Arc::new(FailingSearch),
            Arc::new(MockFetch),
            Arc::new(MockResolver { calls: Mutex::new(Vec::new()) }),
        );
        assert!(session.run("   ").await.is_err());
        let dossier = session.run("some topic").await.expect("empty dossier");
        assert!(dossier.findings.is_empty());
        assert!(dossier.evidence_count == 0);
        assert!(dossier.summary.contains("No evidence spans"));
        assert!(!dossier.notes.is_empty());
    }
}
