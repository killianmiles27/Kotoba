//! SQLite storage layer: schema, migrations, and CRUD for Kotoba.
//!
//! The database is opened in WAL mode with foreign keys enforced.
//! All migrations are idempotent `CREATE TABLE IF NOT EXISTS` statements
//! so re-opening an existing database is a no-op for schema state.

pub mod encryption;
pub mod models;

mod schema;

#[cfg(test)]
mod tests;

pub use models::*;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};

use rusqlite::{params, Connection, OptionalExtension};

use self::encryption::{LegalHold, LegalHoldRegistry};
use crate::providers::airgap::DeploymentProfile;

/// Settings key holding the active deployment profile (`standard`,
/// `enterprise`, `healthcare_hipaa`, `defense_airgap`). This row is the single
/// source of truth that boot restores into `AirGapGuard`.
pub const DEPLOYMENT_PROFILE_SETTING: &str = "deployment_profile";

/// Settings key holding the optional egress allowlist for the `enterprise`
/// and `healthcare_hipaa` profiles (comma/semicolon/newline separated hosts).
pub const DEPLOYMENT_ALLOWLIST_SETTING: &str = "deployment_allowlist";

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Message(String),
}

/// Thread-safe SQLite handle. SQLite itself serializes access through this
/// mutex; callers hold the lock only for a single statement.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    /// Shared, auditable retention gate consulted before destructive writes.
    legal_holds: Arc<RwLock<LegalHoldRegistry>>,
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}


/// Tokenise a free-text query into a safe FTS5 MATCH expression: every
/// whitespace token becomes a quoted phrase (`"token"`) and the terms are
/// OR-ed. Quotes inside a token are doubled to `""` (FTS5 escaping).
fn fts_query_from_tokens(query: &str) -> String {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|t| t.replace('"', "\"\""))
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\""))
        .collect();
    if terms.is_empty() {
        String::new()
    } else {
        terms.join(" OR ")
    }
}

/// Tokenise a free-text query into a literal FTS5 MATCH expression for
/// workspace search: every whitespace token becomes a quoted phrase
/// (`"token"`) and the terms are AND-ed, so punctuation and operator
/// words (`AND`, `OR`, `NOT`, `NEAR`, …) are searched literally instead
/// of being parsed as FTS5 syntax. Quotes inside a token are doubled to
/// `""` (FTS5 escaping). Unlike [`fts_query_from_tokens`] (used for
/// knowledge recall, where OR maximises hits), workspace search keeps the
/// pre-existing multi-term AND semantics: every token must appear.
fn fts_literal_and_query(query: &str) -> String {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|t| t.replace('"', "\"\""))
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\""))
        .collect();
    if terms.is_empty() {
        String::new()
    } else {
        terms.join(" AND ")
    }
}


// ---------------------------------------------------------------------------
// Database implementation
// ---------------------------------------------------------------------------

