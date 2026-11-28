//! Watchable in-app live browser (Tauri v2 child WebView).
//!
//! The browser pane is a **child WebView** (`WebviewBuilder`) attached to the
//! `"main"` window and dynamically positioned to match the React right-pane
//! viewport via [`set_bounds`]. It runs with an **isolated WebView2
//! user-data profile** (`<app_local_data_dir>/browser-profile`) so cookies
//! and sessions persist safely inside the app without ever touching the
//! user's system Chrome/Edge.
//!
//! > On Windows, creating a webview deadlocks from synchronous commands;
//! > the IPC commands wrapping these helpers are therefore `async`.

use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::webview::WebviewBuilder;
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Runtime, WebviewUrl};
use url::Url;

/// Label of the child WebView hosting the live browser.
pub const AGENT_BROWSER_LABEL: &str = "agent-browser";

/// Label of the main (single-file) window the child WebView attaches to.
pub const MAIN_WINDOW_LABEL: &str = "main";

/// Deterministic offline demo page used by QA (never hits the network).
pub const DEMO_SLEEP_STUDY_URL: &str = "kotoba://demo/sleep-study";

/// Geometry used when [`navigate`] must create the webview from scratch
/// (the React `ResizeObserver` corrects it right after via [`set_bounds`]).
pub const DEFAULT_BROWSER_BOUNDS: (f64, f64, f64, f64) = (280.0, 36.0, 900.0, 600.0);

static LIVE_ACTION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Maximum number of live browser tabs tracked for the agent. Opening a
/// further tab replaces the oldest inactive tab so the count never exceeds
/// this limit.
pub const MAX_BROWSER_TABS: usize = 5;

/// Bookkeeping for one open live browser tab. The native view is a single
/// child WebView; navigating to a tab changes which URL it shows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserTabRecord {
    pub id: String,
    pub url: String,
    pub title: String,
    pub active: bool,
}

fn browser_tabs() -> &'static Mutex<Vec<BrowserTabRecord>> {
    static TABS: OnceLock<Mutex<Vec<BrowserTabRecord>>> = OnceLock::new();
    TABS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Record a newly opened tab and make it the active tab.
///
/// Returns `(tab_id, replaced_oldest_inactive)` where the bool is `true`
/// when an inactive tab was evicted to stay within [`MAX_BROWSER_TABS`].
pub fn record_tab_open(url: &str, title: &str) -> (String, bool) {
    let id = uuid::Uuid::new_v4().to_string();
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    let mut replaced = false;
    if tabs.len() >= MAX_BROWSER_TABS {
        if let Some(pos) = tabs.iter().position(|t| !t.active) {
            tabs.remove(pos);
            replaced = true;
        } else if !tabs.is_empty() {
            tabs.remove(0);
            replaced = true;
        }
    }
    for tab in tabs.iter_mut() {
        tab.active = false;
    }
    tabs.push(BrowserTabRecord {
        id: id.clone(),
        url: url.to_string(),
        title: title.to_string(),
        active: true,
    });
    (id, replaced)
}

/// List open tabs as compact `{index, id, url, title, active}` objects
/// (`index` is 1-based and matches `browser_switch_tab` / `browser_close_tab`
/// selectors).
pub fn list_tabs() -> Vec<Value> {
    let tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    tabs.iter()
        .enumerate()
        .map(|(i, tab)| {
            json!({
                "index": i + 1,
                "id": tab.id,
                "url": tab.url,
                "title": tab.title,
                "active": tab.active,
            })
        })
        .collect()
}

/// Resolve `target` (1-based index, tab id, or substring of title/url,
/// case-insensitive) to a tab position.
fn resolve_tab_pos(tabs: &[BrowserTabRecord], target: &str) -> Option<usize> {
    let target = target.trim();
    if target.is_empty() || tabs.is_empty() {
        return None;
    }
    let needle = target.to_ascii_lowercase();
    if let Ok(n) = target.parse::<usize>() {
        if n >= 1 && n <= tabs.len() {
            return Some(n - 1);
        }
    }
    tabs.iter()
        .position(|t| t.id == target)
        .or_else(|| tabs.iter().position(|t| t.id.to_ascii_lowercase() == needle))
        .or_else(|| {
            tabs.iter().position(|t| {
                t.title.to_ascii_lowercase().contains(&needle)
                    || t.url.to_ascii_lowercase().contains(&needle)
            })
        })
}

/// Switch the active tab to `target` (1-based index, tab id, or substring
/// of title/url). Returns the URL the caller should navigate to.
pub fn switch_tab(target: &str) -> Result<String, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Missing tab selector".into());
    }
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    if tabs.is_empty() {
        return Err("No browser tabs are open".into());
    }
    let pos = resolve_tab_pos(&tabs, trimmed)
        .ok_or_else(|| format!("No open browser tab matches '{trimmed}' — call browser_list_tabs to see open tabs"))?;
    for (i, tab) in tabs.iter_mut().enumerate() {
        tab.active = i == pos;
    }
    Ok(tabs[pos].url.clone())
}

/// Close the tab matching `target` (1-based index, tab id, or substring of
/// title/url). Returns the closed tab's id. Closing the active tab
/// promotes the first remaining tab to active.
pub fn close_tab(target: &str) -> Result<String, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Missing tab selector".into());
    }
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    if tabs.is_empty() {
        return Err("No browser tabs are open".into());
    }
    let pos = resolve_tab_pos(&tabs, trimmed)
        .ok_or_else(|| format!("No open browser tab matches '{trimmed}' — call browser_list_tabs to see open tabs"))?;
    let closed = tabs.remove(pos);
    if closed.active {
        if let Some(next) = tabs.first_mut() {
            next.active = true;
        }
    }
    Ok(closed.id)
}

/// Update the stored URL/title for an open tab (e.g. after a read resolves
/// its final URL and title). No-op for unknown ids.
pub fn update_tab(id: &str, url: &str, title: &str) {
    if let Ok(mut tabs) = browser_tabs().lock() {
        if let Some(tab) = tabs.iter_mut().find(|t| t.id == id) {
            if !url.is_empty() {
                tab.url = url.to_string();
            }
            if !title.is_empty() {
                tab.title = title.to_string();
            }
        }
    }
}

/// True when `url` points at a `.pdf` (ignoring query/fragment).
pub fn is_pdf_url(url: &str) -> bool {
    let normalized = normalize_url(url).to_ascii_lowercase();
    let path = normalized.split(['?', '#']).next().unwrap_or(&normalized);
    path.ends_with(".pdf")
}

/// Download `url` as PDF bytes via the SSRF-checked public fetcher
/// (up to 6 MiB), handling up to 5 redirects.
pub async fn fetch_pdf_bytes(url: &str) -> Result<Vec<u8>, String> {
    use std::time::Duration;

    async fn fetch(url: &str) -> Result<Vec<u8>, String> {
        let mut url = Url::parse(url).map_err(|e| format!("Invalid source URL: {e}"))?;
        if is_ad_tracker_url(url.as_str()) {
            return Err("Blocked ad/tracker URL".into());
        }
        for _ in 0..6 {
            let addresses = public_addresses(&url).await?;
            let mut client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .user_agent("Kotoba Reader/1.0");
            if let Some(domain) = url.domain() {
                client = client.resolve_to_addrs(domain, &addresses);
            }
            let mut response = client
                .build()
                .map_err(|e| e.to_string())?
                .get(url.clone())
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| "Redirect has no destination".to_string())?;
                url = url
                    .join(location)
                    .map_err(|e| format!("Invalid redirect destination: {e}"))?;
                if is_ad_tracker_url(url.as_str()) {
                    return Err("Blocked ad/tracker redirect".into());
                }
                continue;
            }
            if !response.status().is_success() {
                return Err(format!("Source returned HTTP {}", response.status()));
            }
            const MAX_BYTES: usize = 6 * 1024 * 1024;
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                let remaining = MAX_BYTES.saturating_sub(body.len());
                if remaining == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
                if body.len() == MAX_BYTES {
                    break;
                }
            }
            return Ok(body);
        }
        Err("Source redirected too many times".into())
    }
    tokio::time::timeout(Duration::from_secs(20), fetch(url))
        .await
        .map_err(|_| "Source request timed out".to_string())?
}

