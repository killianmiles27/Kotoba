//! Clean pure-Rust Markdown extraction, chunking, and guarded fetching.
//!
//! Safety stance (deliberately boring): this module only **detects**
//! human-verification gates and SPA shells and reports them as
//! `status = "human"` / `"live"` so the app can hand the page to the user in
//! the visible Live Browser. It never tries to solve a CAPTCHA, never
//! bypasses Cloudflare Turnstile, and never spoofs a browser. Requests carry
//! an honest `Kotoba-Research/1.0` user agent.
//!
//! Static extraction uses `dom_smoothie::Readability` (`Readability::new` +
//! `parse` → `article.content` HTML → `htmd::convert`), falling back to
//! ad-stripped `htmd::convert` when Readability yields fewer than 600
//! characters of Markdown and the stripped conversion yields more. PubMed/
//! academic abstracts (`abstract-content` / `eng-abstract` / `abstract`
//! blocks) are preserved explicitly; `meta` descriptions are the last
//! resort when the body is still tiny.

use std::collections::HashMap;
use std::fmt::Display;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{Stream, StreamExt};
use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::web::cache::{canonical_url_key, host_of, WebCache, WebError};

/// Default chunk size in characters for [`chunk_markdown_by_headings`].
pub const DEFAULT_TARGET_CHARS: usize = 1000;
/// Readability output below this many characters triggers the fallback.
/// Raised from 400 to 600 after live eval showed PubMed returning only
/// ~94 chars (title stub) while the stripped HTML still held the full
/// abstract; 600 catches that stub and similar thin Readability outputs.
const READABILITY_MIN_CHARS: usize = 600;
/// Body size cap for a single fetch (bytes, before lossy UTF-8 decode).
/// The streaming reader enforces this on *decoded* bytes, so gzip/brotli
/// decompression can never multiply the retained body past this ceiling.
pub const MAX_BODY_BYTES: usize = 4_000_000;
/// Minimum gap between two requests to the same host (politeness).
const HOST_POLITENESS_MS: u64 = 600;
/// Retry-After values are honoured but capped so one hostile host cannot
/// park a worker indefinitely.
const MAX_RETRY_AFTER_SECS: u64 = 30;
/// Exponential 429 backoff ceiling.
const MAX_BACKOFF_SECS: u64 = 120;
/// Maximum characters kept from structured-data / table augmentation.
const STRUCTURED_MD_MAX_CHARS: usize = 6000;
/// How many passages `fetch_and_extract` returns for a focus query.
const PASSAGE_TOP_K: usize = 3;
/// Hard cap on total passage-body characters returned for one page.
/// Without this a single huge PDF/page could flood the model context
/// with hundreds of kilobytes of raw text (live eval saw 192 KB from
/// one IRS PDF). `passages_for` caps at `min(max_chars, MAX)`.
pub const MAX_PASSAGE_CHARS: usize = 8000;
/// A page that yields at least this much extracted Markdown is real content
/// (an article, paper, or docs page), so a stray CAPTCHA / challenge phrase
/// inside its scripts, ads, or prose must never reclassify it as a
/// human-verification gate (live eval: arxiv.org/html/... returned
/// `status = "human"` with 278 KB of extracted Markdown).
pub const MIN_REAL_CONTENT_CHARS: usize = 2500;
/// Hard cap on Markdown produced from a JSON API response body.
const JSON_MD_MAX_CHARS: usize = 8000;

/// One link discovered on a page (href already resolved to absolute form).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedLink {
    pub text: String,
    pub href: String,
}

/// One returned passage: the chunk's heading breadcrumb and body text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedPassage {
    pub heading: String,
    pub body: String,
}

/// OpenGraph / Twitter card metadata found in `<meta>` tags.
/// Additive type only: existing [`ExtractedMarkdown`] construction and
/// field access are unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OpenGraphMeta {
    pub title: String,
    pub description: String,
    pub site_name: String,
    pub kind: String,
    pub url: String,
    pub published: String,
    pub images: Vec<String>,
}

/// One HTML `<table>` reduced to a header row plus body rows.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtractedTable {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

/// All structured data extracted from one document. JSON-LD uses the
/// existing [`JsonLdMeta`] representation; OpenGraph and tables are new.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StructuredExtraction {
    pub json_ld: Option<JsonLdMeta>,
    pub open_graph: OpenGraphMeta,
    pub tables: Vec<ExtractedTable>,
}

/// Markdown extraction result for one HTML document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedMarkdown {
    pub title: String,
    pub byline: String,
    pub published: String,
    pub markdown: String,
    pub links: Vec<ExtractedLink>,
}

/// Result of [`fetch_and_extract`]. `status` is one of `ok`, `live`,
/// `human`, or `err`:
///
/// - `ok`: static Markdown was extracted (or served from cache).
/// - `live`: the page looks like a JS SPA shell; open it in the Live Browser.
/// - `human`: the page is a human-verification gate; the user must solve it
///   in the Live Browser. No bypass is attempted.
/// - `err`: the fetch failed (network or HTTP error); see `url`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedPage {
    pub url: String,
    pub title: String,
    pub byline: String,
    pub published: String,
    pub status: String,
    pub markdown: String,
    pub passages: Vec<ExtractedPassage>,
    pub truncated: bool,
    pub links: Vec<ExtractedLink>,
    pub cached: bool,
}

// ---------------------------------------------------------------------------
// Markdown chunking
// ---------------------------------------------------------------------------

/// Split Markdown into `(heading_breadcrumb, chunk_body)` pairs of roughly
/// `target_chars` characters each.
///
/// Heading lines (`# ` … `###### `) contribute to the breadcrumb (`"Intro >
/// Details"`) but are not repeated in the body; text before the first heading
/// gets an empty breadcrumb. Fenced code blocks (```) are kept intact and
/// `#` lines inside them are not treated as headings. A single section
/// longer than the target is split into consecutive chunks with the same
/// breadcrumb. Empty / whitespace-only fragments never become chunks.
pub fn chunk_markdown_by_headings(md: &str, target_chars: usize) -> Vec<(String, String)> {
    let target = target_chars.max(200);
    let mut chunks: Vec<(String, String)> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut in_fence = false;
    let breadcrumb = |stack: &Vec<String>| stack.join(" > ");

    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            buf.push_str(line);
            buf.push('\n');
            if buf.chars().count() > target {
                chunks.push((breadcrumb(&stack), buf.trim().to_string()));
                buf.clear();
            }
            continue;
        }
        if !in_fence {
            if let Some((level, text)) = parse_heading(line) {
                if !buf.trim().is_empty() {
                    chunks.push((breadcrumb(&stack), buf.trim().to_string()));
                }
                buf.clear();
                while stack.len() >= level {
                    stack.pop();
                }
                // For a skipped level (e.g. H1 then H3) the stack frames are
                // just consecutive parents; join stays readable.
                stack.push(text);
                continue;
            }
        }
        buf.push_str(line);
        buf.push('\n');
        if buf.chars().count() > target {
            chunks.push((breadcrumb(&stack), buf.trim().to_string()));
            buf.clear();
        }
    }
    if !buf.trim().is_empty() {
        chunks.push((breadcrumb(&stack), buf.trim().to_string()));
    }
    chunks
}

/// Convenience wrapper using [`DEFAULT_TARGET_CHARS`] (1000).
pub fn chunk_markdown(md: &str) -> Vec<(String, String)> {
    chunk_markdown_by_headings(md, DEFAULT_TARGET_CHARS)
}

/// Parse an ATX heading line (`# Title` … `###### Title`). Returns
/// `(level, text)` where level is 1..=6. `#tag` without a space after the
/// hashes is not a heading.
fn parse_heading(line: &str) -> Option<(usize, String)> {
    let t = line.trim();
    let hashes = t.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let bytes = t.as_bytes();
    if bytes.len() <= hashes {
        return None;
    }
    if bytes[hashes] != b' ' && bytes[hashes] != b'\t' {
        return None;
    }
    Some((hashes, t[hashes..].trim().to_string()))
}

// ---------------------------------------------------------------------------
// Human-verification / SPA-shell detection (detection only, never bypass)
// ---------------------------------------------------------------------------

/// True when `raw_html` looks like a human-verification gate (CAPTCHA,
/// Cloudflare challenge, "are you human", ...).
///
/// Multi-word challenge phrases are decisive on their own; single-word
/// tokens (`captcha`, `turnstile`, `cloudflare`, ...) only flag short
/// documents, so a long article merely *discussing* CAPTCHAs does not
/// false-positive.
///
/// This variant only sees the raw HTML. Use
/// [`detect_human_verification_with_text`] when the extracted Markdown is
/// available: a page with real content is never a gate, however many
/// challenge phrases its scripts/templates mention.
pub fn detect_human_verification(raw_html: &str) -> bool {
    detect_human_verification_with_text(raw_html, "")
}

/// Human-verification detection that also knows how much real content the
/// page yielded. A document with at least [`MIN_REAL_CONTENT_CHARS`]
/// characters of extracted Markdown is treated as a real article/paper and
/// is NEVER reported as a CAPTCHA gate, no matter which challenge phrases
/// appear in the surrounding HTML.
pub fn detect_human_verification_with_text(raw_html: &str, extracted_md: &str) -> bool {
    if extracted_md.chars().count() >= MIN_REAL_CONTENT_CHARS {
        return false;
    }
    let h = raw_html.to_ascii_lowercase();
    const PHRASES: &[&str] = &[
        "are you human",
        "verify you are human",
        "verify you're human",
        "verify you\u{2019}re human",
        "i am not a robot",
        "i'm not a robot",
        "human verification",
        "checking your browser",
        "checking you are not a bot",
        "prove you are human",
        "security challenge",
        "unusual traffic",
        "access denied",
        "please prove you are not a robot",
    ];
    if PHRASES.iter().any(|p| h.contains(p)) {
        return true;
    }
    // "access denied" alone is weak (many real error pages say this), but it
    // usually accompanies a gate. Only keep it in the short-page branch.
    const WORDS: &[&str] = &[
        "captcha", "recaptcha", "hcaptcha", "turnstile", "cloudflare", "please verify",
        "security check", "are you a robot", "robot check", "cf-challenge", "challenge-platform",
    ];
    if h.len() < 15_000 && WORDS.iter().any(|w| h.contains(w)) {
        return true;
    }
    false
}

/// Classify an already-fetched document as `human`, `live`, or `ok`.
///
/// Real extracted content wins over every heuristic: a long paper that
/// merely mentions CAPTCHAs is `ok`, not a gate. Otherwise a human gate
/// takes precedence over a JS-shell (`live`) signal, because a challenge
/// page must go to the user, never to an automated live fetch.
pub fn classify_page(raw_html: &str, extracted: &ExtractedMarkdown) -> &'static str {
    if extracted.markdown.chars().count() >= MIN_REAL_CONTENT_CHARS {
        return "ok";
    }
    if detect_human_verification_with_text(raw_html, &extracted.markdown) {
        return "human";
    }
    if detect_spa_shell(raw_html, &extracted.markdown) {
        return "live";
    }
    "ok"
}

/// True when the static HTML looks like a JS SPA shell: the extracted
/// Markdown is tiny while the raw HTML asks for JavaScript or mounts a
/// framework root that only renders after hydration.
pub fn detect_spa_shell(raw_html: &str, extracted_md: &str) -> bool {
    let md_len = extracted_md.chars().count();
    if md_len >= 500 {
        return false;
    }
    let h = raw_html.to_ascii_lowercase();
    const JS_NOTICES: &[&str] = &[
        "enable javascript",
        "javascript is required",
        "javascript is disabled",
        "javascript required",
        "requires javascript",
        "please enable javascript",
        "you must enable javascript",
        "this site requires javascript",
        "update your browser to view",
    ];
    if JS_NOTICES.iter().any(|n| h.contains(n)) {
        return true;
    }
    const ROOTS: &[&str] = &[
        "id=\"root\"",
        "id=\"app\"",
        "id=\"__next\"",
        "id=\"next\"",
        "id=\"nuxt\"",
        "__next_data__",
        "window.__next",
        "__nuxt__",
    ];
    if md_len < 220 && ROOTS.iter().any(|r| h.contains(r)) {
        return true;
    }
    md_len < 40 && h.len() > 2000
}

// ---------------------------------------------------------------------------
// SSRF guards (sync literal check + async public-DNS check)
// ---------------------------------------------------------------------------

/// True when `ip` is anything other than a globally routable unicast public
/// address (private, loopback, link-local, multicast, CGNAT, benchmark,
/// documentation, unspecified, ...).
fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.is_documentation()
                || a == 0
                || a >= 240
                // CGNAT 100.64.0.0/10
                || (a == 100 && (64..=127).contains(&b))
                // Benchmarking 198.18.0.0/15
                || (a == 198 && (18..=19).contains(&b))
                // IETF protocol assignments 192.0.0.0/24
                || (a == 192 && b == 0 && c == 0))
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            // Only 2000::/3 (global unicast) counts, and even then exclude
            // Teredo (2001::/32) and documentation (2001:db8::/32).
            first & 0xe000 == 0x2000
                && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                && first != 0x2002
        }
    }
}

