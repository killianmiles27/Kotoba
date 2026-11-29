//! Live end-to-end hillclimb benchmark for Kotoba using the user's connected
//! OpenCode Go provider (`deepseek-v4.1-flash` / DeepSeek V4.1 Flash 1017).
//!
//! Uses a fresh in-memory WebCache and NEVER writes to the user's real DB or
//! prints any API key.
//!
//! Run:
//!   cargo run --manifest-path src-tauri/Cargo.toml --example hillclimb_eval -- --case all

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use kotoba_lib::browser::fetch_page_markdown;
use kotoba_lib::commands::{GOLDFISH_REVIEW_PROMPT, SYSTEM_PROMPT};
use kotoba_lib::office::export_artifact_bytes;
use kotoba_lib::providers::{
    build_provider, AssistantToolCall, LlmProvider, StreamEvent, ToolDefinition,
    UnifiedChatRequest, UnifiedMessage,
};
use kotoba_lib::sandbox::{execute_code, CodeLanguage};
use kotoba_lib::secrets::SecretStore;
use kotoba_lib::storage::Database;
use kotoba_lib::web::{fetch_and_extract, search::search, SearchKeys, SearchOptions, WebCache};

fn user_db_path() -> PathBuf {
    if let Ok(p) = std::env::var("KOTOBA_DB_PATH") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("kotoba").join("kotoba.db");
    }
    PathBuf::from("kotoba.db")
}

fn eval_tools() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "web_search".into(),
            description: "Search the web locally across multiple engines (DDG, Bing RSS, arXiv, Crossref, Wikipedia, HN). Returns ranked URLs and snippets.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "max_results": { "type": "integer" },
                    "fresh": { "type": "string", "enum": ["day", "week", "month", "year"] }
                },
                "required": ["query"]
            }),
        },
        ToolDefinition {
            name: "read_urls_batch".into(),
            description: "Fetch and extract clean Markdown from 1-6 public URLs in parallel. Pass focus='<question>' for BM25 top passages.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "urls": { "type": "array", "items": { "type": "string" } },
                    "focus": { "type": "string" }
                },
                "required": ["urls"]
            }),
        },
        ToolDefinition {
            name: "create_doc".into(),
            description: "Create a publication-grade HTML document in Docs Studio.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "html": { "type": "string" }
                },
                "required": ["title", "html"]
            }),
        },
        ToolDefinition {
            name: "update_doc".into(),
            description: "Update the existing HTML document in Docs Studio with revised HTML.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "html": { "type": "string" }
                },
                "required": ["html"]
            }),
        },
        ToolDefinition {
            name: "create_slides".into(),
            description: "Create a 1280x720 presentation deck in Slides Studio.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "slides": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "kicker": { "type": "string" },
                                "title": { "type": "string" },
                                "subtitle": { "type": "string" },
                                "stat": { "type": "string" },
                                "stat_label": { "type": "string" },
                                "bullets": { "type": "array", "items": { "type": "string" } },
                                "notes": { "type": "string" }
                            },
                            "required": ["title"]
                        }
                    }
                },
                "required": ["title", "slides"]
            }),
        },
        ToolDefinition {
            name: "browser_open".into(),
            description: "Open a live web page in Kotoba's browser engine and return its title, clean markdown content, and clickable links so you can follow links or inspect primary pages directly.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string" }
                },
                "required": ["url"]
            }),
        },
        ToolDefinition {
            name: "execute_code".into(),
            description: "Run Python or JavaScript code locally in a sandbox for calculations and verification.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "language": { "type": "string", "enum": ["python", "javascript"] },
                    "code": { "type": "string" }
                },
                "required": ["language", "code"]
            }),
        },
    ]
}

fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn analyze_prose(text: &str) {
    let lower = text.to_lowercase();
    let banned = [
        "delve", "tapestry", "testament", "pivotal", "foster", "underscore",
        "furthermore", "moreover", "in conclusion", "it is important to note",
        "in today's", "let's dive in", "here's what you need to know",
        "that is the real win", "let that sink in", "multifaceted", "realm",
    ];
    let mut hits = Vec::new();
    for b in banned {
        let c = lower.matches(b).count();
        if c > 0 {
            hits.push(format!("{b}×{c}"));
        }
    }
    let not_just = lower.matches("not just ").count()
        + lower.matches("not only ").count()
        + lower.matches("not merely ").count();
    let em_dashes = text.matches('—').count();
    let sentences: Vec<usize> = text
        .split(|c| c == '.' || c == '!' || c == '?')
        .map(|s| s.split_whitespace().count())
        .filter(|&n| n >= 3)
        .collect();
    let (mean, std_dev) = if !sentences.is_empty() {
        let m = sentences.iter().sum::<usize>() as f64 / sentences.len() as f64;
        let var = sentences
            .iter()
            .map(|&n| (n as f64 - m).powi(2))
            .sum::<f64>()
            / sentences.len() as f64;
        (m, var.sqrt())
    } else {
        (0.0, 0.0)
    };
    let words = text.split_whitespace().count();
    println!(
        "  [PROSE] words={words}, sentences={}, avg_len={mean:.1}, burstiness_sd={std_dev:.1}, em_dashes={em_dashes}, not_just_contrasts={not_just}, banned_hits={:?}",
        sentences.len(),
        hits
    );
}

