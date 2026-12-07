//! HTML snapshot extraction, gate detection and image-magic helpers.

use serde::{Deserialize, Serialize};
use url::Url;

use super::DEMO_SLEEP_STUDY_URL;

/// A single link discovered on a page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageLink {
    pub text: String,
    pub href: String,
}

/// Markdown/reader snapshot of a web page (see [`fetch_page_markdown`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageSnapshot {
    pub url: String,
    pub title: String,
    pub excerpt: String,
    pub links: Vec<PageLink>,
    /// True when the static HTML looks like a JS SPA shell (tiny visible text,
    /// "enable javascript", or an empty React/Next root). The agent should
    /// escalate to the live browser (`browser_open_and_read`).
    #[serde(default)]
    pub needs_live_browser: bool,
    /// True when the page is a human-verification / CAPTCHA gate. The agent
    /// must NOT attempt to solve or bypass it; it should open the page in
    /// the watchable live browser and ask the user to verify directly.
    #[serde(default)]
    pub requires_human_verification: bool,
}

/// Maximum visible-text excerpt carried by a [`PageSnapshot`].
///
/// 8,000 chars lets a live browser traversal see full release notes and
/// mid-sized tables in one hop (it was 4,000 before the web/browser
/// hillclimb round).
const SNAPSHOT_EXCERPT_CHARS: usize = 8_000;
/// Maximum outgoing links carried by a [`PageSnapshot`].
const SNAPSHOT_LINK_CAP: usize = 36;
/// Visible text at or above this length is real page content, so a stray
/// CAPTCHA phrase must not mark the page as a human gate (same rule as
/// `web::extract::MIN_REAL_CONTENT_CHARS`).
pub(super) const MIN_REAL_CONTENT_CHARS: usize = 2_500;

/// Normalize a user-supplied URL: prepend `https://` when no scheme is
/// present, and pass through `http://`, `https://`, `kotoba://` (demo), and
/// `about:blank` unchanged.
pub fn normalize_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return "about:blank".to_string();
    }
    if trimmed.eq_ignore_ascii_case("about:blank") || trimmed.contains("://") {
        return trimmed.to_string();
    }
    format!("https://{trimmed}")
}

/// Lightweight ad/tracker domain blocklist (pure Rust, no deps). Matched
/// against the URL host — a domain also matches all of its subdomains — so
/// the static reader, batch fetcher and PDF fetcher can refuse to follow
/// ad redirects or surface ad links. Keep this list conservative: it is a
/// privacy/cleanliness filter, not a substitute for a full filter list.
pub const AD_TRACKER_DOMAINS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "google-analytics.com",
    "googletagmanager.com",
    "googleadservices.com",
    "googletagservices.com",
    "google.com/ads",
    "taboola.com",
    "taboolasyndication.com",
    "outbrain.com",
    "outbrainwidgets.com",
    "criteo.com",
    "criteo.net",
    "amazon-adsystem.com",
    "facebook.net",
    "scorecardresearch.com",
    "quantserve.com",
    "quantcount.com",
    "adsrvr.org",
    "ads.yahoo.com",
    "adnxs.com",
    "pubmatic.com",
    "openx.net",
    "rubiconproject.com",
    "adroll.com",
    "bat.bing.com",
    "clarity.microsoft.com",
    "hotjar.com",
    "mixpanel.com",
    "segment.com",
    "analytics.twitter.com",
    "adsbygoogle",
    "adchoices",
];

/// True when `host` is — or is a subdomain of — a blocked ad/tracker domain.
pub fn is_ad_tracker_host(host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase().trim_matches('.').to_string();
    if host.is_empty() {
        return false;
    }
    AD_TRACKER_DOMAINS.iter().any(|domain| {
        host == *domain || host.ends_with(&format!(".{domain}"))
    })
}

/// True when `url` points at (or redirects through) a known ad/tracker
/// domain. Host matching is primary; a substring fallback also catches
/// tracker hosts embedded in redirect query strings (`?u=doubleclick.net/...`).
pub fn is_ad_tracker_url(url: &str) -> bool {
    if url.trim().is_empty() {
        return false;
    }
    if let Ok(parsed) = Url::parse(&normalize_url(url)) {
        if let Some(host) = parsed.host_str() {
            if is_ad_tracker_host(host) {
                return true;
            }
        }
    }
    let lower = url.to_ascii_lowercase();
    AD_TRACKER_DOMAINS.iter().any(|domain| lower.contains(domain))
}

