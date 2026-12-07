//! Tiered pluggable web search with zero search-provider SDKs.
//!
//! Tiers, in order:
//! 1. **BYOK** (user-supplied keys): Tavily → Brave → Exa → Serper. The
//!    first adapter that returns results wins and the payload is cached.
//! 2. **Built-in keyless**: DuckDuckGo HTML + Bing RSS merged with
//!    Reciprocal Rank Fusion (RRF), plus intent-triggered Hacker News
//!    (Algolia), Wikipedia and Crossref sources when the query looks like
//!    it wants them. Canonical-URL de-duplication and a max-2-per-host
//!    diversity cap keep one source from dominating the merged page.
//!
//! Every request is a plain HTTP call via the caller's `reqwest::Client`
//! with `Authorization` / `X-API-KEY` / `X-Subscription-Token` headers; the
//! only JSON parsing is `serde_json` over untyped `Value`s so no provider
//! response type can break compilation.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use crate::web::cache::{canonical_url_key, host_of, WebCache};

/// Default result count when [`SearchOptions::max_results`] is 0.
pub const DEFAULT_MAX_RESULTS: usize = 8;
/// Hard cap on result count.
pub const MAX_RESULTS_CAP: usize = 12;
/// Snippet length cap (characters).
pub const SNIPPET_MAX_CHARS: usize = 360;
/// RRF constant (standard 1/(60 + rank + 1) scoring).
const RRF_K: f64 = 60.0;
/// Maximum results from any single host in one page.
const PER_HOST_CAP: usize = 2;

/// Search request. `max_results` defaults to 8 (honoured 1–12, capped at 12).
/// `fresh` is an optional timeframe hint (`"day"`, `"week"`, `"month"`,
/// `"year"`); any value shortens the result-cache TTL to 15 minutes and is
/// passed through to providers that support it. `site` optionally restricts
/// results to one host.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchOptions {
    pub query: String,
    #[serde(default)]
    pub max_results: usize,
    #[serde(default)]
    pub fresh: Option<String>,
    #[serde(default)]
    pub site: Option<String>,
}

impl SearchOptions {
    /// Effective result count: 0 → 8, otherwise clamped to 1..=12.
    pub fn max_n(&self) -> usize {
        if self.max_results == 0 {
            DEFAULT_MAX_RESULTS
        } else {
            self.max_results.clamp(1, MAX_RESULTS_CAP)
        }
    }
}

/// One search hit. `snippet` is capped at 360 characters; `content` holds a
/// longer body text when the provider supplies one (Tavily/Exa content,
/// Crossref abstract). `id` is a stable `"{source}-{sha256(url)[0..12]}"`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub id: String,
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub date: String,
    pub source: String,
    pub content: Option<String>,
}

/// Search result page. `via` names the winning source (`"tavily"`,
/// `"brave"`, `"exa"`, `"serper"`, `"builtin"`, ...). `cached` is true when
/// the answer was served from the 6 h / 15 m search cache.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchOutput {
    pub results: Vec<SearchHit>,
    pub via: String,
    pub cached: bool,
    pub note: Option<String>,
}

/// Bring-your-own-key material. All `None` means "use the built-in tier".
#[derive(Debug, Clone, Default)]
pub struct SearchKeys {
    pub tavily: Option<String>,
    pub brave: Option<String>,
    pub exa: Option<String>,
    pub serper: Option<String>,
}

// ---------------------------------------------------------------------------
// Hit construction helpers (public so the tests can pin the invariants)
// ---------------------------------------------------------------------------

/// Stable hit id: `"{source}-{first 12 hex of sha256(url)}"`.
pub fn hit_id(url: &str, source: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(url.as_bytes());
    let hex: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{source}-{hex}")
}

/// Cap a snippet at [`SNIPPET_MAX_CHARS`] characters (on a char boundary,
/// with a trailing ellipsis when trimmed).
pub fn truncate_snippet(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= SNIPPET_MAX_CHARS {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(SNIPPET_MAX_CHARS - 3).collect();
    format!("{}...", cut.trim_end())
}

/// Build a hit, filling fallbacks and capping the snippet.
pub fn make_hit(
    title: String,
    url: String,
    snippet: String,
    date: String,
    source: &str,
    content: Option<String>,
) -> SearchHit {
    let title = if title.trim().is_empty() {
        host_of(&url).unwrap_or_else(|| url.clone())
    } else {
        title.trim().to_string()
    };
    let snippet = if snippet.trim().is_empty() {
        truncate_snippet(&title)
    } else {
        truncate_snippet(&snippet)
    };
    let id = hit_id(&url, source);
    SearchHit {
        id,
        title,
        url,
        snippet,
        date,
        source: source.to_string(),
        content,
    }
}

/// De-duplicate hits by canonical URL, keeping the first occurrence.
pub fn dedup_hits(hits: Vec<SearchHit>) -> Vec<SearchHit> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for hit in hits {
        let key = canonical_url_key(&hit.url);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(hit);
    }
    out
}

/// Cap hits at `per_host` results from any single host (order preserved).
pub fn cap_per_host(hits: Vec<SearchHit>, per_host: usize) -> Vec<SearchHit> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for hit in hits {
        let host = host_of(&hit.url).unwrap_or_default();
        let count = counts.entry(host).or_insert(0);
        if *count >= per_host {
            continue;
        }
        *count += 1;
        out.push(hit);
    }
    out
}

/// Merge several ranked lists with Reciprocal Rank Fusion:
/// `score(hit) = Σ 1 / (k + rank + 1)` per list, de-duplicated by canonical
/// URL, best score first. Deterministic tie-break on the canonical key so
/// repeated calls with the same input always return the same order.
pub fn rrf_merge(lists: &[Vec<SearchHit>], k: f64) -> Vec<SearchHit> {
    let mut scores: HashMap<String, f64> = HashMap::new();
    let mut best: HashMap<String, SearchHit> = HashMap::new();
    for list in lists {
        for (rank, hit) in list.iter().enumerate() {
            let key = canonical_url_key(&hit.url);
            let add = 1.0 / (k + (rank + 1) as f64);
            scores.entry(key.clone()).and_modify(|s| *s += add).or_insert(add);
            best.entry(key).or_insert_with(|| hit.clone());
        }
    }
    let mut merged: Vec<(String, f64, SearchHit)> = scores
        .into_iter()
        .filter_map(|(key, score)| best.remove(&key).map(|hit| (key, score, hit)))
        .collect();
    merged.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    merged.into_iter().map(|(_, _, hit)| hit).collect()
}

/// Domains treated as off-topic aggregator spam for non-translation
/// queries (regional dictionary / spam aggregators). They are demoted
/// unless the query explicitly asks for a translation/dictionary.
const OFFTOPIC_SPAM_DOMAINS: &[&str] = &[
    "dict.cc",
    "dict.leo.org",
    "linguee.de",
    "linguee.com",
    "kprofiles.com",
    "zhihu.com",
    "playblackdesert.com",
];

/// Stopwords excluded from content-token extraction. Years/numbers are
/// deliberately *kept* as secondary (low-weight) tokens per the live-
/// eval fix: `2024`/`2025`/`2026` still carry signal as a secondary cue.
const RELEVANCE_STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "from", "that", "this", "what", "how", "are",
    "was", "into", "about", "versus", "vs", "trial", "study", "results",
];

/// Extract lowercase content tokens for relevance scoring: alphanumeric
/// tokens of >= 3 chars not in [`RELEVANCE_STOPWORDS`]. Rare/domain words
/// of >= 5 chars are high-weight (see [`token_weight`]); shorter tokens
/// and pure numbers are secondary.
pub fn relevance_content_tokens(query: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let flush = |tokens: &mut Vec<String>, current: &mut String| {
        if current.len() >= 3 && !RELEVANCE_STOPWORDS.contains(&current.as_str()) {
            tokens.push(current.clone());
        }
        current.clear();
    };
    for ch in query.chars() {
        if ch.is_alphanumeric() {
            for c in ch.to_lowercase() {
                current.push(c);
            }
        } else if !current.is_empty() {
            flush(&mut tokens, &mut current);
        }
    }
    if !current.is_empty() {
        flush(&mut tokens, &mut current);
    }
    tokens
}

/// Lexical weight for a content token: 2.0 for rare/domain words of
/// >= 5 chars, 1.0 for secondary tokens (3–4 chars, incl. years).
fn token_weight(token: &str) -> f64 {
    if token.len() >= 5 {
        2.0
    } else {
        1.0
    }
}

/// True when the query explicitly asks for a translation/dictionary, in
/// which case off-topic dictionary domains are *not* penalised.
fn wants_translation(query: &str) -> bool {
    let l = query.to_ascii_lowercase();
    ["translat", "dictionary", "dict.", "meaning of", "what does", "define", "definition of"]
        .iter()
        .any(|k| l.contains(k))
}

/// True when the hit URL sits on an off-topic aggregator domain.
fn is_offtopic_spam_host(url: &str) -> bool {
    let host = host_of(url).unwrap_or_default().to_ascii_lowercase();
    OFFTOPIC_SPAM_DOMAINS.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// Small authority bonus for primary/authoritative sources (NEJM,
/// PubMed, ACC, IRS, .gov/.edu) so genuinely relevant official hits
/// outrank aggregators on ties. 0.15 keeps it a tie-breaker, not a
/// trump that overrides strong token-coverage differences.
fn is_authoritative_host(url: &str) -> bool {
    const AUTH: &[&str] = &[
        "nejm.org", "pubmed.ncbi.nlm.nih.gov", "ncbi.nlm.nih.gov", "acc.org", "irs.gov",
        "nature.com", "thelancet.com", "bmj.com", "nih.gov", "fda.gov",
    ];
    let host = host_of(url).unwrap_or_default().to_ascii_lowercase();
    if AUTH.contains(&host.as_str()) {
        return true;
    }
    host.ends_with(".gov") || host.ends_with(".edu")
}

/// Query-term relevance re-ranking over RRF order.
///
/// For each hit, counts distinct query content tokens (see
/// [`relevance_content_tokens`]) appearing in `title + snippet + url`
/// (whole-word, plural-aware via [`contains_word`]). The final score
/// combines normalised RRF rank (reconstructed from input position),
/// weighted token-coverage, a small authoritative-source bonus and a
/// heavy penalty for off-topic dictionary domains (unless the query
/// asks for translation). When the query has >= 3 content tokens and at
/// least 2 hits match >= 2 tokens, hits matching 0–1 tokens are dropped
/// (e.g. `select-sport.de` on a `SURPASS-CVOT tirzepatide` query).
///
/// Apply after `rrf_merge` (and `dedup_hits`); input order is the RRF
/// order and the output preserves RRF order on exact score ties.
pub fn rerank_and_filter_by_relevance(query: &str, hits: Vec<SearchHit>) -> Vec<SearchHit> {
    let tokens = relevance_content_tokens(query);
    if hits.is_empty() {
        return hits;
    }
    let total_weight: f64 = tokens.iter().map(|t| token_weight(t)).sum();
    let demote_spam = !wants_translation(query);
    struct Scored {
        idx: usize,
        score: f64,
        matched: usize,
        hit: SearchHit,
    }
    let mut scored: Vec<Scored> = Vec::with_capacity(hits.len());
    for (idx, hit) in hits.into_iter().enumerate() {
        let haystack = format!("{} {} {}", hit.title, hit.snippet, hit.url).to_ascii_lowercase();
        let mut matched = 0usize;
        let mut matched_weight = 0.0;
        for tok in &tokens {
            if contains_word(&haystack, tok) {
                matched += 1;
                matched_weight += token_weight(tok);
            }
        }
        let coverage = if total_weight > 0.0 { matched_weight / total_weight } else { 0.0 };
        // Normalised RRF rank reconstructed from input position (RRF order).
        let rrf_norm = 61.0 / (61.0 + idx as f64);
        let authority = if is_authoritative_host(&hit.url) { 0.15 } else { 0.0 };
        let penalised = demote_spam && is_offtopic_spam_host(&hit.url);
        let mut score = 0.35 * rrf_norm + 0.65 * coverage + authority;
        if penalised {
            score *= 0.1;
        }
        scored.push(Scored { idx, score, matched, hit });
    }
    // Filter gate: only when there is enough signal to judge relevance.
    let good = scored.iter().filter(|s| s.matched >= 2).count();
    let mut kept: Vec<Scored> = if tokens.len() >= 3 && good >= 2 {
        scored.into_iter().filter(|s| s.matched >= 2).collect()
    } else {
        scored
    };
    kept.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.idx.cmp(&b.idx))
    });
    kept.into_iter().map(|s| s.hit).collect()
}