/// Fetch a `.pdf` URL and return its extracted text.
///
/// Bytes (up to 6 MiB) are downloaded via the SSRF-checked path,
/// written to a temp file, and extracted with
/// `crate::knowledge::extract_file_from_path` so scanned-of-text PDFs
/// yield readable text instead of an empty page snapshot.
pub async fn fetch_pdf_text(url: &str) -> Result<String, String> {
    let normalized = normalize_url(url);
    let bytes = fetch_pdf_bytes(&normalized).await?;
    if bytes.is_empty() {
        return Err("PDF download returned no bytes".into());
    }
    if !bytes.starts_with(b"%PDF") {
        return Err("Downloaded content is not a PDF".into());
    }
    let tmp = std::env::temp_dir().join(format!("kotoba-agent-pdf-{}.pdf", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, &bytes).map_err(|e| format!("Failed to write PDF temp file: {e}"))?;
    let extracted = crate::knowledge::extract_file_from_path(&tmp);
    let _ = std::fs::remove_file(&tmp);
    let extracted = extracted?;
    let text = extracted.extracted_text.trim().to_string();
    if text.is_empty() {
        return Err("PDF contained no extractable text".into());
    }
    Ok(text)
}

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

fn get_browser<R: Runtime>(app: &AppHandle<R>) -> Result<tauri::Webview<R>, String> {
    app.get_webview(AGENT_BROWSER_LABEL).ok_or_else(|| {
        "browser webview is not open yet — call browser_open (or open_browser_or_navigate) first"
            .to_string()
    })
}

fn set_bounds_on<R: Runtime>(webview: &tauri::Webview<R>, x: f64, y: f64, width: f64, height: f64) -> Result<(), String> {
    webview
        .set_position(LogicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    webview
        .set_size(LogicalSize::new(width.max(100.0), height.max(100.0)))
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Create the child browser WebView if it does not exist yet, otherwise
/// update its bounds, show it, and navigate to `url`.
///
/// Returns the normalized URL that was navigated to.
pub fn open_or_navigate(app: &AppHandle, url: &str, x: f64, y: f64, width: f64, height: f64) -> Result<String, String> {
    let normalized = normalize_url(url);
    let parsed = Url::parse(&normalized).map_err(|e| format!("invalid url '{normalized}': {e}"))?;

    // Existing child webview: resize/show/navigate in place.
    if let Some(existing) = app.get_webview(AGENT_BROWSER_LABEL) {
        set_bounds_on(&existing, x, y, width, height)?;
        existing.show().map_err(|e| e.to_string())?;
        existing.navigate(parsed).map_err(|e| e.to_string())?;
        return Ok(normalized);
    }

    let window = app.get_window(MAIN_WINDOW_LABEL).ok_or_else(|| format!("window '{MAIN_WINDOW_LABEL}' not found"))?;

    // Isolated WebView2 user-data profile: cookies/sessions never touch the
    // user's system Chrome/Edge.
    let profile_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("browser-profile");
    std::fs::create_dir_all(&profile_dir).map_err(|e| format!("failed to create browser profile dir {}: {e}", profile_dir.display()))?;

    let builder = WebviewBuilder::new(AGENT_BROWSER_LABEL, WebviewUrl::External(parsed)).data_directory(profile_dir);
    window
        .add_child(builder, LogicalPosition::new(x, y), LogicalSize::new(width.max(100.0), height.max(100.0)))
        .map_err(|e| e.to_string())?;

    Ok(normalized)
}

/// Navigate the existing browser WebView without touching its bounds.
/// Fails when the browser has not been opened yet (use [`open_or_navigate`]).
pub fn navigate(app: &AppHandle, url: &str) -> Result<String, String> {
    let normalized = normalize_url(url);
    let parsed = Url::parse(&normalized).map_err(|e| format!("invalid url '{normalized}': {e}"))?;
    get_browser(app)?.navigate(parsed).map_err(|e| e.to_string())?;
    Ok(normalized)
}

/// Sync the child WebView bounds to the React right-pane viewport.
pub fn set_bounds(app: &AppHandle, x: f64, y: f64, width: f64, height: f64) -> Result<(), String> {
    set_bounds_on(&get_browser(app)?, x, y, width, height)
}

/// Evaluate JavaScript inside the browser WebView (e.g. injected AI-cursor
/// overlay scripts, scrolling, or `a11y` snapshot extraction).
pub fn eval_script(app: &AppHandle, script: &str) -> Result<(), String> {
    get_browser(app)?.eval(script.to_string()).map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
async fn eval_with_result(app: &AppHandle, script: &str) -> Result<String, String> {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use webview2_com::ExecuteScriptCompletedHandler;
    use windows_core::{HSTRING, PCWSTR};

    let (sender, receiver) = tokio::sync::oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(sender)));
    let script = script.to_owned();
    get_browser(app)?
        .with_webview(move |platform_webview| {
            let callback_sender = Arc::clone(&sender);
            let handler = ExecuteScriptCompletedHandler::create(Box::new(move |status, json| {
                if let Some(sender) = callback_sender.lock().unwrap().take() {
                    let _ = sender.send(status.map(|()| json).map_err(|error| error.to_string()));
                }
                Ok(())
            }));
            // Tauri runs this closure on the UI thread that owns the controller.
            let result = unsafe {
                platform_webview.controller().CoreWebView2().and_then(|webview| {
                    let script = HSTRING::from(script);
                    webview.ExecuteScript(PCWSTR(script.as_ptr()), &handler)
                })
            };
            if let Err(error) = result {
                if let Some(sender) = sender.lock().unwrap().take() {
                    let _ = sender.send(Err(error.to_string()));
                }
            }
        })
        .map_err(|error| error.to_string())?;

    tokio::time::timeout(Duration::from_secs(10), receiver)
        .await
        .map_err(|_| "Live browser script timed out".to_string())?
        .map_err(|_| "Live browser closed before the script returned".to_string())?
}

#[cfg(not(target_os = "windows"))]
async fn eval_with_result(_app: &AppHandle, _script: &str) -> Result<String, String> {
    Err("Live browser automation requires WebView2 on Windows".into())
}

async fn eval_json(app: &AppHandle, script: &str) -> Result<Value, String> {
    let result = eval_with_result(app, script).await?;
    serde_json::from_str(&result).map_err(|error| format!("Invalid live browser result: {error}"))
}

async fn document_state(app: &AppHandle) -> Result<Value, String> {
    eval_json(app, "({url: location.href, ready: document.readyState, started: performance.timeOrigin})").await
}

/// Capture the live browser WebView as a PNG screenshot.
///
/// Returns `(capture_id, file_path, width, height)` where `file_path` is the
/// saved PNG under `<app_local_data_dir>/captures/<capture_id>.png`.
/// Uses `CoreWebView2::CapturePreview` with PNG format into an in-memory
/// COM `IStream` (`shlwapi::SHCreateMemStream`), then seeks/reads the bytes
/// back out and parses width/height from the IHDR bytes (`16..24`).
///
/// > Only `webview2-com` and `windows-core` are direct dependencies on
/// > Windows, so the `windows` crate (and its `SHCreateMemStream` binding)
/// > is not nameable here. The stream is created via a direct `shlwapi`
/// > FFI link and `CapturePreview` is invoked through the
/// > `ICoreWebView2` vtable to avoid needing the typed
/// > `windows::Win32::System::Com::IStream` parameter type.
#[cfg(target_os = "windows")]
pub(crate) async fn capture_screenshot(
    app: &AppHandle,
) -> Result<(String, String, u32, u32), String> {
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use webview2_com::CapturePreviewCompletedHandler;
    use windows_core::Interface as _;

    #[link(name = "shlwapi", kind = "dylib")]
    unsafe extern "system" {
        fn SHCreateMemStream(pinit: *const c_void, cbinit: u32) -> *mut c_void;
    }

    type StreamRead =
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> windows_core::HRESULT;
    type StreamSeek =
        unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> windows_core::HRESULT;
    type StreamRelease = unsafe extern "system" fn(*mut c_void) -> u32;

    unsafe fn release_stream(raw: *mut c_void) {
        if raw.is_null() {
            return;
        }
        // SAFETY: `raw` is a live COM `IStream` whose vtable begins with
        // `IUnknown` (QueryInterface, AddRef, Release at slots 0..=2).
        unsafe {
            let vtable = *(raw as *const *const *const c_void);
            let release: StreamRelease = std::mem::transmute(*vtable.add(2));
            let _ = release(raw);
        }
    }

    unsafe fn read_stream_bytes(raw: *mut c_void) -> Result<Vec<u8>, String> {
        // SAFETY: the caller owns `raw` and keeps it alive across the reads.
        unsafe {
            let vtable = *(raw as *const *const *const c_void);
            let seek: StreamSeek = std::mem::transmute(*vtable.add(5));
            let read: StreamRead = std::mem::transmute(*vtable.add(3));
            // STREAM_SEEK_SET = 0: rewind to the beginning.
            let hr = seek(raw, 0, 0, std::ptr::null_mut());
            if hr.is_err() {
                return Err(format!("Screenshot stream seek failed (HRESULT {:#x})", hr.0));
            }
            let mut bytes = Vec::new();
            let mut buffer = vec![0u8; 65_536];
            loop {
                let mut read_count: u32 = 0;
                let hr = read(
                    raw,
                    buffer.as_mut_ptr() as *mut c_void,
                    buffer.len() as u32,
                    &mut read_count,
                );
                if hr.is_err() {
                    return Err(format!("Screenshot stream read failed (HRESULT {:#x})", hr.0));
                }
                if read_count == 0 {
                    break;
                }
                bytes.extend_from_slice(&buffer[..read_count as usize]);
                if bytes.len() > 64 * 1024 * 1024 {
                    return Err("Screenshot unexpectedly exceeds 64 MiB".to_string());
                }
            }
            Ok(bytes)
        }
    }

    let _ = get_browser(app)?;
    let _ = eval_script(app, "['__kotoba_cursor__','__apsis_ai_cursor__','__apsis_reticle__'].forEach(id=>{const e=document.getElementById(id);if(e)e.style.visibility='hidden';});");
    tokio::time::sleep(Duration::from_millis(45)).await;
    let capture_id = uuid::Uuid::new_v4().to_string();
    let captures_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("captures");
    std::fs::create_dir_all(&captures_dir)
        .map_err(|e| format!("failed to create captures dir {}: {e}", captures_dir.display()))?;
    let file_path = captures_dir.join(format!("{capture_id}.png"));

    let (sender, receiver) = tokio::sync::oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(sender)));
    let stream_cell: Arc<Mutex<Option<usize>>> = Arc::new(Mutex::new(None));

    let with_sender = Arc::clone(&sender);
    let with_stream_cell = Arc::clone(&stream_cell);
    let with_result = get_browser(app)?.with_webview(move |platform_webview| {
            // SAFETY: the UI thread owns the WebView2 controller; the
            // `shlwapi` entry point needs no COM apartment guarantee.
            let stream_raw = unsafe { SHCreateMemStream(std::ptr::null(), 0) };
            if stream_raw.is_null() {
                if let Some(s) = with_sender.lock().unwrap().take() {
                    let _ = s.send(Err("Failed to create screenshot stream".to_string()));
                }
                return;
            }
            *with_stream_cell.lock().unwrap() = Some(stream_raw as usize);

            let handler_sender = Arc::clone(&with_sender);
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |status| {
                if let Some(s) = handler_sender.lock().unwrap().take() {
                    let _ = s.send(status.map_err(|e| e.to_string()));
                }
                Ok(())
            }));

            // SAFETY: Tauri runs this closure on the UI thread that owns the controller.
            let core = unsafe { platform_webview.controller().CoreWebView2() };
            let core = match core {
                Ok(core) => core,
                Err(error) => {
                    // The async side owns the stream and releases it exactly
                    // once after the completion is observed.
                    if let Some(s) = with_sender.lock().unwrap().take() {
                        let _ = s.send(Err(format!("Failed to get CoreWebView2: {error}")));
                    }
                    return;
                }
            };

            // SAFETY: the vtable pointer and argument pointers are valid for
            // the duration of this synchronous call.
            let result = unsafe {
                let core_raw = core.as_raw();
                let capture = core.vtable().CapturePreview;
                let image_format = webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
                capture(core_raw, image_format, stream_raw, handler.as_raw())
            };
            if result.is_err() {
                if let Some(s) = with_sender.lock().unwrap().take() {
                    let _ = s.send(Err(format!("CapturePreview failed (HRESULT {:#x})", result.0)));
                }
            }
    });
    if let Err(error) = with_result {
        if let Some(raw) = stream_cell.lock().unwrap().take() {
            unsafe { release_stream(raw as *mut c_void) };
        }
        return Err(error.to_string());
    }

    let status = tokio::time::timeout(Duration::from_secs(10), receiver)
        .await
        .map_err(|_| "Screenshot capture timed out".to_string())?
        .map_err(|_| "Screenshot capture closed before finishing".to_string())?;
    let _ = eval_script(app, "['__kotoba_cursor__','__apsis_ai_cursor__','__apsis_reticle__'].forEach(id=>{const e=document.getElementById(id);if(e)e.style.visibility='';});");
    let stream_opt = stream_cell
        .lock()
        .unwrap()
        .take()
        .map(|value| value as *mut c_void)
        .filter(|raw| !raw.is_null());
    if let Err(error) = status {
        if let Some(stream_raw) = stream_opt {
            unsafe { release_stream(stream_raw) };
        }
        return Err(error);
    }
    let stream_raw = stream_opt.ok_or_else(|| "Screenshot stream was not created".to_string())?;
    let png = unsafe { read_stream_bytes(stream_raw) };
    unsafe { release_stream(stream_raw) };
    let png = png?;
    if png.len() < 24 || !png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return Err("Captured image is not a PNG".to_string());
    }
    if png[12] != 73 || png[13] != 72 || png[14] != 68 || png[15] != 82 {
        return Err("Captured PNG is missing its IHDR chunk".to_string());
    }
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    if width == 0 || height == 0 {
        return Err("Captured PNG has invalid dimensions".to_string());
    }
    std::fs::write(&file_path, &png)
        .map_err(|e| format!("Failed to save screenshot to {}: {e}", file_path.display()))?;
    Ok((capture_id, file_path.to_string_lossy().to_string(), width, height))
}