/// Detect a human-verification / CAPTCHA gate from title + extracted text +
/// raw HTML (all already lowercased by the caller except title/excerpt which
/// are lowered here). DETECTION ONLY — never attempt to solve or bypass
/// these gates; the agent hands the page to the user in the live browser.
pub(crate) fn detect_human_verification(title: &str, excerpt: &str, html_lower: &str) -> bool {
    const TOKENS: &[&str] = &[
        "captcha",
        "are you human",
        "verify you are human",
        "verify you're human",
        "verify you\u{2019}re human",
        "i am not a robot",
        "i'm not a robot",
        "please verify",
        "human verification",
        "recaptcha",
        "hcaptcha",
        "turnstile",
        "cloudflare",
        "checking your browser",
        "checking you are not a bot",
        "security check",
        "prove you are human",
    ];
    let title = title.to_ascii_lowercase();
    let excerpt = excerpt.to_ascii_lowercase();
    // Real content wins over every heuristic: a long page that merely
    // mentions a CAPTCHA (papers, release notes, support articles) is not a
    // gate. Only short pages can be flagged.
    if excerpt.chars().count() >= MIN_REAL_CONTENT_CHARS {
        return false;
    }
    // Strong phrases in the title or visible text are decisive on their own.
    for token in TOKENS {
        if title.contains(token) || excerpt.contains(token) {
            return true;
        }
    }
    // Raw-HTML tokens only flag a gate when the visible text is also short
    // (a long article merely *discussing* CAPTCHA must not false-positive).
    let visible_len = excerpt.len();
    if visible_len < 1200 {
        for token in TOKENS {
            if html_lower.contains(token) {
                return true;
            }
        }
    }
    false
}

/// Detect a JS SPA shell: tiny visible text plus an "enable javascript"
/// notice or an empty framework root (`#root` / `#app` / `__NEXT_DATA__`).
pub(crate) fn detect_spa_shell(excerpt: &str, html_lower: &str) -> bool {
    let visible_len = excerpt.chars().count();
    if visible_len >= 500 {
        return false;
    }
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
    if JS_NOTICES.iter().any(|n| html_lower.contains(n)) {
        return true;
    }
    // Nearly no static text + a framework root / hydration payload means
    // the real content only appears once JS runs in the live browser.
    let empty_roots: &[&str] = &[
        "id=\"root\"",
        "id=\"app\"",
        "id=\"__next\"",
        "id=\"next\"",
        "id=\"nuxt\"",
        "__next_data__",
        "window.__next",
        "__nuxt__",
    ];
    if visible_len < 220 && empty_roots.iter().any(|r| html_lower.contains(r)) {
        return true;
    }
    // Empty/near-empty page with a big HTML body is almost certainly a shell.
    visible_len < 40 && html_lower.len() > 2000
}

/// True when a tag's attributes (class/id/data-*) mark it as an ad,
/// cookie/consent banner, or promo/newsletter clutter container.
fn tag_attrs_hint_ad(attrs_lower: &str) -> bool {
    const HINTS: &[&str] = &[
        "advert",
        "ad-slot",
        "ad_container",
        "ad-container",
        "ad-unit",
        "adunit",
        "ad-banner",
        "ad_choices",
        "adchoices",
        "sponsored",
        "googlesyndication",
        "doubleclick",
        "taboola",
        "outbrain",
        "criteo",
        "amazon-adsystem",
        "google-analytics",
        "googletagmanager",
        "scorecardresearch",
        "quantserve",
        "cookie",
        "consent",
        "gdpr",
        "ccpa",
        "newsletter",
        "promo",
    ];
    HINTS.iter().any(|hint| attrs_lower.contains(hint))
}