/// Parse `url` and reject anything that is not a plain public http/https
/// URL: wrong scheme, embedded credentials, missing host, IP-literal or
/// well-known internal hostnames.
pub fn check_url_ssrf_sync(url: &str) -> Result<Url, String> {
    let parsed = Url::parse(url).map_err(|e| format!("invalid url '{url}': {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("refusing non-http(s) url: {url}"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("refusing url with embedded credentials".to_string());
    }
    let host = parsed
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .unwrap_or_default();
    if host.is_empty() {
        return Err("url has no host".to_string());
    }
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || host.ends_with(".internal") || host.ends_with(".lan") || host.ends_with(".home.arpa") {
        return Err(format!("refusing internal hostname: {host}"));
    }
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare_host.parse::<IpAddr>() {
        if !is_public_ip(ip) {
            return Err(format!("refusing non-public IP literal: {host}"));
        }
    }
    Ok(parsed)
}

/// Resolve `host` once and return every public answer. The caller must pin
/// *these exact addresses* into the client used for the request; resolving
/// again inside a different client would re-open the DNS-rebinding TOCTOU.
async fn resolve_public_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let addrs: Vec<SocketAddr> = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host((host, port)),
    )
    .await
    .map_err(|_| format!("DNS lookup timed out for host: {host}"))?
    .map_err(|e| format!("could not resolve host {host}: {e}"))?
    .collect();
    if addrs.is_empty() {
        return Err(format!("host resolved to no addresses: {host}"));
    }
    if addrs.iter().any(|a| !is_public_ip(a.ip())) {
        return Err(format!("host {host} resolves to a non-public address"));
    }
    Ok(addrs)
}

/// Build a client whose DNS is pinned to the addresses resolved by
/// [`resolve_public_addrs`]. Redirects are disabled so every hop gets its
/// own literal SSRF check and its own fresh DNS pin.
fn build_pinned_client(host: &str, addrs: &[SocketAddr]) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Kotoba-Research/1.0")
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(|e| format!("could not build DNS-pinned client for {host}: {e}"))
}

/// Same as [`build_pinned_client`] for an already-public IP literal: no DNS
/// resolution is involved, but redirects still need to be handled hop by hop.
fn build_literal_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Kotoba-Research/1.0")
        .gzip(true)
        .brotli(true)
        .deflate(true)
        .build()
        .map_err(|e| format!("could not build client: {e}"))
}

/// Per-host pacing state. Only the gate timestamp and 429 failure count are
/// shared; no response content or credential is ever stored here.
#[derive(Debug, Clone, Copy)]
struct HostGate {
    next_at: Instant,
    failures: u32,
}

fn host_gates() -> &'static Mutex<HashMap<String, HostGate>> {
    static GATES: OnceLock<Mutex<HashMap<String, HostGate>>> = OnceLock::new();
    GATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn host_gate_key(host: &str) -> String {
    host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase()
}

/// Reserve a slot for `host`, returning how long the caller must wait.
/// Pure apart from the gate map so the arithmetic can be unit-tested.
fn reserve_host_slot(host: &str, now: Instant, politeness: Duration) -> Duration {
    let mut gates = host_gates().lock().unwrap_or_else(|e| e.into_inner());
    let gate = gates.entry(host_gate_key(host)).or_insert(HostGate {
        next_at: now,
        failures: 0,
    });
    let wait = gate.next_at.saturating_duration_since(now);
    gate.next_at = gate
        .next_at
        .checked_add(politeness)
        .unwrap_or(now + politeness);
    wait
}

/// Record an HTTP 429 for `host` and set its next-allowed time. Returns the
/// delay actually applied (Retry-After when present, else exponential
/// backoff), always bounded by [`MAX_RETRY_AFTER_SECS`].
pub fn note_host_rate_limit(host: &str, retry_after: Duration) -> Duration {
    let mut gates = host_gates().lock().unwrap_or_else(|e| e.into_inner());
    let gate = gates.entry(host_gate_key(host)).or_insert(HostGate {
        next_at: Instant::now(),
        failures: 0,
    });
    let exponential = Duration::from_secs(
        1u64 << gate.failures.min(MAX_BACKOFF_SECS.ilog2() as u32),
    );
    gate.failures = gate.failures.saturating_add(1);
    let delay = if !retry_after.is_zero() {
        retry_after
    } else {
        exponential
    };
    let delay = delay.min(Duration::from_secs(MAX_RETRY_AFTER_SECS));
    let now = Instant::now();
    gate.next_at = gate.next_at.max(now + delay);
    delay
}

/// Current remaining wait for `host` (0 when it is safe to request now).
/// Exposed for tests and diagnostics; does not reserve a slot.
pub fn host_gate_delay(host: &str) -> Duration {
    let gates = host_gates().lock().unwrap_or_else(|e| e.into_inner());
    gates
        .get(&host_gate_key(host))
        .map(|g| g.next_at.saturating_duration_since(Instant::now()))
        .unwrap_or_default()
}

/// Parse `Retry-After` (delta-seconds; HTTP-date is intentionally ignored
/// because a remote clock must never control local pacing) with a hard cap.
pub fn retry_after_from_headers(headers: &HeaderMap) -> Duration {
    let secs = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0)
        .min(MAX_RETRY_AFTER_SECS);
    Duration::from_secs(secs)
}

/// Politeness gate: sleep outside the lock so parallel calls to the same
/// host serialise their network time but never hold a mutex across `.await`.
async fn wait_for_host(host: &str) {
    let wait = reserve_host_slot(host, Instant::now(), Duration::from_millis(HOST_POLITENESS_MS));
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
}

/// Collect at most `cap` decoded bytes from a streaming body. The cap is
/// applied to the *decoded* stream (reqwest transparently decompresses
/// gzip/brotli/deflate), so a compressed bomb cannot inflate past it.
/// Generic over the byte container and error type so it is testable with an
/// in-memory stream and zero network access.
async fn collect_capped_bytes<S, B, E>(mut stream: S, cap: usize) -> Result<(Vec<u8>, bool), String>
where
    S: Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: Display,
{
    let mut out: Vec<u8> = Vec::with_capacity(cap.min(64 * 1024));
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("failed to read response body: {e}"))?;
        let bytes = chunk.as_ref();
        if out.len() + bytes.len() > cap {
            let room = cap.saturating_sub(out.len());
            out.extend_from_slice(&bytes[..room]);
            return Ok((out, true));
        }
        out.extend_from_slice(bytes);
    }
    Ok((out, false))
}

/// Decode a capped byte buffer. Lossy decoding is safe here: the byte cap,
/// not UTF-8 validity, is the security boundary.
fn decode_capped_bytes(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

async fn read_body_capped(response: reqwest::Response) -> Result<(String, bool), String> {
    let (bytes, truncated) = collect_capped_bytes(response.bytes_stream(), MAX_BODY_BYTES).await?;
    Ok((decode_capped_bytes(&bytes), truncated))
}

// ---------------------------------------------------------------------------
// HTML → Markdown extraction
// ---------------------------------------------------------------------------

/// Extract clean Markdown plus metadata from `raw_html` for `url`.
///
/// Strategy: try Readability first (`article.content` HTML → `htmd::convert`);
/// when that yields under 600 characters, fall back to ad-stripped
/// `htmd::convert` over the whole document and keep whichever Markdown is
/// longer (the stripped conversion only wins when it yields more). PubMed/
/// academic abstracts are then preserved explicitly from raw HTML, with
/// JSON-LD and `meta` description as further fallbacks when the body is
/// still tiny. Title / byline / published come from Readability when
/// available, otherwise from `<title>` and `<meta>` elements.
pub fn extract_markdown(raw_html: &str, url: &str) -> ExtractedMarkdown {
    let url_arg: Option<&str> = match Url::parse(url) {
        Ok(_) => Some(url),
        Err(_) => None,
    };
    let readability = read_with_readability(raw_html, url_arg);
    // One structured-data pass feeds both the JSON-LD fallbacks below and
    // the additive OpenGraph/table augmentation at the end.
    let structured = extract_structured_data(raw_html);
    let json_ld = structured.json_ld.clone();

    let mut best_md = String::new();
    let mut title = String::new();
    let mut byline = String::new();
    let mut published = String::new();

    if let Some((rd_title, rd_byline, rd_published, rd_md)) = readability {
        title = rd_title;
        byline = rd_byline;
        published = rd_published;
        best_md = rd_md;
    }

    if best_md.chars().count() < READABILITY_MIN_CHARS {
        let stripped = strip_ad_and_chrome(raw_html);
        let fallback = clean_markdown(
            &htmd::convert(stripped.as_str()).unwrap_or_default(),
        );
        // The stripped conversion only wins when it yields more content
        // than the Readability stub (significantly more in the PubMed
        // case: full abstract vs ~94-char title).
        if fallback.chars().count() > best_md.chars().count() {
            best_md = fallback;
        }
        // Academic abstract preservation (PubMed / PMC): Readability
        // often returns only the title stub while the real abstract sits
        // in <div class="abstract-content"> / <div id="eng-abstract"> /
        // <section id="abstract">. Extract it explicitly from raw HTML
        // (before any chrome stripping) and keep whichever is longer.
        // This also runs when the stripped conversion already cleared
        // 600 chars of chrome junk but without the abstract: the
        // unconditional post-check below covers that case.
        if best_md.chars().count() < READABILITY_MIN_CHARS {
            if let Some(abs_md) = extract_academic_abstract(raw_html) {
                if abs_md.chars().count() > best_md.chars().count() {
                    best_md = abs_md;
                }
            }
        }
        // JSON-LD fallback: JS-heavy news/docs shells often embed the full
        // article in structured data while the DOM body is thin. The main
        // strip above removes <script>, so read JSON-LD from the raw HTML
        // and keep whichever Markdown is longer.
        if best_md.chars().count() < READABILITY_MIN_CHARS {
            if let Some(ref meta) = json_ld {
                let ld_md = json_ld_markdown(meta);
                if ld_md.chars().count() > best_md.chars().count() {
                    best_md = ld_md;
                }
            }
        }
        // Last resort when the body is still tiny: meta description /
        // og:description (PubMed puts the abstract excerpt here).
        if best_md.chars().count() < READABILITY_MIN_CHARS {
            if let Some(desc) = extract_meta(raw_html, &["description", "og:description", "twitter:description"]) {
                let desc_md = clean_markdown(&strip_tags(&decode_entities(&desc)));
                if desc_md.chars().count() > best_md.chars().count() {
                    best_md = desc_md;
                }
            }
        }
    }

    // Academic abstract: even when the stripped conversion cleared the
    // 600-char bar with chrome junk, an explicitly extracted abstract
    // block that is strictly longer wins (it is the real content).
    if let Some(abs_md) = extract_academic_abstract(raw_html) {
        if abs_md.chars().count() > best_md.chars().count() {
            best_md = abs_md;
        }
    }

    if title.trim().is_empty() {
        title = extract_title(raw_html).unwrap_or_default();
    }
    if title.trim().is_empty() {
        title = extract_meta(raw_html, &["og:title", "twitter:title"]).unwrap_or_default();
    }
    if title.trim().is_empty() {
        if let Some(ref meta) = json_ld {
            if !meta.headline.trim().is_empty() {
                title = meta.headline.clone();
            }
        }
    }
    if title.trim().is_empty() {
        title = host_of(url).unwrap_or_else(|| url.to_string());
    }
    if byline.trim().is_empty() {
        byline = extract_meta(raw_html, &["author", "article:author", "twitter:creator"]).unwrap_or_default();
    }
    if byline.trim().is_empty() {
        if let Some(ref meta) = json_ld {
            if !meta.author.trim().is_empty() {
                byline = meta.author.clone();
            }
        }
    }
    if published.trim().is_empty() {
        published = extract_meta(
            raw_html,
            &["article:published_time", "article:published", "pubDate", "publish_date", "datePublished"],
        )
        .unwrap_or_default();
    }
    if published.trim().is_empty() {
        if let Some(ref meta) = json_ld {
            if !meta.date_published.trim().is_empty() {
                published = meta.date_published.clone();
            }
        }
    }

    // Structured data that is *not* already in the article body is kept:
    // JSON-LD article bodies, OpenGraph descriptions, and HTML tables are
    // exactly the evidence that Readability most often drops.
    let structured_extra = structured_markdown_excluding(&structured, &best_md, STRUCTURED_MD_MAX_CHARS);
    if !structured_extra.is_empty() {
        best_md = clean_markdown(&format!("{}\n\n{}", best_md.trim(), structured_extra));
    }

    let links = extract_links(raw_html, url);
    ExtractedMarkdown {
        title: title.trim().to_string(),
        byline: byline.trim().to_string(),
        published: published.trim().to_string(),
        markdown: best_md,
        links,
    }
}

/// Run `dom_smoothie::Readability` over `raw_html` and convert the winning
/// article's HTML to Markdown. Returns `(title, byline, published, md)`.
fn read_with_readability(raw_html: &str, url: Option<&str>) -> Option<(String, String, String, String)> {
    let mut reader = dom_smoothie::Readability::new(raw_html, url, None).ok()?;
    let article = reader.parse().ok()?;
    let content_html = article.content.to_string();
    let md = clean_markdown(&htmd::convert(content_html.as_str()).unwrap_or_default());
    Some((
        article.title.clone(),
        article.byline.clone().unwrap_or_default(),
        article.published_time.clone().unwrap_or_default(),
        md,
    ))
}

/// Extract a PubMed / academic abstract block as Markdown.
///
/// Looks for `<div class="abstract-content" …>` / `<div id="eng-abstract">`
/// / `<section id="abstract">` containers in raw HTML (Readability
/// frequently drops these to a title-only stub, which is how a PubMed
/// page returned only ~94 chars in live eval). The longest matching
/// block wins; nested same-tag elements are handled via depth counting.
/// Returns `None` when no abstract block (or no body text) is found.
pub fn extract_academic_abstract(html: &str) -> Option<String> {
    if html.trim().is_empty() {
        return None;
    }
    let lower = html.to_ascii_lowercase();
    let mut best: Option<String> = None;
    for tag in ["div", "section"] {
        let mut pos = 0;
        while let Some((start, end)) = find_open_tag(&lower, pos, tag) {
            pos = end + 1;
            let tag_lower = &lower[start..=end];
            let is_abstract = tag_lower.contains("abstract-content")
                || tag_lower.contains("eng-abstract")
                || tag_lower.contains("id=\"abstract\"")
                || tag_lower.contains("id='abstract'")
                || tag_lower.contains("id=abstract");
            if !is_abstract {
                continue;
            }
            let Some(inner) = inner_html_until_close(html, &lower, end + 1, tag) else { continue };
            let md = html_inner_to_markdown(&inner);
            if md.trim().is_empty() {
                continue;
            }
            let better = match &best {
                Some(b) => md.chars().count() > b.chars().count(),
                None => true,
            };
            if better {
                best = Some(md);
            }
        }
    }
    best.filter(|m| !m.trim().is_empty())
}

/// Inner HTML from `from` until the matching `</tag>` (depth-counted so
/// nested same-tag elements do not truncate early). `lower` is the
/// lowercased document for case-insensitive scanning.
fn inner_html_until_close(html: &str, lower: &str, from: usize, tag: &str) -> Option<String> {
    let close_pat = format!("</{tag}");
    let open_pat = format!("<{tag}");
    let mut depth: usize = 1;
    let mut pos = from;
    while pos < lower.len() {
        let lt = lower[pos..].find('<').map(|r| pos + r)?;
        if lower[lt..].starts_with(&close_pat) {
            let after = lt + close_pat.len();
            let nxt = lower[after..].chars().next().unwrap_or('>');
            if nxt == '>' || nxt == '/' || nxt.is_whitespace() {
                depth -= 1;
                if depth == 0 {
                    return Some(html[from..lt].to_string());
                }
                let gt = find_tag_end(lower, lt)?;
                pos = gt + 1;
                continue;
            }
        }
        if lower[lt..].starts_with(&open_pat) {
            let after = lt + 1 + tag.len();
            let nxt = lower[after..].chars().next().unwrap_or('>');
            if nxt.is_whitespace() || nxt == '>' || nxt == '/' {
                depth += 1;
                let gt = find_tag_end(lower, lt)?;
                pos = gt + 1;
                continue;
            }
        }
        pos = lt + 1;
    }
    None
}

/// Convert abstract inner HTML to Markdown: block closers become blank
/// lines, then per-paragraph decode + tag-strip so `<p>` breaks survive.
fn html_inner_to_markdown(inner: &str) -> String {
    let with_breaks = inner
        .replace("</p>", "\n\n")
        .replace("</div>", "\n\n")
        .replace("</section>", "\n\n")
        .replace("</li>", "\n")
        .replace("<br/>", "\n")
        .replace("<br>", "\n");
    let mut paras: Vec<String> = Vec::new();
    for para in with_breaks.split('\n') {
        let t = strip_tags(&decode_entities(para));
        if !t.trim().is_empty() {
            paras.push(t);
        }
    }
    clean_markdown(&paras.join("\n\n"))
}

/// Normalise Markdown whitespace: unify line endings, collapse 3+ blank
/// lines to one blank line, and trim the edges.
pub fn clean_markdown(md: &str) -> String {
    let unified = md.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(unified.len());
    let mut blank_run = 0;
    for line in unified.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                out.push('\n');
            }
        } else {
            blank_run = 0;
            out.push_str(trimmed);
            out.push('\n');
        }
    }
    out.trim_matches('\n').to_string()
}