async fn run_stream_once(
    provider: &dyn LlmProvider,
    req: UnifiedChatRequest,
) -> Result<(String, Vec<AssistantToolCall>, u64, f64), String> {
    let cancel = CancellationToken::new();
    let (tx, mut rx) = mpsc::channel::<StreamEvent>(256);

    let mut text = String::new();
    let mut calls: Vec<AssistantToolCall> = Vec::new();
    let mut out_tokens: u64 = 0;
    let mut first_at: Option<Instant> = None;
    let mut streamed_chars: usize = 0;

    let stream_fut = provider.stream_chat(req, tx, cancel);
    let drain_fut = async {
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::TextDelta { delta, .. } => {
                    if first_at.is_none() {
                        first_at = Some(Instant::now());
                    }
                    streamed_chars += delta.chars().count();
                    text.push_str(&delta);
                }
                StreamEvent::ThinkingDelta { delta, .. } => {
                    if first_at.is_none() {
                        first_at = Some(Instant::now());
                    }
                    streamed_chars += delta.chars().count();
                }
                StreamEvent::ToolCallStart {
                    tool_call_id,
                    name,
                    args_json,
                    ..
                } => {
                    calls.push(AssistantToolCall {
                        id: tool_call_id,
                        name,
                        arguments: args_json,
                    });
                }
                StreamEvent::Usage { tokens_out, .. } => {
                    out_tokens = out_tokens.max(tokens_out);
                }
                StreamEvent::Error { error, .. } => return Err(error),
                StreamEvent::Done { .. } => break,
                _ => {}
            }
        }
        Ok(())
    };

    let (res_stream, res_drain) = tokio::join!(stream_fut, drain_fut);
    res_drain?;
    if let Err(e) = res_stream {
        return Err(e.to_string());
    }

    let tps = if let Some(t0) = first_at {
        let secs = t0.elapsed().as_secs_f64().max(0.05);
        let toks = if out_tokens > 0 {
            out_tokens as f64
        } else {
            streamed_chars as f64 / 4.0
        };
        toks / secs
    } else {
        0.0
    };
    Ok((text, calls, out_tokens, tps))
}

