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
pub const DEFAULT_MAX_RESULTS: usize = 6;
/// Hard cap on result count.
pub const MAX_RESULTS_CAP: usize = 8;
/// Snippet length cap (characters).
pub const SNIPPET_MAX_CHARS: usize = 220;
/// RRF constant (standard 1/(60 + rank + 1) scoring).
const RRF_K: f64 = 60.0;
/// Maximum results from any single host in one page.
const PER_HOST_CAP: usize = 2;

/// Search request. `max_results` defaults to 6 (3–8 honoured, capped at 8).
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
    /// Effective result count: 0 → 6, otherwise clamped to 1..=8.
    pub fn max_n(&self) -> usize {
        if self.max_results == 0 {
            DEFAULT_MAX_RESULTS
        } else {
            self.max_results.clamp(1, MAX_RESULTS_CAP)
        }
    }
}

/// One search hit. `snippet` is capped at 220 characters; `content` holds a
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

/// True for encyclopaedic questions ("what is …", "capital of …") and short
/// bare noun phrases, which Wikipedia answers well.
pub fn wants_wiki(query: &str) -> bool {
    let l = query.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "what is", "who is", "where is", "define ", "definition of", "capital of",
        "meaning of", "meaning in", "how does", "how do ", "when did", "history of",
        "what are",
    ];
    if PATTERNS.iter().any(|p| l.contains(p)) {
        return true;
    }
    let words: Vec<&str> = query.split_whitespace().collect();
    words.len() >= 1
        && words.len() <= 3
        && !l.contains("site:")
        && !l.contains('"')
        && !words.iter().any(|w| w.starts_with('-') || w.contains('='))
}

/// True for scholarly-intent queries (papers, DOIs, arXiv, citations).
pub fn wants_crossref(query: &str) -> bool {
    let l = query.to_ascii_lowercase();
    ["paper", "doi", "arxiv", "research", "journal", "citation", "pubmed", "study"]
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
        qp.append_pair("q", &operator_query(options));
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
/// markup; redirect hrefs (`uddg=`) are unwrapped.
pub async fn search_duckduckgo(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let response = client
        .post("https://html.duckduckgo.com/html/")
        .header("Accept", "text/html;q=0.9")
        .header("User-Agent", "Kotoba-Research/1.0")
        .form(&[("q", operator_query(options))])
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
pub async fn search_bing_rss(
    client: &reqwest::Client,
    options: &SearchOptions,
) -> Result<Vec<SearchHit>, String> {
    let mut endpoint = Url::parse("https://www.bing.com/search").map_err(|e| format!("bing: bad endpoint: {e}"))?;
    {
        let mut qp = endpoint.query_pairs_mut();
        qp.append_pair("q", &operator_query(options));
        qp.append_pair("format", "rss");
        qp.append_pair("setlang", "en");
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
    let value = get_json(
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
    let value = get_json(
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
    let value = get_json(
        "crossref",
        client
            .get(endpoint)
            .header("Accept", "application/json, application/vnd.crossref.unixref+xml")
            .header("User-Agent", "Kotoba-Research/1.0 (mailto:research@kotoba.invalid)"),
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
// Router
// ---------------------------------------------------------------------------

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
            let hits: Vec<SearchHit> = cap_per_host(dedup_hits(hits), PER_HOST_CAP)
                .into_iter()
                .take(max)
                .collect();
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
    let finalise = |mut hits: Vec<SearchHit>, provider: &str, cache: &WebCache| -> SearchOutput {
        hits = cap_per_host(dedup_hits(hits), PER_HOST_CAP);
        hits.truncate(max);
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

    // Tier 2: built-in keyless sources. DDG + Bing RSS run concurrently;
    // intent-triggered sources are collected afterwards.
    let mut lists: Vec<Vec<SearchHit>> = Vec::new();
    let (ddg_result, bing_result) = tokio::join!(
        search_duckduckgo(client, options),
        search_bing_rss(client, options)
    );
    for result in [ddg_result, bing_result] {
        match result {
            Ok(hits) if !hits.is_empty() => lists.push(hits),
            Ok(_) => notes.push("builtin: empty list".to_string()),
            Err(e) => notes.push(e),
        }
    }
    if wants_hn(query) {
        match search_hn(client, options).await {
            Ok(hits) if !hits.is_empty() => lists.push(hits),
            Ok(_) => notes.push("hackernews: no results".to_string()),
            Err(e) => notes.push(e),
        }
    }
    if wants_wiki(query) {
        match search_wiki(client, options).await {
            Ok(hits) if !hits.is_empty() => lists.push(hits),
            Ok(_) => notes.push("wikipedia: no results".to_string()),
            Err(e) => notes.push(e),
        }
    }
    if wants_crossref(query) {
        match search_crossref(client, options).await {
            Ok(hits) if !hits.is_empty() => lists.push(hits),
            Ok(_) => notes.push("crossref: no results".to_string()),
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
    let merged: Vec<SearchHit> = cap_per_host(rrf_merge(&lists, RRF_K), PER_HOST_CAP)
        .into_iter()
        .take(max)
        .collect();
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