// ---------------------------------------------------------------------------
// Minimal HTML helpers (no parser dependency)
// ---------------------------------------------------------------------------

/// Byte offset of the `>` terminating the tag opened at `start` (which must
/// point at `<`). Quotes inside attributes are respected.
fn find_tag_end(html: &str, start: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Public alias of [`find_tag_end`] for cross-module HTML scanning
/// (used by `search.rs` when parsing provider HTML).
pub fn find_tag_end_html(html: &str, start: usize) -> Option<usize> {
    find_tag_end(html, start)
}

/// Find the next `<tag` opening (case-insensitive) at or after `from`.
/// Returns `(tag_start, tag_end)` where `tag_end` is the closing `>`.
/// `tag` must be lowercase.
fn find_open_tag(lower: &str, from: usize, tag: &str) -> Option<(usize, usize)> {
    let mut pos = from;
    loop {
        let rel = lower[pos..].find('<')?;
        let start = pos + rel;
        let tail = &lower[start + 1..];
        if tail.starts_with(tag) {
            let after = start + 1 + tag.len();
            let next = lower[after..].chars().next().unwrap_or('>');
            if next.is_whitespace() || next == '>' || next == '/' {
                let end = find_tag_end(lower, start)?;
                return Some((start, end));
            }
        }
        pos = start + 1;
    }
}

/// Remove every `<tag>…</tag>` block (case-insensitive). Blocks without a
/// closing tag are removed to the end of the document.
fn remove_block(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let close = format!("</{tag}");
    let mut out = String::with_capacity(html.len());
    let mut pos = 0;
    while let Some((start, end)) = find_open_tag(&lower, pos, tag) {
        // Skip closing tags masquerading as openers is unnecessary: find_open_tag
        // requires tag-name bytes right after '<', so `</script` never matches.
        out.push_str(&html[pos..start]);
        let close_at = lower[end..].find(&close).map(|r| end + r);
        match close_at {
            Some(c) => {
                // A closing opener without a `>` runs to the end as well.
                pos = find_tag_end(&lower, c).map(|e| e + 1).unwrap_or(html.len());
            }
            None => {
                // No closing tag: the block runs to the end of the document,
                // so everything from here on is part of it.
                pos = html.len();
                break;
            }
        }
    }
    out.push_str(&html[pos..]);
    out
}

/// Attribute hints that mark a container as ads / consent / promo clutter.
const AD_HINTS: &[&str] = &[
    "advert", "ad-slot", "ad_container", "ad-container", "ad-unit", "adunit", "ad-banner",
    "adchoices", "sponsored", "googlesyndication", "doubleclick", "taboola", "outbrain",
    "criteo", "amazon-adsystem", "cookie", "consent", "gdpr", "ccpa", "newsletter", "promo",
];

fn looks_like_ad_tag(attrs_lower: &str) -> bool {
    AD_HINTS.iter().any(|h| attrs_lower.contains(h))
}

/// Remove ad / consent / promo containers plus `script`, `style`, `nav`,
/// `header`, `footer`, `aside`, `noscript`, `svg`, `iframe` blocks. Document
/// scaffolding and void elements are never removed wholesale.
pub fn strip_ad_and_chrome(html: &str) -> String {
    let mut cleaned = html.to_owned();
    for tag in ["script", "style", "nav", "header", "footer", "aside", "noscript", "svg", "iframe"] {
        cleaned = remove_block(&cleaned, tag);
    }
    // Ad containers: scan tags one by one. Void / self-closing ad tags lose
    // only the tag itself; paired tags lose their whole element.
    const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
    // `pre` / `code` / `table` (and table sections) are never ad-stripped:
    // code samples and data tables are content, not chrome.
    const SCAFFOLD: &[&str] = &[
        "html", "body", "main", "article", "head", "title", "p", "h1", "h2", "h3", "h4", "h5", "h6",
        "li", "ul", "ol", "table", "thead", "tbody", "tfoot", "tr", "td", "th", "pre", "code",
    ];
    let mut result = String::with_capacity(cleaned.len());
    let lower = cleaned.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find('<') {
        let start = pos + rel;
        result.push_str(&cleaned[pos..start]);
        let Some(end) = find_tag_end(&lower, start) else {
            result.push_str(&cleaned[start..]);
            pos = cleaned.len();
            break;
        };
        let inner = &lower[start + 1..end];
        let trimmed = inner.trim_start();
        let is_closing = trimmed.starts_with('/');
        let name_part = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
        let name_len = name_part
            .bytes()
            .position(|b| b.is_ascii_whitespace() || b == b'>' || b == b'/')
            .unwrap_or(name_part.len());
        let name = &name_part[..name_len];
        if !is_closing
            && !name.is_empty()
            && !SCAFFOLD.contains(&name)
            && !VOID.contains(&name)
            && looks_like_ad_tag(inner)
        {
            let close = format!("</{name}");
            if let Some(c_rel) = lower[end + 1..].find(&close) {
                let close_start = end + 1 + c_rel;
                if let Some(close_end) = find_tag_end(&lower, close_start) {
                    // Preserve `<pre>`/`<code>`/`<table>` blocks nested inside
                    // an ad-ish container: drop the wrapper + ad copy, keep
                    // only the content blocks (code + data tables are signal).
                    let inner_lower = &lower[end + 1..close_start];
                    let inner_len = close_start - (end + 1);
                    let mut scan = 0;
                    let mut kept = String::new();
                    while scan < inner_len {
                        let next_pre = inner_lower[scan..].find("<pre").map(|r| scan + r);
                        let next_code = inner_lower[scan..].find("<code").map(|r| scan + r);
                        let next_table = inner_lower[scan..].find("<table").map(|r| scan + r);
                        let earliest = [next_pre, next_code, next_table]
                            .into_iter()
                            .flatten()
                            .min();
                        let Some(block_start) = earliest else { break };
                        let close_for = if inner_lower[block_start..].starts_with("<pre") {
                            "</pre>"
                        } else if inner_lower[block_start..].starts_with("<code") {
                            "</code>"
                        } else {
                            "</table>"
                        };
                        match inner_lower[block_start..].find(close_for) {
                            Some(rel) => {
                                let block_end = block_start + rel + close_for.len();
                                kept.push(' ');
                                kept.push_str(&cleaned[end + 1 + block_start..end + 1 + block_end]);
                                kept.push(' ');
                                scan = block_end;
                            }
                            None => break,
                        }
                    }
                    result.push_str(&kept);
                    if kept.is_empty() {
                        result.push(' ');
                    }
                    pos = close_end + 1;
                    continue;
                }
            }
            pos = end + 1;
            continue;
        }
        result.push_str(&cleaned[start..=end]);
        pos = end + 1;
    }
    result.push_str(&cleaned[pos..]);
    result
}

/// Decode common HTML entities (`&amp;`, `&mdash;`, `&rsquo;`, `&#123;`,
/// `&#x1F;`, ...). Unknown or malformed entities are left literal.
pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(rel) = rest.find('&') {
        out.push_str(&rest[..rel]);
        rest = &rest[rel..];
        let semi = rest.find(';');
        match semi {
            Some(i) if i <= 10 => {
                let body = &rest[1..i];
                let decoded: Option<String> = match body {
                    "amp" | "AMP" => Some("&".to_string()),
                    "lt" | "LT" => Some("<".to_string()),
                    "gt" | "GT" => Some(">".to_string()),
                    "quot" | "QUOT" => Some("\"".to_string()),
                    "apos" | "APOS" => Some("'".to_string()),
                    "nbsp" | "NBSP" => Some(" ".to_string()),
                    "mdash" | "MDASH" => Some("\u{2014}".to_string()),
                    "ndash" | "NDASH" => Some("\u{2013}".to_string()),
                    "rsquo" | "RSQUO" => Some("\u{2019}".to_string()),
                    "lsquo" | "LSQUO" => Some("\u{2018}".to_string()),
                    "ldquo" | "LDQUO" => Some("\u{201C}".to_string()),
                    "rdquo" | "RDQUO" => Some("\u{201D}".to_string()),
                    "hellip" | "HELLIP" => Some("\u{2026}".to_string()),
                    "laquo" | "LAQUO" => Some("\u{00AB}".to_string()),
                    "raquo" | "RAQUO" => Some("\u{00BB}".to_string()),
                    "copy" | "COPY" => Some("\u{00A9}".to_string()),
                    _ if body.starts_with("#x") || body.starts_with("#X") => {
                        u32::from_str_radix(&body[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string())
                    }
                    _ if body.starts_with('#') => {
                        body[1..].parse::<u32>().ok().and_then(char::from_u32).map(|c| c.to_string())
                    }
                    _ => None,
                };
                match decoded {
                    Some(d) => {
                        out.push_str(&d);
                        rest = &rest[i + 1..];
                    }
                    None => {
                        out.push('&');
                        rest = &rest[1..];
                    }
                }
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Strip HTML tags and collapse whitespace into a single line.
pub fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(rel) = rest.find('<') {
        out.push_str(&rest[..rel]);
        match find_tag_end(rest, rel) {
            Some(end) => {
                out.push(' ');
                rest = &rest[end + 1..];
            }
            None => {
                rest = &rest[rel + 1..];
                out.push(' ');
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Text of the first `<title>…</title>` element.
pub fn extract_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let (_start, end) = find_open_tag(&lower, 0, "title")?;
    let close = lower[end..].find("</title>")? + end;
    let title = decode_entities(&html[end + 1..close]);
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(title).filter(|t| !t.is_empty())
}

/// Content of the first `<meta name|property="…">` matching one of `names`.
pub fn extract_meta(html: &str, names: &[&str]) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut pos = 0;
    while let Some((start, end)) = find_open_tag(&lower, pos, "meta") {
        let tag_lower = &lower[start..=end];
        let tag_orig = &html[start..=end];
        for name in names {
            let double = format!("\"{name}\"");
            let single = format!("'{name}'");
            if tag_lower.contains(&double) || tag_lower.contains(&single) {
                if let Some(content) = extract_attr(tag_orig, tag_lower, "content") {
                    return Some(decode_entities(&content));
                }
            }
        }
        pos = end + 1;
        if end + 1 >= html.len() {
            break;
        }
    }
    None
}

/// OpenGraph / Twitter card fields from `<meta>` tags. Every field is
/// optional in practice; missing keys stay empty.
pub fn extract_open_graph(html: &str) -> OpenGraphMeta {
    let images = ["og:image", "og:image:secure_url", "twitter:image"]
        .iter()
        .filter_map(|name| extract_meta(html, &[name]))
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>();
    OpenGraphMeta {
        title: extract_meta(html, &["og:title", "twitter:title"]).unwrap_or_default(),
        description: extract_meta(html, &["og:description", "twitter:description"]).unwrap_or_default(),
        site_name: extract_meta(html, &["og:site_name"]).unwrap_or_default(),
        kind: extract_meta(html, &["og:type"]).unwrap_or_default(),
        url: extract_meta(html, &["og:url"]).unwrap_or_default(),
        published: extract_meta(html, &["article:published_time"]).unwrap_or_default(),
        images,
    }
}

/// Collect all structured data present in one document. JSON-LD uses the
/// existing extractor; OpenGraph and HTML tables are additive.
pub fn extract_structured_data(html: &str) -> StructuredExtraction {
    StructuredExtraction {
        json_ld: extract_json_ld(html),
        open_graph: extract_open_graph(html),
        tables: extract_html_tables(html, 8),
    }
}

/// Render structured data as compact Markdown. `exclude` is the already
/// extracted body: fields repeated verbatim inside it are skipped so the
/// augmentation never doubles article text.
pub fn structured_markdown_excluding(data: &StructuredExtraction, exclude: &str, max_chars: usize) -> String {
    let max = if max_chars == 0 { STRUCTURED_MD_MAX_CHARS } else { max_chars.min(STRUCTURED_MD_MAX_CHARS) };
    let haystack = exclude.to_ascii_lowercase();
    let contains = |s: &str| !s.trim().is_empty() && !haystack.contains(&s.trim().to_ascii_lowercase());
    let mut sections: Vec<String> = Vec::new();

    if let Some(meta) = &data.json_ld {
        let md = json_ld_markdown(meta);
        if !md.trim().is_empty() && contains(md.trim()) {
            sections.push(md);
        }
    }
    let og = &data.open_graph;
    let mut og_lines: Vec<String> = Vec::new();
    if contains(&og.title) {
        og_lines.push(format!("**Title:** {}", og.title.trim()));
    }
    if contains(&og.description) {
        og_lines.push(format!("**Description:** {}", decode_entities(og.description.trim())));
    }
    if contains(&og.site_name) {
        og_lines.push(format!("**Publisher:** {}", og.site_name.trim()));
    }
    if !og.published.trim().is_empty() && !haystack.contains(&og.published.trim().to_ascii_lowercase()) {
        og_lines.push(format!("**Published:** {}", og.published.trim()));
    }
    if !og_lines.is_empty() {
        sections.push(format!("## OpenGraph metadata\n\n{}", og_lines.join("\n")));
    }
    let tables_md = tables_to_markdown(&data.tables);
    if !tables_md.is_empty() && contains(&tables_md) {
        sections.push(tables_md);
    }
    let joined = clean_markdown(&sections.join("\n\n"));
    let (out, _) = truncate_chars(&joined, max);
    out
}

/// Extract HTML tables as Markdown-friendly header/row records. Scripts and
/// style blocks are skipped, nested cells are flattened to text, and each
/// table is capped at 60 rows / 200 chars per cell to bound token cost.
pub fn extract_html_tables(html: &str, max_tables: usize) -> Vec<ExtractedTable> {
    if max_tables == 0 || html.is_empty() {
        return Vec::new();
    }
    let lower = html.to_ascii_lowercase();
    let mut tables = Vec::new();
    let mut pos = 0;
    while let Some((_start, end)) = find_open_tag(&lower, pos, "table") {
        pos = end + 1;
        let Some(inner) = inner_html_until_close(html, &lower, end + 1, "table") else { continue };
        let table = parse_table_inner(&inner);
        if !table.headers.is_empty() || !table.rows.is_empty() {
            tables.push(table);
        }
        if tables.len() >= max_tables {
            break;
        }
    }
    tables
}

fn parse_table_inner(inner: &str) -> ExtractedTable {
    let lower = inner.to_ascii_lowercase();
    let mut table = ExtractedTable::default();
    let mut pos = 0;
    while let Some((_tr_start, tr_end)) = find_open_tag(&lower, pos, "tr") {
        pos = tr_end + 1;
        let Some(row_html) = inner_html_until_close(inner, &lower, tr_end + 1, "tr") else { continue };
        let row_lower = row_html.to_ascii_lowercase();
        let mut cells: Vec<String> = Vec::new();
        let mut cell_pos = 0;
        while let Some(found) = next_table_cell(&row_lower, cell_pos) {
            let (tag, _start, end) = found;
            cell_pos = end + 1;
            let Some(cell_html) = inner_html_until_close(&row_html, row_lower.as_str(), end + 1, tag) else { continue };
            let text = collapse_table_cell(&cell_html);
            if !text.is_empty() {
                cells.push(text);
            }
        }
        if cells.is_empty() {
            continue;
        }
        if row_lower.contains("<th") && table.headers.is_empty() {
            table.headers = cells;
        } else {
            table.rows.push(cells);
        }
        if table.rows.len() >= 60 {
            break;
        }
    }
    table
}

/// Next `<th>` or `<td>` opening tag at or after `from`, in document order.
fn next_table_cell(lower: &str, from: usize) -> Option<(&'static str, usize, usize)> {
    let th = find_open_tag(lower, from, "th");
    let td = find_open_tag(lower, from, "td");
    match (th, td) {
        (Some(a), Some(b)) if a.0 <= b.0 => Some(("th", a.0, a.1)),
        (Some(_), Some(b)) => Some(("td", b.0, b.1)),
        (Some(a), None) => Some(("th", a.0, a.1)),
        (None, Some(b)) => Some(("td", b.0, b.1)),
        (None, None) => None,
    }
}

fn collapse_table_cell(cell: &str) -> String {
    let text = strip_tags(&decode_entities(&cell.replace("<br>", " ").replace("<br/>", " ")));
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.chars().take(200).collect::<String>().trim().to_string()
}

/// Pipe-table Markdown for extracted tables (max 6000 chars).
pub fn tables_to_markdown(tables: &[ExtractedTable]) -> String {
    let mut out = String::new();
    for (i, table) in tables.iter().enumerate() {
        let mut headers: Vec<String> = table.headers.clone();
        if headers.is_empty() {
            headers = (0..table.rows.first().map(Vec::len).unwrap_or(0))
                .map(|n| format!("Column {}", n + 1))
                .collect();
        }
        if headers.is_empty() {
            continue;
        }
        out.push_str(&format!("## Table {}\n\n", i + 1));
        out.push_str(&format!("| {} |\n", headers.join(" | ")));
        out.push_str(&format!("| {} |\n", vec!["---"; headers.len()].join(" | ")));
        for row in &table.rows {
            let mut cells = row.clone();
            cells.resize(headers.len(), String::new());
            out.push_str(&format!("| {} |\n", cells.iter().take(headers.len()).map(|c| c.replace('|', "\\|")).collect::<Vec<_>>().join(" | ")));
        }
        out.push('\n');
        if out.chars().count() >= STRUCTURED_MD_MAX_CHARS {
            break;
        }
    }
    let (truncated, _) = truncate_chars(&out, STRUCTURED_MD_MAX_CHARS);
    truncated
}

/// Structured metadata pulled from `<script type="application/ld+json">`
/// blocks: `articleBody`, `description`, `headline`, `author`, `datePublished`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JsonLdMeta {
    pub headline: String,
    pub description: String,
    pub article_body: String,
    pub author: String,
    pub date_published: String,
}

/// Extract the first non-empty JSON-LD metadata found in `html`.
///
/// Scans every `<script … type="application/ld+json" …>` block (any
/// attribute order / quote style, case-insensitive), parses it as JSON,
/// and flattens single objects, arrays and `@graph` wrappers into
/// candidates. For each candidate, fills `headline` (or `name`),
/// `description`, `articleBody`, `author` and `datePublished` — first
/// non-empty value wins per field. Malformed blocks are skipped.
/// Returns `None` when no usable field was found anywhere.
pub fn extract_json_ld(html: &str) -> Option<JsonLdMeta> {
    let lower = html.to_ascii_lowercase();
    let mut meta = JsonLdMeta::default();
    let mut pos = 0;
    while let Some((start, end)) = find_open_tag(&lower, pos, "script") {
        pos = end + 1;
        let tag = &lower[start..=end];
        if !tag.contains("application/ld+json") {
            continue;
        }
        let Some(close_rel) = lower[end..].find("</script") else { break };
        let close_start = end + close_rel;
        let body = &html[end + 1..close_start];
        pos = close_start;
        let Ok(value) = serde_json::from_str::<Value>(body.trim()) else { continue };
        let mut candidates: Vec<Value> = Vec::new();
        collect_json_ld_candidates(&value, &mut candidates);
        // Prefer an explicit `headline` over a `name` fallback across all
        // candidates, so a WebPage `name` never shadows an Article headline.
        if meta.headline.trim().is_empty() {
            for cand in &candidates {
                let h = json_ld_str(cand, "headline");
                if !h.trim().is_empty() {
                    meta.headline = h;
                    break;
                }
            }
        }
        for cand in &candidates {
            if meta.headline.trim().is_empty() {
                meta.headline = json_ld_str(cand, "name");
            }
            if meta.description.trim().is_empty() {
                meta.description = json_ld_str(cand, "description");
            }
            if meta.article_body.trim().is_empty() {
                meta.article_body = json_ld_str(cand, "articleBody");
            }
            if meta.author.trim().is_empty() {
                meta.author = json_ld_author(cand);
            }
            if meta.date_published.trim().is_empty() {
                meta.date_published = json_ld_str(cand, "datePublished");
            }
        }
    }
    let any = !meta.headline.trim().is_empty()
        || !meta.description.trim().is_empty()
        || !meta.article_body.trim().is_empty()
        || !meta.author.trim().is_empty()
        || !meta.date_published.trim().is_empty();
    if any { Some(meta) } else { None }
}

/// Flatten a JSON-LD value into candidate objects (handle bare objects,
/// arrays, and `@graph` wrappers).
fn collect_json_ld_candidates(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_json_ld_candidates(item, out);
            }
        }
        Value::Object(_) => {
            out.push(value.clone());
            if let Some(Value::Array(graph)) = value.get("@graph") {
                for item in graph {
                    if !out.contains(item) {
                        collect_json_ld_candidates(item, out);
                    }
                }
            }
        }
        _ => {}
    }
}

/// String field from a JSON-LD object; also accepts an array of strings
/// (joined with blank lines, e.g. multi-paragraph `articleBody`).
fn json_ld_str(obj: &Value, key: &str) -> String {
    match obj.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

/// `author` as a display string: plain string, `{name}`, or an array of
/// strings / named objects joined with `", "`.
fn json_ld_author(obj: &Value) -> String {
    match obj.get("author") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(_)) => json_ld_str(obj.get("author").unwrap(), "name"),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => s.clone(),
                Value::Object(_) => json_ld_str(item, "name"),
                _ => String::new(),
            })
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

/// Render JSON-LD metadata as Markdown: `articleBody` preferred,
/// `description` otherwise, with the headline as an `# ` heading.
/// HTML payloads are tag-stripped (block closers become newlines first so
/// paragraphs survive); entity decoding applies in both cases.
pub fn json_ld_markdown(meta: &JsonLdMeta) -> String {
    let body = if !meta.article_body.trim().is_empty() {
        meta.article_body.trim()
    } else {
        meta.description.trim()
    };
    if body.is_empty() {
        return String::new();
    }
    let cleaned = if body.contains('<') {
        let with_breaks = body
            .replace("</p>", "\n\n")
            .replace("</div>", "\n\n")
            .replace("</li>", "\n")
            .replace("<br", "\n")
            .replace("<br/", "\n");
        // strip_tags collapses whitespace per call, so process per line to
        // keep paragraph breaks.
        let mut lines: Vec<String> = Vec::new();
        for para in with_breaks.split('\n') {
            let t = strip_tags(&decode_entities(para));
            if !t.trim().is_empty() {
                lines.push(t);
            }
        }
        lines.join("\n\n")
    } else {
        decode_entities(body)
    };
    let mut md = String::new();
    let headline = decode_entities(meta.headline.trim());
    if !headline.trim().is_empty() && !cleaned.contains(headline.trim()) {
        md.push_str(&format!("# {}\n\n", headline.trim()));
    }
    md.push_str(cleaned.trim());
    clean_markdown(&md)
}

/// Extract one attribute value (`href="…"`, `content='…'`) from a tag slice.
/// `tag_orig` preserves case for the value; `tag_lower` locates the name.
fn extract_attr(tag_orig: &str, tag_lower: &str, attr: &str) -> Option<String> {
    // Find the attribute name as a whole token: the byte before it must be
    // whitespace, '/' (self-closing) or '<' (malformed), so `data-href`
    // can never be mistaken for `href`.
    let mut from = 0;
    let name_at = loop {
        let at = tag_lower[from..].find(attr)? + from;
        let before_ok = at == 0 || {
            let b = tag_lower.as_bytes()[at - 1];
            b.is_ascii_whitespace() || b == b'/' || b == b'<'
        };
        if before_ok {
            break at;
        }
        from = at + attr.len();
    };
    let after = &tag_orig[name_at + attr.len()..];
    let after_lower = &tag_lower[name_at + attr.len()..];
    let eq = after_lower.find('=')?;
    // The '=' must belong to this attribute (allow whitespace).
    if !after_lower[..eq].trim().is_empty() {
        return None;
    }
    let rest = after[eq + 1..].trim_start();
    if rest.is_empty() {
        return None;
    }
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let inner = &rest[quote.len_utf8()..];
        let end = inner.find(quote)?;
        Some(inner[..end].to_string())
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        Some(rest[..end].to_string())
    }
}

