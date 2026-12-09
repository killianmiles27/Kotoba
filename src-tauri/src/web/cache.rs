//! Dedicated lightweight SQLite cache for the web research module.
//!
//! The cache lives in its own file (not the main app DB) so web fetches can
//! be evicted wholesale and a corrupt entry can never take down user data.
//! It stores full-page Markdown plus FTS5 chunks for BM25 passage retrieval,
//! search-result payloads, and per-host routing hints (`live` / `human` /
//! `static`) that remember when a host needed the live browser.
//!
//! All timestamps are Unix seconds (`INTEGER`). Page and search entries are
//! validated by `fetched_at` / `at` against the caller's TTL.

use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

/// Default fresh-cache TTL for web pages served without revalidation.
pub const DEFAULT_PAGE_TTL_SECS: i64 = 3_600; // 1 hour
/// Search-result cache TTL in the default mode.
pub const SEARCH_TTL_DEFAULT: i64 = 21_600; // 6 hours
/// Search-result cache TTL when the caller asks for fresh results.
pub const SEARCH_TTL_FRESH: i64 = 900; // 15 minutes
/// How long a host routing hint stays valid.
pub const HOST_ROUTE_TTL_SECS: i64 = 604_800; // 7 days

#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Message(String),
}

/// One cached web page. Mirrors the `web_page` table (row order matches the
/// SELECTs below).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedPage {
    pub url_key: String,
    pub url: String,
    pub title: String,
    pub byline: String,
    pub published: String,
    pub md: String,
    pub status: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub fetched_at: i64,
}

/// One BM25 passage hit from `web_chunk`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PassageHit {
    pub ord: i64,
    pub heading: String,
    pub body: String,
    pub score: f64,
}

/// One cached search payload. `results_json` is the `serde_json` encoding of
/// the provider's hits (owned by `search.rs`); the cache stays deliberately
/// opaque so it never depends on the search types.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedSearch {
    pub provider: String,
    pub results_json: String,
}

/// Routing hint for one host. `mode` is one of `live`, `human`, or `static`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostRoute {
    pub host: String,
    pub mode: String,
    pub until: i64,
}

/// Thread-safe SQLite handle. Access is serialized through a single mutex;
/// callers hold the lock only for one statement (or one short transaction).
#[derive(Clone)]
pub struct WebCache {
    conn: Arc<Mutex<Connection>>,
}

