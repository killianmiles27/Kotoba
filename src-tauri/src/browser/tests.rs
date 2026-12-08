//! Browser module unit tests.

use super::*;

use super::html_snapshot::{
    detect_human_verification, detect_spa_shell, snapshot_from_html, strip_html,
    MIN_REAL_CONTENT_CHARS,
};
use super::runtime_js::{env_flag_enabled, LIVE_BROWSER_RUNTIME};

#[cfg(test)]
mod tests {
    use super::*;

    fn profile_test_guard() -> std::sync::MutexGuard<'static, ()> {
        EGRESS_CHECK_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[tokio::test]
    async fn airgap_gate_denies_native_browser_and_reader_egress() {
        use crate::providers::airgap::{AirGapGuard, DeploymentProfile};

        let _guard = profile_test_guard();
        struct ResetOnDrop;
        impl Drop for ResetOnDrop {
            fn drop(&mut self) {
                AirGapGuard::reset();
            }
        }
        let _reset = ResetOnDrop;
        AirGapGuard::configure(DeploymentProfile::DefenseAirgap, Vec::<String>::new());

        // The shared gate is the first statement of open_live_page, navigate,
        // open_or_navigate and fetch_page_markdown: no native WebView or
        // Reader request can escape the profile.
        let denied = check_browser_egress_allowed("https://example.com/article").unwrap_err();
        assert!(denied.contains("Browser egress blocked"), "unexpected: {denied}");
        let reader = fetch_page_markdown("https://example.com/article").await.unwrap_err();
        assert!(reader.contains("Browser egress blocked"), "reader leaked: {reader}");
        assert!(check_browser_egress_allowed("https://www.google.com").is_err());
        // Offline fixtures and explicit loopback endpoints stay usable.
        assert!(check_browser_egress_allowed(DEMO_SLEEP_STUDY_URL).is_ok());
        assert!(check_browser_egress_allowed("about:blank").is_ok());
        assert!(check_browser_egress_allowed("http://127.0.0.1:11434").is_ok());
    }

    #[test]
    fn live_runtime_binds_refs_to_generation_and_invalidates_on_takeover() {
        assert!(LIVE_BROWSER_RUNTIME.contains("const ref = '@e' + (index + 1)"));
        assert!(LIVE_BROWSER_RUNTIME.contains("doc_generation: docGeneration"));
        assert!(LIVE_BROWSER_RUNTIME.contains("snapshot_id: bindingSnapshot"));
        assert!(LIVE_BROWSER_RUNTIME.contains("binding.generation !== docGeneration"));
        assert!(LIVE_BROWSER_RUNTIME.contains("binding.snapshot !== snapshotId"));
        assert!(LIVE_BROWSER_RUNTIME.contains("window.__invalidateKotobaRefs"));
        assert!(LIVE_BROWSER_RUNTIME.contains("['pageshow', 'hashchange', 'popstate']"));
        assert!(LIVE_BROWSER_RUNTIME.contains("invalidateRefs('url-change')"));
        let takeover = ref_invalidation_script("takeover");
        assert!(takeover.contains("__kotobaAgent?.invalidateRefs"));
        assert!(takeover.contains("takeover"));
        assert!(!ref_invalidation_script("navigation").contains("takeover"));
    }

    #[test]
    fn live_runtime_surfaces_consent_accept_reject_refs_instead_of_hiding_them() {
        assert!(LIVE_BROWSER_RUNTIME.contains("consent_banner"));
        assert!(LIVE_BROWSER_RUNTIME.contains("accept: consentRefs.find"));
        assert!(LIVE_BROWSER_RUNTIME.contains("reject: consentRefs.find"));
        assert!(LIVE_BROWSER_RUNTIME.contains("if (consentKind(el)) return -1"));
        assert!(LIVE_BROWSER_RUNTIME.contains("consent,"));
        let ad_hide = LIVE_BROWSER_RUNTIME
            .lines()
            .find(|line| line.contains("style.textContent ="))
            .expect("ad-hide rule must exist");
        assert!(!ad_hide.contains("consent"), "consent wall was hidden: {ad_hide}");
        assert!(!ad_hide.contains("cookie"), "consent wall was hidden: {ad_hide}");
        let skip = LIVE_BROWSER_RUNTIME
            .lines()
            .find(|line| line.trim_start().starts_with("const skip ="))
            .expect("skip selector must exist");
        assert!(!skip.contains("cookie") && !skip.contains("consent") && !skip.contains("gdpr"),
            "consent controls were skipped: {skip}");
    }