/// Collect up to 50 outgoing links from the document, resolving relative
/// hrefs against `base_url`. Only http/https targets are kept.
pub fn extract_links(html: &str, base_url: &str) -> Vec<ExtractedLink> {
    let lower = html.to_ascii_lowercase();
    let base = Url::parse(base_url).ok();
    let mut out: Vec<ExtractedLink> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut pos = 0;
    while let Some((start, end)) = find_open_tag(&lower, pos, "a") {
        let tag_orig = &html[start..=end];
        let tag_lower = &lower[start..=end];
        pos = end + 1;
        let Some(href) = extract_attr(tag_orig, tag_lower, "href") else {
            continue;
        };
        let href = href.trim();
        if href.is_empty() || href.starts_with('#') || href.to_ascii_lowercase().starts_with("javascript:") || href.to_ascii_lowercase().starts_with("mailto:") {
            continue;
        }
        let absolute = match (&base, Url::parse(href)) {
            (Some(_base), Ok(absolute)) => absolute.clone(),
            (Some(b), Err(_)) => match b.join(href) {
                Ok(joined) => joined,
                Err(_) => continue,
            },
            (None, Ok(absolute)) => absolute,
            (None, Err(_)) => continue,
        };
        if !matches!(absolute.scheme(), "http" | "https") {
            continue;
        }
        let abs = absolute.to_string();
        if seen.contains(&abs) {
            continue;
        }
        seen.push(abs.clone());
        // Link text: everything between the opening tag and `</a>`.
        let close = lower[end + 1..].find("</a>").map(|r| end + 1 + r);
        let text = match close {
            Some(c) => {
                let raw = &html[end + 1..c];
                let text = strip_tags(&decode_entities(raw));
                if text.is_empty() { abs.clone() } else { text }
            }
            None => abs.clone(),
        };
        out.push(ExtractedLink { text, href: abs });
        if out.len() >= 50 {
            break;
        }
    }
    out
}