/// Remove ad containers, cookie/consent banners and promo/newsletter
/// clutter from `html` (pure-Rust tag scan, no parser dependency). Only
/// whole elements whose own attributes hint at ads/chrome are dropped;
/// document scaffolding (`html`/`body`/`main`/`article`) and void elements
/// are never removed wholesale.
fn remove_ad_containers(html: &str) -> String {
    const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"];
    const SCAFFOLD: &[&str] = &["html", "body", "main", "article", "head", "title", "p", "h1", "h2", "h3", "h4", "li", "ul", "ol", "table"];
    let mut result = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(rel) = rest.find('<') {
        result.push_str(&rest[..rel]);
        let tail = &rest[rel..];
        let Some(tag_end_off) = find_tag_end(tail) else {
            result.push_str(tail);
            break;
        };
        let tag_text = &tail[..=tag_end_off];
        let inner = &tail[1..tag_end_off];
        let trimmed = inner.trim_start();
        let is_closing = trimmed.starts_with('/');
        let name_part = trimmed.strip_prefix('/').unwrap_or(trimmed).trim_start();
        let name_len = name_part.bytes().position(|b| b.is_ascii_whitespace() || b == b'>' || b == b'/').unwrap_or(name_part.len());
        let name = &name_part[..name_len];
        let name_lower = name.to_ascii_lowercase();
        let is_self_closing = inner.trim_end().ends_with('/');
        if !is_closing && !name.is_empty() && !SCAFFOLD.contains(&name_lower.as_str()) && tag_attrs_hint_ad(&inner.to_ascii_lowercase()) {
            if VOID.contains(&name_lower.as_str()) || is_self_closing {
                // Void/self-closing ad tag: drop just the tag.
                rest = &tail[tag_end_off + 1..];
                result.push(' ');
                continue;
            }
            if let Some((_, _, _, end)) = element_bounds(tail, &name_lower) {
                rest = &tail[end..];
                result.push(' ');
                continue;
            }
            rest = &tail[tag_end_off + 1..];
            continue;
        }
        result.push_str(tag_text);
        rest = &tail[tag_end_off + 1..];
    }
    result.push_str(rest);
    result
}

/// Detect an image format from its magic bytes (not the URL extension).
///
/// Returns `(mime_type, file_extension)` for PNG, JPEG, WebP and GIF, or
/// `None` for anything else (e.g. an HTML error page). PNG is `89 50 4E 47`,
/// JPEG is `FF D8 FF`, WebP is `RIFF....WEBP`, GIF is `GIF87a`/`GIF89a`.
pub fn detect_image_magic(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 4 && bytes[0] == 0x89 && bytes[1] == 0x50 && bytes[2] == 0x4E && bytes[3] == 0x47 {
        Some(("image/png", "png"))
    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some(("image/jpeg", "jpg"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        Some(("image/gif", "gif"))
    } else {
        None
    }
}

/// Parse PNG width/height from the IHDR chunk. Returns `(0, 0)` when the
/// bytes are not a PNG or the IHDR chunk is missing/truncated.
pub fn parse_png_dimensions(bytes: &[u8]) -> (u32, u32) {
    if bytes.len() < 24 {
        return (0, 0);
    }
    if !bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return (0, 0);
    }
    if &bytes[12..16] != b"IHDR" {
        return (0, 0);
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width, height)
}

/// Parse JPEG width/height from a Start-Of-Frame segment (SOF0 `0xC0` /
/// SOF2 `0xC2`, and the other SOF markers). Returns `(0, 0)` when no SOF
/// segment is found before SOS/EOI or the bytes are not a JPEG.
pub fn parse_jpeg_dimensions(bytes: &[u8]) -> (u32, u32) {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return (0, 0);
    }
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        if bytes[pos] != 0xFF {
            pos += 1;
            continue;
        }
        // Skip fill bytes (repeated 0xFF) before the marker byte.
        let mut marker_pos = pos;
        while marker_pos + 1 < bytes.len() && bytes[marker_pos + 1] == 0xFF {
            marker_pos += 1;
        }
        if marker_pos + 1 >= bytes.len() {
            break;
        }
        let marker = bytes[marker_pos + 1];
        // Standalone markers carry no payload: TEM, RSTn, SOI, EOI.
        if marker == 0x01 || (0xD0..=0xD9).contains(&marker) {
            if marker == 0xD9 {
                break;
            }
            pos = marker_pos + 2;
            continue;
        }
        if marker == 0xDA {
            // SOS: start of scan — any SOF must precede it.
            break;
        }
        if marker_pos + 3 >= bytes.len() {
            break;
        }
        let segment_len =
            u16::from_be_bytes([bytes[marker_pos + 2], bytes[marker_pos + 3]]) as usize;
        if segment_len < 2 {
            break;
        }
        // SOF0 (0xC0, baseline) and SOF2 (0xC2, progressive) plus the other
        // SOF markers (0xC1/0xC3/0xC5-0xC7/0xC9-0xCB/0xCD-0xCF); DHT (0xC4),
        // JPG (0xC8) and DAC (0xCC) are not frame headers.
        let is_sof = matches!(
            marker,
            0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
        );
        if is_sof {
            // After the 2 length bytes: precision (1), height (2), width (2).
            if marker_pos + 8 >= bytes.len() {
                return (0, 0);
            }
            let height =
                u16::from_be_bytes([bytes[marker_pos + 5], bytes[marker_pos + 6]]) as u32;
            let width =
                u16::from_be_bytes([bytes[marker_pos + 7], bytes[marker_pos + 8]]) as u32;
            return (width, height);
        }
        // Segment length includes its own 2 length bytes but not the marker.
        let next = marker_pos + 2 + segment_len;
        if next <= pos {
            break;
        }
        pos = next;
    }
    (0, 0)
}