    #[test]
    fn live_runtime_pierces_shadow_dom_and_settles_by_mutations_and_resource_timing() {
        assert!(LIVE_BROWSER_RUNTIME.contains("el.shadowRoot"));
        assert!(LIVE_BROWSER_RUNTIME.contains("frame.contentDocument"));
        assert!(LIVE_BROWSER_RUNTIME.contains("window.__settleAndObserve = settleAndObserve"));
        assert!(LIVE_BROWSER_RUNTIME.contains("new MutationObserver"));
        assert!(LIVE_BROWSER_RUNTIME.contains("performance.getEntriesByType('resource')"));
        assert!(LIVE_BROWSER_RUNTIME.contains("pendingNetwork"));
        assert!(!LIVE_BROWSER_RUNTIME.contains("delay(430)"));
        assert!(!LIVE_BROWSER_RUNTIME.contains("delay(400)"));
        assert!(env_flag_enabled("1") && env_flag_enabled("true") && env_flag_enabled("yes"));
        assert!(!env_flag_enabled("0") && !env_flag_enabled("false") && !env_flag_enabled(""));
        assert!(fast_cursor_script(true).contains("kotoba-fast-cursor"));
        assert!(fast_cursor_script(false).contains("window.__kotobaFastCursor = false"));
    }