/// Links parsed out of Markdown `[text](url)` pairs (used for cache hits,
/// where no HTML is stored).
fn links_from_markdown(md: &str, base_url: &str) -> Vec<ExtractedLink> {
    let base = Url::parse(base_url).ok();
    let mut out: Vec<ExtractedLink> = Vec::new();
    for line in md.lines() {
        let mut rest = line;
        while let Some(bracket) = rest.find(']') {
            let before = &rest[..bracket];
            let Some(open) = before.rfind('[') else { break };
            let text = before[open + 1..].to_string();
            let tail = &rest[bracket + 1..];
            if !tail.starts_with('(') {
                rest = tail;
                continue;
            }
            let Some(close) = tail.find(')') else { break };
            let inner = tail[1..close].trim();
            let href = inner.split_whitespace().next().unwrap_or(inner);
            let resolved = match (&base, Url::parse(href)) {
                (Some(_base), Ok(a)) => Some(a),
                (Some(b), Err(_)) => b.join(href).ok(),
                (None, Ok(a)) => Some(a),
                (None, Err(_)) => None,
            };
            if let Some(abs) = resolved {
                if matches!(abs.scheme(), "http" | "https") {
                    out.push(ExtractedLink {
                        text: if text.is_empty() { abs.to_string() } else { text },
                        href: abs.to_string(),
                    });
                }
            }
            rest = &tail[close + 1..];
            if out.len() >= 50 {
                return out;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// JSON API responses (api.github.com, JSON REST endpoints, ...)
// ---------------------------------------------------------------------------

/// True when a response should be treated as JSON: its `Content-Type`
/// contains `json`, or the body starts with `{` / `[`.
fn body_is_json(content_type: Option<&str>, body: &str) -> bool {
    if content_type
        .map(|ct| ct.to_ascii_lowercase().contains("json"))
        .unwrap_or(false)
    {
        return true;
    }
    matches!(body.trim_start().chars().next(), Some('{') | Some('['))
}

/// Format a JSON response as Markdown: a short summary of the top-level
/// array items / object fields, followed by the pretty-printed JSON while
/// budget remains. Total output is capped at `max_chars` (max 8,000).
///
/// Returns `None` when `body` is not valid JSON, so callers can fall back
/// to the HTML extractor.
pub fn json_to_markdown(body: &str, url: &str, max_chars: usize) -> Option<String> {
    let max_chars = max_chars.clamp(200, JSON_MD_MAX_CHARS);
    let value: Value = serde_json::from_str(body.trim()).ok()?;
    let source = host_of(url).unwrap_or_else(|| "API".to_string());
    let mut md = String::new();
    match &value {
        Value::Array(items) => {
            md.push_str(&format!("# {source} JSON response ({} items)\n\n", items.len()));
        }
        Value::Object(map) => {
            md.push_str(&format!("# {source} JSON response ({} fields)\n\n", map.len()));
        }
        _ => md.push_str(&format!("# {source} JSON response\n\n")),
    }
    if !url.trim().is_empty() {
        md.push_str(&format!("Source: {url}\n\n"));
    }
    match &value {
        Value::Array(items) => {
            // Summarize the first items: release lists and API collections
            // are the common case, and 20 items is plenty for one snapshot.
            for (i, item) in items.iter().take(20).enumerate() {
                let label = json_item_label(item).unwrap_or_else(|| format!("Item {}", i + 1));
                md.push_str(&format!("## {label}\n\n"));
                match item {
                    Value::Object(map) => json_fields_markdown(map, &mut md),
                    other => {
                        if let Some(line) = json_scalar_line(other) {
                            md.push_str(&line);
                            md.push('\n');
                        }
                    }
                }
                md.push('\n');
                if md.chars().count() + 400 >= max_chars {
                    break;
                }
            }
        }
        Value::Object(map) => {
            json_fields_markdown(map, &mut md);
            md.push('\n');
        }
        Value::String(s) => {
            md.push_str(s.trim());
            md.push('\n');
        }
        other => {
            md.push_str(&json_scalar_line(other).unwrap_or_else(|| other.to_string()));
            md.push('\n');
        }
    }

    // Exact raw JSON is worth keeping when the summary left room for it.
    let pretty = serde_json::to_string_pretty(&value).unwrap_or_else(|_| body.trim().to_string());
    let used = md.chars().count();
    let remaining = max_chars.saturating_sub(used + 20);
    if remaining >= 400 {
        let (cut, _) = truncate_chars(&pretty, remaining - 20);
        md.push_str("## Raw JSON\n\n```json\n");
        md.push_str(&cut);
        md.push_str("\n```\n");
    }
    let (out, _) = truncate_chars(&md, max_chars);
    Some(out)
}

/// Render one JSON object's fields as Markdown bullets. Short fields
/// (labels, dates, URLs) come first and long prose strings (release notes,
/// changelogs) become a paragraph capped at 1,200 chars, so a budget cut
/// never drops the identifying metadata.
fn json_fields_markdown(map: &serde_json::Map<String, Value>, out: &mut String) {
    for (key, value) in map {
        if json_skip_key(key) || json_is_long_text(value) {
            continue;
        }
        json_field_markdown(key, value, out);
    }
    for (key, value) in map {
        if json_skip_key(key) || !json_is_long_text(value) {
            continue;
        }
        json_field_markdown(key, value, out);
    }
}

/// Noisy GitHub/API plumbing that adds length but no reading value.
fn json_skip_key(key: &str) -> bool {
    matches!(
        key,
        "assets" | "_links" | "node_id" | "upload_url" | "tarball_url" | "zipball_url"
    )
}

/// A string field long enough to deserve a paragraph of its own.
fn json_is_long_text(value: &Value) -> bool {
    matches!(value, Value::String(s) if s.trim().chars().count() > 400)
}

/// Render one JSON field: bullets for scalars and small values, a paragraph
/// for long prose.
fn json_field_markdown(key: &str, value: &Value, out: &mut String) {
    match value {
        Value::Null => {}
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return;
            }
            if s.chars().count() > 400 {
                let (cut, truncated) = truncate_chars(s, 1200);
                out.push_str(&format!("\n**{key}**\n\n{cut}\n"));
                if truncated {
                    out.push_str("\n_(truncated)_\n");
                }
                out.push('\n');
            } else {
                out.push_str(&format!("- **{key}**: {s}\n"));
            }
        }
        Value::Number(_) | Value::Bool(_) => {
            out.push_str(&format!("- **{key}**: {value}\n"));
        }
        Value::Array(items) => {
            let scalars: Vec<String> = items.iter().filter_map(json_scalar_line).collect();
            if !items.is_empty() && scalars.len() == items.len() {
                let (joined, _) = truncate_chars(&scalars.join(", "), 300);
                out.push_str(&format!("- **{key}**: {joined}\n"));
            } else if !items.is_empty() {
                let raw = serde_json::to_string(value).unwrap_or_default();
                let (cut, _) = truncate_chars(&raw, 200);
                out.push_str(&format!("- **{key}**: `{cut}`\n"));
            }
        }
        Value::Object(_) => {
            let raw = serde_json::to_string(value).unwrap_or_default();
            let (cut, _) = truncate_chars(&raw, 200);
            out.push_str(&format!("- **{key}**: `{cut}`\n"));
        }
    }
}

/// One-line rendering of a JSON scalar (strings trimmed to 300 chars).
fn json_scalar_line(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(truncate_chars(t, 300).0)
            }
        }
        Value::Number(_) | Value::Bool(_) => Some(value.to_string()),
        Value::Null => None,
        _ => None,
    }
}

/// Readable heading for one item of a JSON array: the first useful label
/// field (`tag_name`, `name`, `title`, ...) capped at 120 chars.
fn json_item_label(item: &Value) -> Option<String> {
    const KEYS: &[&str] = &["tag_name", "name", "title", "full_name", "headline", "slug", "id"];
    let map = item.as_object()?;
    KEYS.iter().find_map(|key| {
        map.get(*key)
            .and_then(json_scalar_line)
            .map(|s| truncate_chars(&s, 120).0)
    })
}

// ---------------------------------------------------------------------------
// Fetch + extract (SSRF-checked, ETag revalidation, host routing)
// ---------------------------------------------------------------------------

