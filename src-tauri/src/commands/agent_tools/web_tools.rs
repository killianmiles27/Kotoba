//! Web research, live browser controls, image fetch and ID resolution tools.

use super::{
    guard_web_egress, guard_web_fetch_url, parse_args, parse_field, required_string, ToolResult,
};
use crate::{
    browser,
    web::{SearchKeys, SearchOptions},
};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

pub(super) async fn execute_browser_tool(app: &AppHandle, name: &str, args_json: &str) -> Result<ToolResult, String> {
    let args = parse_args(args_json)?;
    let required = |field| required_string(&args, field);
    match name {
        "browser_open_and_read" => {
            let url = required("url")?;
            guard_web_fetch_url("browser_open_and_read", &url)?;
            let (page, live) = browser::open_live_page(app, url, |url| {
                let _ = app.emit("agent://ui", json!({"type": "open_browser", "url": url}));
            })
            .await?;
            let page = enrich_pdf_page(page, url).await;
            let final_url = page["url"].as_str().unwrap_or(url).to_string();
            let title = page["title"].as_str().unwrap_or(url).to_string();
            // Serialize the registry mutation against any in-flight tab
            // open/switch/close holding the navigation lock: recording
            // between its speculation and rollback could evict a tab that
            // rollback is about to restore.
            let (tab_id, _replaced) = {
                let _tab_guard = browser::lock_tab_navigation().await;
                browser::record_tab_open(&final_url, &title)
            };
            Ok(ToolResult {
                summary: if live { format!("Opened and read {title}") } else { format!("Read {title} using the static reader") },
                output: json!({"ok": true, "live": live, "tab_id": tab_id, "page": page}),
            })
        }
        "browser_open_tab" => {
            let url = required("url")?;
            guard_web_fetch_url("browser_open_tab", &url)?;
            // Serialize tab navigation: holding the lock across the awaited
            // navigation means no concurrent open/switch/close can
            // interleave between this speculative record and its outcome.
            // record_tab_open makes the new tab active and may evict the
            // oldest inactive tab to stay within MAX_BROWSER_TABS; on
            // failure, roll back only this mutation (new tab out, evicted
            // tab back at its position, previous tab re-activated) instead
            // of restoring a whole-registry snapshot, which could erase or
            // resurrect tabs a concurrent call changed meanwhile.
            let _tab_guard = browser::lock_tab_navigation().await;
            let (tab_id, undo) = browser::record_tab_open_for_rollback(url, url);
            let opened = browser::open_live_page(app, url, |final_url| {
                let _ = app.emit("agent://ui", json!({"type": "open_browser_tab", "id": tab_id.clone(), "url": final_url}));
            })
            .await;
            let (page, live) = match opened {
                Ok(opened) => opened,
                Err(error) => {
                    browser::rollback_tab_open(&undo);
                    return Err(error);
                }
            };
            let page = enrich_pdf_page(page, url).await;
            let final_url = page["url"].as_str().unwrap_or(url).to_string();
            let title = page["title"].as_str().unwrap_or(url).to_string();
            browser::update_tab(&tab_id, &final_url, &title);
            Ok(ToolResult {
                summary: if live { format!("Opened and read {title} in a new browser tab") } else { format!("Read {title} in a new browser tab using the static reader") },
                output: json!({"ok": true, "live": live, "tab_id": tab_id, "page": page}),
            })
        }
        "browser_switch_tab" => {
            let tab = required("tab")?;
            // Serialize tab navigation (see browser_open_tab). switch_tab
            // flips the active flags before navigation settles and leaves
            // the registry untouched on resolution errors; a guard
            // rejection or failed open rolls back only that flip via the
            // undo token, restoring the previously active tab without
            // clobbering concurrent tab mutations.
            let _tab_guard = browser::lock_tab_navigation().await;
            let (url, undo) = browser::switch_tab_for_rollback(tab)?;
            if let Err(error) = guard_web_fetch_url("browser_switch_tab", &url) {
                browser::rollback_tab_switch(&undo);
                return Err(error);
            }
            let tab_id = undo.tab_id().to_string();
            let opened = browser::open_live_page(app, &url, |final_url| {
                let _ = app.emit("agent://ui", json!({"type": "switch_browser_tab", "id": tab_id.clone(), "url": final_url}));
            })
            .await;
            let (page, live) = match opened {
                Ok(opened) => opened,
                Err(error) => {
                    browser::rollback_tab_switch(&undo);
                    return Err(error);
                }
            };
            let page = enrich_pdf_page(page, &url).await;
            let final_url = page["url"].as_str().unwrap_or(&url).to_string();
            let title = page["title"].as_str().unwrap_or(&url).to_string();
            browser::update_tab(&tab_id, &final_url, &title);
            Ok(ToolResult {
                summary: if live { format!("Switched and read {title} in the live browser") } else { format!("Switched and read {title} using the static reader") },
                output: json!({"ok": true, "live": live, "tab_id": tab_id, "page": page}),
            })
        }
        "browser_close_tab" => {
            let tab = required("tab")?;
            // Serialize with in-flight opens/switches so a close cannot
            // land between another call's speculative tab mutation and
            // its commit/rollback.
            let _tab_guard = browser::lock_tab_navigation().await;
            let closed_id = browser::close_tab(tab)?;
            let _ = app.emit("agent://ui", json!({"type": "close_browser_tab", "id": closed_id}));
            Ok(ToolResult {
                summary: format!("Closed browser tab {closed_id}"),
                output: json!({"ok": true, "tab_id": closed_id, "tabs": browser::list_tabs()}),
            })
        }
        "browser_list_tabs" => {
            let tabs = browser::list_tabs();
            let count = tabs.len();
            Ok(ToolResult {
                summary: format!("Listed {count} open browser tabs"),
                output: json!({"ok": true, "tabs": tabs, "count": count}),
            })
        }
        "browser_read" => {
            let page = browser::read_current_page(app).await?;
            let title = page["title"].as_str().unwrap_or("the current page");
            Ok(ToolResult {
                summary: format!("Re-read {title} in the live browser"),
                output: json!({"ok": true, "page": page}),
            })
        }
        "browser_scroll" => {
            let direction = required("direction")?;
            if !matches!(direction, "down" | "up" | "top" | "bottom") {
                return Err("Direction must be down, up, top or bottom".into());
            }
            let amount = args.get("amount").map(|value| {
                value.as_u64().filter(|amount| *amount > 0)
                    .ok_or_else(|| "Scroll amount must be a positive integer".to_string())
            }).transpose()?;
            let page = browser::live_action(app, "scroll", &[json!(direction), json!(amount)]).await?;
            Ok(ToolResult {
                summary: format!("Scrolled {direction} in the live browser"),
                output: json!({"ok": true, "page": page}),
            })
        }
        "browser_click" => {
            let target = required("target")?;
            let result = browser::live_action(app, "click", &[json!(target)]).await?;
            let label = result["label"].as_str().unwrap_or(target);
            sync_page_tab(&result["page"]);
            let mut out = json!({"ok": true, "clicked": result["clicked"], "label": label});
            if let Some(nav) = result.get("navigated") {
                out["navigated"] = nav.clone();
            }
            if result.get("page").is_some_and(Value::is_object) {
                out["page"] = result["page"].clone();
            }
            Ok(ToolResult {
                summary: format!("Clicked '{label}'"),
                output: out,
            })
        }
        "browser_click_at" => {
            let x = args.get("x").and_then(Value::as_i64).ok_or_else(|| "Expected x to be an integer".to_string())?;
            let y = args.get("y").and_then(Value::as_i64).ok_or_else(|| "Expected y to be an integer".to_string())?;
            let result = browser::live_action(app, "clickAt", &[json!(x), json!(y)]).await?;
            let label = result["label"].as_str().unwrap_or("");
            sync_page_tab(&result["page"]);
            let mut out = json!({"ok": true, "clicked": result["clicked"], "x": x, "y": y, "label": label});
            if let Some(nav) = result.get("navigated") {
                out["navigated"] = nav.clone();
            }
            if result.get("page").is_some_and(Value::is_object) {
                out["page"] = result["page"].clone();
            }
            Ok(ToolResult {
                summary: if label.is_empty() { format!("Clicked ({x}, {y})") } else { format!("Clicked '{label}' at ({x}, {y})") },
                output: out,
            })
        }
        "browser_type" => {
            let target = required("target")?;
            let text = args.get("text").and_then(Value::as_str)
                .ok_or_else(|| "Expected text to be a string".to_string())?;
            let submit = args.get("submit").map(|value| {
                value.as_bool().ok_or_else(|| "Submit must be a boolean".to_string())
            }).transpose()?.unwrap_or(false);
            let result = browser::live_action(app, "type", &[json!(target), json!(text), json!(submit)]).await?;
            let label = result["label"].as_str().unwrap_or(target);
            sync_page_tab(&result["page"]);
            let mut out = json!({"ok": true, "typed": result["typed"], "label": label});
            if let Some(nav) = result.get("navigated") {
                out["navigated"] = nav.clone();
            }
            if result.get("page").is_some_and(Value::is_object) {
                out["page"] = result["page"].clone();
            }
            Ok(ToolResult {
                summary: format!("Typed into '{label}'"),
                output: out,
            })
        }
        "browser_select" => {
            let target = required("target")?;
            let value = required("value")?;
            let result = browser::live_action(app, "select", &[json!(target), json!(value)]).await?;
            let label = result["label"].as_str().unwrap_or(target);
            let selected_text = result["text"].as_str().unwrap_or(value);
            sync_page_tab(&result["page"]);
            let mut out = json!({
                "ok": true,
                "selected": result["selected"],
                "label": label,
                "value": result["value"],
                "text": selected_text,
            });
            if let Some(nav) = result.get("navigated") {
                out["navigated"] = nav.clone();
            }
            if result.get("page").is_some_and(Value::is_object) {
                out["page"] = result["page"].clone();
            }
            Ok(ToolResult {
                summary: format!("Selected '{selected_text}' in '{label}'"),
                output: out,
            })
        }
        "browser_press_key" => {
            let key = required("key")?;
            let result = browser::live_action(app, "pressKey", &[json!(key)]).await?;
            sync_page_tab(&result["page"]);
            let mut out = json!({"ok": true, "pressed": result["pressed"], "key": key});
            if let Some(nav) = result.get("navigated") {
                out["navigated"] = nav.clone();
            }
            if result.get("page").is_some_and(Value::is_object) {
                out["page"] = result["page"].clone();
            }
            Ok(ToolResult {
                summary: format!("Pressed '{key}' in the live browser"),
                output: out,
            })
        }
        "browser_back" => {
            let result = browser::live_action(app, "goBack", &[]).await?;
            sync_page_tab(&result["page"]);
            let title = result["page"]["title"].as_str().unwrap_or("previous page");
            Ok(ToolResult {
                summary: format!("Navigated back to {title}"),
                output: json!({
                    "ok": true,
                    "backed": true,
                    "navigated": result["navigated"],
                    "page": result["page"],
                }),
            })
        }
        "browser_highlight" => {
            let phrase = required("phrase")?;
            let result = browser::live_action(app, "highlight", &[json!(phrase)]).await?;
            Ok(ToolResult {
                summary: "Highlighted a passage in the live browser".into(),
                output: json!({"ok": true, "highlighted": result["highlighted"], "text": result["text"]}),
            })
        }
        "browser_wait" => {
            let seconds = args
                .get("seconds")
                .and_then(Value::as_u64)
                .ok_or_else(|| "Expected seconds to be a whole number".to_string())?;
            if !(1..=20).contains(&seconds) {
                return Err("Seconds must be between 1 and 20".into());
            }
            let page = browser::wait_and_read(app, seconds).await?;
            Ok(ToolResult {
                summary: format!("Waited {seconds}s for the live page to settle"),
                output: json!({"ok": true, "seconds": seconds, "page": page}),
            })
        }
        "browser_screenshot" => {
            let (capture_id, _path, width, height) = browser::capture_screenshot(app).await?;
            let metrics = browser::viewport_metrics(app).await;
            let (viewport_width, viewport_height, dpr) = metrics.unwrap_or((width, height, 1.0));
            Ok(ToolResult {
                summary: format!("Captured the live browser viewport ({viewport_width} × {viewport_height} CSS px; PNG {width} × {height})"),
                output: json!({
                    "ok": true,
                    "capture_id": capture_id,
                    "width": width,
                    "height": height,
                    "viewport_width": viewport_width,
                    "viewport_height": viewport_height,
                    "device_pixel_ratio": dpr,
                    "visual_inspection": "The captured PNG is attached directly to your next turn so you can inspect canvases, charts, maps, iframes, and layout visually. Use CSS viewport coordinates (0..viewport_width, 0..viewport_height) with browser_click_at(x, y).",
                    "embed_hint": format!(
                        "<img src=\"capture://{capture_id}\" alt=\"describe the screenshot\">"
                    ),
                }),
            })
        }
        "browser_request_human_help" => {
            // Placeholder when called outside the interactive loop; the real
            // pause-and-ask flow is intercepted in commands/mod.rs (Wave 2).
            let reason = required("reason")?;
            Err(format!("browser_request_human_help is a placeholder outside the interactive live-browser loop (reason: {reason}); it cannot pause for human input here. Open the page in the watchable live browser and ask the user to complete the CAPTCHA, sign-in, 2FA prompt, or interactive gate directly."))
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}


fn sync_page_tab(page: &Value) {
    if !page.is_object() {
        return;
    }
    let url = page.get("url").and_then(Value::as_str).unwrap_or("");
    let title = page.get("title").and_then(Value::as_str).unwrap_or("");
    browser::sync_active_tab(url, title);
}

/// If `page` came from a `.pdf` URL (or carries <120 chars of text for one),
/// fetch the PDF bytes and replace the empty snapshot with extracted text.
async fn enrich_pdf_page(mut page: Value, url: &str) -> Value {
    let final_url = page.get("url").and_then(Value::as_str).unwrap_or(url).to_string();
    if !browser::is_pdf_url(url) && !browser::is_pdf_url(&final_url) {
        return page;
    }
    let text_len = page
        .get("text")
        .and_then(Value::as_str)
        .map(|s| s.chars().count())
        .or_else(|| page.get("excerpt").and_then(Value::as_str).map(|s| s.chars().count()))
        .unwrap_or(0);
    let target = browser::normalize_url(&final_url);
    match browser::fetch_pdf_text(&target).await {
        Ok(text) => {
            if text.chars().count() <= text_len && text_len >= 120 {
                return page;
            }
            let excerpt: String = text.chars().take(8000).collect();
            if let Some(obj) = page.as_object_mut() {
                obj.insert("text".to_string(), Value::String(excerpt.clone()));
                obj.insert("excerpt".to_string(), Value::String(excerpt));
                obj.insert("is_pdf".to_string(), Value::Bool(true));
            }
            page
        }
        Err(_) => page,
    }
}

/// Read 1-8 URLs in one concurrent round. HTML pages go through the
/// `crate::web::extract::fetch_and_extract` pipeline (FTS5 page/chunk
/// cache + BM25 passages); `.pdf` URLs keep the dedicated PDF text
/// extraction. An optional `focus` question returns BM25 top-k passages
/// instead of full excerpts (3-5x fewer tokens). JS-shell / human-gate
/// outcomes surface as `needs_live_browser` / `requires_human_verification`
/// flags; the tools only detect gates, never solve or bypass them.
pub(super) async fn read_urls_batch(args: &Value) -> Result<ToolResult, String> {
    let urls: Vec<String> = parse_field(args, "urls")?;
    let urls: Vec<String> = urls
        .into_iter()
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .collect();
    if urls.is_empty() {
        return Err("read_urls_batch requires at least one non-empty URL".into());
    }
    if urls.len() > 8 {
        return Err("read_urls_batch accepts at most 8 URLs at once".into());
    }
    // Check every URL before opening a client: a blocked profile must not
    // leak egress through a partially fetched batch.
    for url in &urls {
        guard_web_fetch_url("read_urls_batch", url)?;
    }
    let focus: String = match args.get("focus") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim().to_string(),
        Some(_) => return Err("focus must be a string".into()),
    };
    // One shared cache + one no-redirect client for the whole batch: every
    // redirect hop gets its own SSRF/DNS check inside `fetch_and_extract`.
    // DETECTION ONLY for human-verification gates: never solve/bypass.
    let cache = crate::commands::open_web_cache();
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    async fn read_one(
        client: &reqwest::Client,
        cache: &crate::web::WebCache,
        raw_url: &str,
        focus: &str,
    ) -> Value {
        let normalized = browser::normalize_url(raw_url);
        if browser::is_ad_tracker_url(&normalized) {
            return json!({"url": normalized, "title": "", "excerpt": "", "error": "Blocked ad/tracker URL", "needs_live_browser": false, "requires_human_verification": false});
        }
        if browser::is_pdf_url(&normalized) {
            return match browser::fetch_pdf_text(&normalized).await {
                Ok(text) => {
                    let excerpt: String = text.chars().take(4000).collect();
                    let title = url::Url::parse(&normalized)
                        .ok()
                        .and_then(|u| u.path_segments().and_then(|s| s.last().map(|s| s.to_string())))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "PDF".to_string());
                    json!({"url": normalized, "title": title, "excerpt": excerpt, "needs_live_browser": false, "requires_human_verification": false})
                }
                Err(error) => json!({"url": normalized, "title": "", "excerpt": "", "error": error, "needs_live_browser": false, "requires_human_verification": false}),
            };
        }
        match crate::web::extract::fetch_and_extract(client, cache, &normalized, focus, 4000).await {
            Ok(page) => {
                let needs_live = matches!(page.status.as_str(), "live" | "human");
                let requires_human = page.status == "human";
                let hint = if requires_human {
                    "Human verification gate detected in static fetch. Open this URL in the watchable live browser (browser_open_and_read) and ask the user to complete verification directly; do not attempt CAPTCHA solving or bypass."
                } else if needs_live {
                    "Static fetch returned only a JS shell (tiny text / enable-javascript / empty root). Open in the watchable live browser (browser_open_and_read)."
                } else {
                    ""
                };
                if page.status == "err" {
                    return json!({"url": page.url, "title": page.title, "excerpt": "", "error": page.markdown, "needs_live_browser": false, "requires_human_verification": false, "hint": hint});
                }
                // Focused reads return BM25 passages (heading + body) in
                // place of full-page text; unfocused reads get an excerpt.
                let (excerpt, passages) = if !focus.is_empty() && page.status == "ok" {
                    let joined = page
                        .passages
                        .iter()
                        .map(|p| {
                            if p.heading.is_empty() {
                                p.body.clone()
                            } else {
                                format!("## {}\n{}", p.heading, p.body)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    (truncate_text(&joined, 4000), json!(page.passages))
                } else {
                    (truncate_text(&page.markdown, 4000), json!([]))
                };
                json!({"url": page.url, "title": page.title, "excerpt": excerpt, "passages": passages, "needs_live_browser": needs_live, "requires_human_verification": requires_human, "hint": hint})
            }
            Err(error) => json!({"url": normalized, "title": "", "excerpt": "", "error": error.to_string(), "needs_live_browser": false, "requires_human_verification": false}),
        }
    }
    // Up to 8 pages concurrently: agents fan out search results instead
    // of serial live-browser reads.
    let results = futures_util::future::join_all(urls.iter().map(|u| read_one(&client, &cache, u.as_str(), focus.as_str()))).await;
    let count = results.len();
    Ok(ToolResult {
        summary: format!("Read {count} URLs in one batch"),
        output: json!({"ok": true, "results": results, "count": count}),
    })
}

fn truncate_text(s: &str, max_chars: usize) -> String {
    if max_chars == 0 || s.chars().count() <= max_chars {
        return s.to_string();
    }
    s.chars().take(max_chars).collect()
}



fn identifier_endpoint(kind: crate::web::research::IdentifierKind) -> Option<&'static str> {
    use crate::web::research::IdentifierKind as Kind;
    match kind {
        Kind::Doi => Some("https://api.crossref.org/works/"),
        Kind::Arxiv => Some("https://export.arxiv.org/api/query"),
        Kind::Pubmed => Some("https://eutils.ncbi.nlm.nih.gov/entrez/eutils/esummary.fcgi"),
        Kind::Cik => Some("https://data.sec.gov/submissions/"),
        Kind::Celex => Some("https://eur-lex.europa.eu/legal-content/EN/TXT/"),
        Kind::UkStatute => Some("https://www.legislation.gov.uk/search"),
        Kind::Unknown => None,
    }
}

pub(super) async fn resolve_academic_and_regulatory_ids_tool(args: &Value) -> Result<ToolResult, String> {
    let identifiers: Vec<String> = parse_field(args, "identifiers")?;
    if identifiers.is_empty() {
        return Err("resolve_academic_and_regulatory_ids requires identifiers".into());
    }
    for identifier in &identifiers {
        let kind = crate::web::research::classify_identifier(identifier);
        let endpoint = identifier_endpoint(kind).ok_or_else(|| {
            format!("unrecognised academic/regulatory identifier: '{identifier}'")
        })?;
        guard_web_egress("resolve_academic_and_regulatory_ids", endpoint)?;
    }
    let client = reqwest::Client::builder()
        .user_agent("Kotoba-Identifier-Resolver/1.0")
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| format!("could not build identifier resolver: {e}"))?;
    let mut resolved = Vec::new();
    let mut unavailable = Vec::new();
    for identifier in identifiers {
        match crate::web::research::resolve_academic_and_regulatory_ids(&client, &identifier).await {
            Ok(value) => resolved.push(value),
            Err(error) => unavailable.push(json!({ "identifier": identifier, "error": error })),
        }
    }
    Ok(ToolResult {
        summary: format!(
            "Resolved {}/{} identifier(s) from official metadata endpoints",
            resolved.len(),
            resolved.len() + unavailable.len()
        ),
        output: json!({
            "ok": !resolved.is_empty(),
            "resolved": resolved,
            "unavailable": unavailable
        }),
    })
}

pub(super) async fn deep_research(args: &Value, _state: Option<&crate::AppState>) -> Result<ToolResult, String> {
    let topic = required_string(args, "topic")?;
    let queries: Vec<String> = parse_field(args, "queries")?;
    let queries: Vec<String> = queries
        .into_iter()
        .map(|q| q.trim().to_string())
        .filter(|q| !q.is_empty())
        .collect();
    if !(2..=4).contains(&queries.len()) {
        return Err("deep_research requires 2-4 queries".into());
    }
    guard_web_egress("deep_research", "https://lite.duckduckgo.com/lite/")?;
    let session = crate::web::research::ResearchSession::live()?
        .with_options(crate::web::research::ResearchOptions {
            max_hops: 3,
            max_sources_per_query: 6,
            max_spans: 48,
            max_followups: 4,
            max_findings: 8,
        });
    // `ResearchSession::run` decomposes this combined brief, fans out to
    // primary sources, ingests immutable evidence spans, chases citation
    // gaps/contradictions and returns only anchored findings.
    let combined_query = format!("{}? {}", topic.trim().trim_end_matches(['?', '.', ' ']), queries.join("? "));
    let dossier = session.run(&combined_query).await?;
    let markdown = dossier.markdown();
    let count = dossier.findings.len();
    let evidence_count = dossier.evidence_count;
    let contradictions = dossier.contradictions.len();
    let gaps = dossier.gaps.len();
    Ok(ToolResult {
        summary: format!(
            "Deep research on '{topic}' completed {} hop(s): {count} anchored finding(s), {evidence_count} evidence span(s), {contradictions} contradiction(s), {gaps} gap(s)",
            dossier.hops
        ),
        output: json!({
            "ok": true,
            "topic": topic,
            "queries": queries,
            "dossier": dossier,
            "markdown": markdown,
            "count": count
        }),
    })
}

// Kept as a stable formatting helper for citation metadata.
#[allow(dead_code)]
fn format_citation(source: &Value) -> String {
    let title = source["title"].as_str().unwrap_or("Untitled");
    let url = source["url"].as_str().unwrap_or("");
    let doi = source["doi"].as_str().unwrap_or("");
    if !doi.is_empty() {
        let year = source["year"].as_i64().map(|y| y.to_string()).unwrap_or_else(|| "n.d.".to_string());
        let journal = source["journal"].as_str().unwrap_or("");
        let authors: Vec<&str> = source["authors"].as_array().map(|a| {
            a.iter()
                .filter_map(|author| author["family"].as_str().or_else(|| author["name"].as_str()))
                .collect()
        }).unwrap_or_default();
        let author_str = if authors.is_empty() { "Unknown".to_string() } else { authors.join(", ") };
        if journal.is_empty() {
            format!("{} ({}). {}. https://doi.org/{}", author_str, year, title, doi.trim())
        } else {
            format!("{} ({}). {}. {}. https://doi.org/{}", author_str, year, title, journal, doi.trim())
        }
    } else if !url.is_empty() {
        format!("{}. {}", title, url)
    } else {
        title.to_string()
    }
}

/// Tiered web search: configured BYOK providers (Tavily / Brave / Exa /
/// Serper) first, then the keyless built-in RRF tier (DuckDuckGo HTML +
/// Bing RSS, plus intent-triggered Hacker News / Wikipedia / Crossref).
/// Without a managed `AppState` (unit tests, previews) the keyless tier
/// runs alone, so the tool never hard-fails for missing keys.
pub(super) async fn web_search(
    query: &str,
    state: Option<&crate::AppState>,
    fresh: Option<&str>,
    site: Option<&str>,
) -> Result<ToolResult, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("query must not be empty".into());
    }
    if let Some(f) = fresh {
        if !matches!(f, "day" | "week" | "month" | "year") {
            return Err("fresh must be 'day', 'week', 'month' or 'year'".into());
        }
    }
    let (provider, keys) = match state {
        Some(state) => crate::commands::load_search_keys(state),
        None => ("auto".to_string(), SearchKeys::default()),
    };
    // Search has no caller-supplied URL, so gate the endpoint it will dial.
    // Auto mode may still fall back to the built-in tier, whose DuckDuckGo
    // endpoint is the representative check below.
    let search_endpoint = match provider.as_str() {
        "tavily" => "https://api.tavily.com/search",
        "brave" => "https://api.search.brave.com/res/v1/web/search",
        "exa" => "https://api.exa.ai/search",
        "serper" => "https://google.serper.dev/search",
        _ => "https://lite.duckduckgo.com/lite/",
    };
    guard_web_egress("web_search", search_endpoint)?;
    let cache = crate::commands::open_web_cache();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let options = SearchOptions {
        query: query.to_string(),
        max_results: 0,
        fresh: fresh.map(str::to_string),
        site: site.map(str::to_string),
    };
    let output = crate::web::search::search(&client, &cache, &options, &keys)
        .await
        .map_err(|e| e.to_string())?;
    if output.results.is_empty() {
        let note = output.note.unwrap_or_else(|| "no results".to_string());
        return Err(format!("Web search returned no results: {note}"));
    }
    let unavailable: Vec<String> = output
        .note
        .clone()
        .map(|n| vec![n])
        .unwrap_or_default();
    let via = output.via.clone();
    let cached = output.cached;
    let sources: Vec<Value> = output
        .results
        .into_iter()
        .map(|hit| {
            json!({
                "source": hit.source,
                "title": hit.title,
                "url": hit.url,
                "excerpt": hit.snippet,
                "date": hit.date,
                "content": hit.content,
            })
        })
        .collect();
    let count = sources.len();
    Ok(ToolResult {
        summary: format!("Found {count} sources for '{query}' via {via}"),
        output: json!({"ok": true, "via": via, "cached": cached, "sources": sources, "unavailable": unavailable}),
    })
}