async fn run_case(
    case_num: usize,
    name: &str,
    prompt: &str,
    provider: &dyn LlmProvider,
    model_id: &str,
    client: &reqwest::Client,
    cache: &WebCache,
) {
    println!("\n================================================================");
    println!("CASE {case_num}: {name}");
    println!("================================================================");
    let started = Instant::now();
    let mut messages = vec![UnifiedMessage::text("user", prompt)];
    let tools = eval_tools();
    let mut visited_urls: Vec<String> = Vec::new();
    let mut artifact: Option<(String, String, String)> = None;
    let mut goldfish_ran = false;
    let mut final_reply = String::new();
    let mut last_tps = 0.0;

    for round in 0..16 {
        let req = UnifiedChatRequest {
            messages: messages.clone(),
            model_id: model_id.to_string(),
            effort: Some("high".to_string()),
            system_prompt: Some(SYSTEM_PROMPT.to_string()),
            session_id: Some(format!("hillclimb-case-{case_num}")),
            tools: tools.clone(),
        };
        let (text, calls, _out_toks, tps) = match run_stream_once(provider, req).await {
            Ok(v) => v,
            Err(e) => {
                println!("  [ERROR round {round}] {e}");
                break;
            }
        };
        last_tps = tps;
        println!(
            "  [round {round}] text_chars={}, tool_calls={}, tps={tps:.1}",
            text.len(),
            calls.len()
        );

        if calls.is_empty() {
            final_reply = text.clone();
            if !goldfish_ran {
                if let Some((ref kind, ref title, ref content_json)) = artifact {
                    goldfish_ran = true;
                    let review_input = format!(
                        "Artifact kind: {kind}\nTitle: {title}\nVisited URLs:\n{}\n\nArtifact content:\n{}",
                        visited_urls.join("\n"),
                        content_json.chars().take(24_000).collect::<String>()
                    );
                    let gf_req = UnifiedChatRequest {
                        messages: vec![UnifiedMessage::text("user", review_input)],
                        model_id: model_id.to_string(),
                        effort: Some("medium".to_string()),
                        system_prompt: Some(GOLDFISH_REVIEW_PROMPT.to_string()),
                        session_id: Some(format!("goldfish-case-{case_num}")),
                        tools: Vec::new(),
                    };
                    match run_stream_once(provider, gf_req).await {
                        Ok((gf_text, _, _, gf_tps)) => {
                            let trimmed = gf_text.trim();
                            println!(
                                "  [GOLDFISH] tps={gf_tps:.1} verdict:\n    {}",
                                trimmed.replace('\n', "\n    ")
                            );
                            if !trimmed.to_uppercase().starts_with("APPROVED")
                                && !trimmed.is_empty()
                            {
                                messages.push(UnifiedMessage::text("assistant", text));
                                messages.push(UnifiedMessage::text(
                                    "user",
                                    format!(
                                        "[Internal quality review — fix these concrete issues with update_doc/create_slides, then give your concise final reply without mentioning this review]:\n{trimmed}"
                                    ),
                                ));
                                continue;
                            }
                        }
                        Err(e) => println!("  [GOLDFISH ERROR] {e}"),
                    }
                }
            }
            break;
        }

        messages.push(UnifiedMessage {
            role: "assistant".into(),
            content: text,
            images: Vec::new(),
            tool_calls: calls.clone(),
            tool_call_id: None,
            reasoning_content: None,
            response_items: Vec::new(),
        });

        for call in calls {
            let args_val: Value = serde_json::from_str(&call.arguments).unwrap_or(json!({}));
            let result_str = match call.name.as_str() {
                "web_search" => {
                    let q = args_val.get("query").and_then(|v| v.as_str()).unwrap_or("");
                    let max_r = args_val
                        .get("max_results")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(8) as usize;
                    let fresh = args_val
                        .get("fresh")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    let opts = SearchOptions {
                        query: q.to_string(),
                        max_results: max_r,
                        fresh,
                        site: None,
                    };
                    match search(client, cache, &opts, &SearchKeys::default()).await {
                        Ok(out) => {
                            println!(
                                "    [web_search] q={q:?} -> {} hits (via={})",
                                out.results.len(),
                                out.via
                            );
                            for h in out.results.iter().take(4) {
                                println!("      - {} ({})", h.title, h.url);
                            }
                            serde_json::to_string(&out).unwrap_or_default()
                        }
                        Err(e) => {
                            println!("    [web_search ERR] q={q:?} -> {e}");
                            json!({ "error": e }).to_string()
                        }
                    }
                }
                "read_urls_batch" => {
                    let urls: Vec<String> = args_val
                        .get("urls")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let focus = args_val.get("focus").and_then(|v| v.as_str()).unwrap_or("");
                    let mut pages = Vec::new();
                    for u in urls.into_iter().take(6) {
                        visited_urls.push(u.clone());
                        match fetch_and_extract(client, cache, &u, focus, 5000).await {
                            Ok(p) => {
                                let passage_chars: usize =
                                    p.passages.iter().map(|ps| ps.body.len()).sum();
                                println!(
                                    "    [read_url] {} -> status={}, md_chars={}, passage_chars={}",
                                    u,
                                    p.status,
                                    p.markdown.len(),
                                    passage_chars
                                );
                                pages.push(json!({
                                    "url": p.url,
                                    "title": p.title,
                                    "status": p.status,
                                    "markdown": p.markdown,
                                    "passages": p.passages,
                                }));
                            }
                            Err(e) => {
                                println!("    [read_url ERR] {} -> {e}", u);
                                pages.push(json!({ "url": u, "error": e.to_string() }));
                            }
                        }
                    }
                    json!({ "pages": pages }).to_string()
                }
                "create_doc" | "update_doc" => {
                    let title = args_val
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or_else(|| {
                            artifact
                                .as_ref()
                                .map(|a| a.1.as_str())
                                .unwrap_or("Document")
                        })
                        .to_string();
                    let html = args_val
                        .get("html")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let word_count = strip_html_tags(&html).split_whitespace().count();
                    let content_json = json!({ "html": html }).to_string();
                    println!(
                        "    [{}] title={title:?} html_chars={} word_count={word_count}",
                        call.name,
                        html.len()
                    );
                    artifact = Some(("doc".into(), title, content_json));
                    json!({ "ok": true, "word_count": word_count }).to_string()
                }
                "create_slides" => {
                    let title = args_val
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Deck")
                        .to_string();
                    let slides = args_val.get("slides").cloned().unwrap_or(json!([]));
                    let count = slides.as_array().map(|a| a.len()).unwrap_or(0);
                    let content_json = json!({ "slides": slides }).to_string();
                    println!("    [create_slides] title={title:?} slides={count}");
                    artifact = Some(("slides".into(), title, content_json));
                    json!({ "ok": true, "slides": count }).to_string()
                }
                "browser_open" => {
                    let u = args_val.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    visited_urls.push(u.to_string());
                    match fetch_page_markdown(u).await {
                        Ok(snap) => {
                            let md_preview: String = snap.excerpt.chars().take(8000).collect();
                            println!(
                                "    [browser_open] {} -> title={:?} excerpt_chars={} links={} spa={} gate={}",
                                snap.url,
                                snap.title,
                                snap.excerpt.len(),
                                snap.links.len(),
                                snap.needs_live_browser,
                                snap.requires_human_verification
                            );
                            let links: Vec<Value> = snap
                                .links
                                .iter()
                                .take(36)
                                .map(|l| json!({ "text": l.text, "href": l.href }))
                                .collect();
                            json!({
                                "url": snap.url,
                                "title": snap.title,
                                "markdown": md_preview,
                                "links": links,
                                "needs_live_browser": snap.needs_live_browser,
                                "requires_human_verification": snap.requires_human_verification
                            })
                            .to_string()
                        }
                        Err(e) => {
                            println!("    [browser_open ERR] {} -> {e}", u);
                            json!({ "url": u, "error": e }).to_string()
                        }
                    }
                }
                "execute_code" => {
                    let lang_str = args_val
                        .get("language")
                        .and_then(|v| v.as_str())
                        .unwrap_or("python");
                    let code = args_val.get("code").and_then(|v| v.as_str()).unwrap_or("");
                    match CodeLanguage::parse(lang_str) {
                        Ok(lang) => match execute_code(lang, code, None, 15).await {
                            Ok(res) => {
                                println!(
                                    "    [execute_code] lang={lang_str} exit={} stdout={:?}",
                                    res.exit_code,
                                    res.stdout.trim()
                                );
                                serde_json::to_string(&res).unwrap_or_default()
                            }
                            Err(e) => json!({ "error": e }).to_string(),
                        },
                        Err(e) => json!({ "error": e }).to_string(),
                    }
                }
                other => json!({ "error": format!("unsupported in eval: {other}") }).to_string(),
            };

            messages.push(UnifiedMessage {
                role: "tool".into(),
                content: result_str,
                images: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: Some(call.id),
                reasoning_content: None,
                response_items: Vec::new(),
            });
        }
    }

    println!(
        "  [SUMMARY] elapsed={:.1}s last_tps={last_tps:.1} visited_urls={}",
        started.elapsed().as_secs_f64(),
        visited_urls.len()
    );
    if let Some((kind, title, content_json)) = &artifact {
        let formats: &[&str] = if kind == "slides" {
            &["pptx", "pdf"]
        } else {
            &["docx", "pdf"]
        };
        for fmt in formats {
            match export_artifact_bytes(title, content_json, fmt) {
                Ok(bytes) => println!("  [EXPORT] .{fmt} OK ({} bytes)", bytes.len()),
                Err(e) => println!("  [EXPORT ERR] .{fmt}: {e}"),
            }
        }
        let plain = if kind == "doc" {
            let v: Value = serde_json::from_str(content_json).unwrap_or(Value::Null);
            strip_html_tags(v.get("html").and_then(|h| h.as_str()).unwrap_or(""))
        } else {
            content_json.clone()
        };
        analyze_prose(&plain);
        println!(
            "  [EXCERPT]\n{}\n",
            plain.chars().take(900).collect::<String>()
        );
    } else {
        analyze_prose(&final_reply);
        println!(
            "  [REPLY EXCERPT]\n{}\n",
            final_reply.chars().take(900).collect::<String>()
        );
    }
}