/// `Accept` header for a fetch: HTML plus JSON (so API URLs work), with
/// GitHub's media type on `api.github.com`.
fn accept_header_for(host: &str) -> &'static str {
    const HTML_AND_JSON: &str = "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8";
    const GITHUB_JSON: &str = "application/vnd.github+json, application/json;q=0.9, */*;q=0.8";
    if host.eq_ignore_ascii_case("api.github.com") || host.ends_with(".api.github.com") {
        GITHUB_JSON
    } else {
        HTML_AND_JSON
    }
}

/// Fetch `url` and return its extracted Markdown page.
///
/// Behaviour:
/// - Serves fresh cache entries (1 h TTL) without network access.
/// - Revalidates stale entries with `If-None-Match` / `If-Modified-Since`;
///   a `304` returns the cached page untouched.
/// - Negotiates HTML *and* JSON (`Accept`), and formats JSON API bodies
///   (Content-Type contains `json`, or the body starts with `{` / `[`) as
///   Markdown via [`json_to_markdown`] instead of failing readability.
/// - Classifies the result with [`classify_page`]: real content (>= 2,500
///   extracted chars) is always `ok`, never a CAPTCHA gate.
/// - Resolves each hostname once, then pins those exact public addresses
///   with `reqwest::ClientBuilder::resolve_to_addrs` for the request. This
///   closes the DNS-rebinding TOCTOU: a second lookup inside the transport
///   cannot swap in a private address. Redirects use a fresh pin per hop.
/// - Streams the response body with a hard cap on *decoded* bytes (gzip /
///   brotli inflation cannot exceed it), paces requests per host, and
///   records `Retry-After` / exponential backoff on HTTP 429.
/// - Never caches `human` / `live` / `err` outcomes; instead records a
///   7-day host route so the next fetch short-circuits to the Live Browser.
///
/// Network and HTTP failures produce `Ok` pages with `status = "err"`;
/// only invalid URLs and SSRF rejections return `Err`.
pub async fn fetch_and_extract(
    _client: &reqwest::Client,
    cache: &WebCache,
    url: &str,
    focus: &str,
    max_chars: usize,
) -> Result<ExtractedPage, WebError> {
    let key = canonical_url_key(url);
    let focus = focus.trim();

    // Official public NCBI E-Utilities fast-path for PubMed article URLs
    // (pubmed.ncbi.nlm.nih.gov/<pmid>/ returns HTTP 203 cookies-required to
    // static HTTP clients, while NCBI's official E-Utilities efetch endpoint
    // serves the full structured citation + abstract cleanly).
    if let Ok(parsed_pm) = Url::parse(url) {
        if parsed_pm.host_str().map(|h| h.eq_ignore_ascii_case("pubmed.ncbi.nlm.nih.gov")).unwrap_or(false) {
            let seg = parsed_pm.path().trim_matches('/');
            if !seg.is_empty() && seg.len() <= 12 && seg.bytes().all(|b| b.is_ascii_digit()) {
                let eutils_url = format!(
                    "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/efetch.fcgi?db=pubmed&id={seg}&retmode=text&rettype=abstract"
                );
                // The fast path is still a network fetch: pin its DNS too.
                let fast_result = async {
                    let addrs = resolve_public_addrs("eutils.ncbi.nlm.nih.gov", 443).await?;
                    let pinned = build_pinned_client("eutils.ncbi.nlm.nih.gov", &addrs)?;
                    wait_for_host("eutils.ncbi.nlm.nih.gov").await;
                    let resp = pinned
                        .get(&eutils_url)
                        .timeout(Duration::from_secs(12))
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    if resp.status().as_u16() == 429 {
                        let delay = note_host_rate_limit(
                            "eutils.ncbi.nlm.nih.gov",
                            retry_after_from_headers(resp.headers()),
                        );
                        return Err(format!("NCBI E-Utilities rate limited; backed off {delay:?}"));
                    }
                    if !resp.status().is_success() {
                        return Err(format!("NCBI E-Utilities HTTP {}", resp.status()));
                    }
                    read_body_capped(resp).await.map(|(text, _)| text)
                }
                .await;
                if let Ok(text) = fast_result {
                    {
                            let clean = clean_markdown(&text);
                            if clean.len() >= 120 {
                                let title = clean
                                    .lines()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or("PubMed Abstract")
                                    .trim()
                                    .to_string();
                                let chunks = chunk_markdown_by_headings(&clean, DEFAULT_TARGET_CHARS);
                                let page = crate::web::cache::CachedPage {
                                    url_key: key.clone(),
                                    url: url.to_string(),
                                    title: title.clone(),
                                    byline: String::new(),
                                    published: String::new(),
                                    md: clean.clone(),
                                    status: "ok".to_string(),
                                    etag: None,
                                    last_modified: None,
                                    fetched_at: 0,
                                };
                                let _ = cache.put_cached_page_and_chunks(&page, &chunks);
                                let passages = passages_for(cache, &key, &clean, focus, max_chars);
                                let (markdown, truncated) = truncate_chars(&clean, max_chars);
                                return Ok(ExtractedPage {
                                    url: url.to_string(),
                                    title,
                                    byline: String::new(),
                                    published: String::new(),
                                    status: "ok".to_string(),
                                    markdown,
                                    passages,
                                    truncated,
                                    links: Vec::new(),
                                    cached: false,
                                });
                            }
                    }
                }
            }
        }
    }

    // Fresh cache hit: no network at all.
    if let Some(cached) = cache.get_cached_page(&key, crate::web::cache::DEFAULT_PAGE_TTL_SECS)? {
        let passages = passages_for(cache, &key, &cached.md, focus, max_chars);
        let (markdown, truncated) = truncate_chars(&cached.md, max_chars);
        return Ok(ExtractedPage {
            url: cached.url.clone(),
            title: cached.title.clone(),
            byline: cached.byline.clone(),
            published: cached.published.clone(),
            status: cached.status.clone(),
            markdown,
            passages,
            truncated,
            links: links_from_markdown(&cached.md, &cached.url),
            cached: true,
        });
    }

    // SSRF gate before anything touches the network.
    let parsed = check_url_ssrf_sync(url).map_err(|e| WebError::Message(e))?;
    let host = parsed
        .host_str()
        .map(|h| h.to_ascii_lowercase())
        .unwrap_or_default();

    // Remembered routing: a host that previously needed the live browser
    // (JS SPA) or the user (human gate) short-circuits here.
    if let Some(route) = cache.get_host_route(&host)? {
        if route.mode == "live" || route.mode == "human" {
            return Ok(ExtractedPage {
                url: url.to_string(),
                title: format!("{host} needs the live browser"),
                byline: String::new(),
                published: String::new(),
                status: route.mode,
                markdown: String::new(),
                passages: Vec::new(),
                truncated: false,
                links: Vec::new(),
                cached: false,
            });
        }
    }

    // Stale entry (if any) supplies revalidation headers.
    let stale = cache.get_cached_page_any(&key).unwrap_or(None);

    let mut current = parsed;
    let mut response_body: Option<String> = None;
    let mut response_content_type: Option<String> = None;
    let mut response_etag: Option<String> = None;
    let mut response_modified: Option<String> = None;
    let mut final_url = url.to_string();
    let mut http_error: Option<String> = None;
    let mut body_truncated = false;
    let mut pinned_client: Option<reqwest::Client> = None;
    let mut pinned_host = String::new();

    for _hop in 0..6 {
        // Validate every hop, including redirects. Hostnames are resolved
        // once and the resulting addresses are pinned into a no-redirect
        // client, so the transport never performs a second (rebinding-prone)
        // lookup.
        let host = current
            .host_str()
            .map(|h| h.to_ascii_lowercase())
            .unwrap_or_default();
        let port = current.port_or_known_default().unwrap_or(80);
        if pinned_client.is_none() || pinned_host != host {
            let hop_client = if let Ok(ip) = host.parse::<IpAddr>() {
                if !is_public_ip(ip) {
                    return Err(WebError::Message(format!("refusing non-public IP literal: {host}")));
                }
                build_literal_client().map_err(WebError::Message)?
            } else {
                let addrs = resolve_public_addrs(&host, port)
                    .await
                    .map_err(WebError::Message)?;
                build_pinned_client(&host, &addrs).map_err(WebError::Message)?
            };
            pinned_client = Some(hop_client);
            pinned_host = host.clone();
        }
        wait_for_host(&host).await;
        let hop_client = pinned_client.as_ref().expect("pinned client");
        let mut request = hop_client
            .get(current.clone())
            .header("Accept", accept_header_for(&host))
            .header("User-Agent", "Kotoba-Research/1.0");
        if let Some(stale) = &stale {
            if let Some(etag) = &stale.etag {
                request = request.header("If-None-Match", etag);
            }
            if let Some(lm) = &stale.last_modified {
                request = request.header("If-Modified-Since", lm);
            }
        }
        let response = tokio::time::timeout(Duration::from_secs(15), request.send())
            .await
            .map_err(|_| WebError::Message(format!("request timed out for '{url}'")))?
            .map_err(|e| WebError::Message(format!("request failed for '{url}': {e}")))?;
        let status = response.status();
        if status.as_u16() == 429 {
            let retry_after = retry_after_from_headers(response.headers());
            let waited = note_host_rate_limit(&host, retry_after);
            return Ok(ExtractedPage {
                url: url.to_string(),
                title: String::new(),
                byline: String::new(),
                published: String::new(),
                status: "err".to_string(),
                markdown: format!("source returned HTTP 429 for '{url}'; backing off {waited:?}"),
                passages: Vec::new(),
                truncated: false,
                links: Vec::new(),
                cached: false,
            });
        }
        // The effective URL may differ when the caller's client follows
        // redirects itself; validate it too.
        let effective = response.url().clone();
        check_url_ssrf_sync(effective.as_str()).map_err(|e| WebError::Message(e))?;
        if status.is_redirection() && status.as_u16() != 304 {
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            match location {
                Some(loc) => {
                    current = current.join(&loc).map_err(|e| WebError::Message(format!("invalid redirect destination: {e}")))?;
                    check_url_ssrf_sync(current.as_str()).map_err(|e| WebError::Message(e))?;
                    continue;
                }
                None => {
                    http_error = Some(format!("redirect without destination for '{url}'"));
                    break;
                }
            }
        }
        if status.as_u16() == 304 {
            // Not modified: the stale entry is still authoritative.
            if let Some(stale) = &stale {
                let passages = passages_for(cache, &key, &stale.md, focus, max_chars);
                let (markdown, truncated) = truncate_chars(&stale.md, max_chars);
                return Ok(ExtractedPage {
                    url: stale.url.clone(),
                    title: stale.title.clone(),
                    byline: stale.byline.clone(),
                    published: stale.published.clone(),
                    status: stale.status.clone(),
                    markdown,
                    passages,
                    truncated,
                    links: links_from_markdown(&stale.md, &stale.url),
                    cached: true,
                });
            }
            http_error = Some(format!("unexpected 304 for '{url}' without a cache entry"));
            break;
        }
        if !status.is_success() {
            http_error = Some(format!("source returned HTTP {status} for '{url}'"));
            break;
        }
        response_etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        response_content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        response_modified = response
            .headers()
            .get("last-modified")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let (body, capped) = read_body_capped(response)
            .await
            .map_err(|e| WebError::Message(format!("failed to read body of '{url}': {e}")))?;
        body_truncated = capped;
        response_body = Some(body);
        final_url = effective.to_string();
        break;
    }

    if let Some(err) = http_error {
        return Ok(ExtractedPage {
            url: url.to_string(),
            title: String::new(),
            byline: String::new(),
            published: String::new(),
            status: "err".to_string(),
            markdown: err,
            passages: Vec::new(),
            truncated: false,
            links: Vec::new(),
            cached: false,
        });
    }

    let html = match response_body {
        Some(body) => body,
        None => {
            return Ok(ExtractedPage {
                url: url.to_string(),
                title: String::new(),
                byline: String::new(),
                published: String::new(),
                status: "err".to_string(),
                markdown: format!("source returned no body for '{url}'"),
                passages: Vec::new(),
                truncated: false,
                links: Vec::new(),
                cached: false,
            });
        }
    };

    // JSON API responses (api.github.com/repos/.../releases, REST endpoints)
    // are data, not HTML: summarize them into Markdown instead of running
    // readability over braces. This also skips gate/SPA heuristics, which
    // do not apply to an API payload.
    if body_is_json(response_content_type.as_deref(), &html) {
        if let Some(md) = json_to_markdown(&html, &final_url, JSON_MD_MAX_CHARS) {
            let title = format!(
                "JSON response from {}",
                host_of(&final_url).unwrap_or_else(|| final_url.clone())
            );
            let chunks = chunk_markdown_by_headings(&md, DEFAULT_TARGET_CHARS);
            let page = crate::web::cache::CachedPage {
                url_key: key.clone(),
                url: final_url.clone(),
                title: title.clone(),
                byline: String::new(),
                published: String::new(),
                md: md.clone(),
                status: "ok".to_string(),
                etag: response_etag.clone(),
                last_modified: response_modified.clone(),
                fetched_at: 0,
            };
            let _ = cache.put_cached_page_and_chunks(&page, &chunks);
            let passages = passages_for(cache, &key, &md, focus, max_chars);
            let (markdown, truncated) = truncate_chars(&md, max_chars);
            return Ok(ExtractedPage {
                url: final_url,
                title,
                byline: String::new(),
                published: String::new(),
                status: "ok".to_string(),
                markdown,
                passages,
                truncated: truncated || body_truncated,
                links: Vec::new(),
                cached: false,
            });
        }
    }

    let extracted = extract_markdown(&html, &final_url);

    // Human gate takes precedence: even a JS-shell-looking challenge page
    // routes to the user, not to an automated live fix. Real extracted
    // content always wins over these heuristics (see [`classify_page`]).
    match classify_page(&html, &extracted) {
        "human" => {
            let _ = cache.set_host_route(&host_of(&final_url).unwrap_or_else(|| host.clone()), "human");
            return Ok(ExtractedPage {
                url: final_url.clone(),
                title: extracted.title.clone(),
                byline: extracted.byline.clone(),
                published: extracted.published.clone(),
                status: "human".to_string(),
                markdown: extracted.markdown.clone(),
                passages: Vec::new(),
                truncated: false,
                links: extracted.links.clone(),
                cached: false,
            });
        }
        "live" => {
            let _ = cache.set_host_route(&host_of(&final_url).unwrap_or_else(|| host.clone()), "live");
            return Ok(ExtractedPage {
                url: final_url.clone(),
                title: extracted.title.clone(),
                byline: extracted.byline.clone(),
                published: extracted.published.clone(),
                status: "live".to_string(),
                markdown: extracted.markdown.clone(),
                passages: Vec::new(),
                truncated: false,
                links: extracted.links.clone(),
                cached: false,
            });
        }
        _ => {}
    }

    // Success: cache the full Markdown + chunks, then answer from them.
    let chunks = chunk_markdown_by_headings(&extracted.markdown, DEFAULT_TARGET_CHARS);
    let page = crate::web::cache::CachedPage {
        url_key: key.clone(),
        url: final_url.clone(),
        title: extracted.title.clone(),
        byline: extracted.byline.clone(),
        published: extracted.published.clone(),
        md: extracted.markdown.clone(),
        status: "ok".to_string(),
        etag: response_etag.clone(),
        last_modified: response_modified.clone(),
        fetched_at: 0,
    };
    let _ = cache.put_cached_page_and_chunks(&page, &chunks);
    let passages = passages_for(cache, &key, &extracted.markdown, focus, max_chars);
    let (markdown, truncated) = truncate_chars(&extracted.markdown, max_chars);
    Ok(ExtractedPage {
        url: final_url,
        title: extracted.title,
        byline: extracted.byline,
        published: extracted.published,
        status: "ok".to_string(),
        markdown,
        passages,
        truncated: truncated || body_truncated,
        links: extracted.links,
        cached: false,
    })
}

