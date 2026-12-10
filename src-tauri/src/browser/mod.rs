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

mod html_snapshot;
mod runtime_js;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::webview::WebviewBuilder;
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Runtime, WebviewUrl};
use url::Url;

use html_snapshot::{demo_snapshot, snapshot_from_html};

pub use html_snapshot::{
    detect_image_magic, is_ad_tracker_host, is_ad_tracker_url, normalize_url,
    parse_jpeg_dimensions, parse_png_dimensions, PageLink, PageSnapshot, AD_TRACKER_DOMAINS,
};
use runtime_js::{fast_cursor_env_enabled, LIVE_BROWSER_RUNTIME};
pub(crate) use runtime_js::{fast_cursor_script, ref_invalidation_script};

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

static TAB_NAVIGATION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Serialize live-browser tab open/switch/close navigation.
///
/// Tool batches execute concurrently, so a tab tool that speculatively
/// records or switches a tab, awaits its navigation, and then commits or
/// rolls back must hold this lock for the whole operation; otherwise a
/// concurrent tab mutation can land between the speculation and the
/// rollback and be clobbered by it. Holders should still roll back with
/// the targeted [`rollback_tab_open`] / [`rollback_tab_switch`] helpers
/// so a failure undoes only its own mutation.
///
/// Lock ordering: this lock is always acquired before `LIVE_ACTION_LOCK`
/// (which `open_live_page` takes internally) and never while holding it.
pub async fn lock_tab_navigation() -> tokio::sync::MutexGuard<'static, ()> {
    TAB_NAVIGATION_LOCK.lock().await
}

/// Maximum event-driven settlement budget for an in-page commit (SPA DOM
/// mutation + resource-timing network idle). No blind fixed sleeps remain in
/// the action path; fast-cursor mode bypasses this budget entirely.
const LIVE_SETTLE_MAX_WAIT_MS: u64 = 1_200;

/// Environment variable / launch option that forces the 0 ms cosmetic cursor
/// mode (also settable per pane from the React Live Browser toggle).
pub const KOTOBA_FAST_CURSOR_ENV: &str = "KOTOBA_FAST_CURSOR";

/// Test-only lock: serializes deployment-profile mutation with browser
/// reader tests so a parallel unit test cannot observe a foreign profile.
#[cfg(test)]
static EGRESS_CHECK_LOCK: Mutex<()> = Mutex::new(());

/// Gate every native WebView navigation and Reader fetch through the shared
/// deployment-profile egress guard. Offline demo / blank pages never leave
/// the process and are explicitly allowed.
pub(crate) fn check_browser_egress_allowed(url: &str) -> Result<(), String> {
    let normalized = normalize_url(url);
    if normalized == DEMO_SLEEP_STUDY_URL || normalized.eq_ignore_ascii_case("about:blank") {
        return Ok(());
    }
    crate::providers::airgap::check_egress_allowed(&normalized)
        .map_err(|error| format!("Browser egress blocked by deployment profile: {error}"))
}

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
    let recorded = record_tab_open_inner(url, title);
    (recorded.tab_id, recorded.evicted.is_some())
}

/// Opaque token capturing exactly what one [`record_tab_open_for_rollback`]
/// changed — the new tab, any tab it evicted (with its position), and the
/// previously active tab — so [`rollback_tab_open`] can undo only that
/// mutation without touching concurrent changes to other tabs.
#[derive(Debug, Clone)]
pub struct TabOpenUndo {
    tab_id: String,
    evicted: Option<(usize, BrowserTabRecord)>,
    prior_active_id: Option<String>,
}

impl TabOpenUndo {
    /// Id of the tab whose open this token can roll back.
    pub fn tab_id(&self) -> &str {
        &self.tab_id
    }
}

struct RecordedTabOpen {
    tab_id: String,
    evicted: Option<(usize, BrowserTabRecord)>,
    prior_active_id: Option<String>,
}

fn record_tab_open_inner(url: &str, title: &str) -> RecordedTabOpen {
    let id = uuid::Uuid::new_v4().to_string();
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    let prior_active_id = tabs.iter().find(|t| t.active).map(|t| t.id.clone());
    let mut evicted = None;
    if tabs.len() >= MAX_BROWSER_TABS {
        let pos = tabs
            .iter()
            .position(|t| !t.active)
            .or_else(|| (!tabs.is_empty()).then_some(0));
        if let Some(pos) = pos {
            evicted = Some((pos, tabs.remove(pos)));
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
    RecordedTabOpen {
        tab_id: id,
        evicted,
        prior_active_id,
    }
}

/// Like [`record_tab_open`], but also returns a [`TabOpenUndo`] token that
/// captures the evicted tab (if any) and the previously active tab so a
/// failed navigation can be rolled back with [`rollback_tab_open`].
pub fn record_tab_open_for_rollback(url: &str, title: &str) -> (String, TabOpenUndo) {
    let recorded = record_tab_open_inner(url, title);
    let undo = TabOpenUndo {
        tab_id: recorded.tab_id.clone(),
        evicted: recorded.evicted,
        prior_active_id: recorded.prior_active_id,
    };
    (recorded.tab_id, undo)
}

/// Undo one failed [`record_tab_open_for_rollback`] open: remove only the
/// tab it created, re-insert only the tab it evicted (at its original
/// position), and re-activate only the previously active tab. Every other
/// tab — including concurrent opens, closes, and title/URL updates made
/// while the failed navigation was in flight — is left untouched.
pub fn rollback_tab_open(undo: &TabOpenUndo) {
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = tabs.iter().position(|t| t.id == undo.tab_id) {
        tabs.remove(pos);
    }
    if let Some((pos, evicted)) = &undo.evicted {
        if !tabs.iter().any(|t| t.id == evicted.id) {
            let at = (*pos).min(tabs.len());
            tabs.insert(at, evicted.clone());
        }
    }
    let preferred = undo
        .prior_active_id
        .clone()
        .filter(|id| tabs.iter().any(|t| &t.id == id))
        .or_else(|| {
            if undo.prior_active_id.is_some() {
                tabs.first().map(|t| t.id.clone())
            } else {
                None
            }
        });
    activate_only_tab(&mut tabs, preferred.as_deref());
}

/// Mark exactly the tab with `id` active (or no tab when `id` is `None` or
/// unknown). Used by targeted rollbacks to restore one tab's active flag
/// without rewriting the rest of the registry.
fn activate_only_tab(tabs: &mut [BrowserTabRecord], id: Option<&str>) {
    for tab in tabs.iter_mut() {
        tab.active = Some(tab.id.as_str()) == id;
    }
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
        .or_else(|| {
            tabs.iter()
                .position(|t| t.id.to_ascii_lowercase() == needle)
        })
        .or_else(|| {
            tabs.iter().position(|t| {
                t.title.to_ascii_lowercase().contains(&needle)
                    || t.url.to_ascii_lowercase().contains(&needle)
            })
        })
}

/// Opaque token capturing what one [`switch_tab_for_rollback`] changed —
/// the tab it activated and the tab that was active before — so
/// [`rollback_tab_switch`] can restore the previous active flag without
/// touching concurrent changes to other tabs.
#[derive(Debug, Clone)]
pub struct TabSwitchUndo {
    tab_id: String,
    prior_active_id: Option<String>,
}

impl TabSwitchUndo {
    /// Id of the tab this switch activated.
    pub fn tab_id(&self) -> &str {
        &self.tab_id
    }
}

/// Switch the active tab to `target` (1-based index, tab id, or substring
/// of title/url). Returns the URL the caller should navigate to.
pub fn switch_tab(target: &str) -> Result<String, String> {
    Ok(switch_tab_inner(target)?.0)
}

/// Like [`switch_tab`], but also returns a [`TabSwitchUndo`] token capturing
/// the previously active tab so a failed navigation can be rolled back with
/// [`rollback_tab_switch`]. Resolution errors leave the registry untouched.
pub fn switch_tab_for_rollback(target: &str) -> Result<(String, TabSwitchUndo), String> {
    switch_tab_inner(target)
}

fn switch_tab_inner(target: &str) -> Result<(String, TabSwitchUndo), String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Missing tab selector".into());
    }
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    if tabs.is_empty() {
        return Err("No browser tabs are open".into());
    }
    let pos = resolve_tab_pos(&tabs, trimmed).ok_or_else(|| {
        format!("No open browser tab matches '{trimmed}' — call browser_list_tabs to see open tabs")
    })?;
    let prior_active_id = tabs.iter().find(|t| t.active).map(|t| t.id.clone());
    for (i, tab) in tabs.iter_mut().enumerate() {
        tab.active = i == pos;
    }
    Ok((
        tabs[pos].url.clone(),
        TabSwitchUndo {
            tab_id: tabs[pos].id.clone(),
            prior_active_id,
        },
    ))
}