pub(super) fn demo_snapshot() -> PageSnapshot {
    PageSnapshot {
        url: DEMO_SLEEP_STUDY_URL.to_string(),
        title: "Sleep Study — Kotoba Demo".to_string(),
        excerpt: "Sleep duration strongly predicts next-day recall. In this deterministic demo, adults who slept 8 hours recalled 94% of items, compared with 88% at 7 hours, 74% at 6 hours, and 64% at 5 hours. Regular routines mattered more than total effort.".to_string(),
        links: vec![
            PageLink { text: "Sleep Facts".to_string(), href: "kotoba://demo/sleep-study#facts".to_string() },
            PageLink { text: "Recall by Duration".to_string(), href: "kotoba://demo/sleep-study#chart".to_string() },
            PageLink { text: "Methodology".to_string(), href: "kotoba://demo/sleep-study#method".to_string() },
        ],
        needs_live_browser: false,
        requires_human_verification: false,
    }
}

pub(super) fn snapshot_from_html(url: &str, html: &str) -> PageSnapshot {
    let title = extract_title(html)
        .or_else(|| Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.to_string())))
        .unwrap_or_else(|| url.to_string());
    // Human-verification and SPA-shell signals come from the ORIGINAL html
    // (scripts/styles included) so a gate hidden behind scripts still flags;
    // excerpt quality comes from the ad/chrome-cleaned text below.
    let html_lower = html.to_ascii_lowercase();
    let mut cleaned = html.to_owned();
    for tag in ["script", "style", "head", "nav", "header", "footer", "aside", "noscript", "svg", "iframe", "dialog"] {
        cleaned = remove_block(&cleaned, tag);
    }
    // Cookie/consent banners, ad containers, promo/newsletter clutter.
    cleaned = remove_ad_containers(&cleaned);
    // Pick the first content root (article → main → body) that yields visible
    // text, and keep the text this probe already extracted: `strip_html` is
    // pure, so re-stripping the same slice for the excerpt would parse the
    // identical HTML a second time. `content` stays the chosen slice because
    // link extraction must run against it, not against the stripped text.
    let (content, text) = ["article", "main", "body"]
        .into_iter()
        .find_map(|tag| {
            let (_, start, end, _) = element_bounds(&cleaned, tag)?;
            let content = &cleaned[start..end];
            let text = strip_html(content);
            (!text.is_empty()).then_some((content, text))
        })
        .unwrap_or_else(|| (cleaned.as_str(), strip_html(&cleaned)));
    let excerpt = truncate_chars(&text, SNAPSHOT_EXCERPT_CHARS);
    // Article/main links come first; the rest of the chrome-stripped page
    // and finally the raw HTML (nav/header/footer) only fill leftover slots.
    let links = extract_page_links(content, &cleaned, html, url);
    let requires_human_verification = detect_human_verification(&title, &excerpt, &html_lower);
    // A verification gate takes precedence: even a JS-shell-looking
    // challenge page routes to the user, not to an automated live fix.
    let needs_live_browser = !requires_human_verification && detect_spa_shell(&excerpt, &html_lower);
    PageSnapshot { url: url.to_string(), title, excerpt, links, needs_live_browser, requires_human_verification }
}