/// Passages for a page: BM25-ranked chunks when `focus` is non-empty,
/// otherwise the first chunks in document order. Always at most
/// [`PASSAGE_TOP_K`] entries, with total body characters hard-capped at
/// `min(max_chars, MAX_PASSAGE_CHARS)` (`max_chars == 0` means
/// `MAX_PASSAGE_CHARS`) so one huge PDF/page can never flood the model
/// context with raw text.
fn passages_for(cache: &WebCache, url_key: &str, md: &str, focus: &str, max_chars: usize) -> Vec<ExtractedPassage> {
    let cap = passage_cap(max_chars);
    if !focus.trim().is_empty() {
        if let Ok(hits) = cache.query_passages_bm25(url_key, focus, PASSAGE_TOP_K) {
            if !hits.is_empty() {
                return cap_passages(
                    hits.into_iter()
                        .map(|h| ExtractedPassage { heading: h.heading, body: h.body })
                        .collect(),
                    cap,
                );
            }
        }
    }
    cap_passages(
        chunk_markdown_by_headings(md, DEFAULT_TARGET_CHARS)
            .into_iter()
            .take(PASSAGE_TOP_K)
            .map(|(heading, body)| ExtractedPassage { heading, body })
            .collect(),
        cap,
    )
}

/// Effective passage cap: `max_chars` wins when 1–=8000, otherwise the
/// 8,000-char hard ceiling applies (covers `max_chars == 0` = "no limit"
/// for `markdown` and oversized callers alike).
pub fn passage_cap(max_chars: usize) -> usize {
    if (1..=MAX_PASSAGE_CHARS).contains(&max_chars) {
        max_chars
    } else {
        MAX_PASSAGE_CHARS
    }
}

/// Hard-cap total passage body characters at `cap` (on char boundaries).
/// Passages are kept in order; each body is truncated to the remaining
/// budget, empty bodies are dropped. `cap == 0` falls back to
/// [`MAX_PASSAGE_CHARS`]. This is the choke point that keeps PDF/huge-page
/// extraction from returning hundreds of kilobytes as passages.
pub fn cap_passages(passages: Vec<ExtractedPassage>, cap: usize) -> Vec<ExtractedPassage> {
    let cap = passage_cap(cap);
    let mut out: Vec<ExtractedPassage> = Vec::new();
    let mut remaining: usize = cap;
    for p in passages {
        if remaining == 0 {
            break;
        }
        let len = p.body.chars().count();
        if len <= remaining {
            remaining -= len;
            out.push(p);
        } else {
            let cut: String = p.body.chars().take(remaining).collect();
            if !cut.is_empty() {
                out.push(ExtractedPassage { heading: p.heading, body: cut });
            }
            remaining = 0;
        }
    }
    out
}