/// Undo one failed [`switch_tab_for_rollback`] switch: re-activate only the
/// tab that was active before the switch (or, if that tab is gone, keep
/// the switched-to tab active so some tab stays active). Every other tab
/// — including concurrent opens, closes, and title/URL updates made while
/// the failed navigation was in flight — is left untouched.
pub fn rollback_tab_switch(undo: &TabSwitchUndo) {
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    let preferred = undo
        .prior_active_id
        .clone()
        .filter(|id| tabs.iter().any(|t| &t.id == id))
        .or_else(|| {
            if tabs.iter().any(|t| t.id == undo.tab_id) {
                Some(undo.tab_id.clone())
            } else if undo.prior_active_id.is_some() {
                tabs.first().map(|t| t.id.clone())
            } else {
                None
            }
        });
    activate_only_tab(&mut tabs, preferred.as_deref());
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
    let pos = resolve_tab_pos(&tabs, trimmed).ok_or_else(|| {
        format!("No open browser tab matches '{trimmed}' — call browser_list_tabs to see open tabs")
    })?;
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

/// Update the stored URL/title for whichever tracked tab is currently active
/// (e.g. after an in-page click, form submit, or history.back() navigates).
pub fn sync_active_tab(url: &str, title: &str) {
    if url.is_empty() && title.is_empty() {
        return;
    }
    if let Ok(mut tabs) = browser_tabs().lock() {
        if let Some(tab) = tabs.iter_mut().find(|t| t.active) {
            if !url.is_empty() {
                tab.url = url.to_string();
            }
            if !title.is_empty() {
                tab.title = title.to_string();
            }
        }
    }
}

/// Snapshot the whole tab registry (tab list order + active flags).
///
/// Prefer the targeted [`rollback_tab_open`] / [`rollback_tab_switch`]
/// helpers for speculative open/switch rollback: restoring a whole
/// snapshot across an awaited navigation can erase or resurrect tabs a
/// concurrent call changed meanwhile. A wholesale snapshot/restore pair
/// is only safe while holding the [`lock_tab_navigation`] guard for the
/// entire operation (used by tests). Without rollback a failed open
/// leaves a phantom active tab (and may have permanently evicted a real
/// tab to stay within [`MAX_BROWSER_TABS`]), and a failed switch leaves
/// the wrong tab marked active.
pub fn snapshot_tab_registry() -> Vec<BrowserTabRecord> {
    browser_tabs()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Restore a registry snapshot taken by [`snapshot_tab_registry`], replacing
/// the current tab list and active flags wholesale. Only safe while
/// holding the [`lock_tab_navigation`] guard across the whole operation;
/// production rollback uses [`rollback_tab_open`] / [`rollback_tab_switch`].
pub fn restore_tab_registry(snapshot: Vec<BrowserTabRecord>) {
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    *tabs = snapshot;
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

fn get_browser<R: Runtime>(app: &AppHandle<R>) -> Result<tauri::Webview<R>, String> {
    app.get_webview(AGENT_BROWSER_LABEL).ok_or_else(|| {
        "browser webview is not open yet — call browser_open (or open_browser_or_navigate) first"
            .to_string()
    })
}

fn set_bounds_on<R: Runtime>(
    webview: &tauri::Webview<R>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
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
pub fn open_or_navigate(
    app: &AppHandle,
    url: &str,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<String, String> {
    check_browser_egress_allowed(url)?;
    let normalized = normalize_url(url);
    let parsed = Url::parse(&normalized).map_err(|e| format!("invalid url '{normalized}': {e}"))?;

    // Existing child webview: resize/show/navigate in place.
    if let Some(existing) = app.get_webview(AGENT_BROWSER_LABEL) {
        set_bounds_on(&existing, x, y, width, height)?;
        existing.show().map_err(|e| e.to_string())?;
        existing.navigate(parsed).map_err(|e| e.to_string())?;
        let _ = eval_script(app, &ref_invalidation_script("navigation"));
        return Ok(normalized);
    }

    let window = app
        .get_window(MAIN_WINDOW_LABEL)
        .ok_or_else(|| format!("window '{MAIN_WINDOW_LABEL}' not found"))?;

    // Isolated WebView2 user-data profile: cookies/sessions never touch the
    // user's system Chrome/Edge.
    let profile_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("browser-profile");
    std::fs::create_dir_all(&profile_dir).map_err(|e| {
        format!(
            "failed to create browser profile dir {}: {e}",
            profile_dir.display()
        )
    })?;

    let builder = WebviewBuilder::new(AGENT_BROWSER_LABEL, WebviewUrl::External(parsed))
        .data_directory(profile_dir);
    window
        .add_child(
            builder,
            LogicalPosition::new(x, y),
            LogicalSize::new(width.max(100.0), height.max(100.0)),
        )
        .map_err(|e| e.to_string())?;
    let _ = eval_script(app, &fast_cursor_script(fast_cursor_env_enabled()));
    let _ = eval_script(app, &ref_invalidation_script("navigation"));

    Ok(normalized)
}

/// Navigate the existing browser WebView without touching its bounds.
/// Fails when the browser has not been opened yet (use [`open_or_navigate`]).
pub fn navigate(app: &AppHandle, url: &str) -> Result<String, String> {
    check_browser_egress_allowed(url)?;
    let normalized = normalize_url(url);
    let parsed = Url::parse(&normalized).map_err(|e| format!("invalid url '{normalized}': {e}"))?;
    get_browser(app)?
        .navigate(parsed)
        .map_err(|e| e.to_string())?;
    let _ = eval_script(app, &ref_invalidation_script("navigation"));
    Ok(normalized)
}

/// Sync the child WebView bounds to the React right-pane viewport.
pub fn set_bounds(app: &AppHandle, x: f64, y: f64, width: f64, height: f64) -> Result<(), String> {
    set_bounds_on(&get_browser(app)?, x, y, width, height)
}

/// Evaluate JavaScript inside the browser WebView (e.g. injected AI-cursor
/// overlay scripts, scrolling, or `a11y` snapshot extraction).
pub fn eval_script(app: &AppHandle, script: &str) -> Result<(), String> {
    get_browser(app)?
        .eval(script.to_string())
        .map_err(|e| e.to_string())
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
                if let Some(sender) = callback_sender
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let _ = sender.send(status.map(|()| json).map_err(|error| error.to_string()));
                }
                Ok(())
            }));
            // Tauri runs this closure on the UI thread that owns the controller.
            let result = unsafe {
                platform_webview
                    .controller()
                    .CoreWebView2()
                    .and_then(|webview| {
                        let script = HSTRING::from(script);
                        webview.ExecuteScript(PCWSTR(script.as_ptr()), &handler)
                    })
            };
            if let Err(error) = result {
                if let Some(sender) = sender.lock().unwrap_or_else(|e| e.into_inner()).take() {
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
    eval_json(
        app,
        "({url: location.href, ready: document.readyState, started: performance.timeOrigin})",
    )
    .await
}

/// Best-effort CSS viewport dimensions and devicePixelRatio for mapping
/// screenshot pixels back to CSS viewport coordinates in `browser_click_at`.
pub(crate) async fn viewport_metrics(app: &AppHandle) -> Option<(u32, u32, f64)> {
    let value = eval_json(
        app,
        "({w: Math.round(window.innerWidth || 0), h: Math.round(window.innerHeight || 0), dpr: Number(window.devicePixelRatio || 1)})",
    )
    .await
    .ok()?;
    let w = value["w"].as_u64()? as u32;
    let h = value["h"].as_u64()? as u32;
    let dpr = value["dpr"].as_f64().unwrap_or(1.0);
    if w == 0 || h == 0 {
        return None;
    }
    Some((w, h, dpr))
}

/// Maximum number of files retained in the captures directory. Saving a
/// new capture prunes the oldest files beyond this count (see
/// [`prune_capture_dir`]) so `captures/` never grows unbounded. Tightened
/// from 100: a long browsing session produces dozens of screenshots that the
/// next session never re-reads.
pub const MAX_CAPTURE_FILES: usize = 30;

/// Maximum total size retained in the captures directory (32 MiB). Saving
/// a new capture prunes oldest-first until the total is within this budget.
pub const MAX_CAPTURE_TOTAL_BYTES: u64 = 32 * 1024 * 1024;

/// Maximum age of an ephemeral capture before [`cleanup_stale_captures`]
/// deletes it (24 h). Screenshots are live inspection aids, not documents.
pub const MAX_CAPTURE_AGE_SECS: u64 = 24 * 60 * 60;

/// Maximum size of a capture PNG returned by [`load_capture_png`] (16 MiB).
/// Larger files are rejected without being read into memory.
pub const MAX_CAPTURE_PNG_BYTES: u64 = 16 * 1024 * 1024;

/// Prune `dir` oldest-first until it holds at most `max_files` files and at
/// most `max_total_bytes` bytes in total, returning how many files were
/// removed. Only regular files directly inside `dir` are considered;
/// subdirectories are left untouched. Oldest means earliest modification
/// time, tie-broken by path so the order is deterministic. A missing
/// directory is a no-op (`Ok(0)`). Callers invoke this after saving a new
/// capture and treat failures as best-effort (a failed prune must never
/// fail the capture that triggered it).
pub(crate) fn prune_capture_dir(
    dir: &Path,
    max_files: usize,
    max_total_bytes: u64,
) -> Result<usize, String> {
    use std::time::SystemTime;

    let read_dir = match std::fs::read_dir(dir) {
        Ok(read_dir) => read_dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            return Err(format!(
                "Failed to list captures dir {}: {e}",
                dir.display()
            ))
        }
    };
    struct CaptureEntry {
        path: PathBuf,
        len: u64,
        modified: SystemTime,
    }
    let mut entries: Vec<CaptureEntry> = Vec::new();
    for entry in read_dir {
        let entry =
            entry.map_err(|e| format!("Failed to read captures dir {}: {e}", dir.display()))?;
        // A capture removed concurrently between listing and metadata is
        // simply skipped; the bounds still converge on the next save.
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !metadata.is_file() {
            continue;
        }
        entries.push(CaptureEntry {
            path: entry.path(),
            len: metadata.len(),
            modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        });
    }
    entries.sort_by(|a, b| {
        a.modified
            .cmp(&b.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut total_bytes: u64 = entries
        .iter()
        .fold(0u64, |acc, e| acc.saturating_add(e.len));
    let mut removed = 0usize;
    for entry in &entries {
        let remaining_files = entries.len() - removed;
        if remaining_files <= max_files && total_bytes <= max_total_bytes {
            break;
        }
        match std::fs::remove_file(&entry.path) {
            Ok(()) => {
                total_bytes = total_bytes.saturating_sub(entry.len);
                removed += 1;
            }
            // Raced with another removal: count it toward the bounds.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                total_bytes = total_bytes.saturating_sub(entry.len);
                removed += 1;
            }
            Err(e) => {
                return Err(format!(
                    "Failed to prune capture {}: {e}",
                    entry.path.display()
                ))
            }
        }
    }
    Ok(removed)
}

/// Delete capture files in `dir` whose modification time is older than
/// `max_age_secs`, returning how many were removed.
///
/// Only regular files directly inside `dir` are considered (subdirectories are
/// left alone, matching [`prune_capture_dir`]). A missing directory is a no-op
/// (`Ok(0)`): nothing has ever been captured. Best-effort by design — callers
/// use it on app exit and on session reset, where a failure must never block.
pub(crate) fn cleanup_stale_captures_in_dir(
    dir: &Path,
    max_age_secs: u64,
) -> Result<usize, String> {
    let now = std::time::SystemTime::now();
    let read_dir = match std::fs::read_dir(dir) {
        Ok(read_dir) => read_dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            return Err(format!(
                "Failed to list captures dir {}: {e}",
                dir.display()
            ))
        }
    };
    let mut removed = 0usize;
    for entry in read_dir {
        let entry =
            entry.map_err(|e| format!("Failed to read captures dir {}: {e}", dir.display()))?;
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            // Raced with another cleanup: nothing left to age-check.
            Err(_) => continue,
        };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata.modified().unwrap_or(std::time::UNIX_EPOCH);
        let age = now.duration_since(modified).unwrap_or_default();
        if age.as_secs() < max_age_secs {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!(
                    "Failed to remove stale capture {}: {e}",
                    entry.path().display()
                ))
            }
        }
    }
    Ok(removed)
}