fn main() {
    std::thread::Builder::new()
        .name("hillclimb-eval".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 * 1024 * 1024)
                .build()
                .expect("tokio runtime");
            rt.block_on(async_main());
        })
        .expect("spawn eval thread")
        .join()
        .expect("eval thread panicked");
}

async fn async_main() {
    let args: Vec<String> = std::env::args().collect();
    let case_arg = args
        .windows(2)
        .find(|w| w[0] == "--case")
        .map(|w| w[1].as_str())
        .unwrap_or("all");

    let db_path = user_db_path();
    let db = Database::open(&db_path).expect("open user kotoba.db");
    let providers = db.list_providers().expect("list providers");
    let provider_row = providers
        .into_iter()
        .find(|p| p.kind == "opencode_go" && p.enabled)
        .expect("No enabled opencode_go provider found in Kotoba DB");
    let secrets = SecretStore::new(false);
    let secret = secrets
        .get_secret(&format!("provider:{}", provider_row.id))
        .expect("read secret")
        .expect("missing API key for opencode_go in keyring");

    let models = db.list_models().expect("list models");
    let model_id = models
        .iter()
        .find(|m| m.provider_id == provider_row.id && m.model_id.contains("deepseek-v4.1-flash"))
        .map(|m| m.model_id.clone())
        .unwrap_or_else(|| "deepseek-v4.1-flash".to_string());

    println!(
        "Using provider: {} ({}) | model: {}",
        provider_row.name, provider_row.kind, model_id
    );
    let provider = build_provider(&provider_row, Some(secret)).expect("build provider");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .expect("http client");
    let cache = WebCache::open_in_memory().expect("web cache");

    if case_arg == "all" || case_arg == "1" {
        run_case(
            1,
            "Multi-Source Medical Research + APA Doc + Goldfish Review",
            "Compare the 2024-2026 clinical trial evidence on semaglutide vs tirzepatide for cardiovascular and renal outcomes (cite real trials like SELECT, FLOW, and SURMOUNT/SUMMIT with verified URLs/DOIs). Use web_search and read_urls_batch to verify numbers, then create a publication-grade 800-word HTML research brief using create_doc.",
            provider.as_ref(),
            &model_id,
            &client,
            &cache,
        )
        .await;
    }
    if case_arg == "all" || case_arg == "2" {
        run_case(
            2,
            "Live Browser Navigation & Exact Release Fact-Finding (Rust + Tauri v2)",
            "Find two exact, up-to-date primary-source facts from the live web: (1) the exact latest stable Rust release version number, release date, and 3 headline features directly from blog.rust-lang.org or releases.rs, and (2) the exact latest stable Tauri v2 core release version and date from GitHub releases or tauri.app. Use web_search, browser_open (to inspect live pages and follow release links), and read_urls_batch. Cite ONLY URLs you actually opened/read, and give a crisp, verified summary.",
            provider.as_ref(),
            &model_id,
            &client,
            &cache,
        )
        .await;
    }
    if case_arg == "all" || case_arg == "3" {
        run_case(
            3,
            "IRS 2025-2026 Rules + Python Compounding Math + Human Prose",
            "Look up the official IRS 2025 and 2026 401(k) and IRA contribution limits, including age 50+ and SECURE 2.0 age 60-63 catch-up limits, verify from authoritative sources (irs.gov) via web_search and read_urls_batch. Then use execute_code (Python) to compute the exact future-value difference over 5 years at 7% annual compounding between a 61-year-old maxing the 2026 401(k) super catch-up vs the standard under-50 limit. Write a clear, plain-English guide directly in your reply (no AI fluff).",
            provider.as_ref(),
            &model_id,
            &client,
            &cache,
        )
        .await;
    }
    if case_arg == "all" || case_arg == "4" {
        run_case(
            4,
            "Technical Benchmark Research + 8-Slide Executive Deck + Goldfish Review",
            "Research current Tauri v2 vs Electron desktop app benchmarks (installer size, idle RAM, cold start, WebView2 vs Chromium) using web_search and read_urls_batch, then build a crisp 8-slide executive technical deck with create_slides.",
            provider.as_ref(),
            &model_id,
            &client,
            &cache,
        )
        .await;
    }
    if case_arg == "all" || case_arg == "5" {
        run_case(
            5,
            "Primary Paper (DeepSeek-R1) + MCP Spec Cross-Verification + Technical Brief Doc",
            "Cross-verify two technical primary sources from the live web: (1) the DeepSeek-R1 paper on arXiv (2501.12948) — verify exact title, submission date, core RL algorithm (GRPO), and 2 benchmark scores from the paper itself; and (2) the official Model Context Protocol specification (modelcontextprotocol.io) — verify its supported transports and authorization/security model. Use web_search, browser_open, and read_urls_batch, then produce a crisp 700-word technical brief with create_doc citing only verified URLs.",
            provider.as_ref(),
            &model_id,
            &client,
            &cache,
        )
        .await;
    }
}