// ---------------------------------------------------------------------------
// Minimal HTML extraction (no extra parser dependency needed for the reader)
// ---------------------------------------------------------------------------

/// ASCII case-insensitive substring search returning a byte offset into `haystack`.
fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

fn extract_title(html: &str) -> Option<String> {
    let start = find_ci(html, "<title")?;
    let gt = html[start..].find('>')? + start + 1;
    let end = find_ci(&html[gt..], "</title>")? + gt;
    let title = decode_entities(&html[gt..end]).split_whitespace().collect::<Vec<_>>().join(" ");
    Some(title).filter(|t| !t.is_empty())
}

/// Find the outer and inner boundaries of an element, including nested tags
/// with the same name and quotes in attributes.
fn element_bounds(html: &str, tag: &str) -> Option<(usize, usize, usize, usize)> {
    let raw_text = matches!(tag, "script" | "style");
    let mut from = 0;
    let mut opening = None;
    let mut depth = 0;
    while let Some(relative) = html[from..].find('<') {
        let start = from + relative;
        let tail = &html[start..];
        if tail.starts_with("<!--") && !(raw_text && opening.is_some()) {
            from = start + tail.find("-->")? + 3;
            continue;
        }
        let closing = tail.starts_with("</");
        let name = &tail[if closing { 2 } else { 1 }..];
        let name_len = name.bytes().position(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/')).unwrap_or(name.len());
        if !name[..name_len].eq_ignore_ascii_case(tag) {
            from = if !(raw_text && opening.is_some())
                && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            {
                start + find_tag_end(tail)? + 1
            } else {
                start + 1
            };
            continue;
        }
        from = start + find_tag_end(tail)? + 1;
        if closing && depth > 0 {
            depth -= 1;
            if depth == 0 {
                let (open_start, open_end) = opening?;
                return Some((open_start, open_end, start, from));
            }
        } else if !closing && !(raw_text && opening.is_some()) {
            if tail[..from - start].ends_with("/>") && tag == "svg" {
                if depth == 0 {
                    return Some((start, from, from, from));
                }
                continue;
            }
            opening.get_or_insert((start, from));
            depth += 1;
        }
    }
    opening.map(|(start, end)| (start, end, html.len(), html.len()))
}

/// Remove `<tag>...</tag>` blocks entirely.
fn remove_block(html: &str, tag: &str) -> String {
    let mut result = String::new();
    let mut rest = html;
    while let Some((start, _, _, end)) = element_bounds(rest, tag) {
        result.push_str(&rest[..start]);
        result.push(' ');
        rest = &rest[end..];
    }
    result.push_str(rest);
    result
}

/// Strip all HTML tags, decode entities, and collapse whitespace.
pub(super) fn strip_html(html: &str) -> String {
    let no_scripts = remove_block(html, "script");
    let no_styles = remove_block(&no_scripts, "style");
    let mut out = String::with_capacity(no_styles.len());
    let mut chars = no_styles.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            // Skip to the closing '>' (treat the tag as a single space).
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '>' {
                    closed = true;
                    break;
                }
            }
            if closed {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    decode_entities(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let replacement = match entity {
            "amp" => "&".to_string(),
            "lt" => "<".to_string(),
            "gt" => ">".to_string(),
            "quot" => "\"".to_string(),
            "apos" => "'".to_string(),
            "nbsp" => " ".to_string(),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32).map(|c| c.to_string()).unwrap_or_else(|| format!("&{entity};"))
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32).map(|c| c.to_string()).unwrap_or_else(|| format!("&{entity};"))
            }
            _ => format!("&{entity};"),
        };
        out.push_str(&replacement);
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// Extract up to [`SNAPSHOT_LINK_CAP`] unique `<a href>` links from `html`,
/// resolving relative hrefs against `base_url`. Empty, bare `#`,
/// `javascript:` and `mailto:` hrefs are skipped, as are ad/tracker
/// destinations and any href already present in `links`.
fn extract_links_into(html: &str, base_url: &str, links: &mut Vec<PageLink>) {
    let mut cursor = 0usize;
    while links.len() < SNAPSHOT_LINK_CAP {
        let Some(rel) = find_ci(&html[cursor..], "<a") else { break };
        let tag_start = cursor + rel;
        let after_tag = tag_start + 2;
        // Require a boundary after `<a` (space, `>`, tab, newline, `/`) so we
        // don't match `<abbr>` etc.
        if let Some(&next) = html[after_tag..].as_bytes().first() {
            if !(next == b'>' || next == b'/' || next == b' ' || next == b'\t' || next == b'\n' || next == b'\r') {
                cursor = after_tag;
                continue;
            }
        }
        let Some(end_off) = find_tag_end(&html[tag_start..]) else { break };
        let tag_end = tag_start + end_off + 1;
        let tag = &html[tag_start..tag_end];
        let href = extract_href_attr(tag);

        // Link text runs until `</a>` (or the end of input).
        let text_end = find_ci(&html[tag_end..], "</a>").map(|i| tag_end + i).unwrap_or(html.len());
        let raw_text = &html[tag_end..text_end];
        let text = strip_html(raw_text);
        cursor = text_end;

        let Some(href) = href else { continue };
        let href = href.trim();
        if href.is_empty() || href == "#" {
            continue;
        }
        let href_lower = href.to_ascii_lowercase();
        if href_lower.starts_with("javascript:") || href_lower.starts_with("mailto:") {
            continue;
        }
        let resolved = match (Url::parse(base_url), Url::parse(base_url).and_then(|b| b.join(href))) {
            (Ok(_), Ok(joined)) => joined.to_string(),
            _ => href.to_string(),
        };
        if resolved == "#" || resolved.ends_with("/#") {
            continue;
        }
        // Never surface ad/tracker destinations or duplicate links.
        if is_ad_tracker_url(&resolved) || links.iter().any(|link| link.href == resolved) {
            continue;
        }
        links.push(PageLink { text: if text.is_empty() { resolved.clone() } else { text }, href: resolved });
    }
}