    #[test]
    fn live_runtime_filters_wrapper_divs_and_surfaces_visual_widgets_and_controls() {
        // Real interactive controls are collected via interactiveElements, not raw wrapper divs.
        assert!(LIVE_BROWSER_RUNTIME.contains("function interactiveElements("));
        assert!(LIVE_BROWSER_RUNTIME.contains("const isWrapperNoise ="));
        assert!(LIVE_BROWSER_RUNTIME.contains("ranked.slice(0, 80)"));
        // Select options, visual surfaces (canvas/cross-origin iframe), and new actions are exposed.
        assert!(LIVE_BROWSER_RUNTIME.contains("visual_surfaces"));
        assert!(LIVE_BROWSER_RUNTIME.contains("visual_hint"));
        assert!(LIVE_BROWSER_RUNTIME.contains("cross_origin: crossOrigin"));
        assert!(LIVE_BROWSER_RUNTIME.contains("async function select("));
        assert!(LIVE_BROWSER_RUNTIME.contains("async function pressKey("));
        assert!(LIVE_BROWSER_RUNTIME.contains("async function goBack("));
        assert!(LIVE_BROWSER_RUNTIME.contains("viewportWidth: innerWidth"));
        assert!(LIVE_BROWSER_RUNTIME.contains("devicePixelRatio:"));
        // Empty <main> fallback keeps visible UI text on web apps.
        assert!(LIVE_BROWSER_RUNTIME.contains("if (collected.total < 180 && document.body)"));
    }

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
        let _guard = profile_test_guard();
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
        let _guard = profile_test_guard();
        let snapshot = fetch_page_markdown("about:blank").await.expect("about:blank should succeed");
        assert_eq!(snapshot.url, "about:blank");
        assert!(snapshot.excerpt.is_empty());
        assert!(snapshot.links.is_empty());
    }

    #[tokio::test]
    async fn fetch_rejects_unknown_schemes_without_network() {
        let _guard = profile_test_guard();
        assert!(fetch_page_markdown("ftp://example.com/file").await.is_err());
        assert!(fetch_page_markdown("javascript:alert(1)").await.is_err());
    }

    #[tokio::test]
    async fn fetch_rejects_loopback_ip_urls_without_network() {
        let _guard = profile_test_guard();
        // IP-literal loopback URLs are rejected by `public_addresses` before
        // any network I/O, so these assertions are deterministic offline.
        for url in [
            "http://127.0.0.1/",
            "http://127.0.0.1:80/path?query=1",
            "https://127.0.0.1/",
            "http://[::1]/",
            "http://0.0.0.0/",
        ] {
            let err = fetch_page_markdown(url)
                .await
                .expect_err(&format!("loopback URL must be rejected: {url}"));
            assert!(err.contains("public"), "expected SSRF rejection, got: {err}");
        }
    }

    #[tokio::test]
    async fn fetch_rejects_private_and_link_local_ip_urls_without_network() {
        let _guard = profile_test_guard();
        for url in [
            "http://10.0.0.1/",
            "http://10.255.255.1/admin",
            "http://172.16.0.1/",
            "http://172.31.255.255/",
            "http://192.168.1.1/",
            "http://192.168.0.5:80/",
            "http://169.254.169.254/latest/meta-data/",
        ] {
            let err = fetch_page_markdown(url)
                .await
                .expect_err(&format!("private/link-local URL must be rejected: {url}"));
            assert!(err.contains("public"), "expected SSRF rejection, got: {err}");
        }
    }

    #[tokio::test]
    async fn fetch_rejects_ad_tracker_urls_without_network() {
        let _guard = profile_test_guard();
        let err = fetch_page_markdown("https://www.google-analytics.com/g/collect")
            .await
            .expect_err("ad/tracker URL must be rejected");
        assert!(err.contains("Blocked ad/tracker"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn fetch_rejects_nonstandard_ports_without_network() {
        let _guard = profile_test_guard();
        // Port enforcement (80/443 only) happens in `public_addresses`
        // before any network I/O, even for public IP literals.
        let err = fetch_page_markdown("http://93.184.216.34:8080/")
            .await
            .expect_err("non-standard port must be rejected");
        assert!(err.contains("public"), "expected SSRF rejection, got: {err}");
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
    fn snapshot_collects_36_links_article_first_and_filters_junk() {
        let mut html = String::from("<html><body><header>");
        for i in 0..20 {
            html.push_str(&format!("<a href=\"/nav/{i}\">Nav {i}</a>"));
        }
        html.push_str("</header><article><p>Paper body.</p>");
        html.push_str("<a href=\"/paper\">Paper</a><a href=\"/paper\">Paper again</a>");
        html.push_str("<a href=\"/paper-2\">Paper 2</a>");
        html.push_str("<a href=\"#\">Top</a><a href=\"javascript:void(0)\">JS</a><a href=\"\">Empty</a>");
        html.push_str("<a href=\"#section\">Section</a></article>");
        html.push_str("<footer>");
        for i in 20..40 {
            html.push_str(&format!("<a href=\"/nav/{i}\">Nav {i}</a>"));
        }
        html.push_str("</footer></body></html>");

        let snapshot = snapshot_from_html("https://example.com/paper", &html);
        assert_eq!(snapshot.links.len(), 36, "link cap: {:?}", snapshot.links.len());
        // Article links come first (including named anchor inside article), header/nav fill the leftover slots.
        assert_eq!(snapshot.links[0].href, "https://example.com/paper");
        assert_eq!(snapshot.links[1].href, "https://example.com/paper-2");
        assert_eq!(snapshot.links[2].href, "https://example.com/paper#section");
        assert_eq!(snapshot.links[3].href, "https://example.com/nav/0");
        // Junk hrefs never become links.
        assert!(snapshot.links.iter().all(|l| !l.href.is_empty()
            && l.href != "#"
            && !l.href.starts_with("javascript:")
            && l.href != "https://example.com/#"));
        // Unique hrefs only (the duplicate /paper is dropped).
        let unique: std::collections::HashSet<&str> = snapshot.links.iter().map(|l| l.href.as_str()).collect();
        assert_eq!(unique.len(), snapshot.links.len());
    }

    #[test]
    fn snapshot_excerpt_cap_is_8000_chars() {
        let html = format!("<html><body><article><p>{}</p></article></body></html>", "Recall improves with sleep. ".repeat(800));
        let snapshot = snapshot_from_html("https://example.com/long", &html);
        assert_eq!(snapshot.excerpt.chars().count(), 8_000, "excerpt cap");
        // Long real content is never a CAPTCHA gate.
        assert!(!snapshot.requires_human_verification);
    }

    #[test]
    fn human_verification_detector_ignores_long_content() {
        let long_excerpt = format!(
            "{} This section explains how a captcha and verify you are human prompts work in studies.",
            "Sleep duration predicts recall. ".repeat(200)
        );
        assert!(long_excerpt.chars().count() >= MIN_REAL_CONTENT_CHARS);
        assert!(!detect_human_verification("Sleep and recall", &long_excerpt, "<p>captcha verify you are human</p>"));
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

    // --- m1-browser-image-fetch: magic-byte detection & JPEG dimensions ---

    fn jpeg_bytes_with_sof(marker: u8, width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8];
        // APP0 segment (length 16 includes its 2 length bytes).
        bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        bytes.extend_from_slice(b"JFIF\0");
        bytes.extend_from_slice(&[1, 1, 0, 0, 1, 0, 1, 0, 0]);
        // SOF segment (length 17): precision, height, width, 3 components.
        bytes.extend_from_slice(&[0xFF, marker, 0x00, 0x11, 8]);
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        bytes.extend_from_slice(&[0xFF, 0xD9]);
        bytes
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
        bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x0D]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
        bytes
    }

    #[test]
    fn detect_image_magic_recognizes_png_jpeg_webp_gif() {
        assert_eq!(detect_image_magic(&png_bytes(64, 32)), Some(("image/png", "png")));
        assert_eq!(
            detect_image_magic(&jpeg_bytes_with_sof(0xC0, 640, 480)),
            Some(("image/jpeg", "jpg"))
        );
        let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 ".to_vec();
        assert_eq!(detect_image_magic(&webp), Some(("image/webp", "webp")));
        assert_eq!(detect_image_magic(b"GIF87a\x01\x00\x01\x00"), Some(("image/gif", "gif")));
        assert_eq!(detect_image_magic(b"GIF89a\x01\x00\x01\x00"), Some(("image/gif", "gif")));
    }

    #[test]
    fn detect_image_magic_rejects_html_and_empty_payloads() {
        assert_eq!(detect_image_magic(b"<!DOCTYPE html><html><body>Not found</body></html>"), None);
        assert_eq!(detect_image_magic(b"<html><body>Error</body></html>"), None);
        assert_eq!(detect_image_magic(b""), None);
        assert_eq!(detect_image_magic(b"%PDF-1.4 not an image"), None);
        // Magic bytes win over a misleading extension-less payload: a PNG
        // signature is an image even when the URL claims .html.
        assert_eq!(detect_image_magic(&png_bytes(1, 1)), Some(("image/png", "png")));
    }

    #[test]
    fn parse_jpeg_dimensions_reads_sof0_and_sof2() {
        assert_eq!(parse_jpeg_dimensions(&jpeg_bytes_with_sof(0xC0, 640, 480)), (640, 480));
        assert_eq!(parse_jpeg_dimensions(&jpeg_bytes_with_sof(0xC2, 1920, 1080)), (1920, 1080));
        assert_eq!(parse_jpeg_dimensions(&png_bytes(10, 10)), (0, 0));
        assert_eq!(parse_jpeg_dimensions(&[0xFF, 0xD8, 0xFF]), (0, 0));
        assert_eq!(parse_jpeg_dimensions(b"not a jpeg"), (0, 0));
    }

    #[test]
    fn parse_png_dimensions_reads_ihdr() {
        assert_eq!(parse_png_dimensions(&png_bytes(800, 600)), (800, 600));
        assert_eq!(parse_png_dimensions(b"<html>nope</html>"), (0, 0));
    }

    #[tokio::test]
    async fn fetch_image_bytes_rejects_loopback_and_private_without_network() {
        // IP-literal URLs are rejected by `public_addresses` before any
        // network I/O, so these assertions are deterministic offline.
        for url in [
            "http://127.0.0.1/image.png",
            "https://127.0.0.1/",
            "http://[::1]/image.png",
            "http://0.0.0.0/image.png",
            "http://10.0.0.1/image.png",
            "http://192.168.1.1/image.png",
            "http://169.254.169.254/latest/meta-data/",
        ] {
            let err = fetch_image_bytes(url)
                .await
                .expect_err(&format!("SSRF URL must be rejected: {url}"));
            assert!(err.contains("public"), "expected SSRF rejection, got: {err}");
        }
    }

    #[tokio::test]
    async fn fetch_image_bytes_rejects_ad_tracker_without_network() {
        let err = fetch_image_bytes("https://www.google-analytics.com/g/collect")
            .await
            .expect_err("ad/tracker URL must be rejected");
        assert!(err.contains("Blocked ad/tracker"), "unexpected error: {err}");
        let err = fetch_image_bytes("https://stats.doubleclick.net/imp")
            .await
            .expect_err("ad/tracker URL must be rejected");
        assert!(err.contains("Blocked ad/tracker"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn fetch_image_bytes_rejects_non_http_schemes_and_bad_ports_without_network() {
        assert!(fetch_image_bytes("ftp://example.com/image.png").await.is_err());
        assert!(fetch_image_bytes("file:///etc/passwd").await.is_err());
        let err = fetch_image_bytes("http://93.184.216.34:8080/image.png")
            .await
            .expect_err("non-standard port must be rejected");
        assert!(err.contains("public"), "expected SSRF rejection, got: {err}");
    }
}