impl Database {
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| StorageError::Message(format!("create db dir: {e}")))?;
            }
        }
        let conn = Connection::open(path)?;
        Self::tune_connection(&conn)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            legal_holds: Arc::new(RwLock::new(LegalHoldRegistry::new())),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Performance pragmas for the single shared app connection.
    /// WAL + synchronous=NORMAL is durable across app crashes (only an OS
    /// crash/power loss can drop the last few commits) and makes each
    /// `set_setting` / message insert a cheap append instead of an fsync.
    fn tune_connection(conn: &Connection) -> Result<(), StorageError> {
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "cache_size", -16000)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.set_prepared_statement_cache_capacity(64);
        Ok(())
    }

    /// Test / in-memory handle. Used only by unit tests, never by the app.
    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            legal_holds: Arc::new(RwLock::new(LegalHoldRegistry::new())),
        };
        db.migrate()?;
        Ok(db)
    }

    fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> { self.conn.lock().unwrap_or_else(|e| e.into_inner()) }

    // -- retention & legal holds -----------------------------------------

    /// Handle to the shared legal-hold registry. Callers can inspect or clone
    /// it for policy/audit code without changing the SQLite schema.
    pub fn legal_holds(&self) -> Arc<RwLock<LegalHoldRegistry>> {
        Arc::clone(&self.legal_holds)
    }

    /// Place a whole-matter hold. All artifacts in the matter become
    /// undeletable until the returned hold id is released.
    pub fn hold_matter(&self, matter_id: &str, reason: &str) -> LegalHold {
        self.legal_holds
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .hold_matter(matter_id, reason)
    }

    /// Place a single-artifact hold. Deleting the artifact or its parent
    /// matter is blocked while the hold is active.
    pub fn hold_artifact(&self, matter_id: &str, artifact_id: &str, reason: &str) -> LegalHold {
        self.legal_holds
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .hold_artifact(matter_id, artifact_id, reason)
    }

    pub fn release_legal_hold(&self, hold_id: &str) -> bool {
        self.legal_holds
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .release(hold_id)
    }

    fn assert_deletion_allowed(
        &self,
        matter_id: Option<&str>,
        artifact_id: Option<&str>,
    ) -> Result<(), StorageError> {
        self.legal_holds
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .ensure_deletion_allowed(matter_id, artifact_id)
            .map_err(|e| StorageError::Message(e.to_string()))
    }

    fn migrate(&self) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        schema::migrate(&conn)?;
        Ok(())
    }

    // -- bootstrap ---------------------------------------------------------

    pub fn bootstrap(&self) -> Result<Bootstrap, StorageError> {
        Ok(Bootstrap {
            providers: self.list_providers()?,
            models: self.list_models()?,
            projects: self.list_projects()?,
            conversations: self.list_conversations()?,
            artifacts: self.list_artifacts()?,
            settings: self.get_settings()?,
        })
    }

    pub fn list_providers(&self) -> Result<Vec<Provider>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, name, kind, base_url, enabled, created_at, updated_at FROM providers ORDER BY created_at ASC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Provider {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: row.get(2)?,
                base_url: row.get(3)?,
                enabled: row.get::<_, i64>(4)? != 0,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn list_models(&self) -> Result<Vec<Model>, StorageError> {
        self.list_models_for_provider(None)
    }

    pub fn list_models_for_provider(&self, provider_id: Option<&str>) -> Result<Vec<Model>, StorageError> {
        let conn = self.lock_conn();
        let (sql, params_vec): (String, Vec<String>) = match provider_id {
            Some(pid) => (
                "SELECT id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended FROM models WHERE provider_id = ?1 ORDER BY display_name ASC".to_string(),
                vec![pid.to_string()],
            ),
            None => (
                "SELECT id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended FROM models ORDER BY display_name ASC".to_string(),
                Vec::new(),
            ),
        };
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |row| {
            Ok(Model {
                id: row.get(0)?,
                provider_id: row.get(1)?,
                model_id: row.get(2)?,
                display_name: row.get(3)?,
                context_window: row.get(4)?,
                capabilities: row.get(5)?,
                enabled: row.get::<_, i64>(6)? != 0,
                is_recommended: row.get::<_, i64>(7)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    // -- providers (M1 ingestion) ------------------------------------------
    pub fn upsert_provider(&self, input: UpsertProviderInput) -> Result<Provider, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        if let Some(id) = input.id.clone().filter(|s| !s.trim().is_empty()) {
            conn.execute("UPDATE providers SET name = ?1, kind = ?2, base_url = ?3, updated_at = ?4 WHERE id = ?5", params![input.name, input.kind, input.base_url, now, id])?;
            let found: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM providers WHERE id = ?1)", params![id], |r| r.get(0))?;
            if !found {
                conn.execute("INSERT INTO providers (id, name, kind, base_url, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)", params![id, input.name, input.kind, input.base_url, input.enabled.unwrap_or(true) as i64, now])?;
            }
            let mut stmt = conn.prepare("SELECT id, name, kind, base_url, enabled, created_at, updated_at FROM providers WHERE id = ?1")?;
            return stmt.query_row(params![id], |row| Ok(Provider { id: row.get(0)?, name: row.get(1)?, kind: row.get(2)?, base_url: row.get(3)?, enabled: row.get::<_, i64>(4)? != 0, created_at: row.get(5)?, updated_at: row.get(6)? })).map_err(|_| StorageError::Message(format!("provider not found: {id}")));
        }
        let id = new_id();
        conn.execute("INSERT INTO providers (id, name, kind, base_url, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)", params![id, input.name, input.kind, input.base_url, input.enabled.unwrap_or(true) as i64, now])?;
        Ok(Provider { id: id.clone(), name: input.name, kind: input.kind, base_url: input.base_url, enabled: input.enabled.unwrap_or(true), created_at: now.clone(), updated_at: now })
    }

    pub fn delete_provider(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM providers WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn replace_provider_models(&self, provider_id: &str, models: &[crate::providers::DiscoveredModel]) -> Result<Vec<Model>, StorageError> {
        // Deduplicate incoming models by model_id (case-insensitive) so a
        // provider that returns duplicate ids can never create duplicate rows.
        // This is pure CPU work, so it happens before the transaction opens.
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let models: Vec<&crate::providers::DiscoveredModel> = models
            .iter()
            .filter(|m| seen_ids.insert(m.model_id.to_ascii_lowercase()))
            .collect();
        {
            let mut conn = self.lock_conn();
            // One atomic unit: BEGIN IMMEDIATE takes the write lock up front
            // so the existing-row snapshot, the upserts, and the stale-row
            // deletes below either all commit together or not at all. Any
            // error propagates with `?`, dropping the transaction, and
            // rusqlite rolls back on drop when it was not committed.
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            // Snapshot the provider's current rows keyed by model_id. The
            // (provider_id, model_id) pair is the upsert key; model_id is
            // matched case-insensitively, mirroring the dedupe above, so a
            // provider that changes an id's casing still keeps its row.
            let existing_rows: Vec<(String, String, bool)> = {
                let mut stmt = tx.prepare("SELECT id, model_id, enabled FROM models WHERE provider_id = ?1")?;
                let rows = stmt.query_map(params![provider_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)? != 0))
                })?;
                let mut out = Vec::new();
                for r in rows { out.push(r?); }
                out
            };
            let first_sync = existing_rows.is_empty();
            // First row wins per key; any legacy duplicates for a key are
            // treated as stale and deleted below (they are never kept).
            let mut existing_by_key: HashMap<String, (String, bool)> = HashMap::new();
            for (id, model_id, enabled) in &existing_rows {
                existing_by_key
                    .entry(model_id.to_ascii_lowercase())
                    .or_insert_with(|| (id.clone(), *enabled));
            }
            let mut kept_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
            for m in &models {
                let capabilities = serde_json::to_string(&m.capabilities).unwrap_or_else(|_| "[]".to_string());
                if let Some((existing_id, _prev_enabled)) = existing_by_key.get(&m.model_id.to_ascii_lowercase()) {
                    // Upsert in place: the row keeps its UUID `id` and its
                    // `enabled` flag, so saved selectedModelId/defaultModelId
                    // settings and conversation model_id references stay
                    // valid across re-syncs. Only catalog fields refresh.
                    tx.execute(
                        "UPDATE models SET model_id = ?1, display_name = ?2, context_window = ?3, capabilities = ?4, is_recommended = ?5 WHERE id = ?6 AND provider_id = ?7",
                        params![m.model_id, m.display_name, m.context_window, capabilities, m.is_recommended as i64, existing_id, provider_id],
                    )?;
                    kept_ids.insert(existing_id.clone());
                } else {
                    // New model: fresh UUID and the original enabled
                    // heuristic (first sync of a small catalog enables all;
                    // otherwise only recommended models start enabled).
                    let enabled = if first_sync { if models.len() <= 10 { true } else { m.is_recommended } } else { m.is_recommended };
                    tx.execute(
                        "INSERT INTO models (id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![new_id(), provider_id, m.model_id, m.display_name, m.context_window, capabilities, enabled as i64, m.is_recommended as i64],
                    )?;
                }
            }
            // Delete only this provider's rows that are no longer in the
            // incoming catalog (plus any unkept legacy duplicates). Rows
            // belonging to other providers are never touched.
            for (id, _, _) in &existing_rows {
                if !kept_ids.contains(id) {
                    tx.execute("DELETE FROM models WHERE id = ?1 AND provider_id = ?2", params![id, provider_id])?;
                }
            }
            tx.commit()?;
        }
        self.list_models_for_provider(Some(provider_id))
    }

    /// Keep the row ID when Built-in Local AI changes engines or model families.
    /// Conversations and the default-model setting refer to that ID.
    pub fn upsert_builtin_local_model(
        &self,
        provider_id: &str,
        model: &crate::providers::DiscoveredModel,
    ) -> Result<String, StorageError> {
        let conn = self.lock_conn();
        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM models
                 WHERE provider_id = ?1 AND model_id IN (?2, 'inkling-2-mini-sq-10')
                 ORDER BY (model_id = ?2) DESC, id LIMIT 1",
                params![provider_id, model.model_id],
                |row| row.get(0),
            )
            .optional()?;
        let id = existing.unwrap_or_else(new_id);
        let capabilities = serde_json::to_string(&model.capabilities)
            .unwrap_or_else(|_| "[]".to_string());
        conn.execute(
            "INSERT INTO models
                 (id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
             ON CONFLICT(id) DO UPDATE SET
                 model_id = excluded.model_id,
                 display_name = excluded.display_name,
                 context_window = excluded.context_window,
                 capabilities = excluded.capabilities,
                 is_recommended = excluded.is_recommended",
            params![
                id,
                provider_id,
                model.model_id,
                model.display_name,
                model.context_window,
                capabilities,
                model.is_recommended as i64,
            ],
        )?;
        Ok(id)
    }

    pub fn set_model_enabled(&self, id: &str, enabled: bool) -> Result<Model, StorageError> {
        let conn = self.lock_conn();
        conn.execute("UPDATE models SET enabled = ?1 WHERE id = ?2", params![enabled as i64, id])?;
        let mut stmt = conn.prepare("SELECT id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended FROM models WHERE id = ?1")?;
        stmt.query_row(params![id], |row| Ok(Model { id: row.get(0)?, provider_id: row.get(1)?, model_id: row.get(2)?, display_name: row.get(3)?, context_window: row.get(4)?, capabilities: row.get(5)?, enabled: row.get::<_, i64>(6)? != 0, is_recommended: row.get::<_, i64>(7)? != 0 })).map_err(|_| StorageError::Message(format!("model not found: {id}")))
    }

    pub fn bulk_set_models_enabled(&self, provider_id: &str, mode: &str) -> Result<Vec<Model>, StorageError> {
        let conn = self.lock_conn();
        match mode {
            "all" => { conn.execute("UPDATE models SET enabled = 1 WHERE provider_id = ?1", params![provider_id])?; }
            "none" => { conn.execute("UPDATE models SET enabled = 0 WHERE provider_id = ?1", params![provider_id])?; }
            "recommended" => { conn.execute("UPDATE models SET enabled = is_recommended WHERE provider_id = ?1", params![provider_id])?; }
            other => return Err(StorageError::Message(format!("unknown bulk mode: {other}"))),
        }
        drop(conn);
        self.list_models_for_provider(Some(provider_id))
    }

    pub fn add_manual_model(&self, provider_id: &str, model_id: &str, display_name: &str) -> Result<Model, StorageError> {
        let id = new_id();
        let conn = self.lock_conn();
        conn.execute("INSERT INTO models (id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended) VALUES (?1, ?2, ?3, ?4, NULL, '[]', 1, 0)", params![id, provider_id, model_id, display_name])?;
        Ok(Model { id, provider_id: provider_id.to_string(), model_id: model_id.to_string(), display_name: display_name.to_string(), context_window: None, capabilities: "[]".to_string(), enabled: true, is_recommended: false })
    }

    pub fn list_messages(&self, conversation_id: &str) -> Result<Vec<Message>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare_cached("SELECT id, conversation_id, role, content, thinking, tool_calls_json, created_at FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, rowid ASC")?;
        let rows = stmt.query_map(params![conversation_id], |row| Ok(Message { id: row.get(0)?, conversation_id: row.get(1)?, role: row.get(2)?, content: row.get(3)?, thinking: row.get(4)?, tool_calls_json: row.get(5)?, created_at: row.get(6)? }))?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    pub fn insert_message(&self, conversation_id: &str, role: &str, content: &str) -> Result<Message, StorageError> {
        let id = new_id();
        let now = now_iso();
        let conn = self.lock_conn();
        conn.execute("INSERT INTO messages (id, conversation_id, role, content, thinking, tool_calls_json, created_at) VALUES (?1, ?2, ?3, ?4, NULL, NULL, ?5)", params![id, conversation_id, role, content, now])?;
        Ok(Message { id, conversation_id: conversation_id.to_string(), role: role.to_string(), content: content.to_string(), thinking: None, tool_calls_json: None, created_at: now })
    }

    pub fn update_message_content(&self, id: &str, content: &str, thinking: Option<&str>, tool_calls_json: Option<&str>) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("UPDATE messages SET content = ?1, thinking = ?2, tool_calls_json = ?3 WHERE id = ?4", params![content, thinking, tool_calls_json, id])?;
        Ok(())
    }

    pub fn search_messages(&self, query: &str) -> Result<Vec<SearchHit>, StorageError> {
        let q = query.trim();
        if q.is_empty() { return Ok(Vec::new()); }
        // Literal search: quote every token and AND them, so ordinary
        // punctuation (quotes, parens, hyphens, `C++`, `don't`, …) and
        // operator words (`OR`, `NOT`, …) can never break the MATCH
        // expression. Ordering (`created_at DESC`) and `LIMIT 50` are
        // unchanged from the pre-fix query.
        let match_expr = fts_literal_and_query(q);
        if match_expr.is_empty() { return Ok(Vec::new()); }
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT m.conversation_id, c.title, m.id, m.role, snippet(messages_fts, 0, '...', '...', '...', 12), m.created_at FROM messages_fts f JOIN messages m ON m.rowid = f.rowid JOIN conversations c ON c.id = m.conversation_id WHERE messages_fts MATCH ?1 ORDER BY m.created_at DESC LIMIT 50")?;
        let rows = stmt.query_map(params![match_expr], |row| Ok(SearchHit { conversation_id: row.get(0)?, conversation_title: row.get(1)?, message_id: row.get(2)?, role: row.get(3)?, snippet: row.get(4)?, created_at: row.get(5)? }))?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    // -- conversations -----------------------------------------------------

    pub fn list_conversations(&self) -> Result<Vec<Conversation>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, title, project_id, pinned, model_id, created_at, updated_at FROM conversations ORDER BY pinned DESC, updated_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Conversation {
                id: row.get(0)?,
                title: row.get(1)?,
                project_id: row.get(2)?,
                pinned: row.get::<_, i64>(3)? != 0,
                model_id: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn create_conversation(&self, input: CreateConversationInput) -> Result<Conversation, StorageError> {
        let id = new_id();
        let now = now_iso();
        let title = input.title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "New chat".to_string());
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, pinned, model_id, created_at, updated_at) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?5)",
            params![id, title, input.project_id, input.model_id, now],
        )?;
        Ok(Conversation {
            id,
            title,
            project_id: input.project_id,
            pinned: false,
            model_id: input.model_id,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn update_conversation(&self, id: &str, patch: UpdateConversationPatch) -> Result<Conversation, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        if let Some(title) = patch.title {
            conn.execute(
                "UPDATE conversations SET title = ?1, updated_at = ?2 WHERE id = ?3",
                params![title, now, id],
            )?;
        }
        if let Some(pinned) = patch.pinned {
            conn.execute(
                "UPDATE conversations SET pinned = ?1, updated_at = ?2 WHERE id = ?3",
                params![pinned as i64, now, id],
            )?;
        }
        // Re-read the row so callers get the full authoritative state.
        let mut stmt = conn.prepare("SELECT id, title, project_id, pinned, model_id, created_at, updated_at FROM conversations WHERE id = ?1")?;
        let conv = stmt.query_row(params![id], |row| {
            Ok(Conversation {
                id: row.get(0)?,
                title: row.get(1)?,
                project_id: row.get(2)?,
                pinned: row.get::<_, i64>(3)? != 0,
                model_id: row.get(4)?,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        }).map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("conversation not found: {id}")),
            other => StorageError::Db(other),
        })?;
        Ok(conv)
    }

    pub fn delete_conversation(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        let project_id: Option<Option<String>> = conn
            .query_row("SELECT project_id FROM conversations WHERE id = ?1", params![id], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?;
        if let Some(Some(matter)) = project_id.as_ref() {
            self.assert_deletion_allowed(Some(matter), None)?;
        }
        self.assert_deletion_allowed(Some(id), None)?;
        conn.execute("DELETE FROM attachments WHERE conversation_id = ?1", params![id])?;
        conn.execute("DELETE FROM usage_events WHERE conversation_id = ?1", params![id])?;
        conn.execute("DELETE FROM conversations WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Look up one conversation's `project_id` by primary key.
    ///
    /// This replaces `list_conversations().find(...)` scans on the chat and
    /// artifact-create paths: one indexed point lookup instead of reading
    /// every conversation row. A missing row is reported separately from a
    /// row whose `project_id` is `NULL`, so callers keep their exact
    /// missing-vs-null behaviour.
    pub fn conversation_project_id(
        &self,
        conversation_id: &str,
    ) -> Result<ConversationProjectId, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare_cached("SELECT project_id FROM conversations WHERE id = ?1")?;
        let row: Option<Option<String>> = stmt
            .query_row(params![conversation_id], |row| row.get::<_, Option<String>>(0))
            .optional()?;
        Ok(match row {
            None => ConversationProjectId::ConversationMissing,
            Some(None) => ConversationProjectId::NoProject,
            Some(Some(project_id)) => ConversationProjectId::Project(project_id),
        })
    }

    // -- message truncation & conversation forking -------------------------

    /// Delete `message_id` and every later message in the conversation.
    /// Ordering is by `rowid` (insertion order), matching the fork logic.
    /// The `messages_fts_delete` AFTER DELETE trigger keeps `messages_fts`
    /// in sync, so no manual FTS cleanup is needed. Returns the number of
    /// deleted message rows.
    pub fn truncate_messages_from(&self, conversation_id: &str, message_id: &str) -> Result<usize, StorageError> {
        let now = now_iso();
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        let (target_rowid, _target_created_at): (i64, String) = match tx.query_row(
            "SELECT rowid, created_at FROM messages WHERE id = ?1 AND conversation_id = ?2",
            params![message_id, conversation_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ) {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                return Err(StorageError::Message(format!("message not found: {message_id} in conversation {conversation_id}")));
            }
            Err(e) => return Err(StorageError::Db(e)),
        };
        let deleted = tx.execute(
            "DELETE FROM messages WHERE conversation_id = ?1 AND rowid >= ?2",
            params![conversation_id, target_rowid],
        )?;
        tx.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            params![now, conversation_id],
        )?;
        tx.commit()?;
        Ok(deleted)
    }

    /// Fork `conversation_id` up to and including `up_to_message_id`.
    /// The new conversation copies the source's `project_id`/`model_id`
    /// (never `pinned`) and every message up to the target, in `rowid`
    /// order, with fresh UUIDs but preserved `created_at`, `thinking`, and
    /// `tool_calls_json`. The title is `Fork: <title>`, without doubling
    /// the prefix when forking an existing fork.
    pub fn fork_conversation_from(&self, conversation_id: &str, up_to_message_id: &str) -> Result<Conversation, StorageError> {
        let now = now_iso();
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        let source = match tx.query_row(
            "SELECT id, title, project_id, pinned, model_id, created_at, updated_at FROM conversations WHERE id = ?1",
            params![conversation_id],
            |row| {
                Ok(Conversation {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    project_id: row.get(2)?,
                    pinned: row.get::<_, i64>(3)? != 0,
                    model_id: row.get(4)?,
                    created_at: row.get(5)?,
                    updated_at: row.get(6)?,
                })
            },
        ) {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                return Err(StorageError::Message(format!("conversation not found: {conversation_id}")));
            }
            Err(e) => return Err(StorageError::Db(e)),
        };
        let target_rowid: i64 = match tx.query_row(
            "SELECT rowid FROM messages WHERE id = ?1 AND conversation_id = ?2",
            params![up_to_message_id, conversation_id],
            |row| row.get(0),
        ) {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                return Err(StorageError::Message(format!("message not found: {up_to_message_id} in conversation {conversation_id}")));
            }
            Err(e) => return Err(StorageError::Db(e)),
        };
        let messages: Vec<Message> = {
            let mut stmt = tx.prepare("SELECT id, conversation_id, role, content, thinking, tool_calls_json, created_at FROM messages WHERE conversation_id = ?1 AND rowid <= ?2 ORDER BY rowid ASC")?;
            let rows = stmt.query_map(params![conversation_id, target_rowid], |row| {
                Ok(Message {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    role: row.get(2)?,
                    content: row.get(3)?,
                    thinking: row.get(4)?,
                    tool_calls_json: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            out
        };
        let new_id_val = new_id();
        let title = if source.title.starts_with("Fork: ") {
            source.title.clone()
        } else {
            format!("Fork: {}", source.title)
        };
        tx.execute(
            "INSERT INTO conversations (id, title, project_id, pinned, model_id, created_at, updated_at) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?5)",
            params![new_id_val, title, source.project_id, source.model_id, now],
        )?;
        for msg in &messages {
            tx.execute(
                "INSERT INTO messages (id, conversation_id, role, content, thinking, tool_calls_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![new_id(), new_id_val, msg.role, msg.content, msg.thinking, msg.tool_calls_json, msg.created_at],
            )?;
        }
        tx.commit()?;
        Ok(Conversation {
            id: new_id_val,
            title,
            project_id: source.project_id,
            pinned: false,
            model_id: source.model_id,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    // -- projects ----------------------------------------------------------

    pub fn list_projects(&self) -> Result<Vec<Project>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, name, path, color, mount_mode, created_at, updated_at FROM projects ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                path: row.get(2)?,
                color: row.get(3)?,
                mount_mode: row.get::<_, Option<String>>(4)?.unwrap_or_else(|| "read_only".to_string()),
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn create_project(&self, input: CreateProjectInput) -> Result<Project, StorageError> {
        let id = new_id();
        let now = now_iso();
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(StorageError::Message("project name must not be empty".to_string()));
        }
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO projects (id, name, path, color, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![id, name, input.path, input.color, now],
        )?;
        Ok(Project {
            id,
            name,
            path: input.path,
            color: input.color,
            mount_mode: "read_only".to_string(),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn delete_project(&self, id: &str) -> Result<(), StorageError> {
        self.assert_deletion_allowed(Some(id), None)?;
        let conn = self.lock_conn();
        conn.execute("DELETE FROM projects WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- artifacts ---------------------------------------------------------

    pub fn list_artifacts(&self) -> Result<Vec<Artifact>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, conversation_id, project_id, kind, title, content_json, created_at, updated_at FROM artifacts ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |row| {
            Ok(Artifact {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                project_id: row.get(2)?,
                kind: row.get(3)?,
                title: row.get(4)?,
                content_json: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    // -- artifacts CRUD (M2) ---------------------------------------------

    fn read_artifact(&self, conn: &Connection, id: &str) -> Result<Artifact, StorageError> {
        let mut stmt = conn.prepare("SELECT id, conversation_id, project_id, kind, title, content_json, created_at, updated_at FROM artifacts WHERE id = ?1")?;
        stmt.query_row(params![id], |row| {
            Ok(Artifact {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                project_id: row.get(2)?,
                kind: row.get(3)?,
                title: row.get(4)?,
                content_json: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("artifact not found: {id}")),
            other => StorageError::Db(other),
        })
    }

    fn next_version_number(&self, conn: &Connection, artifact_id: &str) -> Result<i64, StorageError> {
        let next: i64 = conn.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM artifact_versions WHERE artifact_id = ?1",
            params![artifact_id],
            |row| row.get(0),
        )?;
        Ok(next)
    }

    pub fn create_artifact(&self, conversation_id: Option<String>, project_id: Option<String>, kind: &str, title: &str, content_json: &str) -> Result<Artifact, StorageError> {
        let id = new_id();
        let now = now_iso();
        let title = if title.trim().is_empty() { "Untitled document".to_string() } else { title.trim().to_string() };
        let content = if content_json.trim().is_empty() { "{}".to_string() } else { content_json.to_string() };
        let mut conn = self.lock_conn();
        let transaction = conn.transaction()?;
        transaction.execute(
            "INSERT INTO artifacts (id, conversation_id, project_id, kind, title, content_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![id, conversation_id, project_id, kind, title, content, now],
        )?;
        transaction.execute(
            "INSERT INTO artifact_versions (id, artifact_id, version, content_json, created_at) VALUES (?1, ?2, 1, ?3, ?4)",
            params![new_id(), id, content, now],
        )?;
        transaction.commit()?;
        Ok(Artifact { id: id.clone(), conversation_id, project_id, kind: kind.to_string(), title, content_json: content, created_at: now.clone(), updated_at: now })
    }

    pub fn get_artifact(&self, id: &str) -> Result<Option<Artifact>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, conversation_id, project_id, kind, title, content_json, created_at, updated_at FROM artifacts WHERE id = ?1")?;
        let result = stmt.query_row(params![id], |row| {
            Ok(Artifact {
                id: row.get(0)?,
                conversation_id: row.get(1)?,
                project_id: row.get(2)?,
                kind: row.get(3)?,
                title: row.get(4)?,
                content_json: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        });
        match result {
            Ok(a) => Ok(Some(a)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(StorageError::Db(e)),
        }
    }

    /// Update an artifact, optionally snapshotting a new version.
    ///
    /// The content update and the `artifact_versions` insert run inside one
    /// SQLite transaction: a crash or a failed version insert can never leave
    /// an artifact whose current content has no matching version row (which
    /// would make `restore_artifact_version` silently lose the edit).
    pub fn update_artifact(&self, id: &str, title: Option<String>, content_json: Option<String>, save_version: bool) -> Result<Artifact, StorageError> {
        let now = now_iso();
        let mut conn = self.lock_conn();
        let transaction = conn.transaction()?;
        let current = self.read_artifact(&transaction, id)?;
        let new_title = title.filter(|t| !t.trim().is_empty()).unwrap_or(current.title.clone());
        let new_content = content_json.filter(|c| !c.trim().is_empty()).unwrap_or(current.content_json.clone());
        transaction.execute("UPDATE artifacts SET title = ?1, content_json = ?2, updated_at = ?3 WHERE id = ?4", params![new_title, new_content, now, id])?;
        if save_version {
            let version = self.next_version_number(&transaction, id)?;
            transaction.execute("INSERT INTO artifact_versions (id, artifact_id, version, content_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![new_id(), id, version, new_content, now])?;
        }
        transaction.commit()?;
        Ok(Artifact { id: id.to_string(), conversation_id: current.conversation_id, project_id: current.project_id, kind: current.kind, title: new_title, content_json: new_content, created_at: current.created_at, updated_at: now })
    }

    pub fn duplicate_artifact(&self, id: &str) -> Result<Artifact, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        let current = self.read_artifact(&conn, id)?;
        let new_id_val = new_id();
        let new_title = format!("{} (Copy)", current.title);
        conn.execute("INSERT INTO artifacts (id, conversation_id, project_id, kind, title, content_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)", params![new_id_val, current.conversation_id, current.project_id, current.kind, new_title, current.content_json, now])?;
        conn.execute("INSERT INTO artifact_versions (id, artifact_id, version, content_json, created_at) VALUES (?1, ?2, 1, ?3, ?4)", params![new_id(), new_id_val, current.content_json, now])?;
        Ok(Artifact { id: new_id_val, conversation_id: current.conversation_id, project_id: current.project_id, kind: current.kind, title: new_title, content_json: current.content_json, created_at: now.clone(), updated_at: now })
    }

    pub fn delete_artifact(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        // A matter in this schema is the owning project (or, for unprojected
        // artifacts, the conversation). Check both so a hold can never be
        // bypassed by deleting through a different parent path.
        let parents: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT project_id, conversation_id FROM artifacts WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((project_id, conversation_id)) = parents {
            if let Some(matter) = project_id.as_deref() {
                self.assert_deletion_allowed(Some(matter), Some(id))?;
            }
            if let Some(matter) = conversation_id.as_deref() {
                self.assert_deletion_allowed(Some(matter), Some(id))?;
            }
            self.assert_deletion_allowed(None, Some(id))?;
        }
        conn.execute("DELETE FROM artifacts WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_artifact_versions(&self, artifact_id: &str) -> Result<Vec<ArtifactVersion>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, artifact_id, version, content_json, created_at FROM artifact_versions WHERE artifact_id = ?1 ORDER BY version DESC")?;
        let rows = stmt.query_map(params![artifact_id], |row| Ok(ArtifactVersion { id: row.get(0)?, artifact_id: row.get(1)?, version: row.get(2)?, content_json: row.get(3)?, created_at: row.get(4)? }))?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    /// Restore a previous version, snapshotting the restore itself as a new
    /// version. Both statements share one transaction so the artifact content
    /// and its version history can never diverge.
    pub fn restore_artifact_version(&self, artifact_id: &str, version_id: &str) -> Result<Artifact, StorageError> {
        let now = now_iso();
        let mut conn = self.lock_conn();
        let transaction = conn.transaction()?;
        let current = self.read_artifact(&transaction, artifact_id)?;
        let content: String = {
            let mut stmt = transaction.prepare("SELECT content_json FROM artifact_versions WHERE id = ?1 AND artifact_id = ?2")?;
            stmt.query_row(params![version_id, artifact_id], |row| row.get(0)).map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("artifact version not found: {version_id}")),
                other => StorageError::Db(other),
            })?
        };
        transaction.execute("UPDATE artifacts SET content_json = ?1, updated_at = ?2 WHERE id = ?3", params![content, now, artifact_id])?;
        let version = self.next_version_number(&transaction, artifact_id)?;
        transaction.execute("INSERT INTO artifact_versions (id, artifact_id, version, content_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![new_id(), artifact_id, version, content, now])?;
        transaction.commit()?;
        Ok(Artifact { id: artifact_id.to_string(), conversation_id: current.conversation_id, project_id: current.project_id, kind: current.kind, title: current.title, content_json: content, created_at: current.created_at, updated_at: now })
    }

    // -- artifact comments (M2) ------------------------------------------

    pub fn list_artifact_comments(&self, artifact_id: &str) -> Result<Vec<ArtifactComment>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, artifact_id, anchor_text, body, author, resolved, created_at FROM artifact_comments WHERE artifact_id = ?1 ORDER BY created_at ASC")?;
        let rows = stmt.query_map(params![artifact_id], |row| Ok(ArtifactComment { id: row.get(0)?, artifact_id: row.get(1)?, anchor_text: row.get(2)?, body: row.get(3)?, author: row.get(4)?, resolved: row.get::<_, i64>(5)? != 0, created_at: row.get(6)? }))?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    pub fn add_artifact_comment(&self, artifact_id: &str, anchor_text: &str, body: &str, author: &str) -> Result<ArtifactComment, StorageError> {
        let id = new_id();
        let now = now_iso();
        let author = if author.trim().is_empty() { "You".to_string() } else { author.trim().to_string() };
        let conn = self.lock_conn();
        // Validate artifact exists for a clean error.
        let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM artifacts WHERE id = ?1)", params![artifact_id], |r| r.get(0))?;
        if !exists { return Err(StorageError::Message(format!("artifact not found: {artifact_id}"))); }
        conn.execute("INSERT INTO artifact_comments (id, artifact_id, anchor_text, body, author, resolved, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)", params![id, artifact_id, anchor_text, body, author, now])?;
        Ok(ArtifactComment { id, artifact_id: artifact_id.to_string(), anchor_text: anchor_text.to_string(), body: body.to_string(), author, resolved: false, created_at: now })
    }

    pub fn resolve_artifact_comment(&self, comment_id: &str, resolved: bool) -> Result<ArtifactComment, StorageError> {
        let conn = self.lock_conn();
        conn.execute("UPDATE artifact_comments SET resolved = ?1 WHERE id = ?2", params![resolved as i64, comment_id])?;
        let mut stmt = conn.prepare("SELECT id, artifact_id, anchor_text, body, author, resolved, created_at FROM artifact_comments WHERE id = ?1")?;
        stmt.query_row(params![comment_id], |row| Ok(ArtifactComment { id: row.get(0)?, artifact_id: row.get(1)?, anchor_text: row.get(2)?, body: row.get(3)?, author: row.get(4)?, resolved: row.get::<_, i64>(5)? != 0, created_at: row.get(6)? })).map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("comment not found: {comment_id}")),
            other => StorageError::Db(other),
        })
    }

    pub fn delete_artifact_comment(&self, comment_id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM artifact_comments WHERE id = ?1", params![comment_id])?;
        Ok(())
    }

    // -- settings ----------------------------------------------------------

    pub fn get_settings(&self) -> Result<HashMap<String, String>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare_cached("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for r in rows {
            let (k, v) = r?;
            out.insert(k, v);
        }
        Ok(out)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        // Unchanged values skip the row rewrite (and the WAL frame) entirely.
        let mut stmt = conn.prepare_cached(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value WHERE settings.value IS NOT excluded.value",
        )?;
        stmt.execute(params![key, value])?;
        Ok(())
    }

    // -- deployment profile (single source of truth for egress policy) ----

    /// Persisted deployment profile, or `None` when unset/unreadable.
    ///
    /// Read once on boot by [`crate::run`] to seed the process-wide
    /// `AirGapGuard`, so a restart can never silently widen egress.
    pub fn load_deployment_profile(&self) -> Option<DeploymentProfile> {
        self.get_settings()
            .ok()?
            .get(DEPLOYMENT_PROFILE_SETTING)
            .and_then(|raw| DeploymentProfile::parse(raw))
    }

    /// Persist the active deployment profile (called from the `AirGapGuard`
    /// observer, so every `set_deployment_profile` write lands here).
    pub fn persist_deployment_profile(&self, profile: DeploymentProfile) -> Result<(), StorageError> {
        self.set_setting(DEPLOYMENT_PROFILE_SETTING, profile.as_str())
    }

    /// Load the comma/semicolon/newline separated egress allowlist used by the
    /// `enterprise` and `healthcare_hipaa` profiles (empty by default, which is
    /// fail-closed: no domain is allowed until an admin configures one).
    pub fn load_deployment_allowlist(&self) -> Vec<String> {
        self.get_settings()
            .ok()
            .and_then(|settings| settings.get(DEPLOYMENT_ALLOWLIST_SETTING).cloned())
            .map(|raw| {
                raw.split([',', ';', '\n', '\r'])
                    .map(str::trim)
                    .filter(|entry| !entry.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    // -- memories (M6 editable cross-session memory) ---------------------

    pub fn list_memories(&self) -> Result<Vec<MemoryItem>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, content, category, created_at, updated_at FROM memories ORDER BY updated_at DESC, created_at DESC")?;
        let rows = stmt.query_map([], |row| Ok(MemoryItem { id: row.get(0)?, content: row.get(1)?, category: row.get(2)?, created_at: row.get(3)?, updated_at: row.get(4)? }))?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    pub fn add_memory(&self, content: &str, category: &str) -> Result<MemoryItem, StorageError> {
        let content = content.trim().to_string();
        if content.is_empty() {
            return Err(StorageError::Message("memory content must not be empty".to_string()));
        }
        let category = category.trim().to_string();
        let category = if category.is_empty() { "general".to_string() } else { category };
        let id = new_id();
        let now = now_iso();
        let conn = self.lock_conn();
        conn.execute("INSERT INTO memories (id, content, category, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)", params![id, content, category, now])?;
        Ok(MemoryItem { id, content, category, created_at: now.clone(), updated_at: now })
    }

    pub fn update_memory(&self, id: &str, content: &str, category: &str) -> Result<MemoryItem, StorageError> {
        let content = content.trim().to_string();
        if content.is_empty() {
            return Err(StorageError::Message("memory content must not be empty".to_string()));
        }
        let category = category.trim().to_string();
        let category = if category.is_empty() { "general".to_string() } else { category };
        let now = now_iso();
        let conn = self.lock_conn();
        let rows_affected = conn.execute("UPDATE memories SET content = ?1, category = ?2, updated_at = ?3 WHERE id = ?4", params![content, category, now, id])?;
        if rows_affected == 0 {
            return Err(StorageError::Message(format!("memory not found: {id}")));
        }
        let mut stmt = conn.prepare("SELECT id, content, category, created_at, updated_at FROM memories WHERE id = ?1")?;
        stmt.query_row(params![id], |row| Ok(MemoryItem { id: row.get(0)?, content: row.get(1)?, category: row.get(2)?, created_at: row.get(3)?, updated_at: row.get(4)? })).map_err(|e| match e { rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("memory not found: {id}")), other => StorageError::Db(other) })
    }

    pub fn delete_memory(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- MCP servers (M6 plugin hub) --------------------------------------

    pub fn list_mcp_servers(&self) -> Result<Vec<McpServer>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, name, description, command, args_json, env_json, enabled, created_at FROM mcp_servers ORDER BY created_at ASC, name ASC")?;
        let rows = stmt.query_map([], |row| Ok(McpServer { id: row.get(0)?, name: row.get(1)?, description: row.get(2)?, command: row.get(3)?, args_json: row.get(4)?, env_json: row.get(5)?, enabled: row.get::<_, i64>(6)? != 0, created_at: row.get(7)? }))?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    pub fn upsert_mcp_server(&self, input: UpsertMcpServerInput) -> Result<McpServer, StorageError> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(StorageError::Message("mcp server name must not be empty".to_string()));
        }
        let command = input.command.trim().to_string();
        if command.is_empty() {
            return Err(StorageError::Message("mcp server command must not be empty".to_string()));
        }
        let description = input.description.unwrap_or_default().trim().to_string();
        let args_json = input.args_json.unwrap_or_else(|| "[]".to_string());
        let args_json = if args_json.trim().is_empty() { "[]".to_string() } else { args_json };
        let env_json = input.env_json.unwrap_or_else(|| "{}".to_string());
        let env_json = if env_json.trim().is_empty() { "{}".to_string() } else { env_json };
        let enabled = input.enabled.unwrap_or(true);
        let now = now_iso();
        let conn = self.lock_conn();
        if let Some(id) = input.id.clone().filter(|s| !s.trim().is_empty()) {
            let updated = conn.execute("UPDATE mcp_servers SET name = ?1, description = ?2, command = ?3, args_json = ?4, env_json = ?5, enabled = ?6 WHERE id = ?7", params![name, description, command, args_json, env_json, enabled as i64, id])?;
            if updated == 0 {
                conn.execute("INSERT INTO mcp_servers (id, name, description, command, args_json, env_json, enabled, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)", params![id, name, description, command, args_json, env_json, enabled as i64, now])?;
                return Ok(McpServer { id, name, description, command, args_json, env_json, enabled, created_at: now });
            }
            let mut stmt = conn.prepare("SELECT id, name, description, command, args_json, env_json, enabled, created_at FROM mcp_servers WHERE id = ?1")?;
            return stmt.query_row(params![id], |row| Ok(McpServer { id: row.get(0)?, name: row.get(1)?, description: row.get(2)?, command: row.get(3)?, args_json: row.get(4)?, env_json: row.get(5)?, enabled: row.get::<_, i64>(6)? != 0, created_at: row.get(7)? })).map_err(|e| match e { rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("mcp server not found: {id}")), other => StorageError::Db(other) });
        }
        let id = new_id();
        conn.execute("INSERT INTO mcp_servers (id, name, description, command, args_json, env_json, enabled, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)", params![id, name, description, command, args_json, env_json, enabled as i64, now])?;
        Ok(McpServer { id, name, description, command, args_json, env_json, enabled, created_at: now })
    }

    pub fn set_mcp_server_enabled(&self, id: &str, enabled: bool) -> Result<McpServer, StorageError> {
        let conn = self.lock_conn();
        let rows_affected = conn.execute("UPDATE mcp_servers SET enabled = ?1 WHERE id = ?2", params![enabled as i64, id])?;
        if rows_affected == 0 {
            return Err(StorageError::Message(format!("mcp server not found: {id}")));
        }
        let mut stmt = conn.prepare("SELECT id, name, description, command, args_json, env_json, enabled, created_at FROM mcp_servers WHERE id = ?1")?;
        stmt.query_row(params![id], |row| Ok(McpServer { id: row.get(0)?, name: row.get(1)?, description: row.get(2)?, command: row.get(3)?, args_json: row.get(4)?, env_json: row.get(5)?, enabled: row.get::<_, i64>(6)? != 0, created_at: row.get(7)? })).map_err(|e| match e { rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("mcp server not found: {id}")), other => StorageError::Db(other) })
    }

    pub fn delete_mcp_server(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- scheduled tasks (M6 scheduler) -----------------------------------

    pub fn list_scheduled_tasks(&self) -> Result<Vec<ScheduledTask>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, name, prompt, schedule_label, cron_expr, enabled, last_run_at, created_at FROM scheduled_tasks ORDER BY created_at ASC, name ASC")?;
        let rows = stmt.query_map([], |row| Ok(ScheduledTask { id: row.get(0)?, name: row.get(1)?, prompt: row.get(2)?, schedule_label: row.get(3)?, cron_expr: row.get(4)?, enabled: row.get::<_, i64>(5)? != 0, last_run_at: row.get(6)?, created_at: row.get(7)? }))?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    pub fn get_scheduled_task(&self, id: &str) -> Result<Option<ScheduledTask>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, name, prompt, schedule_label, cron_expr, enabled, last_run_at, created_at FROM scheduled_tasks WHERE id = ?1")?;
        let result = stmt.query_row(params![id], |row| Ok(ScheduledTask { id: row.get(0)?, name: row.get(1)?, prompt: row.get(2)?, schedule_label: row.get(3)?, cron_expr: row.get(4)?, enabled: row.get::<_, i64>(5)? != 0, last_run_at: row.get(6)?, created_at: row.get(7)? }));
        match result {
            Ok(t) => Ok(Some(t)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(StorageError::Db(e)),
        }
    }

    pub fn create_scheduled_task(&self, input: CreateScheduledTaskInput) -> Result<ScheduledTask, StorageError> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(StorageError::Message("scheduled task name must not be empty".to_string()));
        }
        let prompt = input.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err(StorageError::Message("scheduled task prompt must not be empty".to_string()));
        }
        let schedule_label = input.schedule_label.trim().to_string();
        if schedule_label.is_empty() {
            return Err(StorageError::Message("scheduled task schedule_label must not be empty".to_string()));
        }
        let cron_expr = input.cron_expr.trim().to_string();
        if cron_expr.is_empty() {
            return Err(StorageError::Message("scheduled task cron_expr must not be empty".to_string()));
        }
        let id = new_id();
        let now = now_iso();
        let conn = self.lock_conn();
        conn.execute("INSERT INTO scheduled_tasks (id, name, prompt, schedule_label, cron_expr, enabled, last_run_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, NULL, ?6)", params![id, name, prompt, schedule_label, cron_expr, now])?;
        Ok(ScheduledTask { id, name, prompt, schedule_label, cron_expr, enabled: true, last_run_at: None, created_at: now })
    }

    pub fn set_scheduled_task_enabled(&self, id: &str, enabled: bool) -> Result<ScheduledTask, StorageError> {
        let conn = self.lock_conn();
        let rows_affected = conn.execute("UPDATE scheduled_tasks SET enabled = ?1 WHERE id = ?2", params![enabled as i64, id])?;
        if rows_affected == 0 {
            return Err(StorageError::Message(format!("scheduled task not found: {id}")));
        }
        let mut stmt = conn.prepare("SELECT id, name, prompt, schedule_label, cron_expr, enabled, last_run_at, created_at FROM scheduled_tasks WHERE id = ?1")?;
        stmt.query_row(params![id], |row| Ok(ScheduledTask { id: row.get(0)?, name: row.get(1)?, prompt: row.get(2)?, schedule_label: row.get(3)?, cron_expr: row.get(4)?, enabled: row.get::<_, i64>(5)? != 0, last_run_at: row.get(6)?, created_at: row.get(7)? })).map_err(|e| match e { rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("scheduled task not found: {id}")), other => StorageError::Db(other) })
    }

    pub fn mark_scheduled_task_run(&self, id: &str) -> Result<ScheduledTask, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        let rows_affected = conn.execute("UPDATE scheduled_tasks SET last_run_at = ?1 WHERE id = ?2", params![now, id])?;
        if rows_affected == 0 {
            return Err(StorageError::Message(format!("scheduled task not found: {id}")));
        }
        let mut stmt = conn.prepare("SELECT id, name, prompt, schedule_label, cron_expr, enabled, last_run_at, created_at FROM scheduled_tasks WHERE id = ?1")?;
        stmt.query_row(params![id], |row| Ok(ScheduledTask { id: row.get(0)?, name: row.get(1)?, prompt: row.get(2)?, schedule_label: row.get(3)?, cron_expr: row.get(4)?, enabled: row.get::<_, i64>(5)? != 0, last_run_at: row.get(6)?, created_at: row.get(7)? })).map_err(|e| match e { rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("scheduled task not found: {id}")), other => StorageError::Db(other) })
    }

    pub fn delete_scheduled_task(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM scheduled_tasks WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- attachments (file ingestion, v5) --------------------------------

    /// Store one extracted attachment. `conversation_id` / `project_id` may be
    /// `None` for project- or conversation-less imports. `image_base64` carries
    /// the bounded (≤4 MiB) PNG/JPEG/WebP payload for multimodal providers.
    pub fn add_attachment(&self, conversation_id: Option<String>, project_id: Option<String>, filename: &str, mime_type: &str, file_path: Option<String>, extracted_text: &str, image_base64: Option<String>, byte_size: i64) -> Result<AttachmentRecord, StorageError> {
        let filename = filename.trim().to_string();
        if filename.is_empty() {
            return Err(StorageError::Message("attachment filename must not be empty".to_string()));
        }
        let mime_type = mime_type.trim().to_string();
        if mime_type.is_empty() {
            return Err(StorageError::Message("attachment mime_type must not be empty".to_string()));
        }
        let id = new_id();
        let now = now_iso();
        let byte_size = byte_size.max(0);
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO attachments (id, conversation_id, project_id, filename, mime_type, file_path, extracted_text, image_base64, byte_size, created_at, message_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL)",
            params![id, conversation_id, project_id, filename, mime_type, file_path, extracted_text, image_base64, byte_size, now],
        )?;
        Ok(AttachmentRecord { id, conversation_id, project_id, message_id: None, filename, mime_type, file_path, extracted_text: extracted_text.to_string(), image_base64, byte_size, created_at: now })
    }

    pub fn list_attachments_for_conversation(&self, conversation_id: &str) -> Result<Vec<AttachmentRecord>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, conversation_id, project_id, message_id, filename, mime_type, file_path, extracted_text, image_base64, byte_size, created_at FROM attachments WHERE conversation_id = ?1 ORDER BY created_at ASC, filename ASC")?;
        let rows = stmt.query_map(params![conversation_id], |row| {
            Ok(AttachmentRecord { id: row.get(0)?, conversation_id: row.get(1)?, project_id: row.get(2)?, message_id: row.get(3)?, filename: row.get(4)?, mime_type: row.get(5)?, file_path: row.get(6)?, extracted_text: row.get(7)?, image_base64: row.get(8)?, byte_size: row.get(9)?, created_at: row.get(10)? })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Claim the conversation's not-yet-sent attachments for `message_id` and
    /// return them.
    ///
    /// An attachment is consumed by exactly one user turn: rows with
    /// `message_id IS NULL` are those uploaded since the previous user message.
    /// They are linked to `message_id` in the same transaction, so a retry or
    /// a parallel turn cannot attach the same image twice.
    pub fn claim_unclaimed_attachments(&self, conversation_id: &str, message_id: &str) -> Result<Vec<AttachmentRecord>, StorageError> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        let claimed = {
            let mut stmt = tx.prepare("SELECT id, conversation_id, project_id, message_id, filename, mime_type, file_path, extracted_text, image_base64, byte_size, created_at FROM attachments WHERE conversation_id = ?1 AND message_id IS NULL ORDER BY created_at ASC, filename ASC")?;
            let rows = stmt.query_map(params![conversation_id], |row| {
                Ok(AttachmentRecord { id: row.get(0)?, conversation_id: row.get(1)?, project_id: row.get(2)?, message_id: row.get(3)?, filename: row.get(4)?, mime_type: row.get(5)?, file_path: row.get(6)?, extracted_text: row.get(7)?, image_base64: row.get(8)?, byte_size: row.get(9)?, created_at: row.get(10)? })
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            out
        };
        for attachment in &claimed {
            tx.execute(
                "UPDATE attachments SET message_id = ?1 WHERE id = ?2",
                params![message_id, attachment.id],
            )?;
        }
        tx.commit()?;
        Ok(claimed
            .into_iter()
            .map(|mut attachment| {
                attachment.message_id = Some(message_id.to_string());
                attachment
            })
            .collect())
    }

    pub fn delete_attachment(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM attachments WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- project knowledge base + hybrid FTS5 RAG (v5) ---------------------

    /// Insert a knowledge file plus its chunks. Chunks are written to both
    /// `knowledge_chunks` and `knowledge_chunks_fts` in one transaction so
    /// FTS search never sees a half-imported file. `chunks` may be empty
    /// (file kept with `chunk_count = 0`).
    pub fn add_knowledge_file_with_chunks(&self, project_id: &str, filename: &str, file_path: Option<String>, extracted_text: &str, chunks: &[String]) -> Result<KnowledgeFileRecord, StorageError> {
        let filename = filename.trim().to_string();
        if filename.is_empty() {
            return Err(StorageError::Message("knowledge filename must not be empty".to_string()));
        }
        let file_id = new_id();
        let now = now_iso();
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        // Deduplicate by (project_id, source_path/file_path): when the source
        // path is non-empty, remove any previous item for the same path
        // (plus its chunks and FTS rows) so remounting a folder never
        // duplicates content.
        if let Some(ref fp) = file_path {
            if !fp.trim().is_empty() {
                tx.execute(
                    "DELETE FROM knowledge_chunks_fts WHERE chunk_id IN (SELECT kc.id FROM knowledge_chunks kc JOIN knowledge_files kf ON kf.id = kc.file_id WHERE kf.project_id = ?1 AND kf.file_path = ?2)",
                    params![project_id, fp.as_str()],
                )?;
                tx.execute(
                    "DELETE FROM knowledge_chunks WHERE file_id IN (SELECT id FROM knowledge_files WHERE project_id = ?1 AND file_path = ?2)",
                    params![project_id, fp.as_str()],
                )?;
                tx.execute(
                    "DELETE FROM knowledge_files WHERE project_id = ?1 AND file_path = ?2",
                    params![project_id, fp.as_str()],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO knowledge_files (id, project_id, filename, file_path, extracted_text, chunk_count, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![file_id, project_id, filename, file_path, extracted_text, chunks.len() as i64, now],
        )?;
        for (index, content) in chunks.iter().enumerate() {
            let chunk_id = new_id();
            tx.execute(
                "INSERT INTO knowledge_chunks (id, file_id, project_id, chunk_index, content) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![chunk_id, file_id, project_id, index as i64, content],
            )?;
            tx.execute(
                "INSERT INTO knowledge_chunks_fts (content, chunk_id, project_id, filename) VALUES (?1, ?2, ?3, ?4)",
                params![content, chunk_id, project_id, filename],
            )?;
        }
        tx.commit()?;
        Ok(KnowledgeFileRecord { id: file_id, project_id: project_id.to_string(), filename, file_path, extracted_text: extracted_text.to_string(), chunk_count: chunks.len() as i64, created_at: now })
    }

    pub fn list_knowledge_files(&self, project_id: &str) -> Result<Vec<KnowledgeFileRecord>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, project_id, filename, file_path, extracted_text, chunk_count, created_at FROM knowledge_files WHERE project_id = ?1 ORDER BY created_at DESC, filename ASC")?;
        let rows = stmt.query_map(params![project_id], |row| {
            Ok(KnowledgeFileRecord { id: row.get(0)?, project_id: row.get(1)?, filename: row.get(2)?, file_path: row.get(3)?, extracted_text: row.get(4)?, chunk_count: row.get(5)?, created_at: row.get(6)? })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Delete a knowledge file, its chunks, and its FTS index entries.
    pub fn delete_knowledge_file(&self, id: &str) -> Result<(), StorageError> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM knowledge_chunks_fts WHERE chunk_id IN (SELECT id FROM knowledge_chunks WHERE file_id = ?1)",
            params![id],
        )?;
        tx.execute("DELETE FROM knowledge_chunks WHERE file_id = ?1", params![id])?;
        tx.execute("DELETE FROM knowledge_files WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    /// Hybrid FTS5 search scoped to one project. The user query is tokenised
    /// into quoted phrase terms (`"term" OR …`) so punctuation / FTS operators
    /// in input can never break the MATCH expression; on any residual FTS
    /// error we fall back to a LIKE scan. `limit` is clamped to 1..=100.
    pub fn search_project_knowledge(&self, project_id: &str, query: &str, limit: i64) -> Result<Vec<KnowledgeHit>, StorageError> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit.clamp(1, 100);
        let fts_query = fts_query_from_tokens(q);
        // Try the FTS path first; fall back to a LIKE scan when FTS errors or
        // returns nothing (hybrid recall for substring queries like "sleep"
        // vs. indexed token "sleepy").
        let fts_result = self.search_project_knowledge_fts(project_id, &fts_query, limit, q);
        match fts_result {
            Ok(hits) if !hits.is_empty() => Ok(hits),
            Ok(_) => self.search_project_knowledge_like(project_id, q, limit),
            Err(_) => self.search_project_knowledge_like(project_id, q, limit),
        }
    }

    fn search_project_knowledge_fts(&self, project_id: &str, fts_query: &str, limit: i64, original_query: &str) -> Result<Vec<KnowledgeHit>, StorageError> {
        let conn = self.lock_conn();
        let sql = "SELECT kf.id, kf.filename, kc.id, kc.chunk_index, kc.content, snippet(knowledge_chunks_fts, 0, '...', '...', '...', 12) FROM knowledge_chunks_fts JOIN knowledge_chunks kc ON kc.id = knowledge_chunks_fts.chunk_id JOIN knowledge_files kf ON kf.id = kc.file_id WHERE knowledge_chunks_fts MATCH ?1 AND kc.project_id = ?2 ORDER BY rank LIMIT ?3";
        let rows_result = conn.prepare(sql).ok().and_then(|mut stmt| {
            stmt.query_map(params![fts_query, project_id, limit], |row| {
                Ok(KnowledgeHit { file_id: row.get(0)?, filename: row.get(1)?, chunk_id: row.get(2)?, chunk_index: row.get(3)?, content: row.get(4)?, snippet: row.get(5)? })
            })
            .ok()
            .map(|rows| {
                let mut out = Vec::new();
                for r in rows {
                    if let Ok(hit) = r {
                        out.push(hit);
                    }
                }
                out
            })
        });
        // `rows_result` is `None` on a MATCH syntax error → outer fallback.
        match rows_result {
            Some(hits) if !hits.is_empty() => Ok(hits),
            Some(hits) => {
                // An empty FTS result may just mean the tokenised phrase was too
                // strict; retry with the raw query terms before LIKE fallback.
                let plain = fts_query_from_tokens(original_query);
                if plain != fts_query {
                    drop(conn);
                    return self.search_project_knowledge_fts_raw(project_id, &plain, limit);
                }
                Ok(hits)
            }
            None => Err(StorageError::Message("fts match failed".to_string())),
        }
    }

    fn search_project_knowledge_fts_raw(&self, project_id: &str, fts_query: &str, limit: i64) -> Result<Vec<KnowledgeHit>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT kf.id, kf.filename, kc.id, kc.chunk_index, kc.content, snippet(knowledge_chunks_fts, 0, '...', '...', '...', 12) FROM knowledge_chunks_fts JOIN knowledge_chunks kc ON kc.id = knowledge_chunks_fts.chunk_id JOIN knowledge_files kf ON kf.id = kc.file_id WHERE knowledge_chunks_fts MATCH ?1 AND kc.project_id = ?2 ORDER BY rank LIMIT ?3")?;
        let rows = stmt.query_map(params![fts_query, project_id, limit], |row| Ok(KnowledgeHit { file_id: row.get(0)?, filename: row.get(1)?, chunk_id: row.get(2)?, chunk_index: row.get(3)?, content: row.get(4)?, snippet: row.get(5)? }))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn search_project_knowledge_like(&self, project_id: &str, query: &str, limit: i64) -> Result<Vec<KnowledgeHit>, StorageError> {
        let conn = self.lock_conn();
        let like = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));
        let mut stmt = conn.prepare("SELECT kf.id, kf.filename, kc.id, kc.chunk_index, kc.content, substr(kc.content, 1, 240) FROM knowledge_chunks kc JOIN knowledge_files kf ON kf.id = kc.file_id WHERE kc.project_id = ?1 AND kc.content LIKE ?2 ESCAPE '\\' ORDER BY kc.chunk_index ASC LIMIT ?3")?;
        let rows = stmt.query_map(params![project_id, like, limit], |row| Ok(KnowledgeHit { file_id: row.get(0)?, filename: row.get(1)?, chunk_id: row.get(2)?, chunk_index: row.get(3)?, content: row.get(4)?, snippet: row.get(5)? }))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Store the raw little-endian `f32` blob for one chunk's embedding.
    pub fn save_chunk_embedding(&self, chunk_id: &str, blob: &[u8]) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("UPDATE knowledge_chunks SET embedding = ?1 WHERE id = ?2", params![blob, chunk_id])?;
        Ok(())
    }

    /// Hybrid retrieval: FTS5/LIKE text hits fused with brute-force cosine
    /// similarity over non-null `embedding` blobs using Reciprocal Rank
    /// Fusion (k = 60). `query_vec` is expected to be the query embedding in
    /// the same dimension as the stored chunk embeddings; chunks whose blob
    /// length does not match are skipped. `limit` is clamped to 1..=100
    /// (0 returns empty). When one side is empty the other side is returned
    /// directly.
    pub fn search_project_knowledge_hybrid(&self, project_id: &str, query: &str, query_vec: &[f32], limit: usize) -> Result<Vec<KnowledgeHit>, StorageError> {
        const RRF_K: f64 = 60.0;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let limit_capped = limit.min(100);
        // Text side via the FTS/LIKE path. Called before the vector lock so
        // guards are never nested.
        let text_hits = if query.trim().is_empty() {
            Vec::new()
        } else {
            self.search_project_knowledge(project_id, query, limit_capped as i64)?
        };
        // Vector side: brute-force cosine over non-null embeddings.
        let mut vector_hits: Vec<KnowledgeHit> = Vec::new();
        if !query_vec.is_empty() {
            let query_norm = query_vec.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>().sqrt();
            if query_norm > f64::EPSILON {
                struct VecCandidate {
                    hit: KnowledgeHit,
                    similarity: f64,
                }
                let mut candidates: Vec<VecCandidate> = Vec::new();
                {
                    let conn = self.lock_conn();
                    let mut stmt = conn.prepare("SELECT kf.id, kf.filename, kc.id, kc.chunk_index, kc.content, kc.embedding FROM knowledge_chunks kc JOIN knowledge_files kf ON kf.id = kc.file_id WHERE kc.project_id = ?1 AND kc.embedding IS NOT NULL")?;
                    let rows = stmt.query_map(params![project_id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)?, row.get::<_, String>(4)?, row.get::<_, Vec<u8>>(5)?))
                    })?;
                    for r in rows {
                        let (file_id, filename, chunk_id, chunk_index, content, blob) = r?;
                        if blob.len() % 4 != 0 || blob.len() / 4 != query_vec.len() {
                            continue;
                        }
                        let mut vec_f32: Vec<f32> = Vec::with_capacity(query_vec.len());
                        let mut valid = true;
                        for chunk in blob.chunks_exact(4) {
                            let arr: [u8; 4] = [chunk[0], chunk[1], chunk[2], chunk[3]];
                            let v = f32::from_le_bytes(arr);
                            if !v.is_finite() {
                                valid = false;
                                break;
                            }
                            vec_f32.push(v);
                        }
                        if !valid {
                            continue;
                        }
                        let vec_norm = vec_f32.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>().sqrt();
                        if vec_norm <= f64::EPSILON {
                            continue;
                        }
                        let dot: f64 = query_vec.iter().zip(vec_f32.iter()).map(|(a, b)| (*a as f64) * (*b as f64)).sum();
                        let similarity = dot / (query_norm * vec_norm);
                        let snippet: String = content.chars().take(240).collect();
                        candidates.push(VecCandidate {
                            hit: KnowledgeHit { file_id, filename, chunk_id, chunk_index, content, snippet },
                            similarity,
                        });
                    }
                }
                // Bounded top-K selection: the full candidate list is never
                // sorted (O(n log n)) and never carried into RRF at full
                // length. `select_nth_unstable_by` partitions in O(n) so only
                // the best `limit_capped` vectors are sorted afterwards.
                let cmp = |a: &VecCandidate, b: &VecCandidate| {
                    b.similarity
                        .partial_cmp(&a.similarity)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.hit.chunk_id.cmp(&b.hit.chunk_id))
                };
                let keep = limit_capped.min(candidates.len());
                if keep > 0 && keep < candidates.len() {
                    candidates.select_nth_unstable_by(keep - 1, cmp);
                    candidates.truncate(keep);
                }
                candidates.sort_by(cmp);
                vector_hits = candidates.into_iter().map(|c| c.hit).collect();
            }
        }
        if text_hits.is_empty() && vector_hits.is_empty() {
            return Ok(Vec::new());
        }
        if text_hits.is_empty() {
            vector_hits.truncate(limit_capped);
            return Ok(vector_hits);
        }
        if vector_hits.is_empty() {
            let mut out = text_hits;
            out.truncate(limit_capped);
            return Ok(out);
        }
        // RRF fusion: score = sum 1/(k + rank), rank 1-indexed.
        let mut scores: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
        let mut hits_by_id: std::collections::HashMap<String, KnowledgeHit> = std::collections::HashMap::new();
        for (i, hit) in text_hits.iter().enumerate() {
            let rank = (i + 1) as f64;
            *scores.entry(hit.chunk_id.clone()).or_insert(0.0) += 1.0 / (RRF_K + rank);
            hits_by_id.entry(hit.chunk_id.clone()).or_insert_with(|| hit.clone());
        }
        for (i, hit) in vector_hits.iter().enumerate() {
            let rank = (i + 1) as f64;
            *scores.entry(hit.chunk_id.clone()).or_insert(0.0) += 1.0 / (RRF_K + rank);
            hits_by_id.entry(hit.chunk_id.clone()).or_insert_with(|| hit.clone());
        }
        let mut fused: Vec<(String, f64, KnowledgeHit)> = scores.into_iter().map(|(id, score)| {
            let hit = hits_by_id.remove(&id).expect("rrf hit exists");
            (id, score, hit)
        }).collect();
        fused.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
        fused.truncate(limit_capped);
        Ok(fused.into_iter().map(|(_, _, h)| h).collect())
    }

    /// Re-point a project at a local folder mount (`None` clears the path).
    /// Returns the updated project row.
    pub fn update_project_path(&self, project_id: &str, path: Option<String>) -> Result<Project, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        let affected = conn.execute("UPDATE projects SET path = ?1, updated_at = ?2 WHERE id = ?3", params![path, now, project_id])?;
        if affected == 0 {
            return Err(StorageError::Message(format!("project not found: {project_id}")));
        }
        let mut stmt = conn.prepare("SELECT id, name, path, color, mount_mode, created_at, updated_at FROM projects WHERE id = ?1")?;
        stmt.query_row(params![project_id], |row| {
            Ok(Project { id: row.get(0)?, name: row.get(1)?, path: row.get(2)?, color: row.get(3)?, mount_mode: row.get::<_, Option<String>>(4)?.unwrap_or_else(|| "read_only".to_string()), created_at: row.get(5)?, updated_at: row.get(6)? })
        })
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("project not found: {project_id}")),
            other => StorageError::Db(other),
        })
    }

    /// Set whether the project mount is read-only or read-write.
    /// Accepts `read_only` and `read_write`. Returns the updated project.
    pub fn set_project_mount_mode(&self, project_id: &str, mode: &str) -> Result<Project, StorageError> {
        let mode = mode.trim().to_string();
        if mode != "read_only" && mode != "read_write_no_delete" && mode != "read_write" {
            return Err(StorageError::Message(format!("invalid mount_mode: {mode} (expected read_only, read_write_no_delete or read_write)")));
        }
        let now = now_iso();
        let conn = self.lock_conn();
        let affected = conn.execute("UPDATE projects SET mount_mode = ?1, updated_at = ?2 WHERE id = ?3", params![mode, now, project_id])?;
        if affected == 0 {
            return Err(StorageError::Message(format!("project not found: {project_id}")));
        }
        let mut stmt = conn.prepare("SELECT id, name, path, color, mount_mode, created_at, updated_at FROM projects WHERE id = ?1")?;
        stmt.query_row(params![project_id], |row| {
            Ok(Project { id: row.get(0)?, name: row.get(1)?, path: row.get(2)?, color: row.get(3)?, mount_mode: row.get::<_, Option<String>>(4)?.unwrap_or_else(|| "read_only".to_string()), created_at: row.get(5)?, updated_at: row.get(6)? })
        })
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("project not found: {project_id}")),
            other => StorageError::Db(other),
        })
    }

    // -- usage events (v5) ---------------------------------------------------

    pub fn record_usage(&self, conversation_id: &str, model_id: &str, tokens_in: i64, tokens_out: i64) -> Result<(), StorageError> {
        let id = new_id();
        let now = now_iso();
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO usage_events (id, conversation_id, model_id, tokens_in, tokens_out, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, conversation_id, model_id, tokens_in.max(0), tokens_out.max(0), now],
        )?;
        Ok(())
    }

    pub fn get_conversation_usage(&self, conversation_id: &str) -> Result<UsageSummary, StorageError> {
        let conn = self.lock_conn();
        let (total_in, total_out, event_count): (i64, i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(tokens_in), 0), COALESCE(SUM(tokens_out), 0), COUNT(*) FROM usage_events WHERE conversation_id = ?1",
            params![conversation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(UsageSummary {
            conversation_id: conversation_id.to_string(),
            total_tokens_in: total_in,
            total_tokens_out: total_out,
            event_count,
            total_input_tokens: total_in,
            total_output_tokens: total_out,
            total_calls: event_count,
            estimated_cost_usd: 0.0,
        })
    }

    pub fn get_conversation_usage_summary(&self, conv_id: &str) -> Result<UsageSummary, StorageError> {
        self.get_conversation_usage(conv_id)
    }

    pub fn get_global_usage_summary(&self) -> Result<UsageSummary, StorageError> {
        let conn = self.lock_conn();
        let (total_in, total_out, total_calls): (i64, i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(tokens_in), 0), COALESCE(SUM(tokens_out), 0), COUNT(*) FROM usage_events",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(UsageSummary {
            conversation_id: String::new(),
            total_tokens_in: total_in,
            total_tokens_out: total_out,
            event_count: total_calls,
            total_input_tokens: total_in,
            total_output_tokens: total_out,
            total_calls,
            estimated_cost_usd: 0.0,
        })
    }

    // -- skills (v6 user-defined skills) ------------------------------------

    fn read_skill(&self, conn: &Connection, id: &str) -> Result<Skill, StorageError> {
        let mut stmt = conn.prepare("SELECT id, name, slug, description, instructions, enabled, created_at, updated_at FROM skills WHERE id = ?1")?;
        stmt.query_row(params![id], |row| {
            Ok(Skill {
                id: row.get(0)?,
                name: row.get(1)?,
                slug: row.get(2)?,
                description: row.get(3)?,
                instructions: row.get(4)?,
                enabled: row.get::<_, i64>(5)? != 0,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("skill not found: {id}")),
            other => StorageError::Db(other),
        })
    }

    pub fn list_skills(&self) -> Result<Vec<Skill>, StorageError> {
        let conn = self.lock_conn();
        let mut stmt = conn.prepare("SELECT id, name, slug, description, instructions, enabled, created_at, updated_at FROM skills ORDER BY created_at ASC, name ASC")?;
        let rows = stmt.query_map([], |row| Ok(Skill { id: row.get(0)?, name: row.get(1)?, slug: row.get(2)?, description: row.get(3)?, instructions: row.get(4)?, enabled: row.get::<_, i64>(5)? != 0, created_at: row.get(6)?, updated_at: row.get(7)? }))?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn create_skill(&self, name: &str, slug: &str, description: &str, instructions: &str) -> Result<Skill, StorageError> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(StorageError::Message("skill name must not be empty".to_string()));
        }
        let slug = slug.trim().to_string();
        if slug.is_empty() {
            return Err(StorageError::Message("skill slug must not be empty".to_string()));
        }
        let description = description.trim().to_string();
        let instructions = instructions.trim().to_string();
        if instructions.is_empty() {
            return Err(StorageError::Message("skill instructions must not be empty".to_string()));
        }
        let id = new_id();
        let now = now_iso();
        let conn = self.lock_conn();
        conn.execute("INSERT INTO skills (id, name, slug, description, instructions, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6)", params![id, name, slug, description, instructions, now])?;
        Ok(Skill { id: id.clone(), name, slug, description, instructions, enabled: true, created_at: now.clone(), updated_at: now })
    }

    pub fn update_skill(&self, id: &str, name: Option<String>, slug: Option<String>, description: Option<String>, instructions: Option<String>, enabled: Option<bool>) -> Result<Skill, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        let current = self.read_skill(&conn, id)?;
        let new_name = match name {
            Some(n) => {
                let t = n.trim().to_string();
                if t.is_empty() {
                    return Err(StorageError::Message("skill name must not be empty".to_string()));
                }
                t
            }
            None => current.name.clone(),
        };
        let new_slug = match slug {
            Some(s) => {
                let t = s.trim().to_string();
                if t.is_empty() {
                    return Err(StorageError::Message("skill slug must not be empty".to_string()));
                }
                t
            }
            None => current.slug.clone(),
        };
        let new_description = match description {
            Some(d) => d.trim().to_string(),
            None => current.description.clone(),
        };
        let new_instructions = match instructions {
            Some(i) => {
                let t = i.trim().to_string();
                if t.is_empty() {
                    return Err(StorageError::Message("skill instructions must not be empty".to_string()));
                }
                t
            }
            None => current.instructions.clone(),
        };
        let new_enabled = enabled.unwrap_or(current.enabled);
        conn.execute("UPDATE skills SET name = ?1, slug = ?2, description = ?3, instructions = ?4, enabled = ?5, updated_at = ?6 WHERE id = ?7", params![new_name, new_slug, new_description, new_instructions, new_enabled as i64, now, id])?;
        Ok(Skill { id: id.to_string(), name: new_name, slug: new_slug, description: new_description, instructions: new_instructions, enabled: new_enabled, created_at: current.created_at, updated_at: now })
    }

    pub fn delete_skill(&self, id: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute("DELETE FROM skills WHERE id = ?1", params![id])?;
        Ok(())
    }

    // -- QA helpers --------------------------------------------------------

    /// Wipe every user-data table (QA `/reset`). Keeps the schema intact.
    pub fn reset_all(&self) -> Result<(), StorageError> {
        let holds = self.legal_holds.read().unwrap_or_else(|e| e.into_inner());
        if holds.has_active_holds() {
            return Err(StorageError::Message(
                "legal hold active: reset_all is blocked until every hold is released".to_string(),
            ));
        }
        drop(holds);
        let conn = self.lock_conn();
        conn.execute_batch(
            "
            DELETE FROM artifact_comments;
            DELETE FROM artifact_versions;
            DELETE FROM artifacts;
            DELETE FROM messages;
            DELETE FROM conversations;
            DELETE FROM models;
            DELETE FROM providers;
            DELETE FROM projects;
            DELETE FROM settings;
            DELETE FROM memories;
            DELETE FROM mcp_servers;
            DELETE FROM scheduled_tasks;
            DELETE FROM knowledge_chunks_fts;
            DELETE FROM knowledge_chunks;
            DELETE FROM knowledge_files;
            DELETE FROM attachments;
            DELETE FROM usage_events;
            DELETE FROM skills;
            "
        )?;
        Ok(())
    }

    /// Insert deterministic sample data for QA (QA `/seed`).
    pub fn seed_qa(&self) -> Result<(), StorageError> {
        self.reset_all()?;
        let now = now_iso();
        let conn = self.lock_conn();

        let project_a = new_id();
        let project_b = new_id();
        let conv_pinned = new_id();
        let conv_recent = new_id();
        let conv_second = new_id();

        conn.execute_batch("PRAGMA foreign_keys = ON;")?;

        let mock_provider_id = new_id();
        conn.execute(
            "INSERT INTO providers (id, name, kind, base_url, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)",
            params![mock_provider_id, "Mock Studio Provider", "mock_studio", None::<String>, now],
        )?;
        for (model_id, display_name) in [
            ("mock/kotoba-studio-pro", "Kotoba Studio Pro (Mock)"),
            ("mock/kotoba-fast", "Kotoba Fast (Mock)"),
            ("mock/kotoba-reasoning", "Kotoba Reasoning (Mock)"),
        ] {
            conn.execute(
                "INSERT INTO models (id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended) VALUES (?1, ?2, ?3, ?4, 128000, '[]', 1, 1)",
                params![new_id(), mock_provider_id, model_id, display_name],
            )?;
        }
        conn.execute(
            "INSERT INTO projects (id, name, path, color, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![project_a, "Sleep Research", None::<String>, Some("#E06C4A"), now],
        )?;
        conn.execute(
            "INSERT INTO projects (id, name, path, color, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![project_b, "Side Project", None::<String>, Some("#4EB89B"), now],
        )?;
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, pinned, model_id, created_at, updated_at) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?5)",
            params![conv_pinned, "Sleep and academic performance", project_a, None::<String>, now],
        )?;
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, pinned, model_id, created_at, updated_at) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?5)",
            params![conv_recent, "Weekly meal plan", None::<String>, None::<String>, now],
        )?;
        conn.execute(
            "INSERT INTO conversations (id, title, project_id, pinned, model_id, created_at, updated_at) VALUES (?1, ?2, ?3, 0, ?4, ?5, ?5)",
            params![conv_second, "Q3 launch outline", project_b, None::<String>, now],
        )?;
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES (?1, ?2, 'user', ?3, ?4)",
            params![new_id(), conv_pinned, "Summarize what we know about sleep and study performance.", now],
        )?;
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES (?1, ?2, 'assistant', ?3, ?4)",
            params![new_id(), conv_pinned, "Here is a draft outline with three sections you can open as a document.", now],
        )?;

        let doc_html = concat!(
            "<h1>Sleep &amp; Study — Report</h1>",
            "<h2>Abstract</h2>",
            "<p>Consolidated sleep improves next-day recall by up to 40% in undergraduate samples (n = 1,284 across 12 studies). Total sleep time and regularity predict exam outcomes more strongly than cramming duration.</p>",
            "<h2>Introduction</h2>",
            "<p>University students chronically under-sleep before examinations, yet survey data show that sleep extension protocols improve performance on both declarative and procedural memory tasks. This report synthesizes the sleep–consolidation literature and translates it into a practical study schedule.</p>",
            "<h2>Key Findings</h2>",
            "<ul><li>7–8 hours per night yields the largest consolidation gains.</li><li>Spaced retrieval practice beats massed rereading.</li><li>Caffeine after 14:00 degrades slow-wave sleep.</li></ul>",
            "<blockquote>Consistency beats intensity: a regular sleep window is the strongest single predictor of retention in this sample.</blockquote>",
            "<h2>References</h2>",
            "<p>Walker, M. (2017). <em>Why We Sleep</em>. Scribner. Rasch, B., &amp; Born, J. (2013). About sleep's role in memory. <em>Physiological Reviews</em>, 93(3), 681–766.</p>",
        );
        let doc_content = serde_json::json!({ "format": "html", "html": doc_html }).to_string();
        let slides_html_1 = r#"<div style="width:1280px;height:720px;background:#131210;color:#F2EDE4;padding:64px;box-sizing:border-box;display:flex;flex-direction:column;justify-content:center;gap:24px"><div style="display:inline-block;background:#E06C4A;color:#131210;font-size:13px;font-weight:700;letter-spacing:0.12em;padding:6px 12px;border-radius:999px">SLEEP SCIENCE</div><h1 style="font-size:64px;line-height:1.05;margin:0;font-family:Georgia,serif">Sleep Facts</h1><p style="font-size:26px;line-height:1.4;color:#9A9286;margin:0">How sleep shapes memory and study performance</p><p style="font-size:18px;color:#9A9286;margin:0">A concise, evidence-first briefing for better exams.</p></div>"#;
        let slides_html_2 = r#"<div style="width:1280px;height:720px;background:#131210;color:#F2EDE4;padding:64px;box-sizing:border-box"><h2 style="font-size:44px;margin:0 0 8px;font-family:Georgia,serif">Key Metrics</h2><p style="font-size:20px;color:#9A9286;margin:0 0 32px">Consolidated sleep moves the numbers that matter.</p><div style="display:flex;gap:24px"><div style="flex:1;background:#1C1A17;border-radius:16px;padding:32px;border:1px solid rgba(255,245,230,0.08)"><div style="font-size:56px;font-weight:800;color:#E06C4A">+40%</div><div style="font-size:16px;margin-top:8px">Next-day recall gain</div><div style="font-size:13px;color:#9A9286;margin-top:6px">n=1,284 across 12 studies</div></div><div style="flex:1;background:#1C1A17;border-radius:16px;padding:32px;border:1px solid rgba(255,245,230,0.08)"><div style="font-size:56px;font-weight:800;color:#E5A93C">7–8h</div><div style="font-size:16px;margin-top:8px">Sweet-spot window</div><div style="font-size:13px;color:#9A9286;margin-top:6px">Largest consolidation gains</div></div><div style="flex:1;background:#1C1A17;border-radius:16px;padding:32px;border:1px solid rgba(255,245,230,0.08)"><div style="font-size:56px;font-weight:800;color:#4EB89B">12</div><div style="font-size:16px;margin-top:8px">Studies synthesized</div><div style="font-size:13px;color:#9A9286;margin-top:6px">Undergraduate samples</div></div></div></div>"#;
        let slides_html_3 = r#"<div style="width:1280px;height:720px;background:#131210;color:#F2EDE4;padding:64px;box-sizing:border-box"><h2 style="font-size:44px;margin:0 0 8px;font-family:Georgia,serif">Sleep Architecture</h2><p style="font-size:20px;color:#9A9286;margin:0 0 28px">Four stages, one nightly cycle of repair.</p><div style="display:flex;gap:16px"><div style="flex:1;background:#1C1A17;border-radius:14px;padding:24px"><div style="font-size:13px;font-weight:700;color:#E5A93C">STAGE N1</div><div style="font-size:22px;margin-top:8px">Light Sleep</div><div style="font-size:14px;color:#9A9286;margin-top:8px">Doze onset · gentle disengagement</div></div><div style="flex:1;background:#1C1A17;border-radius:14px;padding:24px"><div style="font-size:13px;font-weight:700;color:#E5A93C">STAGE N2</div><div style="font-size:22px;margin-top:8px">Light Sleep</div><div style="font-size:14px;color:#9A9286;margin-top:8px">Sleep spindles · memory protection</div></div><div style="flex:1;background:#1C1A17;border-radius:14px;padding:24px"><div style="font-size:13px;font-weight:700;color:#E06C4A">STAGE N3</div><div style="font-size:22px;margin-top:8px">Slow-Wave Sleep</div><div style="font-size:14px;color:#9A9286;margin-top:8px">Deep sleep · declarative consolidation</div></div><div style="flex:1;background:#1C1A17;border-radius:14px;padding:24px"><div style="font-size:13px;font-weight:700;color:#9B7BF7">STAGE REM</div><div style="font-size:22px;margin-top:8px">REM Sleep</div><div style="font-size:14px;color:#9A9286;margin-top:8px">Dreaming · procedural &amp; emotional processing</div></div></div></div>"#;
        let slides_html_4 = r#"<div style="width:1280px;height:720px;background:#131210;color:#F2EDE4;padding:64px;box-sizing:border-box"><h2 style="font-size:44px;margin:0 0 8px;font-family:Georgia,serif">Study Protocol</h2><p style="font-size:20px;color:#9A9286;margin:0 0 28px">Actionable takeaways you can start tonight.</p><ul style="font-size:20px;line-height:1.6;max-width:900px"><li><strong>Anchor a regular sleep window</strong> — same wake time every day, even on weekends.</li><li><strong>Use spaced retrieval practice</strong> — short bursts beat massed rereading.</li><li><strong>Cut caffeine after 14:00</strong> — protect slow-wave sleep from degradation.</li><li><strong>Review weekly</strong> — track sleep hours and recall together in your tracker.</li></ul><div style="margin-top:24px;background:#1C1A17;border-radius:12px;padding:20px 24px;border-left:4px solid #E06C4A;font-size:16px">Consistency beats intensity: a regular sleep window is the strongest single predictor of retention.</div></div>"#;
        let slides_content = serde_json::json!({
            "theme": "sumi",
            "slides": [
                { "id": "slide-1", "title": "Sleep Facts", "subtitle": "How sleep shapes memory and study performance", "bullets": ["Consolidated sleep improves recall up to 40%", "Regularity predicts outcomes better than cramming", "Evidence from 12 studies, n = 1,284"], "notes": "Open with the headline: sleep is a study skill, not a break from studying.", "html": slides_html_1 },
                { "id": "slide-2", "title": "Key Metrics", "subtitle": "The numbers that matter", "bullets": ["+40% next-day recall with consolidated sleep", "7–8 hours is the consolidation sweet spot", "12 studies · n = 1,284 undergraduates"], "notes": "Stat cards: +40% recall, 7–8h window, 12 studies. Pause on the 40% figure.", "html": slides_html_2 },
                { "id": "slide-3", "title": "Sleep Architecture", "subtitle": "Four stages of nightly repair", "bullets": ["N1 Light — doze onset", "N2 Light — spindles protect memory", "N3 Slow-Wave — deep consolidation", "REM — procedural and emotional processing"], "notes": "Walk the four stage cards left to right; highlight N3 slow-wave for declarative memory.", "html": slides_html_3 },
                { "id": "slide-4", "title": "Study Protocol", "subtitle": "Actionable takeaways", "bullets": ["Anchor a regular sleep window", "Spaced retrieval beats rereading", "Caffeine cutoff after 14:00", "Track sleep and recall weekly"], "notes": "Close with the protocol: one anchor habit, one retrieval habit, one environment tweak, one weekly review.", "html": slides_html_4 }
            ]
        }).to_string();
        let sheet_content = serde_json::json!({
            "sheets": [{
                "name": "Cohort Data",
                "rows": [
                    ["Student", "Sleep Hrs", "Recall %", "Study Hrs"],
                    ["A. Sato", "8.2", "92", "3.5"],
                    ["M. Chen", "6.1", "74", "5.0"],
                    ["L. Patel", "7.8", "89", "4.0"],
                    ["K. Silva", "5.4", "65", "6.2"],
                    ["R. Kim", "8.0", "94", "3.8"],
                    ["Average", "=AVERAGE(B2:B6)", "=AVERAGE(C2:C6)", "=AVERAGE(D2:D6)"],
                    ["Total", "=SUM(B2:B6)", "", "=SUM(D2:D6)"]
                ]
            }]
        }).to_string();
        let design_html = r#"<div style="width:800px;height:1120px;background:#F8F5EF;color:#1E1B18;padding:64px;box-sizing:border-box;font-family:Georgia,serif;display:flex;flex-direction:column;gap:28px"><div><div style="display:inline-block;background:#E06C4A;color:#F8F5EF;font-size:12px;font-weight:700;letter-spacing:0.14em;padding:6px 14px;border-radius:999px;font-family:Inter,sans-serif">INFOGRAPHIC · SLEEP SCIENCE</div><h1 style="font-size:52px;line-height:1.05;margin:20px 0 12px">The Science of Deep Sleep</h1><p style="font-size:19px;line-height:1.5;color:#6B655E;margin:0">How slow-wave sleep turns study into lasting memory — and how to protect it night after night.</p></div><div style="display:flex;gap:16px"><div style="flex:1;background:#FFFFFF;border:1px solid #E8E0D4;border-radius:16px;padding:20px"><div style="font-size:40px;font-weight:800;color:#C95233">+40%</div><div style="font-size:13px;color:#6B655E;margin-top:6px">Recall gain after consolidated sleep</div></div><div style="flex:1;background:#FFFFFF;border:1px solid #E8E0D4;border-radius:16px;padding:20px"><div style="font-size:40px;font-weight:800;color:#C95233">90 min</div><div style="font-size:13px;color:#6B655E;margin-top:6px">One full sleep cycle</div></div><div style="flex:1;background:#FFFFFF;border:1px solid #E8E0D4;border-radius:16px;padding:20px"><div style="font-size:40px;font-weight:800;color:#C95233">14:00</div><div style="font-size:13px;color:#6B655E;margin-top:6px">Caffeine cutoff for deep sleep</div></div></div><div style="background:#1C1A17;color:#F2EDE4;border-radius:16px;padding:28px"><div style="font-size:13px;font-weight:700;letter-spacing:0.12em;color:#E5A93C">NIGHTLY TIMELINE</div><ol style="font-size:16px;line-height:1.7;margin:16px 0 0 18px"><li><strong>23:00 — N1/N2</strong> · Light sleep, spindles guard new memories</li><li><strong>00:30 — N3 Slow-Wave</strong> · Hippocampal replay moves facts to cortex</li><li><strong>03:00 — REM</strong> · Procedural skills and emotional processing</li><li><strong>07:00 — Wake</strong> · Stable, consolidated, ready to recall</li></ol></div><div style="background:#E06C4A;color:#F8F5EF;border-radius:16px;padding:24px 28px"><div style="font-size:20px;font-weight:700">Takeaway: keep the same wake time.</div><div style="font-size:15px;margin-top:6px;opacity:0.92">Regularity protects deep sleep more than any single supplement or app.</div></div></div>"#;
        let design_content = serde_json::json!({ "width": 800, "height": 1120, "palette": "sumi", "title": "The Science of Deep Sleep", "html": design_html }).to_string();
        let whiteboard_content = serde_json::json!({
            "elements": [
                { "id": "wb-encoding", "type": "rectangle", "x": 80, "y": 80, "width": 220, "height": 90, "angle": 0, "strokeColor": "#E06C4A", "backgroundColor": "#1C1A17", "fillStyle": "solid", "strokeWidth": 2, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": { "type": 3 }, "seed": 1001, "version": 1, "versionNonce": 101, "isDeleted": false, "boundElements": [{ "id": "wb-encoding-text", "type": "text" }], "updated": 1, "link": null, "locked": false, "text": "Encoding" },
                { "id": "wb-encoding-text", "type": "text", "x": 100, "y": 108, "width": 180, "height": 34, "angle": 0, "strokeColor": "#F2EDE4", "backgroundColor": "transparent", "fillStyle": "solid", "strokeWidth": 1, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": null, "seed": 1002, "version": 1, "versionNonce": 102, "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false, "fontSize": 20, "fontFamily": 1, "text": "Encoding", "textAlign": "left", "verticalAlign": "top", "containerId": "wb-encoding", "originX": "left", "originY": "top", "baseline": 18, "lineHeight": 1.25 },
                { "id": "wb-slow-wave", "type": "rectangle", "x": 80, "y": 260, "width": 220, "height": 90, "angle": 0, "strokeColor": "#E5A93C", "backgroundColor": "#1C1A17", "fillStyle": "solid", "strokeWidth": 2, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": { "type": 3 }, "seed": 2001, "version": 1, "versionNonce": 201, "isDeleted": false, "boundElements": [{ "id": "wb-slow-wave-text", "type": "text" }], "updated": 1, "link": null, "locked": false, "text": "Slow-Wave Sleep" },
                { "id": "wb-slow-wave-text", "type": "text", "x": 100, "y": 288, "width": 180, "height": 34, "angle": 0, "strokeColor": "#F2EDE4", "backgroundColor": "transparent", "fillStyle": "solid", "strokeWidth": 1, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": null, "seed": 2002, "version": 1, "versionNonce": 202, "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false, "fontSize": 20, "fontFamily": 1, "text": "Slow-Wave Sleep", "textAlign": "left", "verticalAlign": "top", "containerId": "wb-slow-wave", "originX": "left", "originY": "top", "baseline": 18, "lineHeight": 1.25 },
                { "id": "wb-replay", "type": "rectangle", "x": 400, "y": 260, "width": 220, "height": 90, "angle": 0, "strokeColor": "#4EB89B", "backgroundColor": "#1C1A17", "fillStyle": "solid", "strokeWidth": 2, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": { "type": 3 }, "seed": 3001, "version": 1, "versionNonce": 301, "isDeleted": false, "boundElements": [{ "id": "wb-replay-text", "type": "text" }], "updated": 1, "link": null, "locked": false, "text": "Hippocampal Replay" },
                { "id": "wb-replay-text", "type": "text", "x": 420, "y": 288, "width": 180, "height": 34, "angle": 0, "strokeColor": "#F2EDE4", "backgroundColor": "transparent", "fillStyle": "solid", "strokeWidth": 1, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": null, "seed": 3002, "version": 1, "versionNonce": 302, "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false, "fontSize": 20, "fontFamily": 1, "text": "Hippocampal Replay", "textAlign": "left", "verticalAlign": "top", "containerId": "wb-replay", "originX": "left", "originY": "top", "baseline": 18, "lineHeight": 1.25 },
                { "id": "wb-cortex", "type": "rectangle", "x": 400, "y": 80, "width": 220, "height": 90, "angle": 0, "strokeColor": "#9B7BF7", "backgroundColor": "#1C1A17", "fillStyle": "solid", "strokeWidth": 2, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": { "type": 3 }, "seed": 4001, "version": 1, "versionNonce": 401, "isDeleted": false, "boundElements": [{ "id": "wb-cortex-text", "type": "text" }], "updated": 1, "link": null, "locked": false, "text": "Long-Term Cortex" },
                { "id": "wb-cortex-text", "type": "text", "x": 420, "y": 108, "width": 180, "height": 34, "angle": 0, "strokeColor": "#F2EDE4", "backgroundColor": "transparent", "fillStyle": "solid", "strokeWidth": 1, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": null, "seed": 4002, "version": 1, "versionNonce": 402, "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false, "fontSize": 20, "fontFamily": 1, "text": "Long-Term Cortex", "textAlign": "left", "verticalAlign": "top", "containerId": "wb-cortex", "originX": "left", "originY": "top", "baseline": 18, "lineHeight": 1.25 },
                { "id": "wb-arrow-1", "type": "arrow", "x": 190, "y": 170, "width": 0, "height": 90, "angle": 0, "strokeColor": "#9A9286", "backgroundColor": "transparent", "fillStyle": "solid", "strokeWidth": 1.5, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": { "type": 2 }, "seed": 5001, "version": 1, "versionNonce": 501, "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false, "points": [[0, 0], [0, 90]], "lastCommittedPoint": null, "startBinding": { "elementId": "wb-encoding", "focus": 0, "gap": 4 }, "endBinding": { "elementId": "wb-slow-wave", "focus": 0, "gap": 4 }, "startArrowhead": null, "endArrowhead": "arrow", "text": "" },
                { "id": "wb-arrow-2", "type": "arrow", "x": 300, "y": 305, "width": 100, "height": 0, "angle": 0, "strokeColor": "#9A9286", "backgroundColor": "transparent", "fillStyle": "solid", "strokeWidth": 1.5, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": { "type": 2 }, "seed": 5002, "version": 1, "versionNonce": 502, "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false, "points": [[0, 0], [100, 0]], "lastCommittedPoint": null, "startBinding": { "elementId": "wb-slow-wave", "focus": 0, "gap": 4 }, "endBinding": { "elementId": "wb-replay", "focus": 0, "gap": 4 }, "startArrowhead": null, "endArrowhead": "arrow", "text": "" },
                { "id": "wb-arrow-3", "type": "arrow", "x": 510, "y": 260, "width": 0, "height": -90, "angle": 0, "strokeColor": "#9A9286", "backgroundColor": "transparent", "fillStyle": "solid", "strokeWidth": 1.5, "strokeStyle": "solid", "roughness": 1, "opacity": 100, "groupIds": [], "frameId": null, "roundness": { "type": 2 }, "seed": 5003, "version": 1, "versionNonce": 503, "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false, "points": [[0, 0], [0, -90]], "lastCommittedPoint": null, "startBinding": { "elementId": "wb-replay", "focus": 0, "gap": 4 }, "endBinding": { "elementId": "wb-cortex", "focus": 0, "gap": 4 }, "startArrowhead": null, "endArrowhead": "arrow", "text": "" }
            ]
        }).to_string();
        let artifacts: Vec<(&str, &str, &str)> = vec![
            ("doc", "Sleep & Study — Report", &doc_content),
            ("slides", "Sleep Facts — Deck", &slides_content),
            ("sheet", "Experiment Tracker", &sheet_content),
            ("design", "Infographic — Deep Sleep", &design_content),
            ("whiteboard", "Memory Consolidation Map", &whiteboard_content),
        ];
        let mut doc_artifact_id: Option<String> = None;
        for (kind, title, content_json) in artifacts {
            let artifact_id = new_id();
            if kind == "doc" { doc_artifact_id = Some(artifact_id.clone()); }
            conn.execute(
                "INSERT INTO artifacts (id, conversation_id, project_id, kind, title, content_json, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![artifact_id, conv_pinned, project_a, kind, title, content_json, now],
            )?;
            conn.execute(
                "INSERT INTO artifact_versions (id, artifact_id, version, content_json, created_at) VALUES (?1, ?2, 1, ?3, ?4)",
                params![new_id(), artifact_id, content_json, now],
            )?;
        }
        if let Some(doc_id) = doc_artifact_id {
            conn.execute(
                "INSERT INTO artifact_comments (id, artifact_id, anchor_text, body, author, resolved, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                params![new_id(), doc_id, "Consolidated sleep improves next-day recall", "Add the 2025 replication citation here?", "You", now],
            )?;
        }
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)",
            params!["theme", "sumi"],
        )?;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)",
            params!["colorMode", "dark"],
        )?;
        // M6 QA seed: editable memories, MCP plugin hub samples, one scheduled task.
        for (content, category) in [
            ("Prefers concise APA-style summaries with bulleted takeaways", "preferences"),
            ("Works on Windows desktop with Rust and TypeScript", "environment"),
        ] {
            conn.execute(
                "INSERT INTO memories (id, content, category, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![new_id(), content, category, now],
            )?;
        }
        for (name, description, command, args_json) in [
            ("Filesystem", "Access local files and folders with the agent", "npx", "[\"-y\",\"@modelcontextprotocol/server-filesystem\"]"),
            ("Web Search", "Search the web and fetch live results", "npx", "[\"-y\",\"@modelcontextprotocol/server-brave-search\"]"),
        ] {
            conn.execute(
                "INSERT INTO mcp_servers (id, name, description, command, args_json, env_json, enabled, created_at) VALUES (?1, ?2, ?3, ?4, ?5, '{}', 1, ?6)",
                params![new_id(), name, description, command, args_json, now],
            )?;
        }
        conn.execute(
            "INSERT INTO scheduled_tasks (id, name, prompt, schedule_label, cron_expr, enabled, last_run_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 1, NULL, ?6)",
            params![new_id(), "Morning AI Research Briefing", "Research the top AI news from the last 24 hours and create a concise 1-page briefing document with bulleted takeaways.", "Every weekday at 8:00 AM", "0 8 * * 1-5", now],
        )?;
        Ok(())
    }

    /// Reset DB with 0 providers (QA `/seed-empty` — tests First-Run Onboarding Wizard).
    pub fn seed_empty(&self) -> Result<(), StorageError> {
        self.reset_all()
    }

    #[cfg(test)]
    pub fn test_insert_message(&self, conversation_id: &str, content: &str) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES (?1, ?2, 'user', ?3, ?4)",
            params![new_id(), conversation_id, content, now_iso()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod replace_provider_models_tests {
    use super::*;
    use crate::providers::DiscoveredModel;

    fn make_provider(db: &Database, name: &str) -> Provider {
        db.upsert_provider(UpsertProviderInput {
            id: None,
            name: name.to_string(),
            kind: "custom_openai".to_string(),
            base_url: None,
            enabled: Some(true),
        })
        .expect("upsert provider")
    }

    fn dm(model_id: &str, display_name: &str, is_recommended: bool) -> DiscoveredModel {
        DiscoveredModel {
            model_id: model_id.to_string(),
            display_name: display_name.to_string(),
            context_window: Some(128_000),
            capabilities: vec!["tools".to_string()],
            is_recommended,
        }
    }

    fn by_model_id<'a>(models: &'a [Model], model_id: &str) -> &'a Model {
        models
            .iter()
            .find(|m| m.model_id == model_id)
            .unwrap_or_else(|| panic!("model {model_id} not found in {models:?}"))
    }

    #[test]
    fn repeated_sync_preserves_uuids_and_enabled_and_updates_catalog_fields() {
        let db = Database::open_in_memory().expect("in-memory db");
        let provider = make_provider(&db, "Sync Provider");
        let other = make_provider(&db, "Other Provider");

        // First sync (<= 10 models): every model starts enabled.
        let first = db
            .replace_provider_models(
                &provider.id,
                &[
                    dm("gpt-a", "Alpha", false),
                    dm("gpt-b", "Beta", false),
                    dm("gpt-c", "Gamma", false),
                ],
            )
            .unwrap();
        assert_eq!(first.len(), 3);
        assert!(first.iter().all(|m| m.enabled));
        let a_id = by_model_id(&first, "gpt-a").id.clone();
        let b_id = by_model_id(&first, "gpt-b").id.clone();
        let c_id = by_model_id(&first, "gpt-c").id.clone();

        // User state that must survive re-syncs: B disabled by hand, a
        // conversation and the saved default selection referencing A's UUID.
        db.set_model_enabled(&b_id, false).unwrap();
        let conversation = db
            .create_conversation(CreateConversationInput {
                title: None,
                project_id: None,
                model_id: Some(a_id.clone()),
            })
            .unwrap();
        db.set_setting("defaultModelId", &a_id).unwrap();
        db.set_setting("selectedModelId", &a_id).unwrap();

        // Another provider happens to carry the same model_id string.
        let other_synced = db
            .replace_provider_models(&other.id, &[dm("gpt-a", "Other Alpha", false)])
            .unwrap();
        let other_a_id = other_synced[0].id.clone();
        assert_ne!(other_a_id, a_id);

        // Second sync: A/B kept (catalog fields refreshed), C dropped,
        // D/E newly discovered. B is now flagged recommended upstream, but
        // its preserved disabled flag must win.
        let mut a_v2 = dm("gpt-a", "Alpha v2", false);
        a_v2.context_window = Some(256_000);
        let catalog_v2 = vec![
            a_v2,
            dm("gpt-b", "Beta v2", true),
            dm("gpt-d", "Delta", false),
            dm("gpt-e", "Epsilon", true),
        ];
        let second = db.replace_provider_models(&provider.id, &catalog_v2).unwrap();
        assert_eq!(second.len(), 4);

        let a = by_model_id(&second, "gpt-a");
        assert_eq!(a.id, a_id, "existing model keeps its UUID across re-sync");
        assert!(a.enabled, "existing enabled flag is preserved");
        assert_eq!(a.display_name, "Alpha v2");
        assert_eq!(a.context_window, Some(256_000));

        let b = by_model_id(&second, "gpt-b");
        assert_eq!(b.id, b_id);
        assert!(!b.enabled, "hand-disabled model stays disabled across re-sync");
        assert!(b.is_recommended, "catalog fields still refresh on the kept row");

        // Dropped model is gone; new models get fresh UUIDs and the
        // non-first-sync heuristic (enabled iff recommended).
        assert!(second.iter().all(|m| m.id != c_id));
        assert!(second.iter().all(|m| m.model_id != "gpt-c"));
        let d = by_model_id(&second, "gpt-d");
        assert!(![a_id.as_str(), b_id.as_str(), c_id.as_str()].contains(&d.id.as_str()));
        assert!(!d.enabled);
        let e = by_model_id(&second, "gpt-e");
        assert!(e.enabled);

        // Saved references still resolve to a live row with the same UUID.
        assert!(second.iter().any(|m| m.id == a_id));
        let convs = db.list_conversations().unwrap();
        assert_eq!(convs[0].id, conversation.id);
        assert_eq!(convs[0].model_id.as_deref(), Some(a_id.as_str()));
        let settings = db.get_settings().unwrap();
        assert_eq!(settings.get("defaultModelId").map(String::as_str), Some(a_id.as_str()));
        assert_eq!(settings.get("selectedModelId").map(String::as_str), Some(a_id.as_str()));

        // The other provider's identically-named model is untouched.
        let other_rows = db.list_models_for_provider(Some(&other.id)).unwrap();
        assert_eq!(other_rows.len(), 1);
        assert_eq!(other_rows[0].id, other_a_id);

        // Third sync with an identical catalog is a no-op for identity:
        // every UUID and enabled flag is stable.
        let third = db.replace_provider_models(&provider.id, &catalog_v2).unwrap();
        assert_eq!(third.len(), second.len());
        for m2 in &second {
            let m3 = by_model_id(&third, &m2.model_id);
            assert_eq!(m3.id, m2.id);
            assert_eq!(m3.enabled, m2.enabled);
        }
    }

    #[test]
    fn failed_sync_rolls_back_atomically() {
        let db = Database::open_in_memory().expect("in-memory db");
        let provider = make_provider(&db, "Atomic Provider");
        let first = db
            .replace_provider_models(
                &provider.id,
                &[dm("gpt-a", "Alpha", false), dm("gpt-b", "Beta", false)],
            )
            .unwrap();
        let a_id = by_model_id(&first, "gpt-a").id.clone();
        let b_id = by_model_id(&first, "gpt-b").id.clone();
        db.set_model_enabled(&b_id, false).unwrap();

        // Force the insert of one incoming model to fail mid-sync, after
        // the update of gpt-a has already been issued inside the sync.
        {
            let conn = db.lock_conn();
            conn.execute_batch(
                "CREATE TRIGGER fail_model_sync BEFORE INSERT ON models \
                 WHEN NEW.model_id = 'acme/boom' \
                 BEGIN SELECT RAISE(ABORT, 'forced sync failure'); END;",
            )
            .unwrap();
        }
        let attempt = db.replace_provider_models(
            &provider.id,
            &[
                dm("gpt-a", "SHOULD NOT STICK", false),
                dm("acme/boom", "Boom", false),
            ],
        );
        assert!(attempt.is_err(), "sync with a failing insert must error");

        // Rollback: no partial update, no deletion of the dropped model,
        // no new row, and identities/flags are exactly as before.
        let rows = db.list_models_for_provider(Some(&provider.id)).unwrap();
        assert_eq!(rows.len(), 2);
        let a = by_model_id(&rows, "gpt-a");
        assert_eq!(a.id, a_id);
        assert_eq!(a.display_name, "Alpha", "in-transaction update must roll back");
        assert!(a.enabled);
        let b = by_model_id(&rows, "gpt-b");
        assert_eq!(b.id, b_id);
        assert!(!b.enabled);

        // The connection is not left inside a transaction: once the
        // sabotage is removed the same shape of sync succeeds.
        db.lock_conn().execute_batch("DROP TRIGGER fail_model_sync;").unwrap();
        let retried = db
            .replace_provider_models(&provider.id, &[dm("gpt-a", "Alpha v2", false)])
            .unwrap();
        assert_eq!(retried.len(), 1);
        assert_eq!(retried[0].id, a_id);
        assert_eq!(retried[0].display_name, "Alpha v2");
    }

    #[test]
    fn sync_dedupes_case_insensitively_and_empty_catalog_clears_provider() {
        let db = Database::open_in_memory().expect("in-memory db");
        let provider = make_provider(&db, "Dedupe Provider");
        let synced = db
            .replace_provider_models(
                &provider.id,
                &[dm("dup-model", "First", false), dm("DUP-MODEL", "Second", false)],
            )
            .unwrap();
        assert_eq!(synced.len(), 1);
        assert_eq!(synced[0].display_name, "First");
        let kept_id = synced[0].id.clone();

        // An empty catalog replaces the provider's models with none.
        let cleared = db.replace_provider_models(&provider.id, &[]).unwrap();
        assert!(cleared.is_empty());
        assert!(db.list_models_for_provider(Some(&provider.id)).unwrap().is_empty());

        // Re-adding afterwards is a fresh insert (the row was dropped, so
        // its old UUID is not resurrected).
        let readded = db
            .replace_provider_models(&provider.id, &[dm("dup-model", "First", false)])
            .unwrap();
        assert_eq!(readded.len(), 1);
        assert_ne!(readded[0].id, kept_id);
    }
}