/// Delete ephemeral captures older than `max_age_secs` from the app's
/// `captures/` directory (callers pass [`MAX_CAPTURE_AGE_SECS`]). Returns how
/// many files were removed.
pub fn cleanup_stale_captures(app: &AppHandle, max_age_secs: u64) -> Result<usize, String> {
    let captures_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("captures");
    cleanup_stale_captures_in_dir(&captures_dir, max_age_secs)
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
                return Err(format!(
                    "Screenshot stream seek failed (HRESULT {:#x})",
                    hr.0
                ));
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
                    return Err(format!(
                        "Screenshot stream read failed (HRESULT {:#x})",
                        hr.0
                    ));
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
    std::fs::create_dir_all(&captures_dir).map_err(|e| {
        format!(
            "failed to create captures dir {}: {e}",
            captures_dir.display()
        )
    })?;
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
                if let Some(s) = with_sender
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let _ = s.send(Err("Failed to create screenshot stream".to_string()));
                }
                return;
            }
            let mut stream_slot = with_stream_cell
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *stream_slot = Some(stream_raw as usize);

            let handler_sender = Arc::clone(&with_sender);
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |status| {
                if let Some(s) = handler_sender
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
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
                    if let Some(s) = with_sender
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                    {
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
                if let Some(s) = with_sender
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let _ = s.send(Err(format!("CapturePreview failed (HRESULT {:#x})", result.0)));
                }
            }
    });
    if let Err(error) = with_result {
        if let Some(raw) = stream_cell.lock().unwrap_or_else(|e| e.into_inner()).take() {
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
        .unwrap_or_else(|e| e.into_inner())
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
    // Bound captures/ retention (30 files / 32 MiB). Best-effort: a
    // failed prune never fails a capture that was just saved.
    let _ = prune_capture_dir(&captures_dir, MAX_CAPTURE_FILES, MAX_CAPTURE_TOTAL_BYTES);
    Ok((
        capture_id,
        file_path.to_string_lossy().to_string(),
        width,
        height,
    ))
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
/// captures directory (no path separators, dots, or traversal), and
/// rejects PNGs over [`MAX_CAPTURE_PNG_BYTES`] (16 MiB) without reading
/// them into memory.
pub(crate) fn load_capture_png(app: &AppHandle, capture_id: &str) -> Result<Vec<u8>, String> {
    let captures_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("captures");
    load_capture_png_from_dir(&captures_dir, capture_id)
}

/// Load `<dir>/<capture_id>.png`, rejecting files over
/// [`MAX_CAPTURE_PNG_BYTES`] (16 MiB). The size is checked from metadata
/// before reading, and the read itself is capped at limit+1 bytes so a
/// file that grows between the check and the read is still bounded.
fn load_capture_png_from_dir(dir: &Path, capture_id: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;

    if capture_id.is_empty()
        || !capture_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("Invalid capture id".to_string());
    }
    let path = dir.join(format!("{capture_id}.png"));
    let metadata = std::fs::metadata(&path)
        .map_err(|e| format!("Failed to load capture '{capture_id}': {e}"))?;
    if metadata.len() > MAX_CAPTURE_PNG_BYTES {
        return Err(format!(
            "Capture '{capture_id}' exceeds the {} MiB size limit ({} bytes)",
            MAX_CAPTURE_PNG_BYTES / (1024 * 1024),
            metadata.len()
        ));
    }
    let file = std::fs::File::open(&path)
        .map_err(|e| format!("Failed to load capture '{capture_id}': {e}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_CAPTURE_PNG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Failed to load capture '{capture_id}': {e}"))?;
    if bytes.len() as u64 > MAX_CAPTURE_PNG_BYTES {
        return Err(format!(
            "Capture '{capture_id}' exceeds the {} MiB size limit",
            MAX_CAPTURE_PNG_BYTES / (1024 * 1024)
        ));
    }
    Ok(bytes)
}

/// A web image downloaded by [`fetch_image_asset`].
///
/// The bytes are saved under `<app_local_data_dir>/captures/<capture_id>.<ext>`
/// (extension derived from the detected magic bytes, never the URL). Use
/// [`load_capture_image`] to read it back, or embed it with [`Self::embed_hint`]
/// (`<img src="capture://{capture_id}" ...>`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FetchedImage {
    pub capture_id: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub byte_len: usize,
    pub source_url: String,
    pub embed_hint: String,
}