impl WebCache {
    /// Open (creating if needed) the dedicated web cache at `path`.
    pub fn open(path: &Path) -> Result<Self, WebError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| WebError::Message(format!("create web cache dir: {e}")))?;
            }
        }
        let conn = Connection::open(path)?;
        Self::tune_connection(&conn)?;
        let cache = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        cache.migrate()?;
        Ok(cache)
    }

    /// Test / QA handle backed by an in-memory database. Never used by the
    /// shipped app; the unit tests in `mod.rs` use this.
    pub fn open_in_memory() -> Result<Self, WebError> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(std::time::Duration::from_millis(5_000))?;
        let cache = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        cache.migrate()?;
        Ok(cache)
    }

    fn tune_connection(conn: &Connection) -> Result<(), WebError> {
        conn.busy_timeout(std::time::Duration::from_millis(5_000))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "cache_size", -8_000)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.set_prepared_statement_cache_capacity(32);
        Ok(())
    }

    fn migrate(&self) -> Result<(), WebError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS web_page (
                url_key TEXT PRIMARY KEY,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                byline TEXT NOT NULL DEFAULT '',
                published TEXT NOT NULL DEFAULT '',
                md TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'ok',
                etag TEXT,
                last_modified TEXT,
                fetched_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS web_chunk USING fts5(url_key UNINDEXED, ord UNINDEXED, heading, body, tokenize='porter unicode61');
            CREATE TABLE IF NOT EXISTS web_search_cache (
                q_key TEXT PRIMARY KEY,
                provider TEXT NOT NULL,
                results_json TEXT NOT NULL,
                at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS host_route (
                host TEXT PRIMARY KEY,
                mode TEXT NOT NULL,
                until INTEGER NOT NULL
            );
            ",
        )?;
        Ok(())
    }

    // -- pages -----------------------------------------------------------

    /// Return the cached page for `url_key` when it is fresher than
    /// `ttl_secs`, otherwise `None`. A negative TTL always yields `None`;
    /// an enormous TTL behaves like "any age is fresh" (no overflow).
    pub fn get_cached_page(
        &self,
        url_key: &str,
        ttl_secs: i64,
    ) -> Result<Option<CachedPage>, WebError> {
        if ttl_secs < 0 {
            return Ok(None);
        }
        let cutoff = Utc::now().timestamp().saturating_sub(ttl_secs);
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT url_key, url, title, byline, published, md, status, etag, last_modified, fetched_at \
             FROM web_page WHERE url_key = ?1 AND fetched_at >= ?2",
        )?;
        let row = stmt.query_row(params![url_key, cutoff], row_to_page);
        match row {
            Ok(page) => Ok(Some(page)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(WebError::Db(e)),
        }
    }

    /// Return the cached page for `url_key` regardless of age. Used for
    /// conditional revalidation (ETag / Last-Modified) when the entry is
    /// stale but the server may answer `304 Not Modified`.
    pub fn get_cached_page_any(&self, url_key: &str) -> Result<Option<CachedPage>, WebError> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT url_key, url, title, byline, published, md, status, etag, last_modified, fetched_at \
             FROM web_page WHERE url_key = ?1",
        )?;
        let row = stmt.query_row(params![url_key], row_to_page);
        match row {
            Ok(page) => Ok(Some(page)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(WebError::Db(e)),
        }
    }

    /// Insert or replace one cached page plus its chunks atomically. Old
    /// chunks for the same `url_key` are deleted first so re-fetches never
    /// accumulate stale passages.
    pub fn put_cached_page_and_chunks(
        &self,
        page: &CachedPage,
        chunks: &[(String, String)],
    ) -> Result<(), WebError> {
        let fetched_at = if page.fetched_at == 0 {
            Utc::now().timestamp()
        } else {
            page.fetched_at
        };
        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO web_page (url_key, url, title, byline, published, md, status, etag, last_modified, fetched_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT(url_key) DO UPDATE SET url = excluded.url, title = excluded.title, \
             byline = excluded.byline, published = excluded.published, md = excluded.md, \
             status = excluded.status, etag = excluded.etag, \
             last_modified = excluded.last_modified, fetched_at = excluded.fetched_at",
            params![
                page.url_key,
                page.url,
                page.title,
                page.byline,
                page.published,
                page.md,
                page.status,
                page.etag,
                page.last_modified,
                fetched_at
            ],
        )?;
        tx.execute(
            "DELETE FROM web_chunk WHERE url_key = ?1",
            params![page.url_key],
        )?;
        for (i, (heading, body)) in chunks.iter().enumerate() {
            tx.execute(
                "INSERT INTO web_chunk (url_key, ord, heading, body) VALUES (?1, ?2, ?3, ?4)",
                params![page.url_key, i as i64, heading, body],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // -- passages (BM25) --------------------------------------------------

    /// Return the `top_k` most relevant chunks of one page for the free-text
    /// `focus` query, ranked by FTS5 BM25 (lower score = more relevant, as
    /// SQLite orders it).
    ///
    /// The focus string is sanitised first (see [`sanitize_fts_query`]):
    /// only alphanumeric tokens survive, each wrapped as a quoted phrase and
    /// OR-ed, so quotes, `*`, `^`, `:`, `NEAR(...)`, parentheses, colons or
    /// any other FTS5 punctuation can never produce a SQLite syntax error.
    /// An empty sanitised query yields an empty result.
    pub fn query_passages_bm25(
        &self,
        url_key: &str,
        focus: &str,
        top_k: usize,
    ) -> Result<Vec<PassageHit>, WebError> {
        let match_expr = sanitize_fts_query(focus);
        if match_expr.is_empty() {
            return Ok(Vec::new());
        }
        let limit = (top_k.max(1).min(20)) as i64;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT ord, heading, body, bm25(web_chunk) FROM web_chunk \
             WHERE web_chunk MATCH ?1 AND url_key = ?2 \
             ORDER BY bm25(web_chunk) LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![match_expr, url_key, limit], |row| {
            Ok(PassageHit {
                ord: row.get(0)?,
                heading: row.get(1)?,
                body: row.get(2)?,
                score: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // -- search cache -----------------------------------------------------

    /// Return the cached search payload for `q_key`, honouring the TTL:
    /// 6 hours in the default mode, 15 minutes when `fresh` is `true`
    /// (the search router passes `options.fresh.is_some()`).
    pub fn get_search_cache(
        &self,
        q_key: &str,
        fresh: bool,
    ) -> Result<Option<CachedSearch>, WebError> {
        let ttl = if fresh {
            SEARCH_TTL_FRESH
        } else {
            SEARCH_TTL_DEFAULT
        };
        let cutoff = Utc::now().timestamp().saturating_sub(ttl);
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT provider, results_json FROM web_search_cache WHERE q_key = ?1 AND at >= ?2",
        )?;
        let row = stmt.query_row(params![q_key, cutoff], |row| {
            Ok(CachedSearch {
                provider: row.get(0)?,
                results_json: row.get(1)?,
            })
        });
        match row {
            Ok(entry) => Ok(Some(entry)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(WebError::Db(e)),
        }
    }

    /// Store `results_json` for `q_key` under provider `provider`, replacing
    /// any previous entry. The timestamp is recorded now.
    pub fn put_search_cache(
        &self,
        q_key: &str,
        provider: &str,
        results_json: &str,
    ) -> Result<(), WebError> {
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO web_search_cache (q_key, provider, results_json, at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(q_key) DO UPDATE SET provider = excluded.provider, \
             results_json = excluded.results_json, at = excluded.at",
            params![q_key, provider, results_json, now],
        )?;
        Ok(())
    }

    // -- host routes ------------------------------------------------------

    /// Return the live routing hint for `host`, or `None` when there is no
    /// hint or it has expired (expired rows are deleted).
    pub fn get_host_route(&self, host: &str) -> Result<Option<HostRoute>, WebError> {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() {
            return Ok(None);
        }
        let now = Utc::now().timestamp();
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT mode, until FROM host_route WHERE host = ?1")?;
        let row = stmt.query_row(params![host], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        });
        match row {
            Ok((mode, until)) => {
                if until <= now {
                    drop(stmt);
                    conn.execute("DELETE FROM host_route WHERE host = ?1", params![host])?;
                    Ok(None)
                } else {
                    Ok(Some(HostRoute { host, mode, until }))
                }
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(WebError::Db(e)),
        }
    }

    /// Record that `host` should be approached with `mode` (`live`, `human`,
    /// or `static`) for the next 7 days.
    pub fn set_host_route(&self, host: &str, mode: &str) -> Result<(), WebError> {
        let host = host.trim().to_ascii_lowercase();
        if host.is_empty() {
            return Ok(());
        }
        let until = Utc::now().timestamp() + HOST_ROUTE_TTL_SECS;
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT INTO host_route (host, mode, until) VALUES (?1, ?2, ?3) \
             ON CONFLICT(host) DO UPDATE SET mode = excluded.mode, until = excluded.until",
            params![host, mode, until],
        )?;
        Ok(())
    }
}

fn row_to_page(row: &rusqlite::Row<'_>) -> Result<CachedPage, rusqlite::Error> {
    Ok(CachedPage {
        url_key: row.get(0)?,
        url: row.get(1)?,
        title: row.get(2)?,
        byline: row.get(3)?,
        published: row.get(4)?,
        md: row.get(5)?,
        status: row.get(6)?,
        etag: row.get(7)?,
        last_modified: row.get(8)?,
        fetched_at: row.get(9)?,
    })
}

// ---------------------------------------------------------------------------
// Canonical keys and FTS5 sanitisation
// ---------------------------------------------------------------------------

/// Tracking parameters stripped from the canonical URL key so that campaign
/// variants of one page share a single cache entry.
const TRACKING_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "utm_id",
    "gclid",
    "dclid",
    "fbclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "yclid",
    "_ga",
    "_gl",
    "_hsenc",
    "_hsmi",
    "mc_campaign",
    "mc_aid",
    "ref_src",
];

fn is_tracking_param(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    TRACKING_PARAMS.contains(&k.as_str()) || k.starts_with("utm_")
}

/// Canonical deduplication / cache key for a URL: lowercased scheme and
/// host, no credentials, no fragment, no default port, tracking query
/// parameters removed, remaining query pairs sorted, trailing slash
/// trimmed (except for the root path). Unparseable input falls back to a
/// lowercased trimmed copy so callers always get a stable key.
pub fn canonical_url_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let Ok(u) = url::Url::parse(&with_scheme) else {
        return trimmed.to_ascii_lowercase();
    };
    let scheme = u.scheme().to_ascii_lowercase();
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() {
        return trimmed.to_ascii_lowercase();
    }
    let port = match (scheme.as_str(), u.port()) {
        ("https", Some(443)) | ("http", Some(80)) => String::new(),
        (_, Some(p)) => format!(":{p}"),
        _ => String::new(),
    };
    let mut path = u.path().to_string();
    if path != "/" && path.ends_with('/') {
        path.truncate(path.len() - 1);
    }
    let mut pairs: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| !is_tracking_param(k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    pairs.sort();
    let query = if pairs.is_empty() {
        String::new()
    } else {
        let encoded = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(&pairs)
            .finish();
        format!("?{encoded}")
    };
    format!("{scheme}://{host}{port}{path}{query}")
}

/// The host of a URL (lowercased, no port), or `None` when unparseable.
/// Used for host routes and per-host diversity caps.
pub fn host_of(raw_url: &str) -> Option<String> {
    let u = url::Url::parse(raw_url).ok()?;
    u.host_str()
        .map(|h| h.to_ascii_lowercase().trim_matches('.').to_string())
        .filter(|h| !h.is_empty())
}

/// Convert a free-text focus query into a safe FTS5 `MATCH` expression.
///
/// Only alphanumeric tokens of length >= 2 survive (lowercased, at most 16,
/// de-duplicated in first-seen order). Each becomes a quoted phrase
/// (`"token"`) and the phrases are OR-ed, so FTS5 operators, quotes, `*`,
/// `^`, `:`, parentheses and newlines in the input are all dropped or
/// rendered inert. Returns an empty string when no usable token exists.
pub fn sanitize_fts_query(focus: &str) -> String {
    let mut seen: Vec<String> = Vec::new();
    for token in focus
        .to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 2)
    {
        if !seen.iter().any(|s| s.as_str() == token) {
            seen.push(token.to_string());
        }
        if seen.len() >= 16 {
            break;
        }
    }
    if seen.is_empty() {
        return String::new();
    }
    seen.iter()
        .map(|t| {
            // Tokens are alphanumeric-only by construction; doubling quotes
            // is belt-and-braces so this is safe even if that changes.
            format!("\"{}\"", t.replace('"', "\"\""))
        })
        .collect::<Vec<_>>()
        .join(" OR ")
}

#[cfg(test)]
mod poison_recovery_tests {
    use super::*;

    /// Poison the cache's connection mutex the way a panic inside a query
    /// would, then assert every later caller still gets served instead of
    /// panicking (a poisoned cache used to kill all web research for the
    /// lifetime of the process).
    #[test]
    fn poisoned_cache_mutex_keeps_serving_reads_and_writes() {
        let cache = WebCache::open_in_memory().expect("in-memory cache");
        let conn = Arc::clone(&cache.conn);
        let poison = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = conn.lock().expect("fresh mutex");
            panic!("simulated panic while holding the web cache mutex");
        }));
        assert!(poison.is_err(), "the simulated panic must unwind");
        assert!(conn.lock().is_err(), "the mutex must actually be poisoned");

        assert!(cache
            .get_cached_page("https://example.com/", 3_600)
            .unwrap()
            .is_none());
        assert!(cache
            .get_cached_page_any("https://example.com/")
            .unwrap()
            .is_none());
        cache
            .put_search_cache("q-key", "exa", "[]")
            .expect("writes must survive a poisoned mutex");
        let cached = cache
            .get_search_cache("q-key", false)
            .expect("reads must survive a poisoned mutex")
            .expect("the entry written above must be readable");
        assert_eq!(cached.provider, "exa");
        cache
            .set_host_route("example.com", "live")
            .expect("host routes must survive a poisoned mutex");
        let route = cache
            .get_host_route("example.com")
            .expect("reads must survive a poisoned mutex")
            .expect("the host route written above must be readable");
        assert_eq!(route.mode, "live");
    }
}