/// Links for a [`PageSnapshot`]: `preferred` (article/main content) first,
/// then `fallback` (chrome-stripped page), then the raw HTML (minus
/// scripts/styles) only while slots remain. De-duplication keeps the
/// preferred copy in front.
fn extract_page_links(preferred: &str, fallback: &str, raw: &str, base_url: &str) -> Vec<PageLink> {
    let mut links = Vec::new();
    extract_links_into(preferred, base_url, &mut links);
    if links.len() < SNAPSHOT_LINK_CAP {
        extract_links_into(fallback, base_url, &mut links);
    }
    if links.len() < SNAPSHOT_LINK_CAP {
        // Header/nav/footer links only fill leftover slots. Scripts and
        // styles are dropped so JS string templates never become links.
        let chrome = remove_block(&remove_block(raw, "script"), "style");
        extract_links_into(&chrome, base_url, &mut links);
    }
    links
}

/// Offset of the `>` terminating the tag that starts at index 0, honoring quotes.
fn find_tag_end(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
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

/// Extract the `href` attribute from an `<a ...>` tag (double, single, or unquoted).
fn extract_href_attr(tag: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("href") {
        let idx = cursor + rel;
        let after = idx + 4;
        // Skip whitespace, expect '=', skip whitespace
        let mut i = after;
        let bytes = tag.as_bytes();
        while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            cursor = after;
            continue;
        }
        i += 1;
        while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            let start = i + 1;
            if let Some(end) = tag[start..].find(q as char) {
                return Some(tag[start..start + end].to_string());
            }
            return None;
        }
        let start = i;
        while i < bytes.len() && !(bytes[i] as char).is_ascii_whitespace() && bytes[i] != b'>' {
            i += 1;
        }
        return Some(tag[start..i].to_string());
    }
    None
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}