// ---------------------------------------------------------------------------
// Query shaping / intent detection
// ---------------------------------------------------------------------------

/// Cache key for a search: normalised query + fresh/site/width, so every
/// distinct request shape gets its own 6 h / 15 m entry.
pub fn canonical_search_key(options: &SearchOptions) -> String {
    let normalised = options
        .query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    format!(
        "{}|fresh={}|site={}|n={}",
        normalised,
        options.fresh.as_deref().unwrap_or(""),
        options.site.as_deref().unwrap_or("").to_ascii_lowercase(),
        options.max_n()
    )
}

/// Query with a `site:` operator appended (for providers that honour it).
fn operator_query(options: &SearchOptions) -> String {
    match &options.site {
        Some(site) if !site.trim().is_empty() => format!("{} site:{}", options.query.trim(), site.trim()),
        _ => options.query.trim().to_string(),
    }
}

/// True when the query asks for Hacker News results ("hacker news", "hn",
/// "show hn", ...).
pub fn wants_hn(query: &str) -> bool {
    let l = query.to_ascii_lowercase();
    l.contains("hacker news")
        || l.contains("hackernews")
        || l.contains("show hn")
        || l.contains("hn:")
        || l.split_whitespace().any(|w| w == "hn")
}

/// True only for definitional / encyclopaedic queries: starts with
/// `what is` / `who is` / `define` / `history of` / `wiki` (or close
/// definitional variants), or contains `biography` / `wikipedia`.
/// Generic 1–3 word queries ("monad", "rust async patterns") deliberately
/// do NOT fire — Wikipedia would otherwise pollute every short search.
pub fn wants_wiki(query: &str) -> bool {
    let l = query.trim().to_ascii_lowercase();
    if l.is_empty() || l.contains("site:") {
        return false;
    }
    if l.contains("wikipedia") || l.contains("biograph") {
        return true;
    }
    // Normalise internal whitespace so "what  is" still matches "what is".
    let norm = l.split_whitespace().collect::<Vec<_>>().join(" ");
    const LEADS: &[&str] = &[
        "what is",
        "who is",
        "what are",
        "who are",
        "what's",
        "who's",
        "define",
        "definition of",
        "history of",
        "wiki",
    ];
    LEADS.iter().any(|p| norm == *p || norm.starts_with(&format!("{p} ")))
}

/// True when `haystack` (lowercased) contains `needle` (lowercased) as a
/// whole word — bounded by non-alphanumeric chars or string edges, with a
/// trailing plural `s` allowed. Prevents "doi" matching "indoor" and
/// "paper" matching "newspaper".
fn contains_word(haystack: &str, needle: &str) -> bool {
    let hay = haystack.as_bytes();
    let nee_len = needle.len();
    if nee_len == 0 || haystack.len() < nee_len {
        return false;
    }
    let mut pos = 0;
    while let Some(rel) = haystack[pos..].find(needle) {
        let start = pos + rel;
        let end = start + nee_len;
        let before_ok = start == 0 || !hay[start - 1].is_ascii_alphanumeric();
        let mut after_ok = end >= haystack.len() || !hay[end].is_ascii_alphanumeric();
        if !after_ok && end < haystack.len() && hay[end] == b's' && (end + 1 >= haystack.len() || !hay[end + 1].is_ascii_alphanumeric()) {
            // Plural form: "papers", "citations".
            after_ok = true;
        }
        if before_ok && after_ok {
            return true;
        }
        pos = start + 1;
    }
    false
}

/// True for scholarly-intent queries (DOIs, arXiv, PubMed, journals,
/// peer-reviewed / meta-analysis / systematic-review, papers, citations).
/// A casual standalone "study" ("how to study for an exam") does NOT fire
/// unless paired with research / trial / journal / cohort (or a further
/// clinical-trial cue such as clinical / randomized / longitudinal).
pub fn wants_crossref(query: &str) -> bool {
    let l = query.to_ascii_lowercase();
    const STRONG: &[&str] = &[
        "doi",
        "arxiv",
        "pubmed",
        "journal",
        "peer-reviewed",
        "peer reviewed",
        "peer review",
        "meta-analysis",
        "meta analysis",
        "systematic review",
        "paper",
        "citation",
    ];
    if STRONG.iter().any(|k| contains_word(&l, k)) {
        return true;
    }
    if l.contains("study") || l.contains("studies") {
        const PAIRING: &[&str] = &[
            "research",
            "trial",
            "journal",
            "cohort",
            "clinical",
            "randomized",
            "randomised",
            "longitudinal",
            "epidemiolog",
            "case-control",
            "placebo",
        ];
        return PAIRING.iter().any(|k| l.contains(k));
    }
    false
}

/// Broader academic-intent gate used to trigger the arXiv adapter:
/// anything [`wants_crossref`] fires on, plus research / academic /
/// preprint / scholarly / thesis-style queries.
pub fn wants_academic(query: &str) -> bool {
    if wants_crossref(query) {
        return true;
    }
    let l = query.to_ascii_lowercase();
    ["arxiv", "research", "academic", "preprint", "scholarly", "thesis", "dissertation", "literature review"]
        .iter()
        .any(|k| l.contains(k))
}

