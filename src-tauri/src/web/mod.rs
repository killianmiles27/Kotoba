//! Lightweight web research module: cached Markdown extraction + tiered
//! search.
//!
//! - [`cache`]: dedicated SQLite cache (pages, FTS5 chunks, search payloads,
//!   host routes) with canonical URL keys and sanitised BM25 queries.
//! - [`extract`]: Readability/htmd Markdown extraction, heading chunking,
//!   human-gate / SPA-shell detection, and SSRF-guarded fetching with ETag
//!   revalidation. Detection-only: gates become `status = "human"` /
//!   `"live"` for handoff to the visible Live Browser. No CAPTCHA solving,
//!   no anti-bot or Turnstile bypass, no fingerprint spoofing.
//! - [`search`]: BYOK adapters (Tavily / Brave / Exa / Serper) over a
//!   keyless built-in tier (DuckDuckGo HTML + Bing RSS + intent-triggered
//!   Hacker News / Wikipedia / Crossref, RRF-merged).

pub mod cache;
pub mod extract;
pub mod research;
pub mod search;

pub use cache::{canonical_url_key, CachedPage, CachedSearch, HostRoute, PassageHit, WebCache, WebError};
pub use extract::{
    chunk_markdown, chunk_markdown_by_headings, detect_human_verification, detect_spa_shell,
    extract_markdown, fetch_and_extract, check_url_ssrf_sync, ExtractedLink, ExtractedMarkdown,
    ExtractedPage, ExtractedPassage,
};
pub use search::{
    cap_per_host, canonical_search_key, dedup_hits, hit_id, make_hit, percent_decode, rrf_merge,
    truncate_snippet, wants_crossref, wants_hn, wants_wiki, SearchHit, SearchKeys, SearchOptions,
    SearchOutput,
};
pub use research::{
    anchor_findings, classify_identifier, decompose_query, detect_contradictions, evidence_gaps,
    normalize_identifier, resolve_academic_and_regulatory_ids, Citation, Contradiction,
    EvidenceLedger, EvidenceSpan, IdentifierKind, ResearchDossier, ResearchOptions, ResearchSession,
    ResolvedIdentifier,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::cache::{
        sanitize_fts_query, DEFAULT_PAGE_TTL_SECS, SEARCH_TTL_FRESH,
    };
    use crate::web::extract::{
        clean_markdown, decode_entities, strip_tags,
    };
    use crate::web::search::{parse_bing_rss, parse_ddg_html};

    fn hit(url: &str, source: &str) -> SearchHit {
        make_hit(url.to_string(), url.to_string(), String::new(), String::new(), source, None)
    }

    fn cached_page(key: &str, url: &str) -> CachedPage {
        CachedPage {
            url_key: key.to_string(),
            url: url.to_string(),
            title: "Test".to_string(),
            byline: String::new(),
            published: String::new(),
            md: String::new(),
            status: "ok".to_string(),
            etag: None,
            last_modified: None,
            fetched_at: 0,
        }
    }

    #[test]
    fn canonical_key_normalises() {
        let a = canonical_url_key("HTTPS://Example.COM:443/a/b/?utm_source=x&b=2&a=1#frag");
        let b = canonical_url_key("https://example.com/a/b?a=1&b=2");
        assert_eq!(a, b);
        assert_eq!(a, "https://example.com/a/b?a=1&b=2");
        assert_eq!(
            canonical_url_key("example.com/path"),
            "https://example.com/path"
        );
    }

    #[test]
    fn fts5_bm25_returns_relevant_chunk_first() {
        let cache = WebCache::open_in_memory().expect("memory cache");
        let key = canonical_url_key("https://example.com/guide");
        let chunks = vec![
            (
                "Cooking basics".to_string(),
                "Chop onions, heat oil, and simmer the soup gently on low heat.".to_string(),
            ),
            (
                "Basil care".to_string(),
                "Place basil near a sunny window and water it when the soil feels dry daily.".to_string(),
            ),
        ];
        cache
            .put_cached_page_and_chunks(&cached_page(&key, "https://example.com/guide"), &chunks)
            .expect("put page");

        let hits = cache
            .query_passages_bm25(&key, "basil sunlight soil", 3)
            .expect("bm25 query");
        assert!(!hits.is_empty(), "expected at least one passage hit");
        assert_eq!(hits[0].heading, "Basil care");
        assert!(hits[0].body.contains("basil"));

        // Unknown page / unknown term: empty, never an error.
        assert!(cache
            .query_passages_bm25("nope", "basil", 3)
            .expect("unknown key")
            .is_empty());
        assert!(cache
            .query_passages_bm25(&key, "xylophone-unicorn", 3)
            .expect("unknown term")
            .is_empty());
    }

    #[test]
    fn fts5_query_sanitisation_never_throws() {
        // FTS5 operators and punctuation must never produce a SQL error.
        for evil in [
            "\"unbalanced quote",
            "a*(b)^c: NEAR(d, e)",
            "token1\" OR \"1\"=\"1",
            "日本語 test ?!",
            "*** ^^^ ::: ;;;",
            "OR AND NOT (x)",
            "",
            "   ",
            "a",
        ] {
            let expr = sanitize_fts_query(evil);
            // The sanitised expression must be empty or a quoted-phrase OR.
            if !expr.is_empty() {
                assert!(!expr.contains("NEAR("), "operator leaked: {expr}");
                assert!(!expr.contains('*'), "star leaked: {expr}");
                for part in expr.split(" OR ") {
                    assert!(part.starts_with('"') && part.ends_with('"'), "unquoted: {part}");
                }
            }
        }
        // And a full round-trip through SQLite with the nastiest input.
        let cache = WebCache::open_in_memory().expect("memory cache");
        let key = canonical_url_key("https://example.com/x");
        cache
            .put_cached_page_and_chunks(
                &cached_page(&key, "https://example.com/x"),
                &[("H".to_string(), "hello world".to_string())],
            )
            .expect("put");
        for evil in ["\"unbalanced", "a*(b)^c: NEAR(d,e)", "***", "\" OR \""] {
            let hits = cache
                .query_passages_bm25(&key, evil, 3)
                .unwrap_or_else(|e| panic!("focus {evil:?} must not throw: {e}"));
            let _ = hits;
        }
    }

    #[test]
    fn cached_page_ttl_and_revalidation() {
        let cache = WebCache::open_in_memory().expect("memory cache");
        let key = canonical_url_key("https://example.com/a");
        let mut page = cached_page(&key, "https://example.com/a");
        page.md = "hello world markdown".to_string();
        page.etag = Some("\"v1\"".to_string());
        cache.put_cached_page_and_chunks(&page, &[]).expect("put");

        let fresh = cache.get_cached_page(&key, DEFAULT_PAGE_TTL_SECS).expect("get").expect("fresh hit");
        assert_eq!(fresh.md, "hello world markdown");
        // A stale entry (fetched 2 h ago) misses under a 1 h TTL but is
        // still available for conditional revalidation.
        let mut old = cached_page(&key, "https://example.com/a");
        old.md = "old body".to_string();
        old.etag = Some("\"v2\"".to_string());
        old.fetched_at = chrono::Utc::now().timestamp() - 7_200;
        cache.put_cached_page_and_chunks(&old, &[]).expect("put old");
        assert!(cache.get_cached_page(&key, DEFAULT_PAGE_TTL_SECS).expect("stale miss").is_none());
        let any = cache.get_cached_page_any(&key).expect("any").expect("stale still there");
        assert_eq!(any.md, "old body");
        assert_eq!(any.etag.as_deref(), Some("\"v2\""));
    }

    #[test]
    fn heading_chunking_splits_with_breadcrumb() {
        let long_body = "word ".repeat(400); // ~2000 chars, forces a split
        let md = format!(
            "# Intro\n\n{long_body}\n\n## Basil\n\n{long_body}\n\n## Watering\n\nShort body."
        );
        let chunks = chunk_markdown_by_headings(&md, 1000);
        assert!(chunks.len() >= 3, "expected >=3 chunks, got {}", chunks.len());
        assert!(chunks.iter().any(|(c, _)| c == "Intro"), "Intro breadcrumb: {chunks:?}");
        assert!(
            chunks.iter().any(|(c, _)| c == "Intro > Basil"),
            "nested breadcrumb: {chunks:?}"
        );
        assert!(chunks.iter().any(|(c, _)| c == "Intro > Watering"));
        assert!(chunks.iter().all(|(_, b)| !b.trim().is_empty()));
        // Heading lines themselves must not repeat inside bodies.
        assert!(!chunks.iter().any(|(_, b)| b.contains("# Intro")));
    }

    #[test]
    fn heading_chunking_plain_and_empty() {
        assert!(chunk_markdown_by_headings("", 1000).is_empty());
        assert!(chunk_markdown_by_headings("   \n\n  ", 1000).is_empty());
        let chunks = chunk_markdown_by_headings("no headings here at all", 1000);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].0, "");
        assert_eq!(chunks[0].1, "no headings here at all");
        // `#tag` without space is not a heading; fenced `# x` is not either.
        let tricky = "#hashtag line\n\n```\n# not a heading\n```\n\nbody";
        let chunks = chunk_markdown_by_headings(tricky, 1000);
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].1.contains("#hashtag line"));
        assert!(chunks[0].1.contains("not a heading"));
    }

    #[test]
    fn rrf_prefers_hit_present_in_both_lists() {
        let a_only = hit("https://a.example/only-a", "duckduckgo");
        let b_only = hit("https://b.example/only-b", "duckduckgo");
        let shared = hit("https://c.example/shared", "bing");
        // `shared` is rank 1 in both lists, so it outscores `a_only`
        // (1+2) and `b_only` (3, single list).
        let list_a = vec![shared.clone(), a_only.clone(), b_only.clone()];
        let list_b = vec![shared.clone(), a_only.clone()];
        let merged = rrf_merge(&[list_a, list_b], 60.0);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].url, "https://c.example/shared");
        let urls: Vec<&str> = merged.iter().map(|h| h.url.as_str()).collect();
        assert_eq!(urls, ["https://c.example/shared", "https://a.example/only-a", "https://b.example/only-b"]);
    }

    #[test]
    fn dedup_uses_canonical_url_and_host_cap_applies() {
        let with_utm = hit("https://x.example/p?utm_source=newsletter&id=1", "tavily");
        let clean = hit("https://x.example/p?id=1", "brave");
        assert_eq!(dedup_hits(vec![with_utm, clean]).len(), 1);

        let many = vec![
            hit("https://same.example/1", "a"),
            hit("https://same.example/2", "a"),
            hit("https://same.example/3", "a"),
            hit("https://other.example/1", "a"),
        ];
        let capped = cap_per_host(many, 2);
        assert_eq!(capped.len(), 3);
        assert!(capped.iter().any(|h| h.url.contains("other.example")));
    }

    #[test]
    fn snippet_truncation_caps_at_360_chars() {
        let long = "word ".repeat(120);
        let truncated = truncate_snippet(&long);
        assert!(truncated.chars().count() <= 360);
        assert!(truncated.ends_with("..."));
        assert_eq!(truncate_snippet("short"), "short");
    }

    #[test]
    fn human_gate_detection() {
        let captcha = "<html><head><title>Attention Required</title></head><body><p>Please verify you are human. reCAPTCHA checks your browser.</p></body></html>";
        assert!(detect_human_verification(captcha));
        let turnstile = "<html><body><script>turnstile challenge plateform</script><div>Checking your browser...</div></body></html>";
        assert!(detect_human_verification(turnstile));
        let normal = "<html><head><title>Growing Basil</title></head><body><article><p>Place basil near a sunny window and water when the soil feels dry. Basil prefers six hours of sunlight daily.</p></article></body></html>";
        assert!(!detect_human_verification(normal));
        // Long article merely discussing CAPTCHAs must not flag.
        let discussion = format!("{}<p>This article discusses how captcha systems work in general.</p>", "<p>".to_string() + &"Some long article text. ".repeat(3000));
        assert!(!detect_human_verification(&discussion));
    }

    #[test]
    fn spa_shell_detection() {
        let shell = "<html><body><div id=\"root\"></div><script>window.__NEXT_DATA__ = {}</script></body></html>";
        assert!(detect_spa_shell(shell, ""));
        assert!(detect_spa_shell(shell, "tiny"));
        let js_needed = "<html><body><noscript>You must enable JavaScript to run this app.</noscript></body></html>";
        assert!(detect_spa_shell(js_needed, ""));
        let article_html = "<html><body><article>Content</article></body></html>";
        let article_md = "word ".repeat(200);
        assert!(!detect_spa_shell(article_html, &article_md));
    }

    #[test]
    fn search_cache_and_host_route_roundtrip() {
        let cache = WebCache::open_in_memory().expect("memory cache");
        assert!(cache.get_search_cache("q", false).expect("miss").is_none());
        cache.put_search_cache("q", "builtin", "[{\"a\":1}]").expect("put");
        let entry = cache.get_search_cache("q", false).expect("hit").expect("entry");
        assert_eq!(entry.provider, "builtin");
        assert!(cache.get_search_cache("q", true).expect("fresh-ttl hit").is_some());

        assert!(cache.get_host_route("example.com").expect("no route").is_none());
        cache.set_host_route("Example.COM", "live").expect("set");
        let route = cache.get_host_route("example.com").expect("route").expect("route present");
        assert_eq!(route.mode, "live");
        assert!(route.until > chrono::Utc::now().timestamp());
        let _ = SEARCH_TTL_FRESH; // TTL constant is covered by q_key shape; smoke-use it.
    }

    #[test]
    fn extract_markdown_prefers_long_readability_output() {
        let body = "Basil prefers bright light and consistent moisture. ".repeat(40); // ~2k chars
        let html = format!(
            "<html><head><title>Growing Basil Indoors</title><meta name=\"author\" content=\"Jane Gardener\"/></head><body><article><h1>Growing Basil</h1><p>{body}</p></article><nav>menu links here</nav></body></html>"
        );
        let extracted = extract_markdown(&html, "https://example.com/basil");
        assert!(extracted.title.contains("Basil"), "title: {}", extracted.title);
        assert!(extracted.markdown.contains("Basil prefers"));
        assert_eq!(extracted.byline, "Jane Gardener");
    }

    #[test]
    fn extract_markdown_falls_back_for_tiny_pages() {
        let html = "<html><head><title>Tiny</title></head><body><p>Hi.</p><a href=\"/more\">more</a></body></html>";
        let extracted = extract_markdown(&html, "https://example.com/tiny");
        assert!(extracted.title.contains("Tiny"), "title: {}", extracted.title);
        assert!(extracted.markdown.contains("Hi."));
        assert_eq!(extracted.links.len(), 1);
        assert_eq!(extracted.links[0].href, "https://example.com/more");
    }

    #[test]
    fn ssrf_rejects_private_targets() {
        assert!(check_url_ssrf_sync("http://127.0.0.1/").is_err());
        assert!(check_url_ssrf_sync("http://192.168.1.1/admin").is_err());
        assert!(check_url_ssrf_sync("http://10.0.0.5/").is_err());
        assert!(check_url_ssrf_sync("http://[::1]/").is_err());
        assert!(check_url_ssrf_sync("http://localhost:8080/").is_err());
        assert!(check_url_ssrf_sync("https://user:pass@example.com/").is_err());
        assert!(check_url_ssrf_sync("ftp://example.com/file").is_err());
        assert!(check_url_ssrf_sync("javascript:alert(1)").is_err());
        assert!(check_url_ssrf_sync("https://example.com/path").is_ok());
        assert!(check_url_ssrf_sync("https://8.8.8.8/").is_ok());
    }

    #[test]
    fn intent_detection() {
        assert!(wants_hn("hacker news: rust threads"));
        assert!(wants_hn("show hn: my tool"));
        assert!(!wants_hn("what is rust"));
        assert!(wants_wiki("what is monad"));
        assert!(wants_wiki("define monad"));
        assert!(!wants_wiki("monad"));
        assert!(wants_crossref("vitamin d paper doi"));
        assert!(!wants_crossref("how to bake bread"));
    }

    #[test]
    fn ddg_and_rss_parsers() {
        let ddg_html = concat!(
            "<div class=\"result\"><a class=\"result__a\" href=\"//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2Fa&amp;rut=1\">Example A</a>",
            "<a class=\"result__snippet\">Snippet for A.</a></div>",
            "<div class=\"result\"><a class=\"result__a\" href=\"https://other.example/b\">Example B</a>",
            "<a class=\"result__snippet\">Snippet for B.</a></div>"
        );
        let hits = parse_ddg_html(ddg_html, 6);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].url, "https://example.com/a");
        assert_eq!(hits[0].snippet, "Snippet for A.");
        assert_eq!(hits[1].url, "https://other.example/b");

        let rss = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><rss><channel><item>",
            "<title>Rust News</title><link>https://rust-lang.org/news</link>",
            "<description><![CDATA[All about <b>Rust</b> today.]]></description>",
            "<pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate></item>",
            "<item><title>Second</title><link>https://example.com/two</link>",
            "<description>Plain &amp; simple.</description></item></channel></rss>"
        );
        let hits = parse_bing_rss(rss, 6);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].url, "https://rust-lang.org/news");
        assert!(hits[0].snippet.contains("All about"));
        assert_eq!(hits[1].snippet, "Plain & simple.");
    }

    #[test]
    fn html_helpers_decode_and_strip() {
        assert_eq!(decode_entities("Fish &amp; Chips &lt;3 &#65; &#x42;"), "Fish & Chips <3 A B");
        assert_eq!(strip_tags("Hello <b>big</b> <i>world</i>"), "Hello big world");
        assert_eq!(
            clean_markdown("a\r\n\r\n\r\n\r\nb"),
            "a\n\nb"
        );
        let key = canonical_search_key(&SearchOptions {
            query: "  Rust  async  ".to_string(),
            max_results: 0,
            fresh: None,
            site: None,
        });
        assert_eq!(key, "rust async|fresh=|site=|n=8");
    }
}