/// SSRF-checked download of an image URL: validates the http/https scheme,
/// ports 80/443 only, and the ad/tracker blocklist on the initial URL and
/// every redirect hop (max 5 redirects), pins DNS via `public_addresses` +
/// `resolve_to_addrs`, enforces a 15s timeout and an 8 MiB cap, and returns
/// `(bytes, final_url)`. Extracted from [`fetch_image_asset`] so the
/// rejection paths are unit-testable offline without an `AppHandle`.
async fn fetch_image_bytes(url: &str) -> Result<(Vec<u8>, String), String> {
    use std::time::Duration;

    async fn fetch(url: &str) -> Result<(Vec<u8>, String), String> {
        let mut url = Url::parse(url).map_err(|e| format!("Invalid source URL: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("Only http:// and https:// image URLs are supported".into());
        }
        if !matches!(url.port_or_known_default(), Some(80 | 443)) {
            return Err("Use a public HTTP or HTTPS URL on port 80 or 443".into());
        }
        if is_ad_tracker_url(url.as_str()) {
            return Err("Blocked ad/tracker URL".into());
        }
        // Max 5 redirects: 1 initial request + 5 redirect hops = 6 attempts.
        for attempt in 0..6 {
            let addresses = public_addresses(&url).await?;
            let mut client_builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .user_agent("Kotoba Reader/1.0");
            if let Some(domain) = url.domain() {
                client_builder = client_builder.resolve_to_addrs(domain, &addresses);
            }
            let client = client_builder.build().map_err(|e| e.to_string())?;
            let mut response = client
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
                let next_url = url
                    .join(location)
                    .map_err(|e| format!("Invalid redirect destination: {e}"))?;
                // Validate every redirect hop before following it.
                if !matches!(next_url.scheme(), "http" | "https") {
                    return Err("Redirect to a non-HTTP(S) URL blocked".into());
                }
                if !matches!(next_url.port_or_known_default(), Some(80 | 443)) {
                    return Err("Use a public HTTP or HTTPS URL on port 80 or 443".into());
                }
                if is_ad_tracker_url(next_url.as_str()) {
                    return Err("Blocked ad/tracker redirect".into());
                }
                if attempt == 5 {
                    return Err("Source redirected too many times".into());
                }
                url = next_url;
                continue;
            }
            if !response.status().is_success() {
                return Err(format!("Source returned HTTP {}", response.status()));
            }
            // Re-check the final URL so a tracker landing URL never yields bytes.
            if is_ad_tracker_url(url.as_str()) {
                return Err("Blocked ad/tracker URL".into());
            }
            const MAX_BYTES: usize = 8 * 1024 * 1024;
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                if body.len().saturating_add(chunk.len()) > MAX_BYTES {
                    return Err("Image exceeds the 8 MiB size limit".into());
                }
                body.extend_from_slice(&chunk);
            }
            if body.is_empty() {
                return Err("Downloaded image was empty".into());
            }
            return Ok((body, url.as_str().to_string()));
        }
        Err("Source redirected too many times".into())
    }
    tokio::time::timeout(Duration::from_secs(15), fetch(url))
        .await
        .map_err(|_| "Source request timed out".to_string())?
}