/// Map a `fresh` hint to provider-specific values.
fn fresh_kind(fresh: Option<&str>) -> Option<&'static str> {
    match fresh.map(|f| f.trim().to_ascii_lowercase()).as_deref() {
        Some("day") | Some("24h") | Some("today") => Some("day"),
        Some("week") | Some("7d") => Some("week"),
        Some("month") | Some("30d") => Some("month"),
        Some("year") | Some("12m") => Some("year"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// BYOK adapters
// ---------------------------------------------------------------------------

async fn get_json(name: &str, request: reqwest::RequestBuilder) -> Result<Value, String> {
    let response = request
        .send()
        .await
        .map_err(|e| format!("{name}: request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{name}: http {}", response.status()));
    }
    response
        .json::<Value>()
        .await
        .map_err(|e| format!("{name}: bad json: {e}"))
}

/// Tavily: `POST https://api.tavily.com/search` with `Authorization: Bearer`.
pub async fn search_tavily(
    client: &reqwest::Client,
    key: &str,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut body = json!({
        "query": options.query.trim(),
        "max_results": options.max_n(),
        "include_answer": false,
        "search_depth": "basic",
    });
    if let Some(site) = options.site.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        body["include_domains"] = json!([site]);
    }
    if let Some(fresh) = fresh_kind(options.fresh.as_deref()) {
        body["time_range"] = json!(fresh);
    }
    let value = get_json(
        "tavily",
        client
            .post("https://api.tavily.com/search")
            .header("Authorization", format!("Bearer {key}"))
            .json(&body),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(results) = value.get("results").and_then(Value::as_array) {
        for result in results {
            let url = result.get("url").and_then(Value::as_str).unwrap_or("").to_string();
            if url.is_empty() {
                continue;
            }
            let content = result.get("content").and_then(Value::as_str).map(str::to_string);
            hits.push(make_hit(
                result.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                url,
                content.clone().unwrap_or_default(),
                result.get("published_date").and_then(Value::as_str).unwrap_or("").to_string(),
                "tavily",
                content,
            ));
        }
    }
    Ok(dedup_hits(hits))
}

/// Brave: `GET https://api.search.brave.com/res/v1/web/search` with
/// `X-Subscription-Token`.
pub async fn search_brave(
    client: &reqwest::Client,
    key: &str,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint = Url::parse("https://api.search.brave.com/res/v1/web/search")
        .map_err(|e| format!("brave: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        let bing_q = operator_query(options).replace('"', "");
        qp.append_pair("q", &bing_q);
        qp.append_pair("count", &options.max_n().to_string());
        match fresh_kind(options.fresh.as_deref()) {
            Some("day") => { qp.append_pair("freshness", "pd"); }
            Some("week") => { qp.append_pair("freshness", "pw"); }
            Some("month") => { qp.append_pair("freshness", "pm"); }
            Some("year") => { qp.append_pair("freshness", "py"); }
            _ => {}
        }
    }
    let value = get_json(
        "brave",
        client
            .get(endpoint)
            .header("X-Subscription-Token", key)
            .header("Accept", "application/json"),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(results) = value
        .get("web")
        .and_then(|w| w.get("results"))
        .and_then(Value::as_array)
    {
        for result in results {
            let url = result.get("url").and_then(Value::as_str).unwrap_or("").to_string();
            if url.is_empty() {
                continue;
            }
            let date = result
                .get("published_at")
                .or_else(|| result.get("page_age"))
                .or_else(|| result.get("age"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            hits.push(make_hit(
                result.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                url,
                result.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                date,
                "brave",
                None,
            ));
        }
    }
    Ok(dedup_hits(hits))
}

/// Exa: `POST https://api.exa.ai/search` with `x-api-key`.
pub async fn search_exa(
    client: &reqwest::Client,
    key: &str,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut body = json!({
        "query": options.query.trim(),
        "numResults": options.max_n(),
        "type": "auto",
        "contents": { "text": true },
        "livecrawl": "fallback",
    });
    if let Some(site) = options.site.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        body["includeDomains"] = json!([site]);
    }
    if let Some(fresh) = fresh_kind(options.fresh.as_deref()) {
        let days = match fresh {
            "day" => 1,
            "week" => 7,
            "month" => 30,
            _ => 365,
        };
        let since = chrono::Utc::now() - chrono::Duration::days(days);
        body["startPublishedDate"] = json!(since.format("%Y-%m-%d").to_string());
    }
    let value = get_json(
        "exa",
        client
            .post("https://api.exa.ai/search")
            .header("x-api-key", key)
            .json(&body),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(results) = value.get("results").and_then(Value::as_array) {
        for result in results {
            let url = result.get("url").and_then(Value::as_str).unwrap_or("").to_string();
            if url.is_empty() {
                continue;
            }
            let text = result.get("text").and_then(Value::as_str).map(str::to_string);
            let snippet = result
                .get("snippet")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| text.clone().unwrap_or_default());
            hits.push(make_hit(
                result.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                url,
                snippet,
                result.get("publishedDate").and_then(Value::as_str).unwrap_or("").to_string(),
                "exa",
                text,
            ));
        }
    }
    Ok(dedup_hits(hits))
}

/// Serper: `POST https://google.serper.dev/search` with `X-API-KEY`.
pub async fn search_serper(
    client: &reqwest::Client,
    key: &str,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut body = json!({
        "q": operator_query(options),
        "num": options.max_n(),
        "gl": "us",
        "hl": "en",
    });
    match fresh_kind(options.fresh.as_deref()) {
        Some("day") => body["tbs"] = json!("qdr:d"),
        Some("week") => body["tbs"] = json!("qdr:w"),
        Some("month") => body["tbs"] = json!("qdr:m"),
        Some("year") => body["tbs"] = json!("qdr:y"),
        _ => {}
    }
    let value = get_json(
        "serper",
        client
            .post("https://google.serper.dev/search")
            .header("X-API-KEY", key)
            .json(&body),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(results) = value.get("organic").and_then(Value::as_array) {
        for result in results {
            let url = result.get("link").and_then(Value::as_str).unwrap_or("").to_string();
            if url.is_empty() {
                continue;
            }
            hits.push(make_hit(
                result.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                url,
                result.get("snippet").and_then(Value::as_str).unwrap_or("").to_string(),
                result.get("date").and_then(Value::as_str).unwrap_or("").to_string(),
                "serper",
                None,
            ));
        }
    }
    Ok(dedup_hits(hits))
}

// ---------------------------------------------------------------------------
// Built-in keyless sources
// ---------------------------------------------------------------------------

/// DuckDuckGo HTML endpoint: `POST https://html.duckduckgo.com/html/` with
/// form field `q`. Results are parsed out of `result__a` / `result__snippet`
/// markup; redirect hrefs (`uddg=`) are unwrapped. A worldwide `kl=wt-wt`
/// region pins the query to worldwide results so a European/non-US IP does
/// not receive regional dictionary spam.
pub async fn search_duckduckgo(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let response = client
        .post("https://html.duckduckgo.com/html/")
        .header("Accept", "text/html;q=0.9")
        .header("User-Agent", "Kotoba-Research/1.0")
        .form(&[("q", operator_query(options)), ("kl", "wt-wt".to_string())])
        .send()
        .await
        .map_err(|e| format!("duckduckgo: request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("duckduckgo: http {}", response.status()));
    }
    let html = response
        .text()
        .await
        .map_err(|e| format!("duckduckgo: bad body: {e}"))?;
    Ok(parse_ddg_html(&html, options.max_n()))
}

/// Parse DuckDuckGo HTML results. Returns at most `max` hits.
pub fn parse_ddg_html(html: &str, max: usize) -> Vec<SearchHit> {
    let lower = html.to_ascii_lowercase();
    let mut titles: Vec<String> = Vec::new();
    let mut urls: Vec<String> = Vec::new();
    let mut snippets: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("result__a") {
        let anchor = pos + rel;
        // Locate the enclosing <a ...> tag: href before the class, title
        // text right after the opening tag's '>'.
        let Some(tag_start) = find_tag_start(&lower, anchor) else { break };
        let Some(tag_end) = crate::web::extract::find_tag_end_html(&lower, tag_start) else { break };
        let tag = &lower[tag_start..=tag_end];
        let Some(href_at) = tag.find("href=\"") else { pos = tag_end + 1; continue };
        let href_start = tag_start + href_at + "href=\"".len();
        let href_end = lower[href_start..].find('"').map(|r| href_start + r).unwrap_or(tag_end + 1);
        let href = &html[href_start..href_end.min(html.len())];
        let url = unwrap_ddg_href(href);
        if url.is_empty() || !url.starts_with("http") {
            pos = tag_end + 1;
            continue;
        }
        let title_text = match lower[tag_end + 1..].find("</a>") {
            Some(close) => crate::web::extract::strip_tags(&crate::web::extract::decode_entities(
                &html[tag_end + 1..tag_end + 1 + close],
            )),
            None => String::new(),
        };
        titles.push(title_text);
        urls.push(url);
        pos = tag_end + 1;
        if urls.len() >= max + 10 {
            break;
        }
    }
    // Snippets in the same document order as the anchors.
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("result__snippet") {
        let anchor = pos + rel;
        let Some(gt) = lower[anchor..].find('>').map(|r| anchor + r) else { break };
        let text_end = lower[gt + 1..]
            .find("</")
            .map(|r| gt + 1 + r)
            .unwrap_or(html.len());
        let snippet = crate::web::extract::strip_tags(&crate::web::extract::decode_entities(
            &html[gt + 1..text_end.min(html.len())],
        ));
        snippets.push(snippet);
        pos = text_end;
        if snippets.len() >= max + 10 {
            break;
        }
    }
    let mut hits = Vec::new();
    for (i, url) in urls.into_iter().enumerate() {
        let title = titles.get(i).cloned().unwrap_or_default();
        let snippet = snippets.get(i).cloned().unwrap_or_default();
        hits.push(make_hit(title, url, snippet, String::new(), "duckduckgo", None));
        if hits.len() >= max {
            break;
        }
    }
    dedup_hits(hits)
}

/// DuckDuckGo Lite: `GET https://lite.duckduckgo.com/lite/?q=…&kl=wt-wt`.
///
/// Lightweight fallback for when the HTML endpoint bot-challenges us
/// (0 hits). The lite page uses `result-link` anchors + `result-snippet`
/// cells; [`parse_ddg_lite_html`] extracts them. A challenge page has no
/// `result-link` anchors, so this degrades to an empty list, never an
/// error. `kl=wt-wt` (worldwide) prevents regional dictionary spam for
/// English queries from non-US IPs.
pub async fn search_ddg_lite(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint =
        Url::parse("https://lite.duckduckgo.com/lite/").map_err(|e| format!("duckduckgo-lite: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        let bing_q = operator_query(options).replace('"', "");
        qp.append_pair("q", &bing_q);
        qp.append_pair("kl", "wt-wt");
    }
    let response = client
        .get(endpoint)
        .header("Accept", "text/html;q=0.9")
        .header("User-Agent", "Kotoba-Research/1.0")
        .send()
        .await
        .map_err(|e| format!("duckduckgo-lite: request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("duckduckgo-lite: http {}", response.status()));
    }
    let html = response
        .text()
        .await
        .map_err(|e| format!("duckduckgo-lite: bad body: {e}"))?;
    Ok(parse_ddg_lite_html(&html, options.max_n()))
}

/// Parse DuckDuckGo Lite results (`result-link` anchors + following
/// `result-snippet` cells). Returns at most `max` hits; a bot-challenge
/// page (no anchors) yields an empty list.
pub fn parse_ddg_lite_html(html: &str, max: usize) -> Vec<SearchHit> {
    let lower = html.to_ascii_lowercase();
    let mut hits = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("result-link") {
        let anchor = pos + rel;
        let Some(tag_start) = find_tag_start(&lower, anchor) else { break };
        let Some(tag_end) = crate::web::extract::find_tag_end_html(&lower, tag_start) else { break };
        let href = extract_href_attr(&html[tag_start..=tag_end], &lower[tag_start..=tag_end]);
        pos = tag_end + 1;
        let Some(href) = href else { continue };
        let url = unwrap_ddg_href(&href);
        if url.is_empty() || !url.starts_with("http") {
            continue;
        }
        let title_text = match lower[tag_end + 1..].find("</a>") {
            Some(close) => crate::web::extract::strip_tags(&crate::web::extract::decode_entities(
                &html[tag_end + 1..tag_end + 1 + close],
            )),
            None => String::new(),
        };
        // Snippet: the next `result-snippet` cell after this anchor, if it
        // appears before the following result anchor.
        let mut snippet = String::new();
        let after_title = tag_end + 1;
        if let Some(sn_rel) = lower[after_title..].find("result-snippet") {
            let sn_at = after_title + sn_rel;
            let next_anchor = lower[sn_at..].find("result-link").map(|r| sn_at + r).unwrap_or(html.len());
            if let Some(gt) = lower[sn_at..].find('>').map(|r| sn_at + r) {
                let end = lower[gt + 1..]
                    .find("</")
                    .map(|r| gt + 1 + r)
                    .unwrap_or(html.len())
                    .min(next_anchor);
                snippet = crate::web::extract::strip_tags(&crate::web::extract::decode_entities(
                    &html[gt + 1..end.min(html.len())],
                ));
            }
        }
        hits.push(make_hit(title_text, url, snippet, String::new(), "duckduckgo-lite", None));
        if hits.len() >= max {
            break;
        }
    }
    dedup_hits(hits)
}

/// Extract a double- or single-quoted `href="…"` attribute from a tag slice.
/// `lower` is the lowercased tag slice; the value comes from `orig`.
fn extract_href_attr(orig: &str, lower: &str) -> Option<String> {
    let at = lower.find("href")?;
    let after = &orig[at + "href".len()..];
    let after_lower = &lower[at + "href".len()..];
    let eq = after_lower.find('=')?;
    if !after_lower[..eq].trim().is_empty() {
        return None;
    }
    let rest = after[eq + 1..].trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &rest[quote.len_utf8()..];
    let end = inner.find(quote)?;
    Some(inner[..end].to_string())
}

/// Byte index of the `<` that opens the tag containing `index`.
fn find_tag_start(lower: &str, index: usize) -> Option<usize> {
    lower[..index].rfind('<')
}

/// Unwrap a DuckDuckGo redirect href (`//duckduckgo.com/l/?uddg=…`) so the
/// cached `url` is the real target. Falls back to the raw href.
fn unwrap_ddg_href(href: &str) -> String {
    let href = crate::web::extract::decode_entities(href);
    let href = href.replace("&amp;", "&");
    if let Some(at) = href.find("uddg=") {
        let encoded = &href[at + "uddg=".len()..];
        let encoded = encoded.split('&').next().unwrap_or(encoded);
        let decoded = percent_decode(encoded);
        if decoded.starts_with("http") {
            return decoded;
        }
    }
    if href.starts_with("//") {
        return format!("https:{href}");
    }
    href
}

/// Minimal percent-decoder (URLs from DDG are ASCII percent-encoded).
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && is_hex(bytes[i + 1])
            && is_hex(bytes[i + 2])
        {
            let hi = hex_val(bytes[i + 1]);
            let lo = hex_val(bytes[i + 2]);
            out.push((hi << 4) | lo);
            i += 3;
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_hex(b: u8) -> bool {
    b.is_ascii_hexdigit()
}

fn hex_val(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Bing RSS: `GET https://www.bing.com/search?q=…&format=rss`.
///
/// For ASCII/English queries the locale is pinned to `setlang=en-US&cc=US&
/// mkt=en-US` so a European/non-US IP does not receive regional dictionary
/// spam (`dict.cc`, `dict.leo.org`, `linguee.de`, `shop-apotheke.com`).
/// Non-ASCII queries keep the generic `setlang=en` hint.
pub async fn search_bing_rss(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint = Url::parse("https://www.bing.com/search").map_err(|e| format!("bing: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        let bing_q = operator_query(options).replace('"', "");
        qp.append_pair("q", &bing_q);
        qp.append_pair("format", "rss");
        let query_ascii = !options.query.trim().is_empty() && options.query.is_ascii();
        if query_ascii {
            qp.append_pair("setlang", "en-US");
            qp.append_pair("cc", "US");
            qp.append_pair("mkt", "en-US");
        } else {
            qp.append_pair("setlang", "en");
        }
    }
    let response = client
        .get(endpoint)
        .header("Accept", "application/rss+xml")
        .header("User-Agent", "Kotoba-Research/1.0")
        .send()
        .await
        .map_err(|e| format!("bing: request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("bing: http {}", response.status()));
    }
    let xml = response
        .text()
        .await
        .map_err(|e| format!("bing: bad body: {e}"))?;
    Ok(parse_bing_rss(&xml, options.max_n()))
}

/// Parse Bing RSS `<item>` blocks (title / link / description / pubDate).
pub fn parse_bing_rss(xml: &str, max: usize) -> Vec<SearchHit> {
    let lower = xml.to_ascii_lowercase();
    let mut hits = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<item>") {
        let start = pos + rel;
        let Some(end_rel) = lower[start..].find("</item>") else { break };
        let block = &xml[start..start + end_rel];
        let title = rss_tag(block, "title").unwrap_or_default();
        let url = rss_tag(block, "link").unwrap_or_default();
        let description = rss_tag(block, "description").unwrap_or_default();
        let date = rss_tag(block, "pubdate").unwrap_or_default();
        if !url.is_empty() {
            hits.push(make_hit(
                title,
                url,
                crate::web::extract::strip_tags(&description),
                date,
                "bing",
                None,
            ));
        }
        pos = start + end_rel + "</item>".len();
        if hits.len() >= max {
            break;
        }
    }
    dedup_hits(hits)
}

/// Extract the text of one RSS element (plain text or CDATA). The search is
/// case-insensitive (`<pubDate>` vs `pubdate`) but the returned text keeps
/// its original casing.
fn rss_tag(block: &str, tag: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = lower.find(&open)? + open.len();
    let end = lower[start..].find(&close)? + start;
    let text = block[start..end].trim();
    if let Some(stripped) = text.strip_prefix("<![CDATA[").and_then(|t| t.strip_suffix("]]>")) {
        Some(stripped.to_string())
    } else {
        Some(crate::web::extract::decode_entities(text))
    }
}

/// Hacker News via Algolia: `GET …/api/v1/search?query=…&tags=story`.
pub async fn search_hn(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint = Url::parse("https://hn.algolia.com/api/v1/search").map_err(|e| format!("hackernews: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        qp.append_pair("query", options.query.trim());
        qp.append_pair("tags", "story");
        qp.append_pair("hitsPerPage", &(options.max_n() * 2).to_string());
    }
    let value = get_json_backoff(
        "hackernews",
        client.get(endpoint).header("Accept", "application/json"),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(items) = value.get("hits").and_then(Value::as_array) {
        for item in items {
            let object_id = item.get("objectID").and_then(Value::as_str).unwrap_or("");
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("https://news.ycombinator.com/item?id={object_id}"));
            hits.push(make_hit(
                item.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                url,
                item.get("story_text").and_then(Value::as_str).unwrap_or("").to_string(),
                item.get("created_at").and_then(Value::as_str).unwrap_or("").to_string(),
                "hackernews",
                None,
            ));
        }
    }
    Ok(dedup_hits(hits))
}

/// Wikipedia: `GET /w/api.php?action=query&list=search&…`.
pub async fn search_wiki(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint =
        Url::parse("https://en.wikipedia.org/w/api.php").map_err(|e| format!("wikipedia: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        qp.append_pair("action", "query");
        qp.append_pair("list", "search");
        qp.append_pair("format", "json");
        qp.append_pair("srsearch", options.query.trim());
        qp.append_pair("srlimit", &options.max_n().to_string());
    }
    let value = get_json_backoff(
        "wikipedia",
        client.get(endpoint).header("Accept", "application/json"),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(items) = value
        .get("query")
        .and_then(|q| q.get("search"))
        .and_then(Value::as_array)
    {
        for item in items {
            let title = item.get("title").and_then(Value::as_str).unwrap_or("");
            if title.is_empty() {
                continue;
            }
            let snippet = crate::web::extract::strip_tags(
                &crate::web::extract::decode_entities(item.get("snippet").and_then(Value::as_str).unwrap_or("")),
            );
            hits.push(make_hit(
                title.to_string(),
                format!("https://en.wikipedia.org/wiki/{}", title.replace(' ', "_")),
                snippet,
                String::new(),
                "wikipedia",
                None,
            ));
        }
    }
    Ok(dedup_hits(hits))
}

/// Crossref scholarly metadata: `GET https://api.crossref.org/works`.
pub async fn search_crossref(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint = Url::parse("https://api.crossref.org/works").map_err(|e| format!("crossref: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        qp.append_pair("query", options.query.trim());
        qp.append_pair("rows", &options.max_n().to_string());
        qp.append_pair("select", "title,DOI,URL,abstract,published,created");
    }
    let value = get_json_backoff(
        "crossref",
        client
            .get(endpoint)
            .header("Accept", "application/json, application/vnd.crossref.unixref+xml")
            .header("User-Agent", "Kotoba-Research/1.0 (mailto:research@kotoba.invalid)")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(items) = value
        .get("message")
        .and_then(|m| m.get("items"))
        .and_then(Value::as_array)
    {
        for item in items {
            let title = match item.get("title") {
                Some(Value::Array(titles)) => titles.first().and_then(Value::as_str).unwrap_or("").to_string(),
                Some(Value::String(title)) => title.clone(),
                _ => String::new(),
            };
            let doi = item.get("DOI").and_then(Value::as_str).unwrap_or("");
            let url = item
                .get("URL")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("https://doi.org/{doi}"));
            if title.is_empty() && doi.is_empty() {
                continue;
            }
            let abstract_text = crate::web::extract::strip_tags(
                &crate::web::extract::decode_entities(
                    item.get("abstract").and_then(Value::as_str).unwrap_or(""),
                ),
            );
            hits.push(make_hit(
                title,
                url,
                abstract_text.clone(),
                crossref_date(item),
                "crossref",
                if abstract_text.is_empty() { None } else { Some(abstract_text) },
            ));
        }
    }
    Ok(dedup_hits(hits))
}

/// arXiv Atom API: `GET https://export.arxiv.org/api/query?search_query=all:…&max_results=5`.
///
/// Keyless scholarly source triggered when [`wants_academic`] or
/// [`wants_crossref`] matches. Results are parsed with
/// [`parse_arxiv_atom`]; the abstract becomes both snippet and `content`.
pub async fn search_arxiv(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint = Url::parse("https://export.arxiv.org/api/query")
        .map_err(|e| format!("arxiv: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        qp.append_pair("search_query", &format!("all:{}", options.query.trim()));
        qp.append_pair("start", "0");
        qp.append_pair("max_results", "5");
    }
    let xml = get_text_backoff(
        "arxiv",
        client
            .get(endpoint)
            .header("Accept", "application/atom+xml")
            .header("User-Agent", "Kotoba-Research/1.0")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    Ok(parse_arxiv_atom(&xml, 5))
}

/// Parse an arXiv Atom feed into hits (title / abs-link / summary /
/// published, at most `max`). Whitespace-collapsed, entity-decoded,
/// de-duplicated.
pub fn parse_arxiv_atom(xml: &str, max: usize) -> Vec<SearchHit> {
    let lower = xml.to_ascii_lowercase();
    let mut hits = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<entry>") {
        let start = pos + rel;
        let Some(end_rel) = lower[start..].find("</entry>") else { break };
        let block = &xml[start..start + end_rel];
        let title = atom_text(block, "title").unwrap_or_default();
        let link_href = atom_link_href(block);
        let id = atom_text(block, "id").unwrap_or_default();
        let url = if id.starts_with("http") {
            id
        } else if let Some(href) = link_href {
            href
        } else {
            String::new()
        };
        let summary = atom_text(block, "summary").unwrap_or_default();
        let published = atom_text(block, "published").unwrap_or_default();
        let date: String = published.chars().take(10).collect();
        if !url.is_empty() {
            hits.push(make_hit(
                title,
                url,
                summary.clone(),
                date,
                "arxiv",
                if summary.is_empty() { None } else { Some(summary) },
            ));
        }
        pos = start + end_rel + "</entry>".len();
        if hits.len() >= max {
            break;
        }
    }
    dedup_hits(hits)
}

/// Extract the normalised text of one Atom element (decode + strip +
/// collapse whitespace). Case-insensitive tag match.
fn atom_text(block: &str, tag: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = lower.find(&open)? + open.len();
    let end = lower[start..].find(&close)? + start;
    let text = block[start..end].trim();
    if let Some(stripped) = text.strip_prefix("<![CDATA[").and_then(|t| t.strip_suffix("]]>")) {
        Some(collapse_ws(stripped))
    } else {
        Some(collapse_ws(&crate::web::extract::strip_tags(&crate::web::extract::decode_entities(text))))
    }
}

/// First `<link … href="…" …/>` href inside an Atom entry block.
fn atom_link_href(block: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let start = lower.find("<link")?;
    let gt = lower[start..].find('>').map(|r| start + r)?;
    extract_href_attr(&block[start..=gt], &lower[start..=gt])
}

/// Collapse all whitespace runs (incl. arXiv title newlines) to single spaces.
fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Best-effort Crossref date ("YYYY-MM-DD") from published/created fields.
fn crossref_date(item: &Value) -> String {
    for field in ["published", "published-print", "published-online", "created"] {
        let Some(node) = item.get(field) else { continue };
        if let Some(dt) = node.get("date-time").and_then(Value::as_str) {
            return dt.chars().take(10).collect();
        }
        if let Some(parts) = node.get("date-parts").and_then(Value::as_array) {
            if let Some(day) = parts.first().and_then(Value::as_array) {
                return day
                    .iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join("-");
            }
        }
    }
    String::new()
}

// ---------------------------------------------------------------------------
// Keyless primary-source verticals (intent-routed, fetched in parallel)
// ---------------------------------------------------------------------------

/// Which keyless primary-source verticals a query should consult. This is a
/// pure function so routing can be unit-tested without any network access.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrimaryIntent {
    pub openalex: bool,
    pub crossref: bool,
    pub pubmed: bool,
    pub arxiv: bool,
    pub sec_edgar: bool,
    pub eurlex: bool,
    pub uk_legislation: bool,
    pub wikipedia: bool,
    pub wikidata: bool,
    pub hn: bool,
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

/// Route a query to the specialist endpoints that can actually answer it.
/// General search always runs independently; this only adds primary sources.
pub fn primary_source_intents(query: &str) -> PrimaryIntent {
    let l = query.trim().to_ascii_lowercase();
    let academic = wants_crossref(query);
    let broad_academic = wants_academic(query);
    let medical = contains_any(
        &l,
        &["pubmed", "pmid", "pmc", "clinical", "randomi", "trial", "patient",
          "disease", "drug", "cancer", "medicine", "medical", "health", "treatment",
          "meta-analysis", "systematic review"],
    );
    PrimaryIntent {
        openalex: academic || broad_academic,
        crossref: academic,
        pubmed: academic && medical,
        arxiv: broad_academic || academic,
        sec_edgar: contains_any(
            &l,
            &["sec ", "sec filing", "sec filings", "edgar", "10-k", "10-q", "8-k",
              "cik", "form 10", "proxy statement", "sec.gov", "annual filing"],
        ),
        eurlex: contains_any(
            &l,
            &["eur-lex", "eurlex", "celex", "european union", "eu directive",
              "eu regulation", "european commission", "european parliament", "eu law",
              "gdpr", "european court of justice"],
        ),
        uk_legislation: contains_any(
            &l,
            &["legislation.gov.uk", "uk statute", "uk act", "uk law", "act of parliament",
              "ukpga", "public general act", "statutory instrument", "uk legislation"],
        ),
        wikipedia: wants_wiki(query) || l.contains("wikidata"),
        wikidata: contains_any(&l, &["wikidata", "q-id", "qid", "entity id", "knowledge graph"]),
        hn: wants_hn(query),
    }
}

/// Build an endpoint URL with query parameters without hand-concatenation.
fn endpoint(base: &str, pairs: &[(&str, &str)]) -> Result<Url, String> {
    let mut url = Url::parse(base).map_err(|e| format!("bad endpoint {base}: {e}"))?;
    {
        let mut qp = url.query_pairs_mut();
        for (k, v) in pairs {
            qp.append_pair(k, v);
        }
    }
    Ok(url)
}

/// Retry a cloneable request on HTTP 429 with Retry-After / exponential
/// backoff. All keyless verticals go through this so one polite 429 does not
/// silently remove an entire source class from the fused result.
async fn get_json_backoff(name: &str, request: reqwest::RequestBuilder) -> Result<Value, String> {
    let builder = request;
    for attempt in 0..3u32 {
        let req = builder
            .try_clone()
            .ok_or_else(|| format!("{name}: request body cannot be retried"))?;
        let response = req.send().await.map_err(|e| format!("{name}: request failed: {e}"))?;
        if response.status().as_u16() == 429 {
            let header_delay = crate::web::extract::retry_after_from_headers(response.headers());
            let delay = if header_delay.is_zero() {
                std::time::Duration::from_secs(1u64 << attempt)
            } else {
                header_delay
            };
            tokio::time::sleep(delay).await;
            continue;
        }
        if !response.status().is_success() {
            return Err(format!("{name}: http {}", response.status()));
        }
        return response
            .json::<Value>()
            .await
            .map_err(|e| format!("{name}: bad json: {e}"));
    }
    Err(format!("{name}: rate limited after 3 attempts"))
}

async fn get_text_backoff(name: &str, request: reqwest::RequestBuilder) -> Result<String, String> {
    let builder = request;
    for attempt in 0..3u32 {
        let req = builder
            .try_clone()
            .ok_or_else(|| format!("{name}: request body cannot be retried"))?;
        let response = req.send().await.map_err(|e| format!("{name}: request failed: {e}"))?;
        if response.status().as_u16() == 429 {
            let header_delay = crate::web::extract::retry_after_from_headers(response.headers());
            let delay = if header_delay.is_zero() {
                std::time::Duration::from_secs(1u64 << attempt)
            } else {
                header_delay
            };
            tokio::time::sleep(delay).await;
            continue;
        }
        if !response.status().is_success() {
            return Err(format!("{name}: http {}", response.status()));
        }
        return response
            .text()
            .await
            .map_err(|e| format!("{name}: bad body: {e}"));
    }
    Err(format!("{name}: rate limited after 3 attempts"))
}

/// Reconstruct an abstract from OpenAlex's inverted index
/// (`{"word": [positions]}`), in position order.
pub fn openalex_abstract(index: Option<&Value>) -> String {
    let Some(Value::Object(map)) = index else { return String::new() };
    let mut words: Vec<(usize, &str)> = Vec::new();
    for (word, positions) in map {
        if let Some(items) = positions.as_array() {
            for pos in items.iter().filter_map(Value::as_u64) {
                words.push((pos as usize, word.as_str()));
            }
        }
    }
    words.sort_by_key(|(pos, _)| *pos);
    words
        .into_iter()
        .map(|(_, w)| w)
        .collect::<Vec<_>>()
        .join(" ")
}

/// OpenAlex works API: broad scholarly coverage with DOI, citation count,
/// publication venue and inverted-index abstract.
pub async fn search_openalex(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let url = endpoint(
        "https://api.openalex.org/works",
        &[
            ("search", options.query.trim()),
            ("per-page", &options.max_n().to_string()),
            ("mailto", "research@kotoba.invalid"),
        ],
    )?;
    let value = get_json_backoff(
        "openalex",
        client
            .get(url)
            .header("Accept", "application/json")
            .header("User-Agent", "Kotoba-Research/1.0 (research@kotoba.invalid)")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    let mut hits = Vec::new();
    if let Some(items) = value.get("results").and_then(Value::as_array) {
        for item in items {
            let title = item
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if title.is_empty() {
                continue;
            }
            let doi = item.get("doi").and_then(Value::as_str).unwrap_or_default();
            let url = item
                .get("primary_location")
                .and_then(|p| p.get("landing_page_url"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| if doi.is_empty() { None } else { Some(format!("https://doi.org/{}", doi.trim_start_matches("https://doi.org/"))) })
                .unwrap_or_else(|| item.get("id").and_then(Value::as_str).unwrap_or("").to_string());
            if url.is_empty() {
                continue;
            }
            let abstract_text = openalex_abstract(item.get("abstract_inverted_index"));
            let venue = item
                .get("primary_location")
                .and_then(|p| p.get("source"))
                .and_then(|s| s.get("display_name"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let citations = item.get("cited_by_count").and_then(Value::as_u64).unwrap_or(0);
            let year = item
                .get("publication_year")
                .and_then(Value::as_u64)
                .map(|y| y.to_string())
                .unwrap_or_default();
            let mut content = abstract_text.clone();
            if !venue.is_empty() {
                content.push_str(&format!("\nVenue: {venue}"));
            }
            if doi.is_empty() {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    content.push_str(&format!("\nOpenAlex: {id}"));
                }
            } else {
                content.push_str(&format!("\nDOI: {doi}"));
            }
            content.push_str(&format!("\nCited by: {citations}"));
            hits.push(make_hit(
                title,
                url,
                abstract_text,
                year,
                "openalex",
                Some(content),
            ));
        }
    }
    Ok(dedup_hits(hits))
}

/// IDs returned by NCBI ESearch (`esearchresult.idlist`).
pub fn ncbi_esearch_ids(value: &Value) -> Vec<String> {
    value
        .get("esearchresult")
        .and_then(|r| r.get("idlist"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty())
        .take(20)
        .map(str::to_string)
        .collect()
}

async fn ncbi_ids(client: &reqwest::Client, db: &str, query: &str, n: usize) -> Result<Vec<String>, String> {
    let url = endpoint(
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esearch.fcgi",
        &[
            ("db", db),
            ("term", query),
            ("retmax", &n.to_string()),
            ("retmode", "json"),
            ("tool", "kotoba"),
            ("email", "research@kotoba.invalid"),
        ],
    )?;
    let value = get_json_backoff(
        "ncbi-esearch",
        client
            .get(url)
            .header("Accept", "application/json")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    Ok(ncbi_esearch_ids(&value))
}

/// Parse an NCBI ESummary payload into hits. `db` is `"pubmed"` or
/// `"pmc"`; the two differ only in their canonical article URL.
pub fn parse_ncbi_esummary(value: &Value, db: &str, max: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let Some(result) = value.get("result") else { return hits };
    let Some(uids) = result.get("uids").and_then(Value::as_array) else { return hits };
    for uid in uids.iter().filter_map(Value::as_str).take(max) {
        let Some(item) = result.get(uid) else { continue };
        let title = item.get("title").and_then(Value::as_str).unwrap_or("").to_string();
        if title.is_empty() {
            continue;
        }
        let pubdate = item.get("pubdate").and_then(Value::as_str).unwrap_or("");
        let date: String = pubdate.chars().take(4).collect::<String>();
        let date = if date.len() == 4 && date.bytes().all(|b| b.is_ascii_digit()) { date } else { String::new() };
        let journal = item
            .get("fulljournalname")
            .and_then(Value::as_str)
            .or_else(|| item.get("source").and_then(Value::as_str))
            .unwrap_or_default();
        let authors: Vec<String> = item
            .get("authors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| a.get("name").and_then(Value::as_str))
            .take(6)
            .map(str::to_string)
            .collect();
        let doi = item
            .get("articleids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|id| id.get("idtype").and_then(Value::as_str) == Some("doi"))
            .and_then(|id| id.get("value").and_then(Value::as_str))
            .unwrap_or_default();
        let url = if db == "pmc" {
            format!("https://www.ncbi.nlm.nih.gov/pmc/articles/PMC{uid}/")
        } else {
            format!("https://pubmed.ncbi.nlm.nih.gov/{uid}/")
        };
        let mut snippet = String::new();
        if !journal.is_empty() {
            snippet.push_str(journal);
        }
        if !authors.is_empty() {
            if !snippet.is_empty() {
                snippet.push_str(" — ");
            }
            snippet.push_str(&authors.join(", "));
        }
        if !doi.is_empty() {
            snippet.push_str(&format!(" DOI: {doi}"));
        }
        let mut content = snippet.clone();
        if !doi.is_empty() {
            content.push_str(&format!("\nhttps://doi.org/{doi}"));
        }
        hits.push(make_hit(
            title,
            url,
            snippet,
            date,
            if db == "pmc" { "pmc" } else { "pubmed" },
            Some(content),
        ));
    }
    dedup_hits(hits)
}

async fn ncbi_summaries(
    client: &reqwest::Client,
    db: &str,
    ids: &[String],
    max: usize,
) -> Result<Vec<SearchHit>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let url = endpoint(
        "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi",
        &[
            ("db", db),
            ("id", &ids.join(",")),
            ("retmode", "json"),
            ("tool", "kotoba"),
            ("email", "research@kotoba.invalid"),
        ],
    )?;
    let value = get_json_backoff(
        "ncbi-esummary",
        client
            .get(url)
            .header("Accept", "application/json")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    Ok(parse_ncbi_esummary(&value, db, max))
}

/// PubMed + PubMed Central, searched together so abstracts and open full
/// text are both available for evidence ingestion.
pub async fn search_pubmed(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let n = options.max_n().min(8);
    let (pmids, pmcids) = tokio::join!(
        ncbi_ids(client, "pubmed", options.query.trim(), n),
        ncbi_ids(client, "pmc", options.query.trim(), n),
    );
    let mut notes = Vec::new();
    let pmids = pmids.unwrap_or_else(|e| { notes.push(e); Vec::new() });
    let pmcids = pmcids.unwrap_or_else(|e| { notes.push(e); Vec::new() });
    let (pubmed, pmc) = tokio::join!(
        ncbi_summaries(client, "pubmed", &pmids, n),
        ncbi_summaries(client, "pmc", &pmcids, n),
    );
    let mut hits = pubmed.unwrap_or_default();
    hits.extend(pmc.unwrap_or_default());
    if hits.is_empty() && !notes.is_empty() {
        return Err(format!("pubmed: {}", notes.join("; ")));
    }
    Ok(dedup_hits(hits))
}

/// Parse SEC EDGAR full-text search hits. Forms, filing dates, CIK and
/// accession numbers become canonical `archives/edgar/data/...` URLs when
/// the payload carries them, otherwise an official browse-edgar URL.
pub fn parse_sec_edgar(value: &Value, max: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let Some(items) = value
        .get("hits")
        .and_then(|h| h.get("hits"))
        .and_then(Value::as_array)
    else {
        return hits;
    };
    for item in items.iter().take(max) {
        let src = item.get("_source").unwrap_or(item);
        let entity = src
            .get("display_names")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .or_else(|| src.get("entity_name").and_then(Value::as_str))
            .unwrap_or_default();
        let form = src.get("form_type").and_then(Value::as_str).unwrap_or("filing");
        let file_date = src.get("file_date").and_then(Value::as_str).unwrap_or_default();
        let period = src
            .get("period_of_report")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let id = item.get("_id").and_then(Value::as_str).unwrap_or_default();
        let id_parts: Vec<&str> = id.split(',').collect();
        let cik = src
            .get("cik")
            .and_then(Value::as_str)
            .or_else(|| id_parts.first().copied())
            .unwrap_or_default();
        let accession = src
            .get("accession_number")
            .and_then(Value::as_str)
            .or_else(|| id_parts.get(1).copied())
            .unwrap_or_default();
        let primary = src
            .get("primary_document")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let url = if !cik.is_empty() && !accession.is_empty() && !primary.is_empty() {
            format!(
                "https://www.sec.gov/Archives/edgar/data/{}/{}/{}",
                cik.trim_start_matches('0'),
                accession.replace('-', ""),
                primary
            )
        } else {
            endpoint(
                "https://www.sec.gov/cgi-bin/browse-edgar",
                &[("action", "getcompany"), ("company", entity), ("type", form)],
            )
            .map(|u| u.to_string())
            .unwrap_or_else(|_| "https://www.sec.gov/edgar/search/".to_string())
        };
        let title = if entity.is_empty() {
            format!("SEC {form} {file_date}")
        } else {
            format!("{entity} — {form} ({file_date})")
        };
        let snippet = format!(
            "Filed {file_date}; period {period}; form {form}; CIK {cik}; accession {accession}."
        );
        hits.push(make_hit(title, url, snippet, file_date.to_string(), "sec-edgar", None));
    }
    dedup_hits(hits)
}

/// SEC EDGAR full-text search API (keyless; requires a descriptive UA).
pub async fn search_sec_edgar(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let url = endpoint(
        "https://efts.sec.gov/LATEST/search-index",
        &[
            ("q", options.query.trim()),
            ("forms", "10-K,10-Q,8-K,S-1"),
            ("dateRange", "custom"),
        ],
    )?;
    let value = get_json_backoff(
        "sec-edgar",
        client
            .get(url)
            .header("Accept", "application/json")
            .header("User-Agent", "Kotoba Research research@kotoba.invalid")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    Ok(parse_sec_edgar(&value, options.max_n()))
}

/// Parse EUR-Lex quick-search result anchors into canonical CELEX URLs.
pub fn parse_eurlex_html(html: &str, max: usize) -> Vec<SearchHit> {
    let lower = html.to_ascii_lowercase();
    let base = Url::parse("https://eur-lex.europa.eu").expect("static base");
    let mut hits = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<a") {
        let start = pos + rel;
        let Some(gt_rel) = lower[start..].find('>') else { break };
        let gt = start + gt_rel;
        let tag = &lower[start..=gt];
        let Some(href) = extract_href_attr(&html[start..=gt], tag) else {
            pos = gt + 1;
            continue;
        };
        if !href.to_ascii_lowercase().contains("celex") && !href.to_ascii_lowercase().contains("/legal-content/") {
            pos = gt + 1;
            continue;
        }
        let Some(close_rel) = lower[gt..].find("</a>") else { break };
        let title = crate::web::extract::strip_tags(&crate::web::extract::decode_entities(
            &html[gt + 1..gt + close_rel],
        ));
        if title.len() < 8 {
            pos = gt + close_rel + 4;
            continue;
        }
        let url = base.join(&href).map(|u| u.to_string()).unwrap_or(href);
        hits.push(make_hit(title, url, String::new(), String::new(), "eurlex", None));
        pos = gt + close_rel + 4;
        if hits.len() >= max {
            break;
        }
    }
    dedup_hits(hits)
}

/// EUR-Lex quick search (EU law, CELEX identifiers, GDPR, directives).
pub async fn search_eurlex(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let url = endpoint(
        "https://eur-lex.europa.eu/search.html",
        &[
            ("scope", "EURLEX"),
            ("text", options.query.trim()),
            ("lang", "en"),
            ("type", "quick"),
        ],
    )?;
    let html = get_text_backoff(
        "eurlex",
        client
            .get(url)
            .header("Accept", "text/html")
            .header("User-Agent", "Kotoba-Research/1.0")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    Ok(parse_eurlex_html(&html, options.max_n()))
}

/// Parse legislation.gov.uk search-result anchors into official URLs.
pub fn parse_legislation_gov_uk_html(html: &str, max: usize) -> Vec<SearchHit> {
    let lower = html.to_ascii_lowercase();
    let base = Url::parse("https://www.legislation.gov.uk").expect("static base");
    let mut hits = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<a") {
        let start = pos + rel;
        let Some(gt_rel) = lower[start..].find('>') else { break };
        let gt = start + gt_rel;
        let tag = &lower[start..=gt];
        let Some(href) = extract_href_attr(&html[start..=gt], tag) else {
            pos = gt + 1;
            continue;
        };
        let h = href.to_ascii_lowercase();
        if !(h.contains("/ukpga/") || h.contains("/uksi/") || h.contains("/ukppa/") || h.contains("/asp/")) {
            pos = gt + 1;
            continue;
        }
        let Some(close_rel) = lower[gt..].find("</a>") else { break };
        let title = crate::web::extract::strip_tags(&crate::web::extract::decode_entities(
            &html[gt + 1..gt + close_rel],
        ));
        if title.len() < 8 {
            pos = gt + close_rel + 4;
            continue;
        }
        let url = base.join(&href).map(|u| u.to_string()).unwrap_or(href);
        hits.push(make_hit(title, url, String::new(), String::new(), "legislation.gov.uk", None));
        pos = gt + close_rel + 4;
        if hits.len() >= max {
            break;
        }
    }
    dedup_hits(hits)
}

/// UK primary legislation search (legislation.gov.uk).
pub async fn search_legislation_gov_uk(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let url = endpoint(
        "https://www.legislation.gov.uk/search",
        &[("query", options.query.trim())],
    )?;
    let html = get_text_backoff(
        "legislation.gov.uk",
        client
            .get(url)
            .header("Accept", "text/html")
            .header("User-Agent", "Kotoba-Research/1.0")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    Ok(parse_legislation_gov_uk_html(&html, options.max_n()))
}

/// Parse Wikidata `wbsearchentities` results.
pub fn parse_wikidata(value: &Value, max: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    if let Some(items) = value.get("search").and_then(Value::as_array) {
        for item in items.iter().take(max) {
            let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
            let title = item.get("label").and_then(Value::as_str).unwrap_or_default();
            if id.is_empty() || title.is_empty() {
                continue;
            }
            let description = item.get("description").and_then(Value::as_str).unwrap_or("");
            let url = item
                .get("concepturi")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("https://www.wikidata.org/wiki/{id}"));
            hits.push(make_hit(
                format!("{title} ({id})"),
                url,
                description.to_string(),
                String::new(),
                "wikidata",
                if description.is_empty() { None } else { Some(description.to_string()) },
            ));
        }
    }
    dedup_hits(hits)
}

/// Wikidata entity search for knowledge-graph / identifier questions.
pub async fn search_wikidata(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let url = endpoint(
        "https://www.wikidata.org/w/api.php",
        &[
            ("action", "wbsearchentities"),
            ("search", options.query.trim()),
            ("language", "en"),
            ("uselang", "en"),
            ("format", "json"),
            ("limit", &options.max_n().to_string()),
        ],
    )?;
    let value = get_json_backoff(
        "wikidata",
        client
            .get(url)
            .header("Accept", "application/json")
            .header("User-Agent", "Kotoba-Research/1.0")
            .timeout(std::time::Duration::from_secs(12)),
    )
    .await?;
    Ok(parse_wikidata(&value, options.max_n()))
}

// ---------------------------------------------------------------------------
// Local fusion: canonical dedup + BM25 + authority + freshness reranking
// ---------------------------------------------------------------------------

/// Primary-source authority multiplier. Specialist APIs outrank generic
/// aggregators on ties; `.gov` / `.edu` and known journals also score.
pub fn authority_score(source: &str, url: &str) -> f64 {
    let host = host_of(url).unwrap_or_default().to_ascii_lowercase();
    let specialist = match source {
        "sec-edgar" | "eurlex" | "legislation.gov.uk" => 0.30,
        "pubmed" | "pmc" | "crossref" | "openalex" => 0.24,
        "arxiv" | "wikidata" | "wikipedia" => 0.16,
        "hackernews" => 0.06,
        _ => 0.0,
    };
    let host_bonus = if host.ends_with(".gov") || host.ends_with(".edu")
        || host == "pubmed.ncbi.nlm.nih.gov" || host.ends_with(".ncbi.nlm.nih.gov")
        || host == "sec.gov" || host.ends_with(".europa.eu")
        || host == "legislation.gov.uk" || host == "nejm.org"
        || host == "nature.com" || host == "thelancet.com"
    {
        0.10
    } else {
        0.0
    };
    specialist + host_bonus
}

/// Freshness score in `0..=0.12`; recent primary sources get a small boost
/// and a missing/unparseable date is neutral (0.0), never penalised.
pub fn freshness_score(date: &str, now_secs: i64) -> f64 {
    let year: i64 = date
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0);
    if !(1990..=2100).contains(&year) {
        return 0.0;
    }
    let age_days = (now_secs - (year as i64 - 1970) * 31_536_000).max(0) as f64 / 86_400.0;
    0.50 * (-age_days / (365.0 * 3.0)).exp()
}

/// De-duplicate by canonical URL, keeping the *richest* record (longest
/// content/snippet, then the most authoritative source) rather than simply
/// the first. This keeps OpenAlex abstracts when DDG returns a bare link.
pub fn dedup_hits_prefer_richest(hits: Vec<SearchHit>) -> Vec<SearchHit> {
    let mut best: Vec<(String, SearchHit)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for hit in hits {
        let key = canonical_url_key(&hit.url);
        let richness = |h: &SearchHit| {
            (h.content.as_deref().unwrap_or("").chars().count()
                + h.snippet.chars().count()
                + if h.date.is_empty() { 0 } else { 20 }) as f64
                + authority_score(&h.source, &h.url) * 100.0
        };
        match index.get(&key).copied() {
            Some(i) if richness(&hit) <= richness(&best[i].1) => {}
            Some(i) => best[i].1 = hit,
            None => {
                index.insert(key.clone(), best.len());
                best.push((key, hit));
            }
        }
    }
    best.into_iter().map(|(_, hit)| hit).collect()
}

/// Additive ranking weights on top of the RRF order (which is already
/// encoded in input positions). BM25 is computed locally over token
/// frequencies with IDF across the candidate set; no model or API needed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RankingWeights {
    pub rrf: f64,
    pub bm25: f64,
    pub authority: f64,
    pub freshness: f64,
}

impl Default for RankingWeights {
    fn default() -> Self {
        Self { rrf: 0.12, bm25: 0.43, authority: 0.20, freshness: 0.25 }
    }
}

/// Re-rank a fused hit list using BM25 over title/snippet/content plus
/// primary-source authority and freshness. Ties keep RRF order.
pub fn rerank_primary_sources(query: &str, hits: Vec<SearchHit>) -> Vec<SearchHit> {
    rerank_primary_sources_with(query, hits, RankingWeights::default(), None)
}

/// Weight-configurable variant; `now_secs` overrides the freshness clock for
/// deterministic tests (`None` uses `chrono::Utc::now()`).
pub fn rerank_primary_sources_with(
    query: &str,
    hits: Vec<SearchHit>,
    weights: RankingWeights,
    now_secs: Option<i64>,
) -> Vec<SearchHit> {
    if hits.len() <= 1 {
        return hits;
    }
    let now = now_secs.unwrap_or_else(|| chrono::Utc::now().timestamp());
    let tokens: Vec<String> = relevance_content_tokens(query)
        .into_iter()
        .filter(|t| t.chars().count() >= 3)
        .collect();
    let n = hits.len() as f64;
    let mut df: HashMap<String, usize> = HashMap::new();
    for token in &tokens {
        let count = hits
            .iter()
            .filter(|h| {
                let hay = format!("{} {} {}", h.title, h.snippet, h.content.as_deref().unwrap_or("")).to_ascii_lowercase();
                contains_word(&hay, token)
            })
            .count();
        df.insert(token.clone(), count);
    }
    let mut scored: Vec<(usize, f64, SearchHit)> = Vec::with_capacity(hits.len());
    for (idx, hit) in hits.into_iter().enumerate() {
        let title = hit.title.to_ascii_lowercase();
        let body = format!(
            "{} {}",
            hit.snippet.to_ascii_lowercase(),
            hit.content.as_deref().unwrap_or("").to_ascii_lowercase()
        );
        let mut bm25 = 0.0;
        for token in &tokens {
            let tf = title.matches(token).count() * 3 + body.matches(token).count();
            if tf == 0 {
                continue;
            }
            let d = *df.get(token).unwrap_or(&0) as f64;
            let idf = (1.0 + (n - d + 0.5) / (d + 0.5)).ln().max(0.0);
            bm25 += idf * (tf as f64 * 2.25) / (tf as f64 + 1.2 * (0.25 + 0.75 * 3.0));
        }
        let max_possible: f64 = tokens
            .iter()
            .map(|t| {
                let d = *df.get(t).unwrap_or(&0) as f64;
                (1.0 + (n - d + 0.5) / (d + 0.5)).ln().max(0.0) * 2.25 / 4.05
            })
            .sum();
        let bm25_norm = if max_possible > 0.0 { (bm25 / max_possible).min(1.0) } else { 0.0 };
        // A deliberately flat RRF prior: fusion order breaks ties, but a
        // strong primary-source/freshness signal can legitimately leapfrog.
        let rrf = 1.0 / (1.0 + 0.5 * idx as f64);
        let auth = authority_score(&hit.source, &hit.url);
        let fresh = freshness_score(&hit.date, now);
        let score = weights.rrf * rrf
            + weights.bm25 * bm25_norm
            + weights.authority * auth
            + weights.freshness * fresh;
        scored.push((idx, score, hit));
    }
    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
    scored.into_iter().map(|(_, _, h)| h).collect()
}

/// Full local fusion: RRF → canonical dedup → lexical relevance filter →
/// BM25/authority/freshness rerank → per-host diversity cap → top-`max`.
pub fn fuse_and_rank(query: &str, lists: &[Vec<SearchHit>], max: usize) -> Vec<SearchHit> {
    let merged = rrf_merge(lists, RRF_K);
    let deduped = dedup_hits_prefer_richest(merged);
    let filtered = rerank_and_filter_by_relevance(query, deduped);
    let ranked = rerank_primary_sources(query, filtered);
    cap_per_host(ranked, PER_HOST_CAP).into_iter().take(max).collect()
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

/// Append one adapter's result to the fusion lists, recording a note for
/// empty/failed sources. `empty_flag` lets the DDG-lite fallback notice an
/// empty primary DDG response.
fn collect_source_result(
    label: &str,
    result: Result<Vec<SearchHit>, String>,
    lists: &mut Vec<Vec<SearchHit>>,
    notes: &mut Vec<String>,
    empty_flag: &mut bool,
) {
    match result {
        Ok(hits) if !hits.is_empty() => {
            *empty_flag = false;
            lists.push(hits);
        }
        Ok(_) => notes.push(format!("{label}: no results")),
        Err(e) => notes.push(e),
    }
}

/// Run the tiered search router.
///
/// Results are cached under [`canonical_search_key`] (6 h, or 15 m when
/// `options.fresh` is set). BYOK providers are tried in Tavily → Brave →
/// Exa → Serper order; the first one returning results wins. When no keyed
/// provider succeeds, the built-in tier (DDG + Bing RSS, plus intent
/// sources) is RRF-merged, de-duplicated and capped to 2 results per host.
/// Total failure yields an empty result page with a `note` describing what
/// went wrong rather than an error, so callers can always show something.
pub async fn search(
    client: &reqwest::Client,
    cache: &WebCache,
    options: &SearchOptions,
    keys: &SearchKeys,
) -> Result<SearchOutput, String> {
    let query = options.query.trim();
    if query.is_empty() {
        return Ok(SearchOutput {
            results: Vec::new(),
            via: "none".to_string(),
            cached: false,
            note: Some("empty query".to_string()),
        });
    }
    let max = options.max_n();
    let q_key = canonical_search_key(options);

    // Cache first: honoured unless the caller asked for fresh results and
    // the entry has aged past the 15-minute TTL.
    if let Ok(Some(entry)) = cache.get_search_cache(&q_key, options.fresh.is_some()) {
        if let Ok(hits) = serde_json::from_str::<Vec<SearchHit>>(&entry.results_json) {
            let hits = fuse_and_rank(query, &[hits], max);
            if !hits.is_empty() {
                return Ok(SearchOutput {
                    results: hits,
                    via: entry.provider,
                    cached: true,
                    note: None,
                });
            }
        }
    }

    let mut notes: Vec<String> = Vec::new();
    let finalise = |hits: Vec<SearchHit>, provider: &str, cache: &WebCache| -> SearchOutput {
        let hits = fuse_and_rank(query, &[hits], max);
        if let Ok(json) = serde_json::to_string(&hits) {
            let _ = cache.put_search_cache(&q_key, provider, &json);
        }
        SearchOutput {
            results: hits,
            via: provider.to_string(),
            cached: false,
            note: None,
        }
    };

    // Tier 1: BYOK adapters in fixed order; first success wins.
    if let Some(key) = keys.tavily.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        match search_tavily(client, key, options).await {
            Ok(hits) if !hits.is_empty() => return Ok(finalise(hits, "tavily", cache)),
            Ok(_) => notes.push("tavily: no results".to_string()),
            Err(e) => notes.push(e),
        }
    }
    if let Some(key) = keys.brave.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        match search_brave(client, key, options).await {
            Ok(hits) if !hits.is_empty() => return Ok(finalise(hits, "brave", cache)),
            Ok(_) => notes.push("brave: no results".to_string()),
            Err(e) => notes.push(e),
        }
    }
    if let Some(key) = keys.exa.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        match search_exa(client, key, options).await {
            Ok(hits) if !hits.is_empty() => return Ok(finalise(hits, "exa", cache)),
            Ok(_) => notes.push("exa: no results".to_string()),
            Err(e) => notes.push(e),
        }
    }
    if let Some(key) = keys.serper.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        match search_serper(client, key, options).await {
            Ok(hits) if !hits.is_empty() => return Ok(finalise(hits, "serper", cache)),
            Ok(_) => notes.push("serper: no results".to_string()),
            Err(e) => notes.push(e),
        }
    }

    // Tier 2: every keyless source that the router selects runs in ONE
    // parallel batch. Specialist primary-source APIs are not an afterthought
    // behind general results; they enter the same RRF fusion, so their rank
    // reflects agreement with the general engines and their own authority.
    let intent = primary_source_intents(query);
    let no_hits = || Ok::<Vec<SearchHit>, String>(Vec::new());
    let (
        ddg_result,
        bing_result,
        hn_result,
        wiki_result,
        wikidata_result,
        crossref_result,
        openalex_result,
        pubmed_result,
        arxiv_result,
        sec_result,
        eurlex_result,
        uklaw_result,
    ) = tokio::join!(
        search_duckduckgo(client, options),
        search_bing_rss(client, options),
        async { if intent.hn { search_hn(client, options).await } else { no_hits() } },
        async { if intent.wikipedia { search_wiki(client, options).await } else { no_hits() } },
        async { if intent.wikidata { search_wikidata(client, options).await } else { no_hits() } },
        async { if intent.crossref { search_crossref(client, options).await } else { no_hits() } },
        async { if intent.openalex { search_openalex(client, options).await } else { no_hits() } },
        async { if intent.pubmed { search_pubmed(client, options).await } else { no_hits() } },
        async { if intent.arxiv { search_arxiv(client, options).await } else { no_hits() } },
        async { if intent.sec_edgar { search_sec_edgar(client, options).await } else { no_hits() } },
        async { if intent.eurlex { search_eurlex(client, options).await } else { no_hits() } },
        async { if intent.uk_legislation { search_legislation_gov_uk(client, options).await } else { no_hits() } },
    );

    let mut lists: Vec<Vec<SearchHit>> = Vec::new();
    let mut ddg_empty = true;
    let mut ignored_empty = true;
    collect_source_result("duckduckgo", ddg_result, &mut lists, &mut notes, &mut ddg_empty);
    collect_source_result("bing", bing_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("hackernews", hn_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("wikipedia", wiki_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("wikidata", wikidata_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("crossref", crossref_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("openalex", openalex_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("pubmed", pubmed_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("arxiv", arxiv_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("sec-edgar", sec_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("eurlex", eurlex_result, &mut lists, &mut notes, &mut ignored_empty);
    collect_source_result("legislation.gov.uk", uklaw_result, &mut lists, &mut notes, &mut ignored_empty);
    if ddg_empty {
        match search_ddg_lite(client, options).await {
            Ok(hits) if !hits.is_empty() => lists.push(hits),
            Ok(_) => notes.push("duckduckgo-lite: no results".to_string()),
            Err(e) => notes.push(e),
        }
    }

    if lists.is_empty() {
        return Ok(SearchOutput {
            results: Vec::new(),
            via: "builtin".to_string(),
            cached: false,
            note: Some(notes.join("; ")),
        });
    }
    let merged = fuse_and_rank(query, &lists, max);
    if let Ok(json) = serde_json::to_string(&merged) {
        let _ = cache.put_search_cache(&q_key, "builtin", &json);
    }
    Ok(SearchOutput {
        results: merged,
        via: "builtin".to_string(),
        cached: false,
        note: if notes.is_empty() { None } else { Some(notes.join("; ")) },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ddg_lite_html_extracts_links_and_snippets() {
        let html = concat!(
            "<table class=\"result-table\">",
            "<tr><td><a rel=\"nofollow\" href=\"//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa&amp;rut=1\" class=\"result-link\">Example A</a></td></tr>",
            "<tr><td class=\"result-snippet\">Snippet for A.</td></tr>",
            "<tr><td><a rel=\"nofollow\" href=\"https://other.example/b\" class=\"result-link\">Example B</a></td></tr>",
            "<tr><td class=\"result-snippet\">Snippet for B.</td></tr>",
            "</table>"
        );
        let hits = parse_ddg_lite_html(html, 6);
        assert_eq!(hits.len(), 2, "hits: {hits:?}");
        assert_eq!(hits[0].url, "https://example.com/a");
        assert_eq!(hits[0].title, "Example A");
        assert_eq!(hits[0].snippet, "Snippet for A.");
        assert_eq!(hits[1].url, "https://other.example/b");
        assert_eq!(hits[1].snippet, "Snippet for B.");
    }

    #[test]
    fn parse_ddg_lite_html_bot_challenge_is_empty() {
        let html = "<html><body>Please verify you are human. If this persists, email us.</body></html>";
        assert!(parse_ddg_lite_html(html, 6).is_empty());
        assert!(parse_ddg_lite_html("", 6).is_empty());
    }

    #[test]
    fn parse_arxiv_atom_extracts_entries() {
        let xml = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<feed xmlns=\"http://www.w3.org/2005/Atom\">",
            "<entry><id>http://arxiv.org/abs/1706.03762v5</id>",
            "<title>Attention Is All You Need</title>",
            "<summary>The dominant sequence transduction models are based on complex recurrent or convolutional neural networks.</summary>",
            "<published>2017-06-12T17:57:38Z</published>",
            "<link href=\"http://arxiv.org/abs/1706.03762v5\" rel=\"alternate\" type=\"text/html\"/>",
            "</entry>",
            "<entry><id>http://arxiv.org/abs/1512.03385v1</id>",
            "<title>Deep Residual Learning for Image Recognition</title>",
            "<summary>Deeper neural networks are more difficult to train.</summary>",
            "<published>2015-12-10T06:38:59Z</published>",
            "<link href=\"http://arxiv.org/abs/1512.03385v1\" rel=\"alternate\" type=\"text/html\"/>",
            "</entry></feed>"
        );
        let hits = parse_arxiv_atom(xml, 5);
        assert_eq!(hits.len(), 2, "hits: {hits:?}");
        assert_eq!(hits[0].url, "http://arxiv.org/abs/1706.03762v5");
        assert!(hits[0].title.contains("Attention Is All You Need"), "title: {}", hits[0].title);
        assert!(hits[0].snippet.contains("sequence transduction"), "snippet: {}", hits[0].snippet);
        assert_eq!(hits[0].date, "2017-06-12");
        assert_eq!(hits[0].source, "arxiv");
        assert!(hits[0].content.as_ref().unwrap().contains("sequence transduction"));
        assert_eq!(hits[1].url, "http://arxiv.org/abs/1512.03385v1");
        // Max cap honoured.
        assert_eq!(parse_arxiv_atom(xml, 1).len(), 1);
    }

    #[test]
    fn wants_wiki_only_fires_on_encyclopedic_queries() {
        // Fires: definitional / encyclopaedic leads + wikipedia/biography.
        assert!(wants_wiki("what is monad"));
        assert!(wants_wiki("What is Rust?"));
        assert!(wants_wiki("who is ada lovelace"));
        assert!(wants_wiki("define recursion"));
        assert!(wants_wiki("history of rome"));
        assert!(wants_wiki("wiki monads explained"));
        assert!(wants_wiki("monad wikipedia"));
        assert!(wants_wiki("ada lovelace biography"));
        // Does NOT fire on generic short queries.
        assert!(!wants_wiki("monad"));
        assert!(!wants_wiki("rust async patterns"));
        assert!(!wants_wiki("how to bake bread"));
        assert!(!wants_wiki("best hiking trails"));
        assert!(!wants_wiki("site:example.com monad"));
        assert!(!wants_wiki(""));
    }

    #[test]
    fn wants_crossref_requires_academic_cues() {
        // Strong cues fire.
        assert!(wants_crossref("vitamin d paper doi"));
        assert!(wants_crossref("arxiv transformer attention paper"));
        assert!(wants_crossref("pubmed alzheimer trial results"));
        assert!(wants_crossref("journal of physics black holes"));
        assert!(wants_crossref("peer-reviewed study on sleep"));
        assert!(wants_crossref("meta-analysis of exercise effects"));
        assert!(wants_crossref("systematic review of diets"));
        assert!(wants_crossref("cite the original citation"));
        // Casual standalone study does NOT fire, even with research-adjacent words.
        assert!(!wants_crossref("how to study for an exam"));
        assert!(!wants_crossref("study"));
        assert!(!wants_crossref("study tips for math"));
        assert!(!wants_crossref("how to bake bread"));
        assert!(!wants_crossref("indoor basil care"));
        assert!(!wants_crossref("newspaper headlines today"));
        // Study + pairing cue fires.
        assert!(wants_crossref("cohort study of smokers and cancer"));
        assert!(wants_crossref("clinical trial study of new drug"));
        assert!(wants_crossref("research study on protein folding"));
    }

    #[test]
    fn wants_academic_covers_research_queries() {
        assert!(wants_academic("quantum computing research"));
        assert!(wants_academic("arxiv attention mechanisms"));
        assert!(wants_academic("academic papers on gravity"));
        assert!(wants_academic("vitamin d doi meta-analysis"));
        assert!(!wants_academic("how to bake bread"));
    }

    #[test]
    fn limits_match_upgraded_defaults() {
        assert_eq!(DEFAULT_MAX_RESULTS, 8);
        assert_eq!(MAX_RESULTS_CAP, 12);
        assert_eq!(SNIPPET_MAX_CHARS, 360);
        let opts = SearchOptions { query: "rust".to_string(), max_results: 0, fresh: None, site: None };
        assert_eq!(opts.max_n(), 8);
        let opts = SearchOptions { query: "rust".to_string(), max_results: 100, fresh: None, site: None };
        assert_eq!(opts.max_n(), 12);
        let long = "word ".repeat(200);
        assert!(truncate_snippet(&long).chars().count() <= 360);
    }

    fn rel_hit(url: &str, title: &str, snippet: &str) -> SearchHit {
        make_hit(title.to_string(), url.to_string(), snippet.to_string(), String::new(), "bing", None)
    }

    #[test]
    fn rerank_filters_offtopic_below_nejm_semaglutide_hits() {
        let query = "SELECT trial semaglutide cardiovascular outcomes NEJM";
        // Tokens: select/semaglutide/cardiovascular/outcomes/nejm (trial excluded).
        let hits = vec![
            rel_hit(
                "https://www.select-sport.de/angebote.html",
                "Select Sport Angebote",
                "Select sports gear and shop discounts here.",
            ),
            rel_hit(
                "https://dict.cc/englisch-deutsch/select.html",
                "select - dictionary",
                "English-German dictionary translation of select.",
            ),
            rel_hit(
                "https://www.nvidia.com/en-us/products",
                "NVIDIA Products",
                "Buy GPUs, GeForce RTX and Data Center GPUs.",
            ),
            rel_hit(
                "https://www.nejm.org/doi/full/10.1056/NEJMoa1234567",
                "Semaglutide and Cardiovascular Outcomes in SELECT Trial",
                "In the SELECT trial semaglutide reduced cardiovascular outcomes.",
            ),
            rel_hit(
                "https://pubmed.ncbi.nlm.nih.gov/37952131/",
                "Semaglutide cardiovascular outcomes SELECT NEJM",
                "Semaglutide cardiovascular outcomes NEJM SELECT trial results.",
            ),
        ];
        let reranked = rerank_and_filter_by_relevance(query, hits);
        let urls: Vec<&str> = reranked.iter().map(|h| h.url.as_str()).collect();
        assert!(
            urls.iter().any(|u| u.contains("nejm.org")),
            "nejm hit kept: {urls:?}"
        );
        assert!(
            urls.iter().any(|u| u.contains("pubmed.ncbi.nlm.nih.gov")),
            "pubmed hit kept: {urls:?}"
        );
        // Off-topic hits matching 0–1 tokens are dropped entirely when
        // >= 2 good hits match >= 2 tokens.
        assert!(
            !urls.iter().any(|u| u.contains("select-sport.de")),
            "select-sport.de filtered: {urls:?}"
        );
        assert!(
            !urls.iter().any(|u| u.contains("nvidia.com")),
            "nvidia.com filtered: {urls:?}"
        );
        assert!(
            !urls.iter().any(|u| u.contains("dict.cc")),
            "dict.cc filtered: {urls:?}"
        );
        assert_eq!(reranked.len(), 2, "only relevant hits remain: {urls:?}");
        assert!(urls.iter().any(|u| u.contains("nejm.org")), "nejm kept: {urls:?}");
    }

    #[test]
    fn rerank_suppresses_dict_spam_and_keeps_translation_queries() {
        let query = "SURPASS-CVOT tirzepatide outcomes";
        let hits = vec![
            rel_hit(
                "https://dict.cc/englisch-deutsch/tirzepatide.html",
                "tirzepatide Uebersetzung",
                "SURPASS-CVOT tirzepatide translation entry.",
            ),
            rel_hit(
                "https://www.acc.org/latest-in-cardiology/acc-surpass-cvot",
                "SURPASS-CVOT tirzepatide outcomes",
                "Tirzepatide outcomes in SURPASS-CVOT reduce CV events.",
            ),
            rel_hit(
                "https://www.nejm.org/surpass-cvot-tirzepatide",
                "SURPASS-CVOT tirzepatide cardiovascular outcomes",
                "SURPASS-CVOT tirzepatide outcomes NEJM report.",
            ),
        ];
        let reranked = rerank_and_filter_by_relevance(query, hits);
        let urls: Vec<&str> = reranked.iter().map(|h| h.url.as_str()).collect();
        assert!(urls.iter().take(2).any(|u| u.contains("nejm.org")), "nejm in top 2: {urls:?}");
        assert!(urls.last().map(|u| u.contains("dict.cc")).unwrap_or(false), "dict.cc demoted last: {urls:?}");
        // Translation query: dictionary hit must NOT be penalised away.
        let trans_query = "tirzepatide translate dictionary";
        let hits = vec![
            rel_hit(
                "https://dict.cc/englisch-deutsch/tirzepatide.html",
                "tirzepatide dictionary",
                "tirzepatide translate dictionary entry.",
            ),
            rel_hit(
                "https://www.nvidia.com/en-us/gpus",
                "NVIDIA GPUs",
                "Graphics cards for gaming.",
            ),
        ];
        let reranked = rerank_and_filter_by_relevance(trans_query, hits);
        assert!(
            reranked.iter().any(|h| h.url.contains("dict.cc")),
            "translation query keeps dict.cc: {:?}",
            reranked.iter().map(|h| &h.url).collect::<Vec<_>>()
        );
    }

    #[test]
    fn rerank_does_not_filter_when_signal_too_thin() {
        // < 3 content tokens: no filtering, only re-ordering.
        let hits = vec![
            rel_hit("https://www.nvidia.com/en-us/gpus", "NVIDIA GPUs", "Graphics cards."),
            rel_hit("https://example.com/monad", "Monads", "Monad explanation."),
        ];
        let reranked = rerank_and_filter_by_relevance("monad", hits);
        assert_eq!(reranked.len(), 2, "thin query keeps all hits");
        assert!(reranked[0].url.contains("example.com"), "relevant first");
        // Token extraction: stopwords excluded, years kept, high-weight len>=5.
        let toks = relevance_content_tokens("SELECT trial semaglutide 2025 outcomes");
        assert!(toks.contains(&"select".to_string()), "toks: {toks:?}");
        assert!(toks.contains(&"semaglutide".to_string()), "toks: {toks:?}");
        assert!(toks.contains(&"2025".to_string()), "years kept: {toks:?}");
        assert!(!toks.contains(&"trial".to_string()), "trial excluded: {toks:?}");
        assert_eq!(token_weight("semaglutide"), 2.0);
        assert_eq!(token_weight("nejm"), 1.0);
        assert_eq!(token_weight("2025"), 1.0);
    }

    #[test]
    fn primary_intents_route_each_vertical() {
        let academic = primary_source_intents("systematic review of semaglutide clinical trial outcomes");
        assert!(academic.openalex && academic.crossref && academic.pubmed && academic.arxiv);
        assert!(!academic.sec_edgar && !academic.eurlex);

        let sec = primary_source_intents("Apple 10-K SEC EDGAR filing CIK 320193 revenue");
        assert!(sec.sec_edgar);
        assert!(!sec.openalex && !sec.pubmed);

        let eu = primary_source_intents("GDPR Article 17 CELEX EUR-Lex right to erasure");
        assert!(eu.eurlex);
        assert!(!eu.sec_edgar);

        let uk = primary_source_intents("Data Protection Act 2018 legislation.gov.uk UK statute");
        assert!(uk.uk_legislation);

        let wiki = primary_source_intents("wikidata Q42 entity id for Douglas Adams");
        assert!(wiki.wikidata && wiki.wikipedia);

        let plain = primary_source_intents("how to bake bread");
        assert_eq!(plain, PrimaryIntent::default());
    }

    #[test]
    fn openalex_abstract_inverted_index_reconstructs_in_order() {
        let index = json!({
            "models": [1], "sequence": [2], "dominant": [0],
            "transduction": [3], "are": [4]
        });
        assert_eq!(
            openalex_abstract(Some(&index)),
            "dominant models sequence transduction are"
        );
        assert_eq!(openalex_abstract(None), "");
        assert_eq!(openalex_abstract(Some(&json!(["bad"]))), "");
    }

    #[test]
    fn ncbi_search_and_summary_parsers() {
        let ids = ncbi_esearch_ids(&json!({"esearchresult":{"idlist":["37952131","123"]}}));
        assert_eq!(ids, vec!["37952131", "123"]);
        assert!(ncbi_esearch_ids(&json!({"esearchresult":{}})).is_empty());

        let summary = json!({
            "result": {
                "uids": ["37952131"],
                "37952131": {
                    "title": "Semaglutide and Cardiovascular Outcomes",
                    "pubdate": "2023 Nov 11",
                    "fulljournalname": "The New England journal of medicine",
                    "authors": [{"name": "Lincoff AM"}, {"name": "Brown-Frandsen K"}],
                    "articleids": [
                        {"idtype": "pmid", "value": "37952131"},
                        {"idtype": "doi", "value": "10.1056/NEJMoa2307563"}
                    ]
                }
            }
        });
        let hits = parse_ncbi_esummary(&summary, "pubmed", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, "pubmed");
        assert_eq!(hits[0].url, "https://pubmed.ncbi.nlm.nih.gov/37952131/");
        assert_eq!(hits[0].date, "2023");
        assert!(hits[0].content.as_deref().unwrap().contains("10.1056/NEJMoa2307563"));
        let pmc = parse_ncbi_esummary(&summary, "pmc", 5);
        assert_eq!(pmc[0].source, "pmc");
        assert!(pmc[0].url.contains("PMC37952131"));
    }

    #[test]
    fn sec_edgar_parser_builds_canonical_archive_url() {
        let value = json!({
            "hits": {"hits": [{
                "_id": "320193,0000320193-24-000081",
                "_source": {
                    "display_names": ["Apple Inc."],
                    "form_type": "10-K",
                    "file_date": "2024-10-31",
                    "period_of_report": "2024-09-28",
                    "cik": "320193",
                    "accession_number": "0000320193-24-000081",
                    "primary_document": "aapl-20240928.htm"
                }
            }]}
        });
        let hits = parse_sec_edgar(&value, 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, "sec-edgar");
        assert_eq!(
            hits[0].url,
            "https://www.sec.gov/Archives/edgar/data/320193/000032019324000081/aapl-20240928.htm"
        );
        assert_eq!(hits[0].date, "2024-10-31");
        assert!(hits[0].title.contains("Apple Inc."));
    }

    #[test]
    fn eurlex_uk_and_wikidata_parsers_are_offline_safe() {
        let eu_html = concat!(
            "<html><body><ul>",
            "<li><a href=\"/legal-content/EN/TXT/?uri=CELEX%3A32016R0679\">Regulation (EU) 2016/679 (GDPR)</a></li>",
            "<li><a href=\"/legal-content/EN/TXT/?uri=CELEX%3A32011R0583\">Regulation (EU) No 583/2011</a></li>",
            "</ul></body></html>"
        );
        let eu = parse_eurlex_html(eu_html, 5);
        assert_eq!(eu.len(), 2);
        assert_eq!(eu[0].source, "eurlex");
        assert!(eu[0].url.contains("CELEX%3A32016R0679"));

        let uk_html = concat!(
            "<html><body><a href=\"/ukpga/2018/12/contents\">Data Protection Act 2018</a>",
            "<a href=\"/uksi/2020/123/contents\">A statutory instrument</a></body></html>"
        );
        let uk = parse_legislation_gov_uk_html(uk_html, 5);
        assert_eq!(uk.len(), 2);
        assert_eq!(uk[0].source, "legislation.gov.uk");
        assert!(uk[0].url.ends_with("/ukpga/2018/12/contents"));

        let wd = parse_wikidata(
            &json!({"search":[{"id":"Q42","label":"Douglas Adams","description":"English writer","concepturi":"http://www.wikidata.org/entity/Q42"}]}),
            5,
        );
        assert_eq!(wd.len(), 1);
        assert_eq!(wd[0].source, "wikidata");
        assert!(wd[0].title.contains("Q42"));
        assert_eq!(wd[0].url, "http://www.wikidata.org/entity/Q42");
    }

    #[test]
    fn local_fusion_prefers_rich_primary_sources_and_fresh_dates() {
        let url = "https://doi.org/10.1056/NEJMoa2307563";
        let ddg = make_hit("Semaglutide trial".into(), url.into(), "short".into(), String::new(), "duckduckgo", None);
        let crossref = make_hit(
            "Semaglutide trial".into(), url.into(), "short".into(), "2023-11-11".into(),
            "crossref", Some("full abstract with semaglutide cardiovascular outcomes".into()),
        );
        let deduped = dedup_hits_prefer_richest(vec![ddg, crossref]);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].source, "crossref");
        assert!(deduped[0].content.is_some());

        let old = make_hit("sec filing revenue".into(), "https://www.sec.gov/a".into(), "revenue".into(), "2001-01-01".into(), "sec-edgar", None);
        let fresh = make_hit("sec filing revenue".into(), "https://www.sec.gov/b".into(), "revenue".into(), "2025-01-01".into(), "sec-edgar", None);
        let ranked = rerank_primary_sources_with(
            "sec filing revenue",
            vec![old, fresh],
            RankingWeights::default(),
            Some(chrono::Utc::now().timestamp()),
        );
        assert!(ranked[0].date == "2025-01-01", "fresh first: {:?}", ranked.iter().map(|h| &h.date).collect::<Vec<_>>());
        assert!(authority_score("sec-edgar", "https://www.sec.gov/Archives/x") > authority_score("duckduckgo", "https://blog.example.com/x"));
        assert_eq!(freshness_score("", 0), 0.0);
    }

    #[test]
    fn fuse_and_rank_canonical_dedups_and_caps_per_host() {
        let hits = vec![
            make_hit("A".into(), "https://x.example/p?utm_source=news&id=1".into(), "semaglutide trial".into(), "2024-01-01".into(), "bing", None),
            make_hit("A".into(), "https://x.example/p?id=1".into(), "semaglutide trial result".into(), "2024-01-01".into(), "openalex", Some("abstract".into())),
            make_hit("B".into(), "https://x.example/other".into(), "semaglutide trial".into(), "2024-01-01".into(), "bing", None),
            make_hit("C".into(), "https://www.nejm.org/doi/10.1056/x".into(), "semaglutide trial outcomes".into(), "2024-01-01".into(), "crossref", None),
        ];
        let ranked = fuse_and_rank("semaglutide trial outcomes", &[hits], 8);
        let urls: Vec<&str> = ranked.iter().map(|h| h.url.as_str()).collect();
        assert_eq!(urls.iter().filter(|u| u.contains("x.example/p?")).count(), 1, "canonical dedup: {urls:?}");
        assert!(urls.iter().filter(|u| u.contains("x.example")).count() <= PER_HOST_CAP, "host cap: {urls:?}");
        assert!(urls.iter().any(|u| u.contains("nejm.org")), "authority retained: {urls:?}");
    }
}