#[cfg(not(target_os = "windows"))]
pub(crate) async fn capture_screenshot(
    _app: &AppHandle,
) -> Result<(String, String, u32, u32), String> {
    Err("Screenshots require WebView2 on Windows".into())
}

/// Load a previously captured screenshot PNG by capture id.
///
/// Rejects ids outside `[a-zA-Z0-9_-]+` so the id can never escape the
/// captures directory (no path separators, dots, or traversal).
pub(crate) fn load_capture_png(app: &AppHandle, capture_id: &str) -> Result<Vec<u8>, String> {
    if capture_id.is_empty()
        || !capture_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Invalid capture id".to_string());
    }
    let captures_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("captures");
    let path = captures_dir.join(format!("{capture_id}.png"));
    std::fs::read(&path).map_err(|e| format!("Failed to load capture '{capture_id}': {e}"))
}

pub(crate) async fn open_live_page(
    app: &AppHandle,
    url: &str,
    open: impl FnOnce(&str),
) -> Result<(Value, bool), String> {
    use std::time::Duration;
    use tokio::time::{sleep, timeout, Instant};

    if !cfg!(target_os = "windows") {
        let page = fetch_public_page(url, open).await?;
        return Ok((serde_json::to_value(page).map_err(|error| error.to_string())?, false));
    }
    let _lock = LIVE_ACTION_LOCK.lock().await;
    let requested = Url::parse(url).map_err(|error| format!("Invalid source URL: {error}"))?;
    public_addresses(&requested).await?;
    let had_webview = get_browser(app).is_ok();
    let previous = timeout(Duration::from_millis(300), document_state(app))
        .await
        .ok()
        .and_then(Result::ok);
    open(requested.as_str());
    sleep(Duration::from_millis(1800)).await;

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_webview = false;
    while Instant::now() < deadline {
        saw_webview |= get_browser(app).is_ok();
        if let Ok(Ok(state)) = timeout(Duration::from_millis(300), document_state(app)).await {
            let current = state["url"].as_str().and_then(|url| Url::parse(url).ok());
            let changed = !had_webview
                || previous.as_ref().is_some_and(|old| state["started"] != old["started"]);
            if let Some(current) = current.filter(|url| {
                matches!(url.scheme(), "http" | "https") && (*url == requested || changed || (url.origin() == requested.origin() && url.path() == requested.path()))
            }) {
                if state["ready"] == "complete" {
                    public_addresses(&current).await?;
                    let page = live_action_on(app, "read", &[], &current).await?;
                    return Ok((page, true));
                }
            }
        }
        sleep(Duration::from_millis(300)).await;
    }
    if saw_webview {
        return Err("The live browser did not finish loading the requested page".into());
    }
    let page = fetch_public_page(requested.as_str(), |_| {}).await?;
    Ok((serde_json::to_value(page).map_err(|error| error.to_string())?, false))
}