/// Download a web image, verify it by magic bytes, and save it as a capture
/// so it can be embedded like a screenshot (`capture://{capture_id}`).
///
/// The download goes through the SSRF-checked [`fetch_image_bytes`] path
/// (http/https only, ports 80/443 only, ad/tracker rejection on the initial
/// and final URL, DNS pinned to public addresses, every redirect hop
/// validated up to 5 redirects, 15s timeout, 8 MiB cap). The payload must
/// start with PNG/JPEG/WebP/GIF magic bytes — non-image payloads such as
/// HTML error pages are rejected. Width/height are parsed for PNG (IHDR)
/// and JPEG (SOF0/SOF2) and fall back to `0x0` for WebP/GIF.
pub async fn fetch_image_asset(app: &AppHandle, url: &str) -> Result<FetchedImage, String> {
    let (bytes, final_url) = fetch_image_bytes(url).await?;
    let (mime_type, ext) = detect_image_magic(&bytes).ok_or_else(|| {
        "Downloaded content is not a supported image (expected PNG, JPEG, WebP, or GIF magic bytes); refusing non-image payload such as an HTML error page".to_string()
    })?;
    let (width, height) = match mime_type {
        "image/png" => parse_png_dimensions(&bytes),
        "image/jpeg" => parse_jpeg_dimensions(&bytes),
        _ => (0, 0),
    };
    let capture_id = uuid::Uuid::new_v4().to_string();
    let captures_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| e.to_string())?
        .join("captures");
    std::fs::create_dir_all(&captures_dir).map_err(|e| {
        format!(
            "failed to create captures dir {}: {e}",
            captures_dir.display()
        )
    })?;
    let file_path = captures_dir.join(format!("{capture_id}.{ext}"));
    let byte_len = bytes.len();
    std::fs::write(&file_path, &bytes).map_err(|e| {
        format!(
            "Failed to save fetched image to {}: {e}",
            file_path.display()
        )
    })?;
    // Bound captures/ retention (30 files / 32 MiB). Best-effort: a
    // failed prune never fails an image that was just saved.
    let _ = prune_capture_dir(&captures_dir, MAX_CAPTURE_FILES, MAX_CAPTURE_TOTAL_BYTES);
    let embed_hint = format!(r#"<img src="capture://{capture_id}" alt="Fetched image">"#);
    Ok(FetchedImage {
        capture_id,
        mime_type: mime_type.to_string(),
        width,
        height,
        byte_len,
        source_url: final_url,
        embed_hint,
    })
}

