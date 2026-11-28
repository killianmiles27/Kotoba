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
//! ad-stripped `htmd::convert` when Readability yields fewer than 400
//! characters of Markdown.

use std::net::IpAddr;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::web::cache::{canonical_url_key, host_of, WebCache, WebError};

/// Default chunk size in characters for [`chunk_markdown_by_headings`].
pub const DEFAULT_TARGET_CHARS: usize = 1000;
/// Readability output below this many characters triggers the fallback.
const READABILITY_MIN_CHARS: usize = 400;
/// Body size cap for a single fetch (bytes, before lossy UTF-8 decode).
const MAX_BODY_BYTES: usize = 2_000_000;
/// How many passages `fetch_and_extract` returns for a focus query.
const PASSAGE_TOP_K: usize = 3;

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
pub fn detect_human_verification(raw_html: &str) -> bool {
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

/// Resolve `host` and require *every* answer to be a public address. This is
/// a best-effort SSRF rejection for caller-provided clients (which cannot
/// be re-pinned per request) and is mirrored on every redirect hop.
async fn check_host_public(host: &str, port: u16) -> Result<(), String> {
    let addrs: Vec<std::net::SocketAddr> = tokio::time::timeout(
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
    Ok(())
}

// ---------------------------------------------------------------------------
// HTML → Markdown extraction
// ---------------------------------------------------------------------------

/// Extract clean Markdown plus metadata from `raw_html` for `url`.
///
/// Strategy: try Readability first (`article.content` HTML → `htmd::convert`);
/// when that yields under 400 characters, fall back to ad-stripped
/// `htmd::convert` over the whole document and keep whichever Markdown is
/// longer. Title / byline / published come from Readability when available,
/// otherwise from `<title>` and `<meta>` elements.
pub fn extract_markdown(raw_html: &str, url: &str) -> ExtractedMarkdown {
    let url_arg: Option<&str> = match Url::parse(url) {
        Ok(_) => Some(url),
        Err(_) => None,
    };
    let readability = read_with_readability(raw_html, url_arg);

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
        if fallback.chars().count() > best_md.chars().count() {
            best_md = fallback;
        }
    }

    if title.trim().is_empty() {
        title = extract_title(raw_html).unwrap_or_default();
    }
    if title.trim().is_empty() {
        title = extract_meta(raw_html, &["og:title", "twitter:title"]).unwrap_or_default();
    }
    if title.trim().is_empty() {
        title = host_of(url).unwrap_or_else(|| url.to_string());
    }
    if byline.trim().is_empty() {
        byline = extract_meta(raw_html, &["author", "article:author", "twitter:creator"]).unwrap_or_default();
    }
    if published.trim().is_empty() {
        published = extract_meta(
            raw_html,
            &["article:published_time", "article:published", "pubDate", "publish_date", "datePublished"],
        )
        .unwrap_or_default();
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
    const SCAFFOLD: &[&str] = &["html", "body", "main", "article", "head", "title", "p", "h1", "h2", "h3", "h4", "h5", "h6", "li", "ul", "ol", "table"];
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
        let is_self_closing = inner.trim_end().ends_with('/');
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
                    result.push(' ');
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

/// Decode common HTML entities (`&amp;`, `&#123;`, `&#x1F;`, ...). Unknown
/// or malformed entities are left literal.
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
    let (start, end) = find_open_tag(&lower, 0, "title")?;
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
            let needle = format!("\"{name}\"");
            if tag_lower.contains(&needle) {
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
            (Some(b), Ok(absolute)) => absolute.clone(),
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
                (Some(b), Ok(a)) => Some(a),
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
// Fetch + extract (SSRF-checked, ETag revalidation, host routing)
// ---------------------------------------------------------------------------

/// Fetch `url` and return its extracted Markdown page.
///
/// Behaviour:
/// - Serves fresh cache entries (1 h TTL) without network access.
/// - Revalidates stale entries with `If-None-Match` / `If-Modified-Since`;
///   a `304` returns the cached page untouched.
/// - Rejects private / loopback / link-local / internal addresses before
///   every hop (including redirects) and requires DNS answers to all be
///   public. Caller-supplied clients cannot be DNS-pinned per request, so
///   the DNS check is best-effort; pass a no-redirect client to let every
///   redirect hop be validated individually.
/// - Never caches `human` / `live` / `err` outcomes; instead records a
///   7-day host route so the next fetch short-circuits to the Live Browser.
///
/// Network and HTTP failures produce `Ok` pages with `status = "err"`;
/// only invalid URLs and SSRF rejections return `Err`.
pub async fn fetch_and_extract(
    client: &reqwest::Client,
    cache: &WebCache,
    url: &str,
    focus: &str,
    max_chars: usize,
) -> Result<ExtractedPage, WebError> {
    let key = canonical_url_key(url);
    let focus = focus.trim();

    // Fresh cache hit: no network at all.
    if let Some(cached) = cache.get_cached_page(&key, crate::web::cache::DEFAULT_PAGE_TTL_SECS)? {
        let passages = passages_for(cache, &key, &cached.md, focus);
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
    let mut response_etag: Option<String> = None;
    let mut response_modified: Option<String> = None;
    let mut final_url = url.to_string();
    let mut http_error: Option<String> = None;

    for _hop in 0..6 {
        // Validate (and DNS-check) every hop, including redirects.
        let host = current
            .host_str()
            .map(|h| h.to_ascii_lowercase())
            .unwrap_or_default();
        let port = current.port_or_known_default().unwrap_or(80);
        if host.parse::<IpAddr>().is_err() {
            check_host_public(&host, port)
                .await
                .map_err(|e| WebError::Message(e))?;
        }
        let mut request = client
            .get(current.clone())
            .header("Accept", "text/markdown, text/html;q=0.9")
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
        // The effective URL may differ when the caller's client follows
        // redirects itself; validate it too.
        let effective = response.url().clone();
        check_url_ssrf_sync(effective.as_str()).map_err(|e| WebError::Message(e))?;
        if status.is_redirection() {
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
                let passages = passages_for(cache, &key, &stale.md, focus);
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
        response_modified = response
            .headers()
            .get("last-modified")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let bytes = response
            .bytes()
            .await
            .map_err(|e| WebError::Message(format!("failed to read body of '{url}': {e}")))?;
        let len = bytes.len().min(MAX_BODY_BYTES);
        response_body = Some(String::from_utf8_lossy(&bytes[..len]).into_owned());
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

    let extracted = extract_markdown(&html, &final_url);

    // Human gate takes precedence: even a JS-shell-looking challenge page
    // routes to the user, not to an automated live fix.
    if detect_human_verification(&html) {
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

    if detect_spa_shell(&html, &extracted.markdown) {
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
    let passages = passages_for(cache, &key, &extracted.markdown, focus);
    let (markdown, truncated) = truncate_chars(&extracted.markdown, max_chars);
    Ok(ExtractedPage {
        url: final_url,
        title: extracted.title,
        byline: extracted.byline,
        published: extracted.published,
        status: "ok".to_string(),
        markdown,
        passages,
        truncated,
        links: extracted.links,
        cached: false,
    })
}

/// Passages for a page: BM25-ranked chunks when `focus` is non-empty,
/// otherwise the first chunks in document order. Always at most
/// [`PASSAGE_TOP_K`] entries.
fn passages_for(cache: &WebCache, url_key: &str, md: &str, focus: &str) -> Vec<ExtractedPassage> {
    if !focus.trim().is_empty() {
        if let Ok(hits) = cache.query_passages_bm25(url_key, focus, PASSAGE_TOP_K) {
            if !hits.is_empty() {
                return hits
                    .into_iter()
                    .map(|h| ExtractedPassage { heading: h.heading, body: h.body })
                    .collect();
            }
        }
    }
    chunk_markdown_by_headings(md, DEFAULT_TARGET_CHARS)
        .into_iter()
        .take(PASSAGE_TOP_K)
        .map(|(heading, body)| ExtractedPassage { heading, body })
        .collect()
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