pub(crate) async fn live_action(
    app: &AppHandle,
    action: &str,
    args: &[Value],
) -> Result<Value, String> {
    use std::time::Duration;
    use tokio::time::{sleep, Instant};

    let mut lock_guard = LIVE_ACTION_LOCK.lock().await;
    let state = document_state(app).await?;
    let url = state["url"].as_str().and_then(|url| Url::parse(url).ok())
        .ok_or_else(|| "The live browser has no loaded page".to_string())?;
    public_addresses(&url).await?;
    let result = live_action_on(app, action, args, &url).await;

    if action == "click" || action == "type" || action == "clickAt" {
        let navigated = match &result {
            Err(e) if e.contains("navigated") => true,
            Ok(val) if !val.get("page").is_some_and(|page| page.is_object()) => true,
            _ => false,
        };
        if navigated {
            // Release the lock while the navigated page settles, then wait
            // 600ms before re-acquiring it for the follow-up read.
            drop(lock_guard);
            sleep(Duration::from_millis(600)).await;
            lock_guard = LIVE_ACTION_LOCK.lock().await;
            // Wait up to 6s for readyState == "complete" on the new URL.
            let deadline = Instant::now() + Duration::from_secs(6);
            let mut new_url = None;
            while Instant::now() < deadline {
                if let Ok(state) = document_state(app).await {
                    if state["ready"] == "complete" {
                        if let Some(candidate) = state["url"].as_str().and_then(|url| Url::parse(url).ok()) {
                            if matches!(candidate.scheme(), "http" | "https") {
                                new_url = Some(candidate);
                                break;
                            }
                        }
                    }
                }
                sleep(Duration::from_millis(250)).await;
            }
            let new_url = new_url.ok_or_else(|| "The live page navigated but the new page did not finish loading".to_string())?;
            public_addresses(&new_url).await?;
            let page = live_action_on(app, "read", &[], &new_url).await?;
            return Ok(serde_json::json!({ "clicked": action == "click" || action == "clickAt", "typed": action == "type", "navigated": true, "page": page }));
        }
    }
    result
}