/// Load a previously fetched/captured image by capture id.
///
/// Validates `capture_id` as `[a-zA-Z0-9_-]+` (so it can never escape the
/// captures directory), then checks `.png`, `.jpg`, `.webp` and `.gif` in
/// order, returning `(bytes, mime_type)` for the first hit.
pub fn load_capture_image(app: &AppHandle, capture_id: &str) -> Result<(Vec<u8>, String), String> {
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
    for (ext, mime_type) in [
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
    ] {
        let path = captures_dir.join(format!("{capture_id}.{ext}"));
        match std::fs::read(&path) {
            Ok(bytes) => return Ok((bytes, mime_type.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("Failed to load capture '{capture_id}': {e}")),
        }
    }
    Err(format!("Failed to load capture '{capture_id}': not found"))
}

/// Wait for the current WebView document to settle using the in-page
/// `__settleAndObserve(maxWaitMs)` helper (DOM mutations + ResourceTiming
/// network idle). Replaces blind fixed sleeps; fast-cursor mode resolves in
/// 0 ms. Never panics when the runtime is unavailable — callers continue
/// with their existing readiness deadline.
async fn settle_live_page(app: &AppHandle, max_wait_ms: u64) -> Value {
    use std::time::{Duration, Instant};
    use tokio::time::sleep;

    let budget = max_wait_ms.min(10_000);
    if !matches!(
        eval_json(app, "Boolean(window.__beginSettle)").await,
        Ok(Value::Bool(true))
    ) {
        let _ = eval_script(app, &fast_cursor_script(fast_cursor_env_enabled()));
        let _ = eval_script(app, LIVE_BROWSER_RUNTIME);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let id_json = serde_json::to_string(&id).unwrap_or_else(|_| "\"settle\"".to_string());
    let begin = format!(
        "(() => {{ if (!window.__beginSettle) return false; window.__beginSettle({id_json}, {budget}); return true; }})()"
    );
    if !matches!(eval_json(app, &begin).await, Ok(Value::Bool(true))) {
        return json!({ "settled": false, "reason": "runtime-unavailable" });
    }
    let take = format!("window.__takeSettle?.({id_json}) ?? null");
    let deadline = Instant::now() + Duration::from_millis(budget.saturating_add(600));
    loop {
        if let Ok(value) = eval_json(app, &take).await {
            match value["state"].as_str() {
                Some("done") => return value["value"].clone(),
                Some("error") => {
                    return json!({
                        "settled": false,
                        "reason": value["error"].as_str().unwrap_or("settle-error")
                    });
                }
                _ => {}
            }
        }
        if Instant::now() >= deadline {
            return json!({ "settled": false, "reason": "timeout" });
        }
        sleep(Duration::from_millis(40)).await;
    }
}

pub(crate) async fn open_live_page(
    app: &AppHandle,
    url: &str,
    open: impl FnOnce(&str),
) -> Result<(Value, bool), String> {
    use std::time::Duration;
    use tokio::time::{sleep, timeout, Instant};

    check_browser_egress_allowed(url)?;
    if !cfg!(target_os = "windows") {
        let page = fetch_public_page(url, open).await?;
        return Ok((
            serde_json::to_value(page).map_err(|error| error.to_string())?,
            false,
        ));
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
    // Event-driven settlement: DOM mutations + ResourceTiming idle, with a
    // bounded budget. Fast mode skips this entirely (0 ms cosmetic wait).
    let _settlement = settle_live_page(app, LIVE_SETTLE_MAX_WAIT_MS).await;

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_webview = false;
    while Instant::now() < deadline {
        saw_webview |= get_browser(app).is_ok();
        if let Ok(Ok(state)) = timeout(Duration::from_millis(300), document_state(app)).await {
            let current = state["url"].as_str().and_then(|url| Url::parse(url).ok());
            let changed = !had_webview
                || previous
                    .as_ref()
                    .is_some_and(|old| state["started"] != old["started"]);
            if let Some(current) = current.filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && (*url == requested
                        || changed
                        || (url.origin() == requested.origin() && url.path() == requested.path()))
            }) {
                if state["ready"] == "complete" {
                    check_browser_egress_allowed(current.as_str())?;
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
    Ok((
        serde_json::to_value(page).map_err(|error| error.to_string())?,
        false,
    ))
}

/// Read the settled page after a navigation and prove the snapshot belongs to
/// the document generation that was observed.
///
/// [`live_action`] releases [`LIVE_ACTION_LOCK`] while the navigated page
/// settles, so another task (or a late redirect) can change the document
/// underneath us — that reopen is exactly the TOCTOU window this closes. The
/// generation is `performance.timeOrigin`, which is unique per document, so a
/// snapshot is only returned when the document did not move between the
/// observation and the read (up to 3 attempts). `Ok(None)` means no complete
/// http(s) document appeared within the deadline.
async fn read_settled_document(app: &AppHandle) -> Result<Option<(Url, Value, Value)>, String> {
    use std::time::{Duration, Instant};
    use tokio::time::sleep;

    let deadline = Instant::now() + Duration::from_secs(6);
    for _attempt in 0..3 {
        let mut observed: Option<(Url, Value)> = None;
        while Instant::now() < deadline {
            if let Ok(state) = document_state(app).await {
                if state["ready"] == "complete" {
                    if let Some(candidate) =
                        state["url"].as_str().and_then(|url| Url::parse(url).ok())
                    {
                        if matches!(candidate.scheme(), "http" | "https") {
                            observed = Some((candidate, state["started"].clone()));
                            break;
                        }
                    }
                }
            }
            sleep(Duration::from_millis(250)).await;
        }
        let Some((url, generation)) = observed else {
            return Ok(None);
        };
        check_browser_egress_allowed(url.as_str())?;
        public_addresses(&url).await?;
        let page = live_action_on(app, "read", &[], &url).await?;
        // The snapshot is only trustworthy when the document is still the one
        // we just observed (egress-checked) and not a newer one.
        let same_document = document_state(app)
            .await
            .map(|state| state["started"] == generation)
            .unwrap_or(false);
        if same_document {
            return Ok(Some((url, generation, page)));
        }
    }
    Err("The live page kept navigating while its snapshot was captured".to_string())
}

pub(crate) async fn live_action(
    app: &AppHandle,
    action: &str,
    args: &[Value],
) -> Result<Value, String> {
    let lock_guard = LIVE_ACTION_LOCK.lock().await;
    let state = document_state(app).await?;
    let url = state["url"]
        .as_str()
        .and_then(|url| Url::parse(url).ok())
        .ok_or_else(|| "The live browser has no loaded page".to_string())?;
    check_browser_egress_allowed(url.as_str())?;
    public_addresses(&url).await?;
    // The document generation before the action: used to decide whether a
    // navigation really happened once the lock has been released/re-acquired.
    let before_generation = state["started"].clone();
    let before_url = url.as_str().to_string();
    let result = live_action_on(app, action, args, &url).await;

    if matches!(
        action,
        "click" | "type" | "clickAt" | "select" | "pressKey" | "goBack"
    ) {
        let navigated = match &result {
            Err(e) if e.contains("navigated") => true,
            Ok(val) if !val.get("page").is_some_and(|page| page.is_object()) => true,
            _ => false,
        };
        if navigated {
            // Release the lock while the navigated page settles via DOM
            // mutation + resource-timing network idle (not a fixed sleep).
            drop(lock_guard);
            let settlement = settle_live_page(app, LIVE_SETTLE_MAX_WAIT_MS).await;
            let settle_confirmed = settlement
                .get("settled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            // Hold the lock again through the follow-up read so no other
            // action interleaves with the settled page snapshot.
            let _reacquired_lock = LIVE_ACTION_LOCK.lock().await;
            // TOCTOU: the settle window is unlocked, so nothing guarantees the
            // document is still the one the action started on. `read_settled_document`
            // re-validates the generation after the read, and `navigated: true`
            // is only reported for a *different* document generation or URL — a
            // stale snapshot of the pre-action page is never passed off as the
            // result of the click.
            let settled = read_settled_document(app).await?;
            let (settled_url, generation, page) = match settled {
                Some(settled) => settled,
                None => {
                    return Err(
                        "The live page navigated but the new page did not finish loading"
                            .to_string(),
                    )
                }
            };
            let new_document =
                settled_url.as_str() != before_url || generation != before_generation;
            if !new_document && !settle_confirmed && action != "goBack" {
                return Err(
                    "The live page did not settle after the action, so the result could not be confirmed. Read the page again before continuing."
                        .to_string(),
                );
            }
            return Ok(serde_json::json!({
                "clicked": action == "click" || action == "clickAt",
                "typed": action == "type",
                "selected": action == "select",
                "pressed": action == "pressKey",
                "backed": action == "goBack",
                "navigated": new_document,
                "page": page,
            }));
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
                if let Some(candidate) = state["url"].as_str().and_then(|url| Url::parse(url).ok())
                {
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
    check_browser_egress_allowed(url.as_str())?;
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
    let id = serde_json::to_string(&uuid::Uuid::new_v4().to_string())
        .map_err(|error| error.to_string())?;
    check_browser_egress_allowed(url.as_str())?;
    let fast_cursor = fast_cursor_script(fast_cursor_env_enabled());
    let start = format!(
        "(() => {{ if ((location.origin + location.pathname) !== {expected}) return false; {fast_cursor}\n{LIVE_BROWSER_RUNTIME}\n\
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
                    return Err(result["error"]
                        .as_str()
                        .unwrap_or("Live browser action failed")
                        .to_string());
                }
                _ => return Err("The live page navigated before the action finished".into()),
            }
        }
    })
    .await
    .map_err(|_| "Live browser action timed out".to_string())?
}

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

/// Close every tracked tab except the active one, returning how many
/// background tabs were closed.
///
/// The native pane is a single child WebView that only ever shows the active
/// tab, so anything else in the registry is bookkeeping for a page nobody is
/// looking at. Dropping it at the end of a multi-tab agent turn keeps stale
/// URLs/titles out of the next turn and stops the registry (and any
/// `browser_switch_tab` index the model remembered) from leaking across
/// conversations. No-op (`0`) when nothing or only the active tab is tracked.
pub fn close_background_tabs() -> usize {
    let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
    if tabs.is_empty() {
        return 0;
    }
    let keep = tabs
        .iter()
        .position(|tab| tab.active)
        .unwrap_or(0);
    let mut kept = tabs.remove(keep);
    kept.active = true;
    let closed = tabs.len();
    tabs.clear();
    tabs.push(kept);
    closed
}

/// Outcome of a [`reset_browser_session`] call (also returned by the
/// `reset_browser_session` Tauri command).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BrowserSessionReset {
    /// Tracked tabs dropped from the registry.
    pub tabs_closed: usize,
    /// Whether the native view was pointed at `about:blank`.
    pub navigated_to_blank: bool,
    /// Ephemeral captures deleted (stale by age, or over the retention budget).
    pub captures_removed: usize,
}

/// Reset the live browser session: drop every tracked tab, point the native
/// view at `about:blank`, and prune the captures directory (stale files by
/// [`MAX_CAPTURE_AGE_SECS`], then the [`MAX_CAPTURE_FILES`] /
/// [`MAX_CAPTURE_TOTAL_BYTES`] budget).
///
/// Best-effort: an absent browser is not an error (a fresh app has no webview),
/// and every step reports rather than fails so app exit can call it
/// unconditionally. Cookies/session data in the isolated profile are left
/// alone deliberately — that profile is the user's browser session.
pub fn reset_browser_session(app: &AppHandle) -> Result<BrowserSessionReset, String> {
    let mut summary = BrowserSessionReset::default();
    {
        let mut tabs = browser_tabs().lock().unwrap_or_else(|e| e.into_inner());
        summary.tabs_closed = tabs.len();
        tabs.clear();
    }
    if app.get_webview(AGENT_BROWSER_LABEL).is_some() {
        summary.navigated_to_blank = navigate(app, "about:blank").is_ok();
        let _ = hide_browser(app);
    }
    summary.captures_removed = cleanup_stale_captures(app, MAX_CAPTURE_AGE_SECS).unwrap_or(0);
    if let Ok(dir) = app.path().app_local_data_dir() {
        let captures_dir = dir.join("captures");
        summary.captures_removed += prune_capture_dir(
            &captures_dir,
            MAX_CAPTURE_FILES,
            MAX_CAPTURE_TOTAL_BYTES,
        )
        .unwrap_or(0);
    }
    Ok(summary)
}

/// Reader fetch: return a [`PageSnapshot`] for `url`.
///
/// - `kotoba://demo/sleep-study` returns a deterministic offline snapshot
///   (used by QA; never touches the network).
/// - `about:blank` returns an empty snapshot.
/// - `http://` / `https://` URLs are fetched via [`fetch_public_page`], the
///   SSRF-checked path that pins DNS to validated public addresses, validates
///   every redirect hop, enforces ports 80/443, and blocks private/loopback/
///   link-local IPs. Ad/tracker domains are rejected on both the initial and
///   final URL. The `<title>`, stripped body text (up to 8,000 chars), and up
///   to 36 unique `<a href>` links (article/main first, then the rest of the
///   page) are extracted.
pub async fn fetch_page_markdown(url: &str) -> Result<PageSnapshot, String> {
    check_browser_egress_allowed(url)?;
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

    // SSRF-checked fetch: `fetch_public_page` pins DNS to validated public
    // addresses (`resolve_to_addrs`), validates every redirect hop via
    // `public_addresses`, enforces ports 80/443, and blocks private/loopback/
    // link-local IPs. It also enforces the ad/tracker blocklist on the
    // initial and every redirect URL; re-check the final URL here so a
    // tracker landing URL is never surfaced to callers.
    let snapshot = fetch_public_page(&normalized, |_| {}).await?;
    if is_ad_tracker_url(&snapshot.url) {
        return Err("Blocked ad/tracker redirect".into());
    }
    Ok(snapshot)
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
    let host = url
        .host()
        .ok_or_else(|| "Source URL has no host".to_string())?;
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
            check_browser_egress_allowed(url.as_str())?;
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

#[cfg(test)]
mod tab_capture_rollback_tests {
    use super::*;

    /// Serializes tests that mutate the global tab registry.
    static TAB_REGISTRY_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock_tab_registry() -> std::sync::MutexGuard<'static, ()> {
        TAB_REGISTRY_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn tab_record(id: &str, url: &str, title: &str, active: bool) -> BrowserTabRecord {
        BrowserTabRecord {
            id: id.to_string(),
            url: url.to_string(),
            title: title.to_string(),
            active,
        }
    }

    fn registry_tuples() -> Vec<(String, String, String, bool)> {
        snapshot_tab_registry()
            .into_iter()
            .map(|t| (t.id, t.url, t.title, t.active))
            .collect()
    }

    fn active_id() -> Option<String> {
        snapshot_tab_registry()
            .into_iter()
            .find(|t| t.active)
            .map(|t| t.id)
    }

    struct TempCaptureDir(std::path::PathBuf);

    impl TempCaptureDir {
        fn new(label: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("kotoba-{label}-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).expect("create temp captures dir");
            Self(path)
        }
    }

    impl Drop for TempCaptureDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_capture(dir: &Path, name: &str, bytes: &[u8]) {
        std::fs::write(dir.join(name), bytes).expect("write capture file");
    }

    #[test]
    fn prune_capture_dir_removes_oldest_files_over_count_limit() {
        let dir = TempCaptureDir::new("prune-count");
        for i in 0..5 {
            write_capture(&dir.0, &format!("cap-0{i}.png"), &vec![b'x'; 10]);
        }
        // A subdirectory (and its contents) must never be pruned.
        let subdir = dir.0.join("keep");
        std::fs::create_dir_all(&subdir).expect("create subdir");
        write_capture(&subdir, "nested.png", b"nested");

        let removed = prune_capture_dir(&dir.0, 2, u64::MAX).expect("prune by count");
        assert_eq!(removed, 3);
        assert!(!dir.0.join("cap-00.png").exists());
        assert!(!dir.0.join("cap-01.png").exists());
        assert!(!dir.0.join("cap-02.png").exists());
        assert!(dir.0.join("cap-03.png").exists());
        assert!(dir.0.join("cap-04.png").exists());
        assert!(subdir.join("nested.png").exists());
    }

    #[test]
    fn prune_capture_dir_removes_oldest_files_over_total_bytes() {
        let dir = TempCaptureDir::new("prune-bytes");
        for i in 0..4 {
            write_capture(&dir.0, &format!("cap-0{i}.png"), &vec![b'y'; 100]);
        }
        // 400 bytes total, budget 250: exactly the two oldest must go.
        let removed = prune_capture_dir(&dir.0, 100, 250).expect("prune by bytes");
        assert_eq!(removed, 2);
        assert!(!dir.0.join("cap-00.png").exists());
        assert!(!dir.0.join("cap-01.png").exists());
        assert!(dir.0.join("cap-02.png").exists());
        assert!(dir.0.join("cap-03.png").exists());
    }

    #[test]
    fn prune_capture_dir_is_noop_within_limits_and_for_missing_dir() {
        let dir = TempCaptureDir::new("prune-noop");
        write_capture(&dir.0, "cap-a.png", b"aaaa");
        write_capture(&dir.0, "cap-b.png", b"bbbb");
        let removed = prune_capture_dir(&dir.0, MAX_CAPTURE_FILES, MAX_CAPTURE_TOTAL_BYTES)
            .expect("prune within limits");
        assert_eq!(removed, 0);
        assert!(dir.0.join("cap-a.png").exists());
        assert!(dir.0.join("cap-b.png").exists());

        let missing = dir.0.join("does-not-exist");
        assert_eq!(prune_capture_dir(&missing, 1, 1), Ok(0));
        assert_eq!(MAX_CAPTURE_FILES, 30);
        assert_eq!(MAX_CAPTURE_TOTAL_BYTES, 32 * 1024 * 1024);
    }

    #[test]
    fn load_capture_png_from_dir_enforces_16_mib_size_cap() {
        assert_eq!(MAX_CAPTURE_PNG_BYTES, 16 * 1024 * 1024);
        let dir = TempCaptureDir::new("load-cap");

        write_capture(&dir.0, "small.png", b"png-bytes");
        assert_eq!(
            load_capture_png_from_dir(&dir.0, "small").expect("small png loads"),
            b"png-bytes"
        );

        // Exactly at the cap loads; one byte over is rejected.
        write_capture(
            &dir.0,
            "exact.png",
            &vec![7u8; MAX_CAPTURE_PNG_BYTES as usize],
        );
        let exact = load_capture_png_from_dir(&dir.0, "exact").expect("at-cap png loads");
        assert_eq!(exact.len() as u64, MAX_CAPTURE_PNG_BYTES);

        write_capture(
            &dir.0,
            "big.png",
            &vec![7u8; MAX_CAPTURE_PNG_BYTES as usize + 1],
        );
        let err =
            load_capture_png_from_dir(&dir.0, "big").expect_err("over-cap png must be rejected");
        assert!(err.contains("16 MiB"), "unexpected error: {err}");

        // Traversal ids are still rejected before any path is built, and a
        // missing capture reports a load failure (not a size error).
        assert_eq!(
            load_capture_png_from_dir(&dir.0, "../secret").unwrap_err(),
            "Invalid capture id"
        );
        let missing_err = load_capture_png_from_dir(&dir.0, "missing").expect_err("missing png");
        assert!(
            missing_err.contains("Failed to load capture"),
            "unexpected error: {missing_err}"
        );
    }

    #[test]
    fn failed_tab_open_rolls_back_eviction_and_active_tab() {
        let _lock = lock_tab_registry();
        // Fill the registry to the cap with t2 active, mirroring the state
        // browser_open_tab sees before record_tab_open evicts a tab.
        restore_tab_registry(vec![
            tab_record("t1", "https://example.com/1", "One", false),
            tab_record("t2", "https://example.com/2", "Two", true),
            tab_record("t3", "https://example.com/3", "Three", false),
            tab_record("t4", "https://example.com/4", "Four", false),
            tab_record("t5", "https://example.com/5", "Five", false),
        ]);
        let prior = snapshot_tab_registry();

        // Simulate browser_open_tab: record first (evicts oldest inactive,
        // t1), then the navigation fails and the caller rolls back only
        // its own mutation.
        let (phantom_id, undo) = record_tab_open_for_rollback("https://example.com/new", "New");
        assert!(undo.evicted.is_some(), "opening at the cap must evict");
        assert_eq!(active_id().as_deref(), Some(phantom_id.as_str()));
        assert!(
            !snapshot_tab_registry().iter().any(|t| t.id == "t1"),
            "t1 evicted by the recorded open"
        );

        let expected: Vec<(String, String, String, bool)> = prior
            .iter()
            .map(|t| (t.id.clone(), t.url.clone(), t.title.clone(), t.active))
            .collect();
        rollback_tab_open(&undo);
        assert_eq!(registry_tuples(), expected);
        assert_eq!(active_id().as_deref(), Some("t2"));
        assert!(
            !snapshot_tab_registry().iter().any(|t| t.id == phantom_id),
            "phantom tab must not survive rollback"
        );

        restore_tab_registry(Vec::new());
    }

    #[test]
    fn failed_tab_switch_rolls_back_active_tab() {
        let _lock = lock_tab_registry();
        restore_tab_registry(vec![
            tab_record("t1", "https://example.com/1", "One", true),
            tab_record("t2", "https://example.com/2", "Two", false),
            tab_record("t3", "https://example.com/3", "Three", false),
        ]);
        // Simulate browser_switch_tab: switch first, navigation then fails,
        // caller rolls back only the active-flag flip.
        let (url, undo) = switch_tab_for_rollback("2").expect("switch resolves");
        assert_eq!(url, "https://example.com/2");
        assert_eq!(active_id().as_deref(), Some("t2"));

        rollback_tab_switch(&undo);
        assert_eq!(active_id().as_deref(), Some("t1"));
        let restored = registry_tuples();
        assert_eq!(restored.len(), 3);
        assert_eq!(restored[0].0, "t1");
        assert_eq!(restored[1].0, "t2");
        assert_eq!(restored[2].0, "t3");
        assert!(restored[0].3 && !restored[1].3 && !restored[2].3);

        restore_tab_registry(Vec::new());
    }

    #[test]
    fn tab_rollbacks_preserve_concurrent_mutations() {
        let _lock = lock_tab_registry();
        restore_tab_registry(vec![
            tab_record("t1", "https://example.com/1", "One", false),
            tab_record("t2", "https://example.com/2", "Two", true),
            tab_record("t3", "https://example.com/3", "Three", false),
            tab_record("t4", "https://example.com/4", "Four", false),
            tab_record("t5", "https://example.com/5", "Five", false),
        ]);

        // A failed open at the cap evicts t1 and activates a phantom tab.
        // While its navigation is in flight, a concurrent call closes t5
        // and retitles t2. Rolling back must remove only the phantom and
        // restore only t1 (at its original position): t5 stays closed and
        // t2 keeps its new title instead of being clobbered by a stale
        // whole-registry snapshot.
        let (phantom_id, open_undo) =
            record_tab_open_for_rollback("https://example.com/new", "New");
        assert_eq!(close_tab("t5").expect("close t5"), "t5");
        update_tab("t2", "https://example.com/2-changed", "Two changed");
        rollback_tab_open(&open_undo);
        let tabs = snapshot_tab_registry();
        assert!(
            !tabs.iter().any(|t| t.id == phantom_id),
            "phantom tab must not survive rollback"
        );
        assert!(
            !tabs.iter().any(|t| t.id == "t5"),
            "concurrently closed tab must not be resurrected"
        );
        assert_eq!(
            tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t1", "t2", "t3", "t4"],
            "evicted tab restored at its original position, others untouched"
        );
        assert_eq!(tabs[1].url, "https://example.com/2-changed");
        assert_eq!(tabs[1].title, "Two changed");
        assert_eq!(active_id().as_deref(), Some("t2"));

        // Same for a failed switch: a concurrent close of t4 and retitle
        // of t1 survive the rollback of the active-flag flip.
        let (url, switch_undo) = switch_tab_for_rollback("3").expect("switch resolves");
        assert_eq!(url, "https://example.com/3");
        assert_eq!(close_tab("t4").expect("close t4"), "t4");
        update_tab("t1", "https://example.com/1-changed", "One changed");
        rollback_tab_switch(&switch_undo);
        let tabs = snapshot_tab_registry();
        assert_eq!(
            tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t1", "t2", "t3"],
            "concurrently closed tab must not be resurrected"
        );
        assert_eq!(tabs[0].title, "One changed");
        assert_eq!(active_id().as_deref(), Some("t2"));

        restore_tab_registry(Vec::new());
    }

    #[tokio::test]
    async fn tab_navigation_lock_blocks_concurrent_holders() {
        let guard = lock_tab_navigation().await;
        let blocked =
            tokio::time::timeout(std::time::Duration::from_millis(100), lock_tab_navigation())
                .await;
        assert!(
            blocked.is_err(),
            "a second tab navigation must wait while the first holds the lock"
        );
        drop(guard);
        let _second =
            tokio::time::timeout(std::time::Duration::from_secs(5), lock_tab_navigation())
                .await
                .expect("lock must be free once the first guard is dropped");
    }
}
