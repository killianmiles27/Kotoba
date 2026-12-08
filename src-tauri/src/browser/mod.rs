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

use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::webview::WebviewBuilder;
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Runtime, WebviewUrl};
use url::Url;

use html_snapshot::{demo_snapshot, snapshot_from_html};

pub use html_snapshot::{
    detect_image_magic, is_ad_tracker_host, is_ad_tracker_url, normalize_url,
    parse_jpeg_dimensions, parse_png_dimensions, AD_TRACKER_DOMAINS, PageLink, PageSnapshot,
};
pub(crate) use runtime_js::{fast_cursor_script, ref_invalidation_script};
use runtime_js::{fast_cursor_env_enabled, LIVE_BROWSER_RUNTIME};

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
    get_browser(app)?.navigate(parsed).map_err(|e| e.to_string())?;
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
    std::fs::create_dir_all(&captures_dir)
        .map_err(|e| format!("failed to create captures dir {}: {e}", captures_dir.display()))?;
    let file_path = captures_dir.join(format!("{capture_id}.{ext}"));
    let byte_len = bytes.len();
    std::fs::write(&file_path, &bytes)
        .map_err(|e| format!("Failed to save fetched image to {}: {e}", file_path.display()))?;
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
                || previous.as_ref().is_some_and(|old| state["started"] != old["started"]);
            if let Some(current) = current.filter(|url| {
                matches!(url.scheme(), "http" | "https") && (*url == requested || changed || (url.origin() == requested.origin() && url.path() == requested.path()))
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
    Ok((serde_json::to_value(page).map_err(|error| error.to_string())?, false))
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
                    if let Some(candidate) = state["url"].as_str().and_then(|url| Url::parse(url).ok()) {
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
    let url = state["url"].as_str().and_then(|url| Url::parse(url).ok())
        .ok_or_else(|| "The live browser has no loaded page".to_string())?;
    check_browser_egress_allowed(url.as_str())?;
    public_addresses(&url).await?;
    // The document generation before the action: used to decide whether a
    // navigation really happened once the lock has been released/re-acquired.
    let before_generation = state["started"].clone();
    let before_url = url.as_str().to_string();
    let result = live_action_on(app, action, args, &url).await;

    if matches!(action, "click" | "type" | "clickAt" | "select" | "pressKey" | "goBack") {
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
                        "The live page navigated but the new page did not finish loading".to_string(),
                    )
                }
            };
            let new_document = settled_url.as_str() != before_url || generation != before_generation;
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
    let id = serde_json::to_string(&uuid::Uuid::new_v4().to_string()).map_err(|error| error.to_string())?;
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
                    return Err(result["error"].as_str().unwrap_or("Live browser action failed").to_string());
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