/// Truncate to `max_chars` characters (on a char boundary). `max_chars == 0`
/// means "no limit". The bool reports whether truncation happened.
fn truncate_chars(s: &str, max_chars: usize) -> (String, bool) {
    if max_chars == 0 {
        return (s.to_string(), false);
    }
    if s.chars().count() <= max_chars {
        return (s.to_string(), false);
    }
    let cut: String = s.chars().take(max_chars).collect();
    (cut, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::cache::{canonical_url_key, WebCache};

    #[test]
    fn decode_entities_handles_named_entities() {
        assert_eq!(decode_entities("a&nbsp;b"), "a b");
        assert_eq!(decode_entities("a&mdash;b"), "a\u{2014}b");
        assert_eq!(decode_entities("a&ndash;b"), "a\u{2013}b");
        assert_eq!(decode_entities("&rsquo;hi&rsquo;"), "\u{2019}hi\u{2019}");
        assert_eq!(decode_entities("&lsquo;hi&lsquo;"), "\u{2018}hi\u{2018}");
        assert_eq!(decode_entities("&ldquo;hi&rdquo;"), "\u{201C}hi\u{201D}");
        // Existing entities still decode; unknown stays literal.
        assert_eq!(decode_entities("Fish &amp; Chips"), "Fish & Chips");
        assert_eq!(decode_entities("&nosuchentity;"), "&nosuchentity;");
    }

    #[test]
    fn json_ld_fallback_yields_text_for_thin_body() {
        let body = "Structured data carries the full article here. ".repeat(20);
        let html = format!(
            "<html><head><title>JS Shell</title><script type=\"application/ld+json\">{{\"@context\":\"https://schema.org\",\"@type\":\"NewsArticle\",\"headline\":\"Big Story\",\"author\":{{\"@type\":\"Person\",\"name\":\"Jane Doe\"}},\"datePublished\":\"2024-03-01T08:00:00Z\",\"description\":\"Short desc.\",\"articleBody\":\"{body}\",\"articleBody2\":\"\"}}</script></head><body><div id=\"root\"></div><script>window.__NEXT_DATA__ = {{}}</script></body></html>",
            body = body.replace('"', "\\\"")
        );
        // Direct extraction.
        let meta = extract_json_ld(&html).expect("json-ld meta");
        assert_eq!(meta.headline, "Big Story");
        assert_eq!(meta.author, "Jane Doe");
        assert_eq!(meta.date_published, "2024-03-01T08:00:00Z");
        assert!(meta.article_body.contains("Structured data carries"), "body: {}", meta.article_body);
        // extract_markdown falls back to JSON-LD when the DOM body is thin.
        let extracted = extract_markdown(&html, "https://example.com/story");
        assert!(
            extracted.markdown.contains("Structured data carries"),
            "markdown: {}",
            extracted.markdown
        );
        assert_eq!(extracted.byline, "Jane Doe");
        assert_eq!(extracted.published, "2024-03-01T08:00:00Z");
    }

    #[test]
    fn json_ld_handles_arrays_graph_and_author_objects() {
        let html = "<html><head><script type='application/ld+json'>{\"@graph\":[{\"@type\":\"WebPage\",\"name\":\"Graph Title\"},{\"@type\":\"Article\",\"headline\":\"Graph Headline\",\"description\":\"Graph description text\",\"author\":[{\"name\":\"A One\"},{\"name\":\"B Two\"}],\"datePublished\":\"2024-01-02\"}]}</script></head><body></body></html>";
        let meta = extract_json_ld(html).expect("graph meta");
        assert_eq!(meta.headline, "Graph Headline");
        assert_eq!(meta.author, "A One, B Two");
        assert_eq!(meta.description, "Graph description text");
        // No JSON-LD at all -> None.
        assert!(extract_json_ld("<html><body>no ld here</body></html>").is_none());
        // Malformed JSON-LD -> None, never panics.
        assert!(extract_json_ld("<script type=\"application/ld+json\">{not json</script>").is_none());
    }

    #[test]
    fn strip_preserves_pre_code_and_table() {
        let html = "<html><body><nav>menu</nav><div class=\"ad-banner\"><p>Buy stuff</p><pre><code>fn main() { println!(\"hi\"); }</code></pre></div><div class=\"advert\"><table><tr><td>Cell A</td><td>Cell B</td></tr></table></div><p>Real content here.</p></body></html>";
        let cleaned = strip_ad_and_chrome(html);
        assert!(cleaned.contains("fn main()"), "pre/code preserved: {cleaned}");
        assert!(cleaned.contains("Cell A") && cleaned.contains("Cell B"), "table preserved: {cleaned}");
        assert!(!cleaned.contains("Buy stuff"), "ad copy removed: {cleaned}");
        assert!(!cleaned.contains("menu"), "nav removed: {cleaned}");
        assert!(cleaned.contains("Real content here."));
    }

    #[test]
    fn body_cap_is_four_megabytes() {
        assert_eq!(MAX_BODY_BYTES, 4_000_000);
    }

    #[test]
    fn pubmed_abstract_extracted_from_abstract_content() {
        // Realistic PubMed HTML: Readability yields only the title stub,
        // the full abstract lives in abstract-content / eng-abstract.
        let background = "Background: semaglutide reduces cardiovascular events in SELECT. ";
        let methods = "Methods: participants with overweight or obesity were randomized to semaglutide or placebo. ";
        let results = "Results: major adverse cardiovascular events were lower with semaglutide. ".repeat(8);
        let conclusion = "Conclusion: semaglutide improved cardiovascular outcomes.";
        let html = format!(
            "<html><head><title>Semaglutide and Cardiovascular Outcomes - PubMed</title><meta name=\"description\" content=\"{background}{methods}{results}{conclusion}\"/></head><body><h1 class=heading-title>Semaglutide and Cardiovascular Outcomes</h1><nav>Home PubMed</nav><div class=abstract-content selected id=eng-abstract><p>{background}{methods}</p><p>{results}</p><p>{conclusion}</p></div><footer>footer</footer></body></html>"
        );
        let abstract_text = extract_academic_abstract(&html).expect("abstract block");
        assert!(abstract_text.contains("Background:"), "abstract: {abstract_text}");
        assert!(abstract_text.contains("Conclusion:"), "abstract: {abstract_text}");
        assert!(abstract_text.chars().count() > 600, "abstract is full-length: {}", abstract_text.chars().count());
        let extracted = extract_markdown(&html, "https://pubmed.ncbi.nlm.nih.gov/37952131/");
        assert!(
            extracted.markdown.contains("Background:"),
            "markdown keeps abstract: {}",
            extracted.markdown
        );
        assert!(
            extracted.markdown.contains("Conclusion:"),
            "markdown keeps abstract: {}",
            extracted.markdown
        );
        assert!(
            extracted.markdown.chars().count() > 600,
            "markdown exceeds title stub: {}",
            extracted.markdown.chars().count()
        );
    }

    #[test]
    fn pubmed_meta_description_fallback_for_thin_body() {
        let desc = "meta description carries the abstract excerpt for thin pages here. ".repeat(12);
        let html = format!(
            "<html><head><title>Thin</title><meta name=\"description\" content=\"{desc}\"/></head><body><p>Hi.</p></body></html>"
        );
        let extracted = extract_markdown(&html, "https://pubmed.ncbi.nlm.nih.gov/37952131/");
        assert!(
            extracted.markdown.contains("meta description carries"),
            "meta fallback used: {}",
            extracted.markdown
        );
    }

    #[test]
    fn passages_total_never_exceeds_cap() {
        assert_eq!(MAX_PASSAGE_CHARS, 8000);
        assert_eq!(passage_cap(0), 8000);
        assert_eq!(passage_cap(4000), 4000);
        assert_eq!(passage_cap(192_139), 8000);
        // Simulate the IRS-PDF blowup: three 64 KB passages must collapse
        // to at most the 8,000-char ceiling (or max_chars when smaller).
        let huge = ExtractedPassage { heading: "IRS".to_string(), body: "x".repeat(64_000) };
        let capped = cap_passages(vec![huge.clone(), huge.clone(), huge.clone()], 0);
        let total: usize = capped.iter().map(|p| p.body.chars().count()).sum();
        assert!(total <= 8000, "total {total} exceeds cap");
        assert!(!capped.is_empty(), "first passage survives");
        let capped_small = cap_passages(vec![huge.clone(), huge.clone()], 4000);
        let total_small: usize = capped_small.iter().map(|p| p.body.chars().count()).sum();
        assert!(total_small <= 4000, "total {total_small} exceeds max_chars");
        // Multi-passage packing: small passages keep their split.
        let small = (0..5)
            .map(|i| ExtractedPassage { heading: format!("H{i}"), body: "word ".repeat(400) }) // ~2000 chars each
            .collect::<Vec<_>>();
        let capped_pack = cap_passages(small, 8000);
        let total_pack: usize = capped_pack.iter().map(|p| p.body.chars().count()).sum();
        assert!(total_pack <= 8000, "packed total {total_pack}");
        assert!(total_pack > 6000, "packing is greedy: {total_pack}");
        // passages_for itself caps: huge markdown never yields >cap.
        let md = "IRS Notice 2025-67. ".repeat(20_000); // ~400 KB
        let cache = WebCache::open_in_memory().expect("memory cache");
        let key = canonical_url_key("https://www.irs.gov/pub/irs-drop/n-25-67.pdf");
        let out = passages_for(&cache, &key, &md, "", 4000);
        let out_total: usize = out.iter().map(|p| p.body.chars().count()).sum();
        assert!(out_total <= 4000, "passages_for total {out_total}");
        let out_default = passages_for(&cache, &key, &md, "", 0);
        let out_default_total: usize = out_default.iter().map(|p| p.body.chars().count()).sum();
        assert!(out_default_total <= 8000, "passages_for default total {out_default_total}");
    }

    #[test]
    fn long_paper_mentioning_captcha_is_not_a_human_gate() {
        // Live-eval regression: arxiv.org/html/2501.12948v2 returned
        // status=human with 278 KB of extracted Markdown because its page
        // templates/scripts mention a CAPTCHA. Real content must win.
        let body = "We introduce DeepSeek-R1 and study reinforcement learning for reasoning. ".repeat(70);
        let html = format!(
            "<html><head><title>DeepSeek-R1: Incentivizing Reasoning</title></head><body><article><h1>DeepSeek-R1</h1><p>{body}</p><p>Appendix: usability notes mention captcha wording such as \"verify you are human\" inside the recruitment form.</p></article><script>window.turnstile='captcha'; /* verify you are human */</script></body></html>"
        );
        let extracted = extract_markdown(&html, "https://arxiv.org/html/2501.12948v2");
        assert!(
            extracted.markdown.chars().count() >= 2500,
            "paper extraction must exceed the real-content bar: {}",
            extracted.markdown.chars().count()
        );
        // The legacy raw-HTML check cannot know page size and may still see
        // the phrase; the fetch path uses the content-aware classifier.
        assert!(!detect_human_verification_with_text(&html, &extracted.markdown));
        assert_eq!(classify_page(&html, &extracted), "ok");
        let cache = WebCache::open_in_memory().expect("memory cache");
        let key = canonical_url_key("https://arxiv.org/html/2501.12948v2");
        let passages = passages_for(&cache, &key, &extracted.markdown, "reasoning", 5000);
        assert!(!passages.is_empty(), "status=ok must carry passages");
        assert!(
            passages.iter().any(|p| p.body.contains("DeepSeek-R1") || p.body.contains("reasoning")),
            "passages carry the paper body: {passages:?}"
        );
        // Sanity: a genuinely short gate page is still classified as human.
        let gate = extract_markdown(
            "<html><head><title>Attention Required</title></head><body><p>Please verify you are human. reCAPTCHA checks your browser.</p></body></html>",
            "https://example.com/gate",
        );
        assert_eq!(classify_page("<p>verify you are human captcha</p>", &gate), "human");
    }

    #[test]
    fn json_api_response_extracts_markdown_and_passages() {
        // NB: no `"#` sequence may appear inside this raw string (that is
        // the raw-string terminator), so the release bodies avoid markdown
        // headings.
        let body = r#"[
            {"tag_name":"tauri-v2.1.0","name":"Tauri 2.1.0","published_at":"2024-11-11T00:00:00Z","html_url":"https://github.com/tauri-apps/tauri/releases/tag/tauri-v2.1.0","prerelease":false,"body":"Changes:\n- Fixed the updater signature check\n- Improved IPC performance on Windows"},
            {"tag_name":"tauri-v2.0.6","name":"Tauri 2.0.6","published_at":"2024-10-30T00:00:00Z","html_url":"https://github.com/tauri-apps/tauri/releases/tag/tauri-v2.0.6","prerelease":false,"body":"- Patched the tray icon regression"}
        ]"#;
        assert!(body_is_json(Some("application/json; charset=utf-8"), body));
        assert!(body_is_json(None, body));
        assert!(body_is_json(None, "  [1,2,3]"));
        assert!(body_is_json(None, "{\"ok\":true}"));
        assert!(!body_is_json(None, "<html><body>hi</body></html>"));
        assert!(!body_is_json(Some("text/html"), "<html></html>"));

        let md = json_to_markdown(
            body,
            "https://api.github.com/repos/tauri-apps/tauri/releases?per_page=5",
            JSON_MD_MAX_CHARS,
        )
        .expect("JSON body formats to Markdown");
        assert!(md.chars().count() <= JSON_MD_MAX_CHARS, "cap respected: {}", md.chars().count());
        assert!(md.contains("## tauri-v2.1.0"), "item heading: {md}");
        assert!(md.contains("## tauri-v2.0.6"), "item heading: {md}");
        assert!(md.contains("Fixed the updater signature check"), "release notes kept: {md}");
        assert!(md.contains("https://github.com/tauri-apps/tauri/releases/tag/tauri-v2.1.0"));

        // The fetch path returns this as status=ok with passages.
        let extracted = ExtractedMarkdown {
            title: "JSON response from api.github.com".to_string(),
            byline: String::new(),
            published: String::new(),
            markdown: md.clone(),
            links: Vec::new(),
        };
        assert_eq!(classify_page(body, &extracted), "ok");
        let cache = WebCache::open_in_memory().expect("memory cache");
        let key = canonical_url_key("https://api.github.com/repos/tauri-apps/tauri/releases?per_page=5");
        let passages = passages_for(&cache, &key, &md, "updater", 5000);
        assert!(!passages.is_empty(), "JSON extraction yields passages");

        // Non-JSON bodies are not silently swallowed by the JSON path.
        assert!(json_to_markdown("<html>nope</html>", "https://example.com", 8000).is_none());
        // Tiny objects still round-trip as valid Markdown.
        let tiny = json_to_markdown("{\"message\":\"Not Found\"}", "https://api.example.com/x", 8000)
            .expect("tiny object");
        assert!(tiny.contains("message") && tiny.contains("Not Found"), "tiny: {tiny}");
    }

    #[test]
    fn accept_header_negotiates_html_and_json() {
        assert!(accept_header_for("example.com").contains("text/html"));
        assert!(accept_header_for("example.com").contains("application/json;q=0.9"));
        assert_eq!(accept_header_for("api.github.com"), accept_header_for("API.GitHub.com"));
        assert!(accept_header_for("api.github.com").starts_with("application/vnd.github+json"));
        assert!(accept_header_for("gist.api.github.com").starts_with("application/vnd.github+json"));
    }

    #[tokio::test]
    async fn streaming_body_cap_counts_decoded_bytes() {
        // Simulates a gzip-expanded stream: three chunks, cap of 10 bytes.
        let chunks: Vec<Result<Vec<u8>, String>> = vec![
            Ok(b"12345".to_vec()),
            Ok(b"67890ABCDE".to_vec()),
            Ok(b"MORE".to_vec()),
        ];
        let (bytes, truncated) = collect_capped_bytes(futures_util::stream::iter(chunks), 10)
            .await
            .expect("collect");
        assert!(truncated);
        assert_eq!(bytes, b"1234567890");
        assert_eq!(decode_capped_bytes(&bytes), "1234567890");

        let exact: Vec<Result<Vec<u8>, String>> = vec![Ok(b"1234567890".to_vec())];
        let (bytes, truncated) = collect_capped_bytes(futures_util::stream::iter(exact), 10)
            .await
            .expect("collect exact");
        assert!(!truncated);
        assert_eq!(bytes.len(), 10);

        let failing: Vec<Result<Vec<u8>, String>> = vec![Err("broken stream".to_string())];
        assert!(collect_capped_bytes(futures_util::stream::iter(failing), 100).await.is_err());
    }

    #[test]
    fn per_host_pacing_and_429_backoff_are_isolated_by_host() {
        let now = Instant::now();
        assert_eq!(reserve_host_slot("pace-a.example", now, Duration::from_millis(50)), Duration::ZERO);
        let second = reserve_host_slot("PACE-A.example", now, Duration::from_millis(50));
        assert!(second >= Duration::from_millis(49), "second slot delayed: {second:?}");
        assert_eq!(reserve_host_slot("pace-b.example", now, Duration::from_millis(50)), Duration::ZERO);

        let delay = note_host_rate_limit("rate-a.example", Duration::from_millis(120));
        assert_eq!(delay, Duration::from_millis(120));
        assert!(host_gate_delay("RATE-A.example") > Duration::from_millis(50));
        assert_eq!(host_gate_delay("rate-b.example"), Duration::ZERO);
        // Exponential backoff when Retry-After is absent.
        let exponential = note_host_rate_limit("rate-b.example", Duration::ZERO);
        assert_eq!(exponential, Duration::from_secs(1));
        let exponential2 = note_host_rate_limit("rate-b.example", Duration::ZERO);
        assert_eq!(exponential2, Duration::from_secs(2));
    }

    #[test]
    fn retry_after_header_is_capped_and_numeric_only() {
        let mut headers = HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, "7".parse().unwrap());
        assert_eq!(retry_after_from_headers(&headers), Duration::from_secs(7));
        headers.insert(reqwest::header::RETRY_AFTER, "999999".parse().unwrap());
        assert_eq!(retry_after_from_headers(&headers), Duration::from_secs(MAX_RETRY_AFTER_SECS));
        headers.insert(reqwest::header::RETRY_AFTER, "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap());
        assert_eq!(retry_after_from_headers(&headers), Duration::ZERO);
    }

    #[test]
    fn open_graph_and_html_tables_are_extracted_additively() {
        let html = concat!(
            "<html><head>",
            "<meta property='og:title' content='Quarterly Results'>",
            "<meta name=\"og:description\" content='Revenue rose 12% year over year.'>",
            "<meta property=\"og:site_name\" content='Example Investor Relations'>",
            "<meta property=\"og:image\" content='https://example.com/chart.png'>",
            "</head><body><article><p>The narrative body explains the quarter.</p>",
            "<table><thead><tr><th>Metric</th><th>2024</th></tr></thead>",
            "<tbody><tr><td>Revenue</td><td>1,240</td></tr><tr><td>Margin</td><td>18%</td></tr></tbody></table>",
            "</article></body></html>"
        );
        let og = extract_open_graph(html);
        assert_eq!(og.title, "Quarterly Results");
        assert_eq!(og.description, "Revenue rose 12% year over year.");
        assert_eq!(og.site_name, "Example Investor Relations");
        assert_eq!(og.images, vec!["https://example.com/chart.png"]);

        let tables = extract_html_tables(html, 4);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].headers, vec!["Metric", "2024"]);
        assert_eq!(tables[0].rows.len(), 2);
        assert_eq!(tables[0].rows[0], vec!["Revenue", "1,240"]);
        let md = tables_to_markdown(&tables);
        assert!(md.contains("| Metric | 2024 |"));
        assert!(md.contains("| Revenue | 1,240 |"));

        let structured = extract_structured_data(html);
        assert_eq!(structured.open_graph.title, "Quarterly Results");
        let extracted = extract_markdown(html, "https://example.com/q3");
        assert!(extracted.markdown.contains("narrative body"), "body retained");
        assert!(extracted.markdown.contains("Revenue") && extracted.markdown.contains("1,240"), "table retained: {}", extracted.markdown);
        assert!(extracted.markdown.contains("Example Investor Relations"), "og retained");
    }
}