pub(crate) async fn read_current_page(app: &AppHandle) -> Result<Value, String> {
    use std::time::Duration;
    use tokio::time::{sleep, Instant};

    let _lock = LIVE_ACTION_LOCK.lock().await;
    let deadline = Instant::now() + Duration::from_secs(6);
    let url = loop {
        if let Ok(state) = document_state(app).await {
            if state["ready"] == "complete" {
                if let Some(candidate) = state["url"].as_str().and_then(|url| Url::parse(url).ok()) {
                    if matches!(candidate.scheme(), "http" | "https") {
                        break candidate;
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("The live page did not finish loading".into());
        }
        sleep(Duration::from_millis(250)).await;
    };
    public_addresses(&url).await?;
    live_action_on(app, "read", &[], &url).await
}

pub(crate) async fn wait_and_read(app: &AppHandle, seconds: u64) -> Result<Value, String> {
    use std::time::Duration;

    tokio::time::sleep(Duration::from_secs(seconds.clamp(1, 20))).await;
    read_current_page(app).await
}

async fn live_action_on(
    app: &AppHandle,
    action: &str,
    args: &[Value],
    url: &Url,
) -> Result<Value, String> {
    use std::time::Duration;
    use tokio::time::{sleep, timeout};

    let action = serde_json::to_string(action).map_err(|error| error.to_string())?;
    let args = serde_json::to_string(args).map_err(|error| error.to_string())?;
    let expected = serde_json::to_string(&format!(
        "{}{}",
        url.origin().ascii_serialization(),
        url.path()
    ))
    .map_err(|error| error.to_string())?;
    let id = serde_json::to_string(&uuid::Uuid::new_v4().to_string()).map_err(|error| error.to_string())?;
    let start = format!(
        "(() => {{ if ((location.origin + location.pathname) !== {expected}) return false; {LIVE_BROWSER_RUNTIME}\n\
         return window.__kotobaAgent.start({id}, {action}, {args}); }})()"
    );
    if eval_json(app, &start).await? != true {
        return Err("Could not start the action on the current live page".into());
    }

    // ExecuteScript serializes immediate results. The page keeps the result
    // while its animation runs, and commits clicks or form submissions in the
    // final synchronous script so navigation cannot discard the pending result.
    let take = format!("window.__kotobaAgent?.take({id}) ?? null");
    timeout(Duration::from_secs(25), async {
        loop {
            sleep(Duration::from_millis(75)).await;
            let result = eval_json(app, &take).await?;
            match result["state"].as_str() {
                Some("pending") => {}
                Some("done") => return Ok(result["value"].clone()),
                Some("error") => {
                    return Err(result["error"].as_str().unwrap_or("Live browser action failed").to_string());
                }
                _ => return Err("The live page navigated before the action finished".into()),
            }
        }
    })
    .await
    .map_err(|_| "Live browser action timed out".to_string())?
}

const LIVE_BROWSER_RUNTIME: &str = r###"
if (!window.__kotobaAgent) {
  window.__kotobaAgent = (() => {
    const interactive = 'a[href], button, input:not([type="hidden"]), textarea, select, [role="button"], [role="tab"], [role="checkbox"], [role="option"], [role="menuitem"], [role="listbox"], [role="switch"], [role="slider"], [role="combobox"], summary, [tabindex]:not([tabindex="-1"]), [data-testid], [aria-label]';
    const skip = 'nav, header, footer, aside, script, style, noscript, svg, iframe, [hidden], [aria-hidden="true"], [id*="ad-slot"], [class*="ad-slot"], [id*="ad-container"], [class*="ad-container"], [id*="ad-banner"], [class*="ad-banner"], [id*="advert"], [class*="advert"], [id*="sponsored"], [class*="sponsored"], [id*="taboola"], [class*="taboola"], [id*="outbrain"], [class*="outbrain"], [id*="criteo"], [class*="criteo"], [id*="cookie"], [class*="cookie"], [id*="consent"], [class*="consent"], [id*="gdpr"], [class*="gdpr"], [id*="newsletter"], [class*="newsletter"]';
    const textInput = 'textarea, input:not([type]), input:is([type="text"], [type="search"], [type="email"], [type="url"], [type="tel"], [type="number"])';
    const clean = text => String(text || '').replace(/\s+/g, ' ').trim();
    // Tiny cosmetic ad-hiding rule injected once per page: hides known ad/
    // tracker containers so they never confuse the LLM. Display:none only
    // (never DOM removal), so page behaviour is unchanged.
    (function injectAdHide(){
      if (document.querySelector('style[data-kotoba-adhide]')) return;
      const style = document.createElement('style');
      style.setAttribute('data-kotoba-adhide', '1');
      style.textContent = '[class*="ad-slot"],[class*="ad-container"],[class*="ad-banner"],[class*="advert"],[class*="sponsored"],[class*="taboola"],[class*="outbrain"],[class*="criteo"],iframe[src*="doubleclick"],iframe[src*="googlesyndication"],iframe[src*="taboola"],iframe[src*="outbrain"],[id*="cookie-banner"],[class*="cookie-banner"],[class*="consent"],[class*="gdpr"]{display:none!important;visibility:hidden!important;height:0!important;min-height:0!important;overflow:hidden!important}';
      (document.head || document.documentElement).appendChild(style);
    })();
    const content = () => document.querySelector('article, main, [role="main"]') || document.body;
    const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
    const inViewport = rect => rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth;
    const visible = el => el?.isConnected && !el.closest('[inert]') &&
      el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
      el.getBoundingClientRect().width > 0 && el.getBoundingClientRect().height > 0;
    const enabled = el => visible(el) && !el.matches(':disabled, [aria-disabled="true"]');
    const labels = el => [
      el.getAttribute('aria-label'), el.innerText, (el.matches('input[type="checkbox"],input[type="radio"]') ? (el.labels?.[0]?.innerText || el.closest('label')?.innerText || el.parentElement?.innerText || '') : ''), el.getAttribute('placeholder'),
      el.matches('input[type="submit"],input[type="button"]') ? el.value : '',
      el.getAttribute('title'), el.getAttribute('name')
    ].map(clean).filter(Boolean);
    const labelFor = el => labels(el)[0] || el.localName;
    const styles = (el, values) => Object.assign(el.style, values);
    const waitForScroll = async position => {
      let previous = position();
      let stable = 0;
      for (let elapsed = 0; elapsed < 1200; elapsed += 50) {
        await delay(50);
        const next = position();
        stable = next === previous ? stable + 1 : 0;
        if (stable >= 3) break;
        previous = next;
      }
    };

    const cursor = document.createElement('div');
    cursor.id = '__kotoba_cursor__';
    cursor.setAttribute('aria-hidden', 'true');
    cursor.setAttribute('popover', 'manual');
    styles(cursor, {
      all: 'initial', position: 'fixed', inset: '0 auto auto 0', zIndex: '2147483647',
      margin: '0', padding: '0', border: '0', overflow: 'visible', background: 'transparent',
      pointerEvents: 'none', transform: 'translate(24px, 24px)',
      transition: 'transform 420ms cubic-bezier(0.22, 1, 0.36, 1)'
    });
    const shadow = cursor.attachShadow({ mode: 'closed' });
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('width', '24');
    svg.setAttribute('height', '28');
    svg.setAttribute('viewBox', '0 0 24 28');
    const pointer = document.createElementNS(svg.namespaceURI, 'path');
    pointer.setAttribute('d', 'M2 2 L2 22 L8 17 L12 26 L16 24 L12 15 L21 14 Z');
    pointer.setAttribute('fill', '#B982F6');
    pointer.setAttribute('stroke', '#11192B');
    pointer.setAttribute('stroke-width', '1.5');
    pointer.setAttribute('stroke-linejoin', 'round');
    svg.append(pointer);
    const badge = document.createElement('span');
    styles(badge, {
      position: 'absolute', left: '20px', top: '18px', borderRadius: '4px',
      background: '#11192B', color: '#B982F6', border: '1px solid #B982F6',
      padding: '3px 6px', whiteSpace: 'nowrap', font: '600 11px system-ui'
    });
    shadow.append(svg, badge);

    async function moveTo(x, y, label) {
      if (!cursor.isConnected) {
        document.documentElement.append(cursor);
        // The top layer keeps the cursor visible over modal cookie dialogs.
        cursor.showPopover();
        // Give the first move a rendered starting position.
        cursor.getBoundingClientRect();
        await delay(30);
      }
      x = Math.max(0, Math.min(innerWidth - 4, x));
      y = Math.max(0, Math.min(innerHeight - 4, y));
      badge.textContent = 'Apsis · ' + label;
      if (x > innerWidth - 142) {
        badge.style.left = 'auto';
        badge.style.right = '2px';
      } else {
        badge.style.left = '20px';
        badge.style.right = 'auto';
      }
      badge.style.top = y > innerHeight - 42 ? '-24px' : '18px';
      cursor.style.transform = `translate(${x}px, ${y}px)`;
      await delay(430);
    }

    async function pointAt(rect, label) {
      const left = Math.max(0, rect.left);
      const right = Math.min(innerWidth, rect.right);
      const top = Math.max(0, rect.top);
      const bottom = Math.min(innerHeight, rect.bottom);
      await moveTo((left + right) / 2, (top + bottom) / 2, label);
    }

    function ripple() {
      const ring = document.createElement('span');
      styles(ring, {
        position: 'fixed', left: '2px', top: '2px', width: '26px', height: '26px',
        boxSizing: 'border-box', border: '2px solid #B982F6', borderRadius: '50%'
      });
      shadow.prepend(ring);
      const animation = ring.animate([
        { transform: 'translate(-50%, -50%) scale(.35)', opacity: 1 },
        { transform: 'translate(-50%, -50%) scale(1.4)', opacity: 0 }
      ], 350);
      animation.onfinish = () => ring.remove();
    }

    function* textNodes(root) {
      if (!root || root.closest(skip)) return;
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
        acceptNode(node) {
          if (node.nodeType === Node.TEXT_NODE) return NodeFilter.FILTER_ACCEPT;
          if (node.matches(skip) || getComputedStyle(node).display === 'none') return NodeFilter.FILTER_REJECT;
          return NodeFilter.FILTER_SKIP;
        }
      });
      while (walker.nextNode()) {
        const node = walker.currentNode;
        const parent = node.parentElement;
        if (node.data.trim() && parent.checkVisibility({
          checkOpacity: true, checkVisibilityCSS: true, contentVisibilityAuto: false
        })) yield node;
      }
    }

    let references = [];
    function extractPage() {
      const viewport = [];
      const body = [];
      let visibleLength = 0;
      let bodyLength = 0;
      const range = document.createRange();
      for (const node of textNodes(content())) {
        const text = clean(node.data);
        range.selectNodeContents(node);
        if (Array.from(range.getClientRects()).some(inViewport)) {
          if (visibleLength < 10000) {
            viewport.push(text);
            visibleLength += text.length + 1;
          }
        } else if (bodyLength < 10000) {
          body.push(text);
          bodyLength += text.length + 1;
        }
      }
      const visibleText = viewport.join(' ').slice(0, 10000);
      const seenElements = new Set();
      const candidates = [];
      for (const el of document.querySelectorAll(interactive)) {
        if (!seenElements.has(el) && enabled(el)) {
          seenElements.add(el);
          candidates.push(el);
        }
      }
      // Visible clickable elements that only signal via computed cursor.
      for (const el of document.querySelectorAll('div, span, li, td, th, label')) {
        if (seenElements.has(el) || !enabled(el)) continue;
        try {
          if (getComputedStyle(el).cursor === 'pointer') {
            seenElements.add(el);
            candidates.push(el);
          }
        } catch (_) {
          // Style access can fail on detached or synthetic nodes.
        }
      }
      const rank = el => {
        if (!inViewport(el.getBoundingClientRect())) return 2;
        if (el.matches(textInput)) return 0;
        return el.closest('dialog, [role="dialog"], [aria-modal="true"]') ? 0 : 1;
      };
      const ranked = candidates.map(el => ({ el, rank: rank(el) }));
      ranked.sort((a, b) => a.rank - b.rank);
      for (const el of references) el.removeAttribute('data-kotoba-ref');
      references = ranked.slice(0, 50).map(({ el }) => el);
      const elements = references.map((el, index) => {
        const ref = index + 1;
        el.setAttribute('data-kotoba-ref', String(ref));
        return {
          ref, tag: el.localName, text: labelFor(el).slice(0, 160), href: el.href || null,
          role: el.getAttribute('role') || null,
          checked: el.getAttribute('aria-checked')
            ?? (typeof el.checked === 'boolean' ? String(el.checked) : null),
          pressed: el.getAttribute('aria-pressed')
            ?? (typeof el.pressed === 'boolean' ? String(el.pressed) : null),
          expanded: el.getAttribute('aria-expanded')
            ?? (typeof el.expanded === 'boolean' ? String(el.expanded) : null)
        };
      });
      const fullText = [...viewport, ...body].join(' ').slice(0, 10000);
      const gateText = (document.title + ' ' + fullText).toLowerCase();
      const requires_human_verification = gateText.includes('captcha') || gateText.includes('verify you are human') || gateText.includes('are you human') || gateText.includes('recaptcha') || gateText.includes('hcaptcha') || gateText.includes('turnstile') || gateText.includes('cloudflare') || gateText.includes('checking your browser') || gateText.includes('security check');
      const needs_live_browser = !requires_human_verification && fullText.length < 180;
      return {
        url: location.href, title: document.title || location.href,
        scrollY, scrollHeight: document.scrollingElement?.scrollHeight || 0,
        viewportHeight: innerHeight, viewportText: visibleText,
        text: fullText, elements, needs_live_browser, requires_human_verification
      };
    }

    function find(target, selector) {
      const accepts = el => enabled(el) && (!selector || el.matches(selector));
      const ref = /^#?([1-9]\d*)$/.exec(target);
      if (ref) return references[Number(ref[1]) - 1] && accepts(references[Number(ref[1]) - 1])
        ? references[Number(ref[1]) - 1] : null;
      const name = clean(target).toLowerCase();
      const candidates = Array.from(document.querySelectorAll(selector || interactive)).filter(accepts);
      const matches = candidates.map(el => ({ el, labels: labels(el).map(text => text.toLowerCase()) }));
      const exact = matches.find(item => item.labels.includes(name));
      if (exact) return exact.el;
      try {
        const selected = Array.from(document.querySelectorAll(target)).find(accepts);
        if (selected) return selected;
      } catch (_) {
        // Visible text need not be a valid selector.
      }
      const partial = matches.find(item => item.labels.some(text => text.includes(name)))?.el;
      if (partial) return partial;
      if (!selector) {
        const all = Array.from(document.querySelectorAll('label, span, div, li, p, td, th, summary, [role]')).filter(el => {
          if (!enabled(el)) return false;
          const txt = clean(el.innerText);
          return txt.length > 0 && txt.length <= 80 && txt.toLowerCase().includes(name);
        });
        all.sort((a, b) => {
          const aExact = clean(a.innerText).toLowerCase() === name ? 0 : 1;
          const bExact = clean(b.innerText).toLowerCase() === name ? 0 : 1;
          if (aExact !== bExact) return aExact - bExact;
          const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
          return (ra.width * ra.height) - (rb.width * rb.height);
        });
        if (all[0]) return all[0];
      }
      return null;
    }

    async function aim(el, label) {
      if (!el) throw new Error('No matching visible element on this page');
      el.scrollIntoView({ behavior: 'smooth', block: 'center', inline: 'nearest' });
      await waitForScroll(() => {
        const rect = el.getBoundingClientRect();
        return `${rect.x},${rect.y}`;
      });
      await pointAt(el.getBoundingClientRect(), label);
    }

    async function read() {
      const root = content();
      const heading = root?.querySelector('h1, h2, [role="heading"]');
      const rect = heading?.getBoundingClientRect();
      if (rect && inViewport(rect)) await pointAt(rect, 'Reading');
      else await moveTo(innerWidth * .55, innerHeight * .25, 'Reading');
      return extractPage();
    }

    async function scroll(direction, amount) {
      await moveTo(innerWidth * .77, innerHeight * .52, 'Scrolling');
      const delta = amount ?? Math.round(innerHeight * .8);
      const beforeY = window.scrollY;
      if (direction === 'top' || direction === 'bottom') {
        const bottom = document.scrollingElement?.scrollHeight || 0;
        window.scrollTo({ top: direction === 'top' ? 0 : bottom, behavior: 'smooth' });
      } else {
        window.scrollBy({ top: direction === 'up' ? -delta : delta, behavior: 'smooth' });
      }
      await waitForScroll(() => window.scrollY);
      if (window.scrollY === beforeY) {
        let best = null;
        let bestArea = 0;
        for (const el of document.querySelectorAll('*')) {
          if (!el.isConnected) continue;
          let overflowY;
          try { overflowY = getComputedStyle(el).overflowY; } catch (_) { continue; }
          if (overflowY !== 'auto' && overflowY !== 'scroll') continue;
          if (!(el.scrollHeight > el.clientHeight + 20)) continue;
          if (!visible(el)) continue;
          const rect = el.getBoundingClientRect();
          if (!inViewport(rect)) continue;
          const area = rect.width * rect.height;
          if (area > bestArea) { bestArea = area; best = el; }
        }
        if (best) {
          if (direction === 'top') {
            best.scrollTo({ top: 0, behavior: 'smooth' });
          } else if (direction === 'bottom') {
            best.scrollTo({ top: best.scrollHeight, behavior: 'smooth' });
          } else {
            best.scrollBy({ top: direction === 'up' ? -delta : delta, behavior: 'smooth' });
          }
          await waitForScroll(() => best.scrollTop);
        }
      }
      return extractPage();
    }

    async function click(target, defer = false) {
      const el = find(target);
      await aim(el, 'Clicking');
      ripple();
      // Let the ring paint before a link can navigate away.
      await delay(85);
      const commit = () => {
        if (!enabled(el) || typeof el.click !== 'function') throw new Error('The click target is no longer available');
        const label = labelFor(el).slice(0, 160);
        const navigates = (el instanceof HTMLAnchorElement && Boolean(el.href))
          || ((el instanceof HTMLButtonElement || el instanceof HTMLInputElement)
            && el.type === 'submit' && Boolean(el.form));
        el.click();
        // Navigating clicks return immediately so the synchronous take()
        // result is not discarded by the unload; in-page clicks settle
        // 400ms so SPA DOM updates land before page extraction.
        return navigates ? { clicked: true, label } : { clicked: true, label, __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await delay(400);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function clickAt(x, y, defer = false) {
      x = Math.max(0, Math.min(innerWidth - 1, x));
      y = Math.max(0, Math.min(innerHeight - 1, y));
      await moveTo(x, y, 'Clicking');
      ripple();
      await delay(85);
      const commit = () => {
        const el = document.elementFromPoint(x, y);
        if (!el) throw new Error('No element at click coordinates');
        const init = { bubbles: true, cancelable: true, clientX: x, clientY: y };
        el.dispatchEvent(new PointerEvent('pointerdown', init));
        el.dispatchEvent(new MouseEvent('mousedown', init));
        el.dispatchEvent(new PointerEvent('pointerup', init));
        el.dispatchEvent(new MouseEvent('mouseup', init));
        el.dispatchEvent(new MouseEvent('click', init));
        el.click?.();
        return { clicked: true, x, y, label: labelFor(el), __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await delay(400);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function type(target, value, submit, defer = false) {
      const el = find(target, textInput);
      await aim(el, 'Typing');
      const commit = () => {
        if (!enabled(el) || el.readOnly) throw new Error('The input is no longer editable');
        const label = labelFor(el).slice(0, 160);
        const prototype = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        el.focus({ preventScroll: true });
        Object.getOwnPropertyDescriptor(prototype, 'value').set.call(el, value);
        el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, data: value, inputType: 'insertText' }));
        const lastKey = value.length ? value[value.length - 1] : 'Unidentified';
        el.dispatchEvent(new KeyboardEvent('keydown', { key: lastKey, bubbles: true, composed: true }));
        el.dispatchEvent(new KeyboardEvent('keyup', { key: lastKey, bubbles: true, composed: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        if (submit) {
          const enter = { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true, composed: true };
          const shouldSubmit = el.dispatchEvent(new KeyboardEvent('keydown', enter));
          el.dispatchEvent(new KeyboardEvent('keyup', enter));
          if (shouldSubmit) el.form?.requestSubmit();
        }
        // Submitting forms may navigate away; return immediately so the
        // synchronous take() result survives. Plain typing settles 400ms
        // so SPA DOM updates land before page extraction.
        return submit ? { typed: true, label } : { typed: true, label, __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await delay(400);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function wait(seconds) {
      const secs = Math.max(1, Math.min(20, Math.floor(Number(seconds) || 1)));
      await moveTo(innerWidth * .55, innerHeight * .25, `Waiting… ${secs}s`);
      await delay(secs * 1000);
      return extractPage();
    }

    async function highlight(phrase) {
      const escaped = phrase.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const pattern = new RegExp(escaped.replace(/\s+/g, '\\s+'), 'iu');
      for (const node of textNodes(content())) {
        const match = pattern.exec(node.data);
        if (!match) continue;
        const range = document.createRange();
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        node.parentElement.scrollIntoView({ behavior: 'smooth', block: 'center' });
        await waitForScroll(() => {
          const rect = range.getBoundingClientRect();
          return `${rect.x},${rect.y}`;
        });
        await pointAt(range.getBoundingClientRect(), 'Highlighting');
        if (!node.isConnected || pattern.exec(node.data)?.index !== match.index) {
          throw new Error('The matching passage changed before it could be highlighted');
        }
        const mark = document.createElement('mark');
        styles(mark, {
          background: 'rgba(185, 130, 246, 0.28)', outline: '1px solid #B982F6',
          borderRadius: '2px', color: 'inherit'
        });
        range.surroundContents(mark);
        return { highlighted: true, text: clean(match[0]) };
      }
      throw new Error('The phrase was not found in the visible article text');
    }

    const actions = { read, scroll, click, clickAt, type, highlight, wait };
    const results = new Map();
    function failure(error) {
      return { state: 'error', error: String(error?.message || error) };
    }
    function start(id, action, args) {
      if (!Object.hasOwn(actions, action)) return false;
      results.set(id, { state: 'pending' });
      const actionArgs = action === 'click' || action === 'type' || action === 'clickAt' ? [...args, true] : args;
      Promise.resolve().then(() => actions[action](...actionArgs)).then(
        value => results.set(id, { state: 'done', value }),
        error => results.set(id, failure(error))
      );
      setTimeout(() => results.delete(id), 30000);
      return true;
    }
    function take(id) {
      const result = results.get(id);
      if (!result || result.state === 'pending') return result;
      if (result.state === 'settling') {
        if (Date.now() < result.readyAt) return { state: 'pending' };
        results.delete(id);
        try {
          return { state: 'done', value: { ...result.value, page: extractPage() } };
        } catch (error) {
          return failure(error);
        }
      }
      results.delete(id);
      try {
        if (typeof result.value === 'function') {
          const value = result.value();
          // Deferred SPA commits settle 400ms so DOM updates land before
          // the page snapshot; take() stays synchronous for polling.
          if (value && value.__settle) {
            const { __settle, ...rest } = value;
            results.set(id, { state: 'settling', readyAt: Date.now() + 400, value: rest });
            return { state: 'pending' };
          }
          result.value = value;
        }
        return result;
      } catch (error) {
        return failure(error);
      }
    }
    return { moveTo, extractPage, scroll, click, clickAt, type, highlight, wait, start, take };
  })();
}
"###;

/// Hide the native child WebView (used when closing the browser pane or
/// opening a React modal over it, so WebView2 never covers React modals).
/// A no-op when the browser is not open.
pub fn hide_browser(app: &AppHandle) -> Result<(), String> {
    if let Some(webview) = app.get_webview(AGENT_BROWSER_LABEL) {
        webview.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Close (destroy) the native child WebView. A no-op when not open.
pub fn close_browser(app: &AppHandle) -> Result<(), String> {
    if let Some(webview) = app.get_webview(AGENT_BROWSER_LABEL) {
        webview.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Reader fetch: return a [`PageSnapshot`] for `url`.
///
/// - `kotoba://demo/sleep-study` returns a deterministic offline snapshot
///   (used by QA; never touches the network).
/// - `about:blank` returns an empty snapshot.
/// - `http://` / `https://` URLs are fetched with `reqwest` (8s timeout);
///   the `<title>`, stripped body text (up to 4,000 chars), and the top 12
///   `<a href>` links are extracted.
pub async fn fetch_page_markdown(url: &str) -> Result<PageSnapshot, String> {
    let normalized = normalize_url(url);

    if normalized == DEMO_SLEEP_STUDY_URL {
        return Ok(demo_snapshot());
    }
    if normalized.eq_ignore_ascii_case("about:blank") {
        return Ok(PageSnapshot {
            url: normalized,
            title: "about:blank".to_string(),
            excerpt: String::new(),
            links: Vec::new(),
            needs_live_browser: false,
            requires_human_verification: false,
        });
    }
    if !(normalized.starts_with("http://") || normalized.starts_with("https://")) {
        return Err(format!(
            "unsupported url '{normalized}' for reader fetch (only http:// and https:// can be fetched)"
        ));
    }
    if is_ad_tracker_url(&normalized) {
        return Err("Blocked ad/tracker URL".into());
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent("Kotoba Reader/1.0")
        .build()
        .map_err(|e| format!("http client error: {e}"))?;

    let response = client
        .get(&normalized)
        .send()
        .await
        .map_err(|e| format!("request failed for '{normalized}': {e}"))?;
    if is_ad_tracker_url(response.url().as_str()) {
        return Err("Blocked ad/tracker redirect".into());
    }
    if !response.status().is_success() {
        return Err(format!("request for '{normalized}' failed with status {}", response.status()));
    }
    let html = response.text().await.map_err(|e| format!("failed to read body of '{normalized}': {e}"))?;

    Ok(snapshot_from_html(&normalized, &html))
}

async fn public_addresses(url: &Url) -> Result<Vec<std::net::SocketAddr>, String> {
    use std::net::IpAddr;

    fn is_public(ip: IpAddr) -> bool {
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
                    || (a == 100 && (64..=127).contains(&b))
                    || (a == 198 && (18..=19).contains(&b))
                    || (a == 192 && b == 0 && c == 0))
            }
            IpAddr::V6(ip) => {
                let [first, second, ..] = ip.segments();
                first & 0xe000 == 0x2000
                    && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                    && first != 0x2002
            }
        }
    }

    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
        || !matches!(url.port_or_known_default(), Some(80 | 443))
    {
        return Err("Use a public HTTP or HTTPS URL without credentials".into());
    }
    let host = url.host().ok_or_else(|| "Source URL has no host".to_string())?;
    let port = url.port_or_known_default().expect("checked above");
    match host {
        url::Host::Domain(domain) => {
            let addresses: Vec<_> = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                tokio::net::lookup_host((domain, port)),
            )
            .await
            .map_err(|_| "Source host lookup timed out".to_string())?
            .map_err(|error| format!("Could not resolve source host: {error}"))?
            .collect();
            if addresses.is_empty() || addresses.iter().any(|address| !is_public(address.ip())) {
                return Err("Source host must resolve to public addresses".into());
            }
            Ok(addresses)
        }
        url::Host::Ipv4(ip) if !is_public(ip.into()) => Err("Source address must be public".into()),
        url::Host::Ipv6(ip) if !is_public(ip.into()) => Err("Source address must be public".into()),
        _ => Ok(Vec::new()),
    }
}

/// Resolve and pin each redirect target before fetching a public page.
pub(crate) async fn fetch_public_page(
    url: &str,
    open: impl FnOnce(&str),
) -> Result<PageSnapshot, String> {
    use std::time::Duration;

    async fn fetch(url: &str, open: impl FnOnce(&str)) -> Result<PageSnapshot, String> {
        let mut url = Url::parse(url).map_err(|e| format!("Invalid source URL: {e}"))?;
        if is_ad_tracker_url(url.as_str()) {
            return Err("Blocked ad/tracker URL".into());
        }
        for _ in 0..6 {
            let addresses = public_addresses(&url).await?;
            let mut client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .user_agent("Kotoba Reader/1.0");
            if let Some(domain) = url.domain() {
                client = client.resolve_to_addrs(domain, &addresses);
            }
            let mut response = client
                .build()
                .map_err(|e| e.to_string())?
                .get(url.clone())
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if response.status().is_redirection() {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| "Redirect has no destination".to_string())?;
                url = url
                    .join(location)
                    .map_err(|e| format!("Invalid redirect destination: {e}"))?;
                if is_ad_tracker_url(url.as_str()) {
                    return Err("Blocked ad/tracker redirect".into());
                }
                continue;
            }
            open(url.as_str());
            if !response.status().is_success() {
                return Err(format!("Source returned HTTP {}", response.status()));
            }
            let mut body = Vec::new();
            const MAX_BYTES: usize = 1_048_576;
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                body.extend_from_slice(&chunk[..chunk.len().min(MAX_BYTES - body.len())]);
                if body.len() == MAX_BYTES {
                    break;
                }
            }
            return Ok(snapshot_from_html(
                url.as_str(),
                &String::from_utf8_lossy(&body),
            ));
        }
        Err("Source redirected too many times".into())
    }
    tokio::time::timeout(Duration::from_secs(15), fetch(url, open))
        .await
        .map_err(|_| "Source request timed out".to_string())?
}

fn demo_snapshot() -> PageSnapshot {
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

fn snapshot_from_html(url: &str, html: &str) -> PageSnapshot {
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
    let excerpt = truncate_chars(&text, 4_000);
    let links = extract_links(content, url);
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
fn strip_html(html: &str) -> String {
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

/// Extract up to 12 `<a href>` links, resolving relative hrefs against `base_url`.
fn extract_links(html: &str, base_url: &str) -> Vec<PageLink> {
    let mut links = Vec::new();
    let mut cursor = 0usize;
    while links.len() < 12 {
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
        if href.is_empty() || href.starts_with('#') && href.len() == 1 {
            continue;
        }
        let resolved = match (Url::parse(base_url), Url::parse(base_url).and_then(|b| b.join(href))) {
            (Ok(_), Ok(joined)) => joined.to_string(),
            _ => href.to_string(),
        };
        // Never surface ad/tracker destinations as page links.
        if is_ad_tracker_url(&resolved) {
            continue;
        }
        links.push(PageLink { text: if text.is_empty() { resolved.clone() } else { text }, href: resolved });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_url_prepends_https_when_missing_scheme() {
        assert_eq!(normalize_url("example.com"), "https://example.com");
        assert_eq!(normalize_url("http://example.com"), "http://example.com");
        assert_eq!(normalize_url("https://example.com/page"), "https://example.com/page");
        assert_eq!(normalize_url("about:blank"), "about:blank");
        assert_eq!(normalize_url("kotoba://demo/sleep-study"), "kotoba://demo/sleep-study");
        assert_eq!(normalize_url(""), "about:blank");
    }

    #[tokio::test]
    async fn fetch_demo_sleep_study_offline() {
        let snapshot = fetch_page_markdown("kotoba://demo/sleep-study").await.expect("demo fetch should succeed offline");
        assert_eq!(snapshot.url, "kotoba://demo/sleep-study");
        assert!(snapshot.title.to_lowercase().contains("sleep"), "title was: {}", snapshot.title);
        assert!(!snapshot.excerpt.is_empty(), "expected a non-empty demo excerpt");
        assert!(snapshot.links.len() >= 2, "expected demo links, got {:?}", snapshot.links);
        // Deterministic: a second call returns the same snapshot.
        let again = fetch_page_markdown("kotoba://demo/sleep-study").await.expect("demo fetch should be deterministic");
        assert_eq!(snapshot.title, again.title);
        assert_eq!(snapshot.excerpt, again.excerpt);
        assert_eq!(snapshot.links.len(), again.links.len());
    }

    #[tokio::test]
    async fn fetch_about_blank_is_empty() {
        let snapshot = fetch_page_markdown("about:blank").await.expect("about:blank should succeed");
        assert_eq!(snapshot.url, "about:blank");
        assert!(snapshot.excerpt.is_empty());
        assert!(snapshot.links.is_empty());
    }

    #[tokio::test]
    async fn fetch_rejects_unknown_schemes_without_network() {
        assert!(fetch_page_markdown("ftp://example.com/file").await.is_err());
        assert!(fetch_page_markdown("javascript:alert(1)").await.is_err());
    }

    #[test]
    fn snapshot_from_html_extracts_title_excerpt_and_links() {
        let html = r#"
            <html><head><title>Example &amp; Co</title><style>body{margin:0}</style></head>
            <body><script>var x = 1 < 2;</script><p>Hello <b>world</b> &amp; friends.</p>
            <a href="/about">About us</a><a HREF="https://example.com/docs">Docs</a><a href='../top'>Top</a>
            </body></html>
        "#;
        let snapshot = snapshot_from_html("https://example.com/guide", html);
        assert_eq!(snapshot.title, "Example & Co");
        assert!(snapshot.excerpt.contains("Hello world"), "excerpt was: {}", snapshot.excerpt);
        assert!(snapshot.excerpt.contains("friends."), "excerpt was: {}", snapshot.excerpt);
        assert!(!snapshot.excerpt.contains("var x"), "script body must be stripped: {}", snapshot.excerpt);
        assert_eq!(snapshot.links.len(), 3);
        assert_eq!(snapshot.links[0].text, "About us");
        assert_eq!(snapshot.links[0].href, "https://example.com/about");
        assert_eq!(snapshot.links[1].href, "https://example.com/docs");
        assert_eq!(snapshot.links[2].href, "https://example.com/top");
    }

    #[test]
    fn strip_html_removes_script_and_style_blocks() {
        let text = strip_html("<p>Keep me</p><script>drop(</script><style>.x{}</style><p>And me</p>");
        assert_eq!(text, "Keep me And me");
    }

    #[test]
    fn snapshot_prefers_article_and_excludes_nested_chrome() {
        let snapshot = snapshot_from_html("https://example.com/paper", r#"
            <head><title>Research</title></head><body>
            <nav><nav>Nested menu</nav>Primary menu</nav>
            <main><p>Site introduction</p>
                <!-- <article>Ignored article</article> -->
                <ARTICLE title="data > 0">
                    <header>Article toolbar</header><p>Abstract &amp; methods</p>
                    <aside>Related articles</aside><svg><title>Icon</title></svg>
                    <noscript>Enable scripts</noscript><footer>Article footer</footer>
                    <a href="/results">Results</a>
                </ARTICLE>
            </main><footer>Site footer</footer></body>
        "#);
        assert_eq!(snapshot.title, "Research");
        assert_eq!(snapshot.excerpt, "Abstract & methods Results");
        assert_eq!(snapshot.links.len(), 1);
        assert_eq!(snapshot.links[0].href, "https://example.com/results");
    }

    #[test]
    fn snapshot_uses_main_when_there_is_no_article() {
        let snapshot = snapshot_from_html(
            "https://example.com/report",
            "<body><header>Banner</header><p>Outside</p><main><p>Report findings</p></main></body>",
        );
        assert_eq!(snapshot.excerpt, "Report findings");
    }

    #[test]
    fn ad_tracker_url_blocks_known_domains_and_subdomains() {
        assert!(is_ad_tracker_url("https://www.google-analytics.com/g/collect"));
        assert!(is_ad_tracker_url("https://stats.doubleclick.net/imp"));
        assert!(is_ad_tracker_url("https://www.taboola.com/"));
        assert!(!is_ad_tracker_url("https://en.wikipedia.org/wiki/Sleep"));
        assert!(!is_ad_tracker_url("") );
    }

    #[test]
    fn human_verification_detector_flags_gates_only() {
        assert!(detect_human_verification("Checking your browser", "Please wait while we check your browser.", "checking your browser"));
        assert!(detect_human_verification("", "Please verify you are human to continue.", "verify you are human"));
        assert!(!detect_human_verification("Sleep study", "Sleep duration predicts recall and performance.", "<article>sleep study</article>"));
    }

    #[test]
    fn spa_shell_detector_flags_tiny_js_pages() {
        assert!(detect_spa_shell("Loading", "<div id=\"root\"></div><script>enable javascript</script>"));
        assert!(detect_spa_shell("", "<div id=\"__next\"></div>"));
        assert!(!detect_spa_shell("A full article with real body text that exceeds the threshold for shells and should be treated as static content.", "<article>content</article>"));
    }

    #[test]
    fn snapshot_strips_ads_and_blocks_ad_links() {
        let snapshot = snapshot_from_html("https://example.com/story", r#"
            <head><title>Real story</title></head><body>
            <div class="ad-container">BUY NOW SPAM</div>
            <div class="cookie-banner">We use cookies, accept?</div>
            <article><p>Real article body text stays here.</p>
            <a href="https://www.google-analytics.com/collect">tracker</a>
            <a href="https://example.com/next">Next</a></article>
            </body>
        "#);
        assert_eq!(snapshot.title, "Real story");
        assert!(snapshot.excerpt.contains("Real article body"), "excerpt: {}", snapshot.excerpt);
        assert!(!snapshot.excerpt.contains("BUY NOW"), "ad text leaked: {}", snapshot.excerpt);
        assert!(!snapshot.excerpt.contains("cookies"), "cookie banner leaked: {}", snapshot.excerpt);
        assert_eq!(snapshot.links.len(), 1);
        assert_eq!(snapshot.links[0].href, "https://example.com/next");
        assert!(!snapshot.requires_human_verification);
    }

    #[test]
    fn snapshot_flags_verification_and_shell_pages() {
        let gate = snapshot_from_html("https://example.com/", r#"<head><title>Just a moment...</title></head><body><p>Checking your browser before you access example.com.</p></body>"#);
        assert!(gate.requires_human_verification);
        assert!(!gate.needs_live_browser);
        let shell = snapshot_from_html("https://example.com/app", r#"<head><title>App</title></head><body><div id="root"></div><p>Please enable javascript to continue.</p></body>"#);
        assert!(!shell.requires_human_verification);
        assert!(shell.needs_live_browser);
    }
}
