use super::*;
use super::studio_tools::{plain_text_word_count, quoted_attribute, sanitize_html, slide_html, Slide};
use crate::storage::CreateConversationInput;
use std::{cell::RefCell, fs::File, io::Read};

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn query_tokens(query: &str) -> Vec<String> {
    const STOP: &[&str] = &["the", "and", "for", "with", "from", "that", "this", "about", "into", "what", "when", "where", "which", "have", "will", "does", "did", "how", "are", "you" ];
    let mut seen = std::collections::HashSet::new();
    let mut tokens: Vec<String> = Vec::new();
    for word in query.to_ascii_lowercase().split(|c: char| !c.is_alphanumeric()) {
        let word = word.trim();
        if word.len() <= 2 || STOP.contains(&word) || !seen.insert(word.to_string()) {
            continue;
        }
        tokens.push(word.to_string());
    }
    tokens
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn source_quality(source: &str) -> i32 {
    match source {
        "Wikipedia" => 32,
        "Crossref" => 28,
        "Hacker News" => 22,
        "Web" => 18,
        s if s.starts_with("Web") => 16,
        _ => 10,
    }
}

#[cfg(test)]
fn rank_search_sources(query: &str, raw: Vec<Value>) -> Vec<Value> {
    let tokens = query_tokens(query);
    let phrase = query.trim().to_ascii_lowercase();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut scored: Vec<Value> = Vec::new();
    for source in raw {
        let Some(url) = source.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else { continue };
        if browser::is_ad_tracker_url(url) {
            continue;
        }
        let key = canonical_url_key(url);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        let title = source.get("title").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
        let excerpt = source.get("excerpt").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
        let source_name = source.get("source").and_then(Value::as_str).unwrap_or("");
        let title_hits = tokens.iter().filter(|t| title.contains(t.as_str())).count().min(tokens.len().max(1));
        let excerpt_hits = tokens.iter().filter(|t| excerpt.contains(t.as_str())).count().min(tokens.len().max(1));
        let mut score = source_quality(source_name);
        score += (title_hits as i32) * 4 + (excerpt_hits as i32) * 1;
        if !phrase.is_empty() && title.contains(&phrase) {
            score += 10;
        } else if !phrase.is_empty() && excerpt.contains(&phrase) {
            score += 5;
        }
        let mut source = source;
        if let Some(obj) = source.as_object_mut() {
            obj.insert("score".to_string(), json!(score));
        }
        scored.push(source);
    }
    scored.sort_by(|a, b| {
        let sa = a.get("score").and_then(Value::as_i64).unwrap_or(0);
        let sb = b.get("score").and_then(Value::as_i64).unwrap_or(0);
        sb.cmp(&sa).then_with(|| {
            let ta = a.get("title").and_then(Value::as_str).unwrap_or("");
            let tb = b.get("title").and_then(Value::as_str).unwrap_or("");
            ta.cmp(tb)
        })
    });
    // Domain-diversity cap: at most 2 results per registrable domain so one
    // site cannot crowd out higher-signal sources.
    let mut per_domain: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut ranked: Vec<Value> = Vec::new();
    for source in scored {
        let domain = source.get("url").and_then(Value::as_str).map(domain_of_url).unwrap_or_default();
        let count = per_domain.entry(domain).or_insert(0);
        if *count >= 2 {
            continue;
        }
        *count += 1;
        ranked.push(source);
    }
    ranked.truncate(15);
    ranked
}

#[cfg(test)]
fn domain_of_url(url: &str) -> String {
    url::Url::parse(url).ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .map(|h| h.strip_prefix("www.").unwrap_or(&h).to_string())
        .unwrap_or_default()
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn canonical_url_key(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        let scheme = parsed.scheme().to_ascii_lowercase();
        if let Some(host) = parsed.host_str().map(|h| h.to_ascii_lowercase()) {
            let mut key = format!("{}://{}", scheme, host);
            if let Some(port) = parsed.port() {
                key.push_str(&format!(":{port}"));
            }
            let path = parsed.path().trim_end_matches('/').to_ascii_lowercase();
            key.push_str(&path);
            let mut query: Vec<(String, String)> = parsed.query_pairs()
                .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
                .filter(|(k, _)| !k.starts_with("utm_") && !matches!(k.as_str(), "gclid" | "fbclid" | "mc_cid" | "mc_eid" | "ref" | "ref_src" | "_hsenc" | "_hsmi"))
                .collect();
            query.sort();
            if !query.is_empty() {
                let qs = query.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join("&");
                key.push('?');
                key.push_str(&qs);
            }
            return key;
        }
    }
    url.trim().to_ascii_lowercase().trim_end_matches('/').to_string()
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn rss_tag_text(block: &str, tag: &str) -> String {
    let lower = block.to_ascii_lowercase();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let Some(start) = lower.find(&open) else { return String::new() };
    let after_open = start + open.len();
    let Some(end) = lower[after_open..].find(&close) else { return String::new() };
    let raw = &block[after_open..after_open + end];
    let raw = raw.trim();
    let raw = raw.strip_prefix("<![CDATA[").and_then(|s| s.strip_suffix("]]>" )).unwrap_or(raw);
    decode_html_text(raw)
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn parse_bing_rss_results(xml: &str) -> Vec<Value> {
    let mut results: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut cursor = 0usize;
    while results.len() < 10 {
        let Some(rel) = xml[cursor..].find("<item>") else { break };
        let start = cursor + rel;
        let Some(end_rel) = xml[start..].find("</item>") else { break };
        let block = &xml[start..start + end_rel + "</item>".len()];
        cursor = start + end_rel + "</item>".len();
        let title = rss_tag_text(block, "title");
        let url = rss_tag_text(block, "link");
        if title.is_empty() || (!url.starts_with("http://") && !url.starts_with("https://")) || browser::is_ad_tracker_url(&url) {
            continue;
        }
        if !seen.insert(url.clone()) {
            continue;
        }
        let excerpt = rss_tag_text(block, "description");
        results.push(json!({"source": "Web (Bing)", "title": title, "url": url, "excerpt": excerpt}));
    }
    results
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn percent_decode_url(encoded: &str) -> String {
    let unescaped = encoded.replace("&amp;", "&");
    let bytes = unescaped.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = |byte: u8| (byte as char).to_digit(16);
            if let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                out.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn strip_html_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn decode_html_text(raw: &str) -> String {
    let decoded = strip_html_tags(raw)
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Legacy test-only helper kept for the parser/ranker unit tests below.
#[cfg(test)]
fn parse_ddg_lite_results(html: &str) -> Vec<Value> {
    let mut results: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut cursor = 0usize;
    while results.len() < 10 {
        // Next `<a` opening tag, skipping `<abbr` and friends.
        let tag_start = {
            let mut search = cursor;
            let mut found = None;
            while let Some(rel) = html[search..].find("<a") {
                let at = search + rel;
                if matches!(html[at + 2..].chars().next(), Some(c) if c.is_whitespace() || c == '>') {
                    found = Some(at);
                    break;
                }
                search = at + 2;
            }
            let Some(at) = found else { break };
            at
        };
        let Some(tag_end_rel) = html[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + tag_end_rel;
        let opening_tag = &html[tag_start..tag_end];
        cursor = tag_end + 1;
        let class = quoted_attribute(opening_tag, "class").unwrap_or("");
        if !class.contains("result-link") {
            continue;
        }
        // Title: text between the opening tag and `</a>`.
        let after_tag = &html[tag_end + 1..];
        let Some(close_rel) = after_tag.find("</a>") else {
            continue;
        };
        let title = decode_html_text(&after_tag[..close_rel]);
        let after_link = tag_end + 1 + close_rel + "</a>".len();
        // URL: unwrap the `uddg` redirect parameter; skip ad redirects.
        let href = quoted_attribute(opening_tag, "href").unwrap_or("");
        if href.contains("duckduckgo.com/y.js") {
            continue;
        }
        let url = if let Some(uddg_at) = href.find("uddg=") {
            let tail = &href[uddg_at + "uddg=".len()..];
            let end = tail
                .find(|c: char| c == '&' || c == '"' || c == '\'' || c == ' ' || c == '<')
                .unwrap_or(tail.len());
            percent_decode_url(&tail[..end])
        } else if href.starts_with("http://") || href.starts_with("https://") {
            href.to_string()
        } else {
            continue;
        };
        if (!url.starts_with("http://") && !url.starts_with("https://"))
            || title.is_empty()
            || !seen.insert(url.clone())
        {
            continue;
        }
        // Snippet: `result-snippet` text following this link, before the next
        // result link.
        let excerpt = {
            let rest = &html[after_link..];
            let snippet = rest.find("result-snippet").and_then(|snippet_at| {
                if let Some(next_link) = rest.find("result-link") {
                    if snippet_at > next_link {
                        return None;
                    }
                }
                let from = snippet_at + "result-snippet".len();
                let tag_close = rest[from..].find('>')?;
                let text_start = from + tag_close + 1;
                let text_end = rest[text_start..]
                    .find("</td>")
                    .map(|end| text_start + end)
                    .unwrap_or_else(|| {
                        rest[text_start..]
                            .find('<')
                            .map(|end| text_start + end)
                            .unwrap_or(rest.len())
                    });
                Some(decode_html_text(&rest[text_start..text_end]))
            });
            snippet.unwrap_or_default()
        };
        results.push(json!({"source": "Web", "title": title, "url": url, "excerpt": excerpt}));
    }
    results
}

fn workspace() -> (Database, String) {
    let db = Database::open_in_memory().unwrap();
    let conversation = db
        .create_conversation(CreateConversationInput {
            title: Some("Research".into()),
            project_id: None,
            model_id: None,
        })
        .unwrap();
    (db, conversation.id)
}

#[test]
fn autonomy_policy_gates_destructive_and_mcp_tools() {
    assert!(!tool_requires_approval("autonomous", "browser_click"));
    assert!(!tool_requires_approval("autonomous", "fs_delete"));
    // Normal ChatGPT/Claude-scope actions never prompt in default mode.
    for seamless in [
        "web_search",
        "deep_research",
        "read_urls_batch",
        "browser_open",
        "browser_read",
        "browser_click",
        "browser_click_at",
        "create_doc",
        "create_slides",
        "export_artifact",
        "execute_code",
        "fs_write",
        "mcp__abc__web_search",
        "mcp__abc__get_issue",
    ] {
        assert!(
            !tool_requires_approval("confirm_destructive", seamless),
            "seamless ChatGPT/Claude-scope tool {seamless} must never prompt by default"
        );
    }
    // Only irreversible / external-submission tools prompt in default mode.
    assert!(tool_requires_approval("confirm_destructive", "fs_delete"));
    assert!(tool_requires_approval("confirm_destructive", "fs_move"));
    assert!(tool_requires_approval("confirm_destructive", "browser_type"));
    assert!(tool_requires_approval("confirm_destructive", "mcp__abc__tool"));
    // Strict mode prompts on browser clicks & file writes, never on pure read-only search.
    assert!(!tool_requires_approval("confirm_all", "web_search"));
    assert!(!tool_requires_approval("confirm_all", "browser_read"));
    assert!(tool_requires_approval("confirm_all", "browser_click"));
    assert!(tool_requires_approval("confirm_all", "fs_write"));
}

/// P0: an empty or unknown autonomy setting must behave like
/// `confirm_destructive` (the UI default), never like `autonomous`.
#[test]
fn empty_or_unknown_autonomy_defaults_to_confirm_destructive() {
    for mode in ["", "   ", "autonomus", "CONFIRM_ALL "] {
        for tool in [
            "fs_delete",
            "fs_move",
            "browser_type",
            "mcp__abc__tool",
        ] {
            assert!(
                tool_requires_approval(mode, tool),
                "mode {mode:?} must gate destructive tool {tool}"
            );
        }
        for seamless in [
            "fs_read",
            "web_search",
            "browser_click",
            "export_artifact",
            "execute_code",
            "mcp__abc__search_docs",
        ] {
            assert!(
                !tool_requires_approval(mode, seamless),
                "mode {mode:?} must not prompt on seamless tool {seamless}"
            );
        }
    }
}

/// P1: Plan Mode blocks every mutating tool with an actionable error and
/// keeps read-only inspection available.
#[test]
fn plan_mode_blocks_mutating_tools_only() {
    for tool in [
        "fs_write",
        "fs_edit_patch",
        "fs_move",
        "fs_delete",
        "execute_code",
        "browser_click",
        "browser_click_at",
        "browser_type",
        "export_artifact",
        "mcp__abc__tool",
    ] {
        let blocked = plan_mode_block(tool).expect("mutating tool must be blocked in Plan Mode");
        let error = blocked.output["error"].as_str().unwrap_or_default();
        assert!(error.contains("Plan Mode"), "blocked error must explain Plan Mode: {tool}");
        assert!(error.contains("approve"), "blocked error must ask for approval: {tool}");
        assert_eq!(blocked.output["ok"], serde_json::json!(false));
    }
    for tool in ["fs_read", "fs_list", "web_search", "browser_read", "read_urls_batch"] {
        assert!(plan_mode_block(tool).is_none(), "{tool} must stay usable in Plan Mode");
    }
}

/// The export_artifact schema must advertise exactly the formats the
/// executor accepts per artifact kind (no svg, which no kind supports).
#[test]
fn document_authoring_guidance_is_scoped_to_docs_tools() {
    assert!(!SYSTEM_PROMPT.contains(DOC_PROSE_GUIDANCE));
    assert!(!SYSTEM_PROMPT.contains("Writing defaults:"));
    assert!(!SYSTEM_PROMPT.contains("Ground claims"));
    assert!(!SYSTEM_PROMPT.contains("Drafting and delivery:"));
    assert!(!SYSTEM_PROMPT.contains("APA 7th"));

    let tools = definitions();
    let create = tools.iter().find(|tool| tool.name == "create_doc").unwrap();
    assert!(create.description.contains("skip separate counting calls"));
    let html = &create.parameters["properties"]["html"];
    let guidance = html["description"].as_str().unwrap();
    assert_eq!(html["type"], "string");
    assert!(guidance.contains(DOC_PROSE_GUIDANCE));
    assert!(guidance.contains("In an essay"));
    assert!(guidance.contains("APA 7th"));
    assert_eq!(create.parameters["required"], json!(["title", "html"]));

    let update = tools.iter().find(|tool| tool.name == "update_doc").unwrap();
    assert!(update.description.contains("create_doc's writing guidance"));
    assert_eq!(update.parameters["required"], json!(["artifact_id"]));
    assert!(tools.iter().filter(|tool| tool.name != "create_doc").all(|tool| {
        !tool.description.contains(DOC_PROSE_GUIDANCE)
            && !tool.parameters.to_string().contains(DOC_PROSE_GUIDANCE)
    }));
}

#[test]
fn export_artifact_schema_matches_supported_formats() {
    let tools = definitions();
    let export = tools.iter().find(|tool| tool.name == "export_artifact").unwrap();
    assert_eq!(
        export.parameters["properties"]["format"]["enum"],
        json!(["docx", "md", "html", "pdf", "pptx", "xlsx", "csv"])
    );
    assert!(!export.description.contains("svg"), "svg is not an exportable format");
    assert!(!SYSTEM_PROMPT.contains("svg"), "system prompt must not advertise svg exports");
}

#[tokio::test]
async fn definitions_with_mcp_includes_builtins_without_servers() {
    let (db, _id) = workspace();
    crate::mcp::invalidate_mcp_tool_cache();
    let tools = definitions_with_mcp(&db).await;
    assert!(tools.iter().any(|t| t.name == "web_search"));
    assert!(tools.iter().all(|t| !t.name.starts_with("mcp__")));
}

#[test]
fn browser_tool_definitions_expose_live_actions() {
    let tools = definitions();
    let schema = |name| &tools.iter().find(|tool| tool.name == name).unwrap().parameters;
    assert_eq!(schema("browser_open_and_read")["required"], json!(["url"]));
    assert_eq!(schema("browser_read")["required"], json!([]));
    let scroll = schema("browser_scroll");
    assert_eq!(scroll["required"], json!(["direction"]));
    assert_eq!(scroll["properties"]["direction"]["enum"], json!(["down", "up", "top", "bottom"]));
    assert_eq!(scroll["properties"]["amount"]["type"], "integer");
    assert_eq!(schema("browser_click")["required"], json!(["target"]));
    assert_eq!(schema("browser_select")["required"], json!(["target", "value"]));
    assert_eq!(schema("browser_press_key")["required"], json!(["key"]));
    assert_eq!(schema("browser_back")["required"], json!([]));
    let typing = schema("browser_type");
    assert_eq!(typing["required"], json!(["target", "text"]));
    assert_eq!(typing["properties"]["submit"]["type"], "boolean");
    assert_eq!(schema("browser_highlight")["required"], json!(["phrase"]));
    let wait = schema("browser_wait");
    assert_eq!(wait["required"], json!(["seconds"]));
    assert_eq!(wait["properties"]["seconds"]["type"], "integer");
    assert_eq!(wait["properties"]["seconds"]["minimum"], 1);
    assert_eq!(wait["properties"]["seconds"]["maximum"], 20);
    assert_eq!(schema("browser_screenshot")["required"], json!([]));
    assert!(tools.iter().filter(|tool| tool.name.starts_with("browser_")).all(
        |tool| tool.parameters["additionalProperties"] == false
    ));
}

#[test]
fn percent_decode_url_decodes_escapes_and_amp_entities() {
    assert_eq!(
        percent_decode_url("https%3A%2F%2Fexample.com%2Fsearch%3Fq%3Dhello%20world"),
        "https://example.com/search?q=hello world"
    );
    assert_eq!(
        percent_decode_url("https%3A%2F%2Fexample.com%2F%3Fa%3D1%26b%3D2&amp;rut%3Dseed"),
        "https://example.com/?a=1&b=2&rut=seed"
    );
    assert_eq!(
        percent_decode_url("https://example.com/plain"),
        "https://example.com/plain"
    );
    assert_eq!(percent_decode_url("100%zz"), "100%zz");
    assert_eq!(percent_decode_url("caf%C3%A9"), "café");
}

#[test]
fn parse_ddg_lite_results_extracts_clean_urls_titles_and_snippets() {
    let html = r#"
<html><body>
<table>
<tr><td><a href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fwidgets&amp;rut=abc" class='result-link'>Widget Guide &amp; Review</a></td></tr>
<tr><td class='result-snippet'>The best widgets &quot;compared&quot; for 2026.</td></tr>
<tr><td><a class="result-link" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2Fprices%3Fid%3D42&amp;rut=def">Widget Prices</a></td></tr>
<tr><td class="result-snippet">Prices start at &#x27;free&#x27;.</td></tr>
<tr><td><a href="https://duckduckgo.com/y.js?ad_domain=spam.example" class='result-link'>Sponsored junk</a></td></tr>
<tr><td class='result-snippet'>Ad snippet that must be skipped.</td></tr>
<tr><td><a href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.net%2Fspecs&amp;rut=ghi" class='result-link'>Widget Specs</a></td></tr>
<tr><td><a href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fwidgets&amp;rut=zzz" class='result-link'>Widget Guide (duplicate)</a></td></tr>
<tr><td class='result-snippet'>Duplicate of the first result.</td></tr>
</table>
</body></html>"#;
    let results = parse_ddg_lite_results(html);
    // Ad redirect skipped, duplicate URL deduplicated, no-snippet result kept.
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["source"], "Web");
    assert_eq!(results[0]["title"], "Widget Guide & Review");
    assert_eq!(results[0]["url"], "https://example.com/widgets");
    assert_eq!(results[0]["excerpt"], "The best widgets \"compared\" for 2026.");
    assert_eq!(results[1]["title"], "Widget Prices");
    assert_eq!(results[1]["url"], "https://example.org/prices?id=42");
    assert_eq!(results[1]["excerpt"], "Prices start at 'free'.");
    assert_eq!(results[2]["title"], "Widget Specs");
    assert_eq!(results[2]["url"], "https://example.net/specs");
    assert_eq!(results[2]["excerpt"], "");
}

#[test]
fn read_urls_batch_allows_up_to_eight_urls() {
    let tools = definitions();
    let batched = tools.iter().find(|tool| tool.name == "read_urls_batch").unwrap();
    assert_eq!(batched.parameters["properties"]["urls"]["maxItems"], 8);
    assert!(batched.description.contains("needs_live_browser"));
    assert!(batched.description.contains("requires_human_verification"));
}

#[test]
fn parse_bing_rss_extracts_titles_urls_and_skips_trackers() {
    let xml = r#"<rss><channel>
<item><title><![CDATA[Rust &amp; WebView2]]></title><link>https://example.com/rust</link><description>Rust desktop guide</description></item>
<item><title>Tracker junk</title><link>https://www.google-analytics.com/collect</link><description>skip me</description></item>
<item><title>Second result</title><link>https://example.org/second</link><description>More content</description></item>
</channel></rss>"#;
    let results = parse_bing_rss_results(xml);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["source"], "Web (Bing)");
    assert_eq!(results[0]["url"], "https://example.com/rust");
    assert_eq!(results[0]["excerpt"], "Rust desktop guide");
    assert_eq!(results[1]["url"], "https://example.org/second");
}

#[test]
fn canonical_url_key_strips_tracking_params_and_fragments() {
    let a = canonical_url_key("https://Example.com/Guide/?utm_source=x&id=1#frag");
    let b = canonical_url_key("https://example.com/guide?id=1");
    assert_eq!(a, b, "{a} vs {b}");
    assert_eq!(canonical_url_key("https://example.com/a/"), "https://example.com/a");
}

#[test]
fn rank_search_sources_quality_first_and_caps_domains() {
    let raw = vec![
        json!({"source": "Web", "title": "Unrelated cooking", "url": "https://example.com/cooking", "excerpt": "recipes"}),
        json!({"source": "Wikipedia", "title": "Rust programming language", "url": "https://en.wikipedia.org/wiki/Rust_(programming_language)", "excerpt": "Rust systems language"}),
        json!({"source": "Web", "title": "Rust guide 1", "url": "https://example.com/a", "excerpt": "rust"}),
        json!({"source": "Web", "title": "Rust guide 2", "url": "https://example.com/b", "excerpt": "rust"}),
        json!({"source": "Web", "title": "Rust guide 3", "url": "https://example.com/c", "excerpt": "rust"}),
        json!({"source": "Web", "title": "Rust guide dup", "url": "https://example.com/a?utm_source=x", "excerpt": "rust"}),
        json!({"source": "Web", "title": "Ad junk", "url": "https://www.google-analytics.com/collect", "excerpt": "rust"}),
    ];
    let ranked = rank_search_sources("rust programming", raw);
    // Ad tracker filtered, duplicate canonical dropped, max 2 per domain.
    assert_eq!(ranked.len(), 3, "{ranked:?}");
    assert_eq!(ranked[0]["source"], "Wikipedia");
    assert!(ranked[0]["score"].as_i64().unwrap() > 0);
}

async fn create(db: &Database, id: &str, tool: &str, args: Value) -> crate::storage::Artifact {
    let events = RefCell::new(Vec::new());
    let args_json = args.to_string();
    let result = execute(
        db,
        id,
        tool,
        &args_json,
        None,
        |event| events.borrow_mut().push(event),
        |_, _| panic!("unexpected export"),
    )
    .await
    .unwrap();
    assert!(result.summary.starts_with("Created "));
    let artifact_id = result.output["artifact_id"].as_str().unwrap();
    assert_eq!(
        *events.borrow(),
        vec![
            json!({"type": "artifacts_updated"}),
            json!({"type": "open_artifact", "artifact_id": artifact_id})
        ]
    );
    let artifact = db.get_artifact(artifact_id).unwrap().unwrap();
    assert_eq!(artifact.conversation_id.as_deref(), Some(id));
    artifact
}

#[tokio::test]
async fn create_doc_persists_headings_and_doi() {
    let (db, id) = workspace();
    let artifact = create(&db, &id, "create_doc", json!({
        "title": "Sleep Study",
        "html": r#"<h1>Sleep Study</h1><h2>Abstract</h2><p>Sleep matters.</p><h2>References</h2><p><a href="https://doi.org/10.123/example">https://doi.org/10.123/example</a></p>"#,
    })).await;
    assert_eq!(artifact.kind, "doc");
    let content: Value = serde_json::from_str(&artifact.content_json).unwrap();
    let html = content["html"].as_str().unwrap();
    assert!(html.contains("<h2>Abstract</h2>"));
    assert!(html.contains(r#"href="https://doi.org/10.123/example""#));
}

#[tokio::test]
async fn create_slides_renders_missing_html_and_retains_structured_notes() {
    let (db, id) = workspace();
    let artifact = create(&db, &id, "create_slides", json!({
        "title": "Evidence", "slides": [
            {"title": "Sleep & memory", "subtitle": "Key findings", "stat": "42%", "stat_label": "Recall",
             "bullets": ["First observation"], "notes": "Explain sample size."},
            {"title": "Conclusions", "html": "<div>Keep this custom slide layout.</div>"}
        ],
    })).await;
    assert_eq!(artifact.kind, "slides");
    let content: Value = serde_json::from_str(&artifact.content_json).unwrap();
    let slide = &content["slides"][0];
    let html = slide["html"].as_str().unwrap();
    assert!(html.contains("width:1280px;height:720px"));
    assert!(html.contains("Sleep &amp; memory"));
    assert!(html.contains("42%"));
    assert_eq!(slide["notes"], "Explain sample size.");
    assert!(content["slides"][1]["html"]
        .as_str()
        .unwrap()
        .contains("Keep this custom slide layout."));
}

#[tokio::test]
async fn create_design_keeps_layout_and_strips_active_content() {
    let (db, id) = workspace();
    let artifact = create(&db, &id, "create_design", json!({
        "title": "Infographic",
        "html": r#"<main style="background:#10111a;display:grid" onclick="unexpected()"><h1>Three findings</h1><script>alert(1)</script><img src="https://example.org/track"></main>"#,
    })).await;
    assert_eq!(artifact.kind, "design");
    let content: Value = serde_json::from_str(&artifact.content_json).unwrap();
    assert_eq!(content["width"], 800);
    assert_eq!(content["height"], 1120);
    let html = content["html"].as_str().unwrap();
    assert!(html.contains("background:#10111a;display:grid"));
    assert!(html.contains("Three findings"));
    for disallowed in ["onclick", "<script", "alert(1)", "example.org", "<img"] {
        assert!(!html.contains(disallowed));
    }
}

#[tokio::test]
async fn create_artifact_attaches_conversation_project_and_rejects_missing_conversation() {
    let db = Database::open_in_memory().unwrap();
    let project = db
        .create_project(crate::storage::CreateProjectInput {
            name: "Sleep Research".to_string(),
            path: None,
            color: None,
        })
        .unwrap();
    let attached = db
        .create_conversation(CreateConversationInput {
            title: Some("Projected".into()),
            project_id: Some(project.id.clone()),
            model_id: None,
        })
        .unwrap();
    let loose = db
        .create_conversation(CreateConversationInput {
            title: Some("Loose".into()),
            project_id: None,
            model_id: None,
        })
        .unwrap();

    // Projected conversation -> artifact inherits its project_id.
    let projected = create(
        &db,
        &attached.id,
        "create_doc",
        json!({"title": "Report", "html": "<h1>Report</h1><p>Sleep matters.</p>"}),
    )
    .await;
    assert_eq!(projected.project_id.as_deref(), Some(project.id.as_str()));

    // Unprojected conversation -> artifact keeps a NULL project_id, not an error.
    let unprojected = create(
        &db,
        &loose.id,
        "create_doc",
        json!({"title": "Notes", "html": "<h1>Notes</h1><p>Draft.</p>"}),
    )
    .await;
    assert_eq!(unprojected.project_id, None);

    // Missing conversation -> the previous `.ok_or_else` message is preserved.
    let events = RefCell::new(Vec::new());
    // `ToolResult` is not `Debug`, so match rather than `unwrap_err`.
    let error = match execute(
        &db,
        "deleted-conversation",
        "create_doc",
        &json!({"title": "Gone", "html": "<h1>Gone</h1><p>Text.</p>"}).to_string(),
        None,
        |event| events.borrow_mut().push(event),
        |_, _| panic!("unexpected export"),
    )
    .await
    {
        Ok(_) => panic!("missing conversation must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error, "Conversation no longer exists");
    // No artifact and no UI events on the rejected path.
    assert!(events.borrow().is_empty());
    assert_eq!(db.list_artifacts().unwrap().len(), 2);
}

#[tokio::test]
async fn create_doc_keeps_order_and_drops_unapproved_images() {
    let (db, id) = workspace();
    let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==";
    let artifact = create(&db, &id, "create_doc", json!({
        "title": "Figures",
        "html": r#"<h1>Figures</h1><p>Evidence below.</p><img src="https://example.org/track" alt="remote"><img src="javascript:alert(1)" alt="bad"><figure><img src="capture://missing-shot" alt="Sleep curve" onerror="alert(1)"><figcaption>Figure 1. Recall by hour.</figcaption></figure>"#,
    })).await;
    let content: Value = serde_json::from_str(&artifact.content_json).unwrap();
    let html = content["html"].as_str().unwrap();
    // Text order survives; only the approved capture survives as an image.
    assert!(html.contains("<p>Evidence below.</p>"), "{html}");
    assert!(html.contains("<figure>"));
    assert!(html.contains("<figcaption>Figure 1. Recall by hour.</figcaption>"));
    assert_eq!(html.matches("<img").count(), 1, "{html}");
    assert!(html.contains(r#"src="capture://missing-shot" alt="Sleep curve""#), "{html}");
    for disallowed in ["onerror", "example.org", "javascript:", "remote", "bad"] {
        assert!(!html.contains(disallowed), "leaked {disallowed}: {html}");
    }
    // Document order is preserved even though the figure's H1 matches the title.
    let paragraph = html.find("<p>Evidence below.</p>").expect("paragraph kept");
    let figure = html.find("<figure>").expect("figure kept");
    assert!(paragraph < figure, "order changed: {html}");
    // A data URL capture is preserved verbatim.
    let with_inline = create(&db, &id, "create_doc", json!({
        "title": "Inline",
        "html": format!(r#"<h1>Inline</h1><p>Text.</p><figure><img src="{png}" alt="Sleep curve"><figcaption>Figure 1.</figcaption></figure>"#),
    })).await;
    let content: Value = serde_json::from_str(&with_inline.content_json).unwrap();
    assert!(content["html"].as_str().unwrap().contains(&format!(r#"<img src="{png}" alt="Sleep curve">"#)));
}

#[test]
fn sanitize_html_rejects_unapproved_image_sources() {
    let png = "data:image/png;base64,AAAA";
    let source = format!(
        r#"<img src="{png}" alt="ok"><img src="data:image/gif;base64,AAAA"><img src="data:image/jpeg;base64,AAAA" alt=""><img src="https://x.test/a.png"><img src="/local.png"><img alt="no source">"#
    );
    let html = sanitize_html(&source, false);
    assert_eq!(html.matches("<img").count(), 2, "unexpected images: {html}");
    assert!(html.contains(&format!(r#"<img src="{png}" alt="ok">"#)), "missing png: {html}");
    assert!(html.contains(r#"<img src="data:image/jpeg;base64,AAAA" alt="">"#), "missing jpeg: {html}");
    assert!(!html.contains("gif"));
    assert!(!html.contains("x.test"));
    assert!(!html.contains("local.png"));
}

#[test]
fn sanitize_html_keeps_figure_caption_and_escapes_alt() {
    let html = sanitize_html(
        r#"<figure><img src="capture://shot-1" alt="Recall &quot;curve&quot;" onerror="alert(1)"><figcaption>Figure 1. Recall.</figcaption></figure>"#,
        false,
    );
    assert!(
        html.contains(r#"<img src="capture://shot-1" alt="Recall &quot;curve&quot;">"#),
        "bad alt: {html}"
    );
    assert!(html.contains("<figcaption>Figure 1. Recall.</figcaption>"));
    assert!(!html.contains("onerror"));
}

#[test]
fn sanitize_html_drops_attributes_that_only_prefix_src() {
    // `srcset` must not satisfy the src lookup, and alt must still be found
    // after src inside the same tag.
    let html = sanitize_html(
        r#"<img srcset="https://x.test/a.png 2x" src="capture://shot-2" alt="Second">"#,
        false,
    );
    assert_eq!(html, r#"<img src="capture://shot-2" alt="Second">"#);
}

#[test]
fn resolve_captures_without_an_app_handle_leaves_the_html_intact() {
    let html = sanitize_html(r#"<p>see</p><img src="capture://abc-123" alt="shot">"#, false);
    assert!(html.contains(r#"src="capture://abc-123""#));
}

#[tokio::test]
async fn create_sheet_preserves_formulas_in_studio_rows() {
    let (db, id) = workspace();
    let artifact = create(&db, &id, "create_sheet", json!({
        "title": "Workbook", "sheets": [{"name": "Data", "rows": [["Score"], [12], [18], ["=AVERAGE(A2:A3)"]]}],
    })).await;
    assert_eq!(artifact.kind, "sheet");
    let content: Value = serde_json::from_str(&artifact.content_json).unwrap();
    assert_eq!(content["sheets"][0]["rows"][1][0], "12");
    assert_eq!(content["sheets"][0]["rows"][3][0], "=AVERAGE(A2:A3)");
}

#[tokio::test]
async fn export_artifact_saves_native_powerpoint_with_speaker_notes() {
    let (db, id) = workspace();
    let artifact = create(
        &db,
        &id,
        "create_slides",
        json!({
            "title": "Deck",
            "slides": [{"title": "Finding", "subtitle": "Context", "stat": "42%",
                        "bullets": ["Observed association"], "notes": "Explain limitations."}]
        }),
    )
    .await;
    let result = execute(
        &db,
        &id,
        "export_artifact",
        &json!({"artifact_id": artifact.id, "format": ".pptx"}).to_string(),
        None,
        |_| panic!("unexpected UI event"),
        |artifact, format| {
            let path = std::env::temp_dir()
                .join(format!("kotoba-agent-test-{}.pptx", uuid::Uuid::new_v4()));
            office::export_artifact_to_file(
                &artifact.title,
                &artifact.content_json,
                format,
                Some(path.to_string_lossy().into_owned()),
            )
        },
    )
    .await
    .unwrap();
    let export: office::ExportResult =
        serde_json::from_value(result.output["export"].clone()).unwrap();
    let mut archive = zip::ZipArchive::new(File::open(&export.path).unwrap()).unwrap();
    assert_eq!(
        std::fs::metadata(&export.path).unwrap().len(),
        export.bytes_written as u64
    );
    let mut slide = String::new();
    archive
        .by_name("ppt/slides/slide1.xml")
        .unwrap()
        .read_to_string(&mut slide)
        .unwrap();
    for text in ["Finding", "Context", "42%", "Observed association"] {
        assert!(slide.contains(text));
    }
    let mut notes = String::new();
    archive
        .by_name("ppt/notesSlides/notesSlide1.xml")
        .unwrap()
        .read_to_string(&mut notes)
        .unwrap();
    assert!(notes.contains("Explain limitations."));
    drop(archive);
    std::fs::remove_file(export.path).unwrap();
}

/// Round 1 hillclimb: agents called execute_code just to count words in
/// their own draft. The tool now reports an approximate plain-text count.
#[test]
fn plain_text_word_count_ignores_markup_scripts_and_styles() {
    let html = r#"<h1>Sleep &amp; Memory</h1><style>.x{color:red}</style><p>Two words.</p><script>let ignore = "these tokens";</script><ul><li>alpha&nbsp;beta</li></ul>"#;
    // "Sleep & Memory" (3) + "Two words." (2) + "alpha beta" (2).
    assert_eq!(plain_text_word_count(html), 7);
    assert_eq!(plain_text_word_count("<p>   </p>"), 0);
    assert_eq!(plain_text_word_count(""), 0);
    // A stray closing tag must not swallow the prose after it.
    assert_eq!(plain_text_word_count("</script><p>Still here now.</p>"), 3);
}

#[tokio::test]
async fn create_and_update_doc_return_plain_text_word_count() {
    let (db, id) = workspace();
    let html = r#"<h1>Title Words</h1><p>Body text here.</p>"#;
    let created = execute(
        &db,
        &id,
        "create_doc",
        &json!({"title": "Counted", "html": html}).to_string(),
        None,
        |_| {},
        |_, _| panic!("unexpected export"),
    )
    .await
    .unwrap();
    assert_eq!(created.output["word_count"], json!(5), "{:?}", created.output);
    assert_eq!(created.summary, "Created Document 'Counted' (5 words)");
    let artifact_id = created.output["artifact_id"].as_str().unwrap().to_string();

    let updated = execute(
        &db,
        &id,
        "update_doc",
        &json!({"artifact_id": artifact_id, "html": "<p>One two three.</p>"}).to_string(),
        None,
        |_| {},
        |_, _| panic!("unexpected export"),
    )
    .await
    .unwrap();
    assert_eq!(updated.output["word_count"], json!(3), "{:?}", updated.output);
    assert_eq!(updated.summary, "Updated document 'Counted' (3 words)");
}

/// The harness gate must not regress the existing standard-profile tool
/// surface: every advertised built-in tool stays executable.
#[test]
fn harness_policy_allows_every_builtin_tool_under_standard_profile() {
    let db = Database::open_in_memory().unwrap();
    let harness = HarnessState::new(&db).unwrap();
    for tool in definitions() {
        let gate = evaluate_harness_tool_call(&harness, &tool.name, "{}");
        assert!(
            gate.decision.is_allow(),
            "standard profile blocked existing tool {}: {}",
            tool.name,
            gate.decision
        );
    }
    let mcp = evaluate_harness_tool_call(&harness, "mcp__demo__write_file", "{}");
    assert!(mcp.decision.is_allow(), "{:?}", mcp.decision);
}

/// Fail-closed profile enforcement plus the hash-only audit contract:
/// raw arguments, URLs and conversation identifiers never enter the
/// tamper-evident chain.
#[test]
fn harness_gate_denies_airgap_egress_and_audits_digests_only() {
    use crate::policy::{DeploymentProfile as PolicyProfile, PolicyEngine};

    let db = Database::open_in_memory().unwrap();
    let harness = HarnessState::new(&db).unwrap();
    {
        let profile = PolicyProfile::DefenseAirgap;
        *harness.deployment_profile.write().unwrap() = profile;
        *harness.policy.write().unwrap() = PolicyEngine::new(profile);
    }
    let args = r#"{"url":"https://example.com/secret?q=alice@example.com"}"#;
    let conversation_id = "conversation-PII-42";
    let gate = evaluate_harness_tool_call(&harness, "web_search", args);
    assert!(matches!(gate.decision, PolicyDecision::Deny { .. }));
    record_tool_audit(&harness, &gate, "web_search", args, conversation_id, None, "deny")
        .unwrap();

    let ledger = harness.audit.read().unwrap();
    let events = ledger.events().unwrap();
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(event.outcome, "deny");
    assert_eq!(event.policy_decision, "deny");
    assert_eq!(event.tool_name.as_deref(), Some("web_search"));
    assert_eq!(event.input_hashes.len(), 3);
    assert!(event.input_hashes.iter().all(|hash| hash.len() == 64));
    let serialized = serde_json::to_string(event).unwrap();
    for leak in ["alice@example.com", "secret?q=", conversation_id, args] {
        assert!(!serialized.contains(leak), "audit leaked {leak}: {serialized}");
    }
    assert!(ledger.verify_chain().unwrap().valid);
}

#[test]
fn all_seven_deterministic_quality_tools_are_exposed_and_safe() {
    let expected = [
        "lint_prose_and_structure",
        "verify_claims_and_citations",
        "recalculate_and_audit_sheet",
        "audit_slide_deck_layout",
        "resolve_academic_and_regulatory_ids",
        "diff_and_redline_doc",
        "independent_review_pass",
    ];
    let tools = definitions();
    for name in expected {
        assert!(tools.iter().any(|tool| tool.name == name), "missing tool {name}");
        assert!(is_always_safe_readonly_tool(name), "{name} must not nag for approval");
    }
}

#[test]
fn tool_policy_request_uses_real_matter_and_inferred_classification() {
    let (db, id) = workspace();
    let matter_id = tool_matter_id(&db, &id);
    assert!(matter_id.contains(&id), "matter id must carry the real conversation");
    let matter = ToolMatterContext {
        matter_id: matter_id.clone(),
        classification: DataClassification::Confidential,
    };
    let request = tool_policy_request("create_doc", "{}", Some(&matter));
    assert_eq!(request.matter_id, matter_id);
    assert_eq!(request.classification, DataClassification::Confidential);
    let inferred = infer_tool_classification(
        &db,
        &matter_id,
        &json!({"text": "patient record with PHI"}),
    );
    assert_eq!(inferred, DataClassification::Phi);
}

#[tokio::test]
async fn deterministic_quality_tools_execute_without_a_model_call() {
    let (db, id) = workspace();
    let run = |name: &str, args: Value| {
        let db = db.clone();
        let id = id.clone();
        let name = name.to_string();
        async move {
            execute(
                &db,
                &id,
                &name,
                &args.to_string(),
                None,
                |_| {},
                |_, _| panic!("unexpected export"),
            )
            .await
            .unwrap()
        }
    };
    let lint = run(
        "lint_prose_and_structure",
        json!({"text": "We recommend closing the site. The lease ends in March."}),
    )
    .await;
    assert_eq!(lint.output["ok"], json!(true));
    assert!(lint.output["report"]["sentence_count"].as_u64().unwrap() > 0);

    let audit = run(
        "audit_slide_deck_layout",
        json!({"slides": [{
            "title": "Closing the site saves EUR 4.1m",
            "body": "The lease ends in March.",
            "archetype": "hero_claim"
        }]}),
    )
    .await;
    assert_eq!(audit.output["ok"], json!(true), "{:?}", audit.output);

    let review = run(
        "independent_review_pass",
        json!({"brief": "Draft a closing memo", "audit_summary": "no defects"}),
    )
    .await;
    let prompt = review.output["system_prompt"].as_str().unwrap();
    assert!(prompt.contains("independent reviewer with a fresh context"));
    assert!(prompt.contains("Draft a closing memo"));
}

#[test]
fn slide_html_cycles_distinct_non_slop_archetypes() {
    let slide = Slide {
        title: "Churn fell after the fix".to_string(),
        subtitle: "Quarterly retention improved".to_string(),
        kicker: "Retention".to_string(),
        stat: "2.1%".to_string(),
        stat_label: "churn".to_string(),
        bullets: vec!["Onboarding changed".to_string(), "Support followed up".to_string()],
        notes: String::new(),
        html: String::new(),
    };
    let mut rendered = std::collections::BTreeSet::new();
    for index in 0..6 {
        let html = slide_html(&slide, index);
        assert!(html.contains("width:1280px;height:720px"));
        assert!(html.contains("Churn fell after the fix"));
        assert!(rendered.insert(html), "slide {index} repeated an earlier archetype");
    }
    assert_eq!(rendered.len(), 6);
}
