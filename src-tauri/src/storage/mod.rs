//! SQLite storage layer: schema, migrations, and CRUD for Kotoba.
//!
//! The database is opened in WAL mode with foreign keys enforced.
//! All migrations are idempotent `CREATE TABLE IF NOT EXISTS` statements
//! so re-opening an existing database is a no-op for schema state.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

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
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn default_mount_mode() -> String {
    "read_only".to_string()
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
// Row structs (mirror the TypeScript types in `src/lib/types.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub base_url: Option<String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub context_window: Option<i64>,
    pub capabilities: String,
    pub enabled: bool,
    #[serde(default)]
    pub is_recommended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: Option<String>,
    pub color: Option<String>,
    #[serde(default = "default_mount_mode")]
    pub mount_mode: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub project_id: Option<String>,
    pub pinned: bool,
    pub model_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Outcome of looking up one conversation's `project_id` by primary key.
///
/// The three cases are deliberately distinct: callers that only need "which
/// project, if any" collapse them, while callers that must reject a deleted
/// conversation can tell [`ConversationProjectId::ConversationMissing`] apart
/// from a conversation that simply has no project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationProjectId {
    /// No `conversations` row with the supplied id.
    ConversationMissing,
    /// The conversation exists and its `project_id` is `NULL`.
    NoProject,
    /// The conversation exists and is attached to this project.
    Project(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub tool_calls_json: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub conversation_id: String,
    pub conversation_title: String,
    pub message_id: String,
    pub role: String,
    pub snippet: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertProviderInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub conversation_id: Option<String>,
    pub project_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub content_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactVersion {
    pub id: String,
    pub artifact_id: String,
    pub version: i64,
    pub content_json: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactComment {
    pub id: String,
    pub artifact_id: String,
    pub anchor_text: String,
    pub body: String,
    pub author: String,
    pub resolved: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    pub content: String,
    pub category: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServer {
    pub id: String,
    pub name: String,
    pub description: String,
    pub command: String,
    pub args_json: String,
    pub env_json: String,
    pub enabled: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledTask {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub schedule_label: String,
    pub cron_expr: String,
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertMcpServerInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub command: String,
    #[serde(default)]
    pub args_json: Option<String>,
    #[serde(default)]
    pub env_json: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateScheduledTaskInput {
    pub name: String,
    pub prompt: String,
    pub schedule_label: String,
    pub cron_expr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bootstrap {
    pub providers: Vec<Provider>,
    pub models: Vec<Model>,
    pub projects: Vec<Project>,
    pub conversations: Vec<Conversation>,
    pub artifacts: Vec<Artifact>,
    pub settings: HashMap<String, String>,
}

/// Inputs for creating rows from the frontend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateConversationInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConversationPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProjectInput {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
}

/// Row from `attachments` (file attachments / ingestion, v5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttachmentRecord {
    pub id: String,
    pub conversation_id: Option<String>,
    pub project_id: Option<String>,
    /// User message that consumed this attachment, if any. `None` means the
    /// attachment has not been sent to the model yet; it is claimed by the
    /// next user turn (see [`Database::claim_unclaimed_attachments`]).
    #[serde(default)]
    pub message_id: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub file_path: Option<String>,
    pub extracted_text: String,
    pub image_base64: Option<String>,
    pub byte_size: i64,
    pub created_at: String,
}

/// Row from `knowledge_files` (project knowledge base, v5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeFileRecord {
    pub id: String,
    pub project_id: String,
    pub filename: String,
    pub file_path: Option<String>,
    pub extracted_text: String,
    pub chunk_count: i64,
    pub created_at: String,
}

/// One FTS5 hybrid hit in `knowledge_chunks_fts` (RAG retrieval).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnowledgeHit {
    pub file_id: String,
    pub filename: String,
    pub chunk_id: String,
    pub chunk_index: i64,
    pub content: String,
    pub snippet: String,
}

/// Aggregate usage for one conversation (v5 `usage_events`).
///
/// The `total_*` / `event_count` fields are the original v5 names (kept for
/// backward compatibility with `get_conversation_usage` and the frontend).
/// The v6 aliases (`total_input_tokens`, `total_output_tokens`,
/// `total_calls`, `estimated_cost_usd`) mirror the same values so new
/// callers can use the shorter names; `estimated_cost_usd` is `0.0` until
/// per-model pricing is configured.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSummary {
    pub conversation_id: String,
    pub total_tokens_in: i64,
    pub total_tokens_out: i64,
    pub event_count: i64,
    #[serde(default)]
    pub total_input_tokens: i64,
    #[serde(default)]
    pub total_output_tokens: i64,
    #[serde(default)]
    pub total_calls: i64,
    #[serde(default)]
    pub estimated_cost_usd: f64,
}

/// Row from `skills` (v6 user-defined skills / instruction bundles).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub description: String,
    pub instructions: String,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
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
        };
        db.migrate()?;
        Ok(db)
    }

    fn lock_conn(&self) -> std::sync::MutexGuard<'_, Connection> { self.conn.lock().unwrap_or_else(|e| e.into_inner()) }

    fn migrate(&self) -> Result<(), StorageError> {
        let conn = self.lock_conn();
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS providers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                kind TEXT NOT NULL,
                base_url TEXT,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS models (
                id TEXT PRIMARY KEY,
                provider_id TEXT NOT NULL REFERENCES providers(id) ON DELETE CASCADE,
                model_id TEXT NOT NULL,
                display_name TEXT NOT NULL,
                context_window INTEGER,
                capabilities TEXT NOT NULL DEFAULT '[]',
                enabled INTEGER NOT NULL DEFAULT 1
            );
            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                path TEXT,
                color TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS conversations (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL DEFAULT 'New chat',
                project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                model_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(content);
            CREATE TRIGGER IF NOT EXISTS messages_fts_insert AFTER INSERT ON messages
            BEGIN
                INSERT INTO messages_fts(rowid, content) VALUES (new.rowid, new.content);
            END;
            CREATE TRIGGER IF NOT EXISTS messages_fts_delete AFTER DELETE ON messages
            BEGIN
                DELETE FROM messages_fts WHERE rowid = old.rowid;
            END;
            CREATE TRIGGER IF NOT EXISTS messages_fts_update AFTER UPDATE ON messages
            BEGIN
                DELETE FROM messages_fts WHERE rowid = old.rowid;
                INSERT INTO messages_fts(rowid, content) VALUES (new.rowid, new.content);
            END;
            CREATE TABLE IF NOT EXISTS artifacts (
                id TEXT PRIMARY KEY,
                conversation_id TEXT REFERENCES conversations(id) ON DELETE SET NULL,
                project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                content_json TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS artifact_versions (
                id TEXT PRIMARY KEY,
                artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
                version INTEGER NOT NULL,
                content_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS memories (
                id TEXT PRIMARY KEY,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_conversations_updated ON conversations(updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_messages_conv ON messages(conversation_id);
            CREATE INDEX IF NOT EXISTS idx_artifacts_updated ON artifacts(updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_models_provider ON models(provider_id);
            ",
        )?;
        // Migration v2 (idempotent): M1 columns. Must run AFTER the
        // CREATE TABLE batch so fresh DBs have the tables first.
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN thinking TEXT", []);
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN tool_calls_json TEXT", []);
        let _ = conn.execute("ALTER TABLE models ADD COLUMN is_recommended INTEGER NOT NULL DEFAULT 0", []);
        // Migration v3 (idempotent): M2 inline comments.
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS artifact_comments (
                id TEXT PRIMARY KEY,
                artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
                anchor_text TEXT NOT NULL,
                body TEXT NOT NULL,
                author TEXT NOT NULL DEFAULT 'You',
                resolved INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_artifact_comments_artifact ON artifact_comments(artifact_id);
            ",
        )?;
        // Migration v4 (idempotent): M5/M6 editable memory, MCP hub, scheduled tasks.
        // `memories.category` is added with a default so pre-v4 rows keep working.
        let _ = conn.execute("ALTER TABLE memories ADD COLUMN category TEXT NOT NULL DEFAULT 'general'", []);
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS mcp_servers (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                command TEXT NOT NULL,
                args_json TEXT NOT NULL DEFAULT '[]',
                env_json TEXT NOT NULL DEFAULT '{}',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS scheduled_tasks (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                prompt TEXT NOT NULL,
                schedule_label TEXT NOT NULL,
                cron_expr TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                last_run_at TEXT,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_memories_updated ON memories(updated_at DESC);
            ",
        )?;
        // Migration v5 (idempotent): file attachments, project knowledge base
        // + FTS5 hybrid RAG, and usage events. `knowledge_chunks_fts` keeps
        // `chunk_id` / `project_id` / `filename` as UNINDEXED so retrieval can
        // join back to `knowledge_chunks` / `knowledge_files` while only
        // `content` is indexed.
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS attachments (
                id TEXT PRIMARY KEY,
                conversation_id TEXT,
                project_id TEXT,
                filename TEXT NOT NULL,
                mime_type TEXT NOT NULL,
                file_path TEXT,
                extracted_text TEXT NOT NULL DEFAULT '',
                image_base64 TEXT,
                byte_size INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                message_id TEXT
            );
            CREATE TABLE IF NOT EXISTS knowledge_files (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                filename TEXT NOT NULL,
                file_path TEXT,
                extracted_text TEXT NOT NULL DEFAULT '',
                chunk_count INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS knowledge_chunks (
                id TEXT PRIMARY KEY,
                file_id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                chunk_index INTEGER NOT NULL,
                content TEXT NOT NULL
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_chunks_fts USING fts5(content, chunk_id UNINDEXED, project_id UNINDEXED, filename UNINDEXED);
            CREATE TABLE IF NOT EXISTS usage_events (
                id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                model_id TEXT NOT NULL,
                tokens_in INTEGER NOT NULL,
                tokens_out INTEGER NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_attachments_conversation ON attachments(conversation_id);
            CREATE INDEX IF NOT EXISTS idx_knowledge_files_project ON knowledge_files(project_id);
            CREATE INDEX IF NOT EXISTS idx_knowledge_chunks_file ON knowledge_chunks(file_id);
            CREATE INDEX IF NOT EXISTS idx_knowledge_chunks_project ON knowledge_chunks(project_id);
            CREATE INDEX IF NOT EXISTS idx_usage_conversation ON usage_events(conversation_id);
            -- Hot-path indexes: message history load (WHERE conversation_id ORDER BY created_at),
            -- FK cascades / SET NULL on conversation + project delete, sidebar ordering,
            -- and artifact version history.
            CREATE INDEX IF NOT EXISTS idx_messages_conv_created ON messages(conversation_id, created_at);
            CREATE INDEX IF NOT EXISTS idx_artifacts_conversation ON artifacts(conversation_id);
            CREATE INDEX IF NOT EXISTS idx_artifacts_project ON artifacts(project_id);
            CREATE INDEX IF NOT EXISTS idx_conversations_project ON conversations(project_id);
            CREATE INDEX IF NOT EXISTS idx_conversations_pinned_updated ON conversations(pinned DESC, updated_at DESC);
            CREATE INDEX IF NOT EXISTS idx_artifact_versions_artifact ON artifact_versions(artifact_id, version DESC);
            ",
        )?;
        // Migration v7 (idempotent): attachments belong to the user turn that
        // consumed them, so images from an earlier turn are never re-sent.
        // Added after the table/index batch above so `CREATE TABLE` on a fresh
        // database and `ALTER TABLE` on an old one both end up with the column.
        let _ = conn.execute("ALTER TABLE attachments ADD COLUMN message_id TEXT", []);
        let _ = conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_attachments_message ON attachments(message_id)",
            [],
        );
        // Migration v6 (idempotent): mount mode, chunk embeddings, skills.
        // Column additions are checked via PRAGMA table_info so re-running
        // on an already-migrated database is a no-op.
        {
            let project_cols: Vec<String> = {
                let mut stmt = conn.prepare("PRAGMA table_info(projects)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                let mut cols = Vec::new();
                for r in rows {
                    cols.push(r?);
                }
                cols
            };
            if !project_cols.iter().any(|c| c == "mount_mode") {
                conn.execute(
                    "ALTER TABLE projects ADD COLUMN mount_mode TEXT NOT NULL DEFAULT 'read_only'",
                    [],
                )?;
            }
        }
        {
            let kc_cols: Vec<String> = {
                let mut stmt = conn.prepare("PRAGMA table_info(knowledge_chunks)")?;
                let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
                let mut cols = Vec::new();
                for r in rows {
                    cols.push(r?);
                }
                cols
            };
            if !kc_cols.iter().any(|c| c == "embedding") {
                conn.execute(
                    "ALTER TABLE knowledge_chunks ADD COLUMN embedding BLOB",
                    [],
                )?;
            }
        }
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS skills (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                slug TEXT NOT NULL UNIQUE,
                description TEXT NOT NULL DEFAULT '',
                instructions TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_skills_slug ON skills(slug);
            CREATE INDEX IF NOT EXISTS idx_skills_enabled ON skills(enabled);
            ",
        )?;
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
        let conn = self.lock_conn();
        let mut existing: HashMap<String, bool> = HashMap::new();
        let mut stmt = conn.prepare("SELECT model_id, enabled FROM models WHERE provider_id = ?1")?;
        let rows = stmt.query_map(params![provider_id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0)))?;
        for r in rows { let (mid, en) = r?; existing.insert(mid, en); }
        drop(stmt);
        // Deduplicate incoming models by model_id (case-insensitive) so a
        // provider that returns duplicate ids can never create duplicate rows.
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let models: Vec<&crate::providers::DiscoveredModel> = models
            .iter()
            .filter(|m| seen_ids.insert(m.model_id.to_ascii_lowercase()))
            .collect();
        let first_sync = existing.is_empty();
        conn.execute("DELETE FROM models WHERE provider_id = ?1", params![provider_id])?;
        for m in &models {
            let id = new_id();
            let capabilities = serde_json::to_string(&m.capabilities).unwrap_or_else(|_| "[]".to_string());
            let enabled = if let Some(prev) = existing.get(&m.model_id) { *prev } else if first_sync { if models.len() <= 10 { true } else { m.is_recommended } } else { m.is_recommended };
            conn.execute("INSERT INTO models (id, provider_id, model_id, display_name, context_window, capabilities, enabled, is_recommended) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)", params![id, provider_id, m.model_id, m.display_name, m.context_window, capabilities, enabled as i64, m.is_recommended as i64])?;
        }
        drop(conn);
        self.list_models_for_provider(Some(provider_id))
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

    pub fn update_artifact(&self, id: &str, title: Option<String>, content_json: Option<String>, save_version: bool) -> Result<Artifact, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        let current = self.read_artifact(&conn, id)?;
        let new_title = title.filter(|t| !t.trim().is_empty()).unwrap_or(current.title.clone());
        let new_content = content_json.filter(|c| !c.trim().is_empty()).unwrap_or(current.content_json.clone());
        conn.execute("UPDATE artifacts SET title = ?1, content_json = ?2, updated_at = ?3 WHERE id = ?4", params![new_title, new_content, now, id])?;
        if save_version {
            let version = self.next_version_number(&conn, id)?;
            conn.execute("INSERT INTO artifact_versions (id, artifact_id, version, content_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![new_id(), id, version, new_content, now])?;
        }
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

    pub fn restore_artifact_version(&self, artifact_id: &str, version_id: &str) -> Result<Artifact, StorageError> {
        let now = now_iso();
        let conn = self.lock_conn();
        let current = self.read_artifact(&conn, artifact_id)?;
        let mut stmt = conn.prepare("SELECT content_json FROM artifact_versions WHERE id = ?1 AND artifact_id = ?2")?;
        let content: String = stmt.query_row(params![version_id, artifact_id], |row| row.get(0)).map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StorageError::Message(format!("artifact version not found: {version_id}")),
            other => StorageError::Db(other),
        })?;
        conn.execute("UPDATE artifacts SET content_json = ?1, updated_at = ?2 WHERE id = ?3", params![content, now, artifact_id])?;
        let version = self.next_version_number(&conn, artifact_id)?;
        conn.execute("INSERT INTO artifact_versions (id, artifact_id, version, content_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![new_id(), artifact_id, version, content, now])?;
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
                candidates.sort_by(|a, b| b.similarity.partial_cmp(&a.similarity).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.hit.chunk_id.cmp(&b.hit.chunk_id)));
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
mod tests {
    use super::*;
    use crate::providers::DiscoveredModel;

    #[test]
    fn migration_v2_provider_model_crud_and_bulk() {
        let db = Database::open_in_memory().expect("in-memory db");
        // Provider CRUD.
        let provider = db.upsert_provider(UpsertProviderInput {
            id: None,
            name: "Test Provider".to_string(),
            kind: "custom_openai".to_string(),
            base_url: None,
            enabled: Some(true),
        }).expect("upsert provider");
        assert_eq!(db.list_providers().unwrap().len(), 1);
        // Model sync with recommended heuristic (first sync, >10 models → only recommended enabled).
        let mut discovered = Vec::new();
        for i in 0..12 {
            let mid = if i == 0 { "openai/gpt-5".to_string() } else { format!("acme/model-{i}") };
            discovered.push(DiscoveredModel {
                model_id: mid.clone(),
                display_name: mid,
                context_window: None,
                capabilities: vec![],
                is_recommended: i == 0,
            });
        }
        let synced = db.replace_provider_models(&provider.id, &discovered).unwrap();
        assert_eq!(synced.len(), 12);
        assert_eq!(synced.iter().filter(|m| m.enabled).count(), 1);
        // Bulk: none → all → recommended.
        let none = db.bulk_set_models_enabled(&provider.id, "none").unwrap();
        assert!(none.iter().all(|m| !m.enabled));
        let all = db.bulk_set_models_enabled(&provider.id, "all").unwrap();
        assert!(all.iter().all(|m| m.enabled));
        let rec = db.bulk_set_models_enabled(&provider.id, "recommended").unwrap();
        assert_eq!(rec.iter().filter(|m| m.enabled).count(), 1);
        // Toggle + manual model.
        let one = db.set_model_enabled(&rec[0].id, false).unwrap();
        assert!(!one.enabled);
        let manual = db.add_manual_model(&provider.id, "acme/manual", "Manual Model").unwrap();
        assert!(manual.enabled);
        // Delete provider cascades models.
        db.delete_provider(&provider.id).unwrap();
        assert!(db.list_providers().unwrap().is_empty());
        assert!(db.list_models().unwrap().is_empty());
    }

    #[test]
    fn conversation_project_id_distinguishes_missing_null_and_project() {
        let db = Database::open_in_memory().expect("in-memory db");

        // Missing conversation: distinct from a row with a NULL project_id.
        assert_eq!(
            db.conversation_project_id("no-such-conversation").unwrap(),
            ConversationProjectId::ConversationMissing
        );

        // Unprojected conversation.
        let loose = db
            .create_conversation(CreateConversationInput {
                title: Some("Loose chat".to_string()),
                project_id: None,
                model_id: None,
            })
            .unwrap();
        assert_eq!(
            db.conversation_project_id(&loose.id).unwrap(),
            ConversationProjectId::NoProject
        );

        // Projected conversation resolves to exactly that project.
        let project = db
            .create_project(CreateProjectInput {
                name: "Sleep Research".to_string(),
                path: None,
                color: None,
            })
            .unwrap();
        let attached = db
            .create_conversation(CreateConversationInput {
                title: Some("Attached chat".to_string()),
                project_id: Some(project.id.clone()),
                model_id: None,
            })
            .unwrap();
        assert_eq!(
            db.conversation_project_id(&attached.id).unwrap(),
            ConversationProjectId::Project(project.id.clone())
        );

        // Detaching (project delete -> ON DELETE SET NULL) reads back as NULL,
        // not as a missing conversation.
        db.delete_project(&project.id).unwrap();
        assert_eq!(
            db.conversation_project_id(&attached.id).unwrap(),
            ConversationProjectId::NoProject
        );

        // Deleting the conversation flips it to missing again.
        db.delete_conversation(&loose.id).unwrap();
        assert_eq!(
            db.conversation_project_id(&loose.id).unwrap(),
            ConversationProjectId::ConversationMissing
        );
    }

    #[test]
    fn fts5_search_returns_expected_hits() {
        let db = Database::open_in_memory().expect("in-memory db");
        let conv = db.create_conversation(CreateConversationInput { title: Some("Sleep chat".to_string()), project_id: None, model_id: None }).unwrap();
        db.test_insert_message(&conv.id, "sleep research findings about memory").unwrap();
        db.test_insert_message(&conv.id, "unrelated content about lunch").unwrap();
        let hits = db.search_messages("sleep").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].conversation_id, conv.id);
        assert!(!hits[0].snippet.is_empty());
        assert!(db.search_messages("   ").unwrap().is_empty());
    }

    #[test]
    fn search_messages_treats_punctuation_and_operators_literally() {
        let db = Database::open_in_memory().expect("in-memory db");
        let conv = db.create_conversation(CreateConversationInput { title: Some("Literal chat".to_string()), project_id: None, model_id: None }).unwrap();
        db.test_insert_message(&conv.id, "sleep research findings about memory").unwrap();
        db.test_insert_message(&conv.id, "well-known OR gate, don't panic about C++").unwrap();
        db.test_insert_message(&conv.id, "sleep only here").unwrap();
        // Multi-term queries keep AND semantics: every token must appear.
        let and_hits = db.search_messages("sleep memory").unwrap();
        assert_eq!(and_hits.len(), 1, "only the message with both tokens may match");
        assert!(and_hits[0].snippet.contains("memory") || and_hits[0].snippet.contains("sleep"));
        // Operator words are literal tokens, not FTS5 syntax.
        let or_hits = db.search_messages("OR").unwrap();
        assert_eq!(or_hits.len(), 1, "only the message containing the word OR may match");
        assert!(db.search_messages("sleep OR memory").unwrap().is_empty(), "literal AND of sleep + OR + memory matches no message");
        // Ordinary punctuation stays inside quoted phrases and cannot error.
        assert_eq!(db.search_messages("well-known").unwrap().len(), 1);
        assert_eq!(db.search_messages("don't").unwrap().len(), 1);
        assert_eq!(db.search_messages("C++").unwrap().len(), 1);
        assert_eq!(db.search_messages("sleep!").unwrap().len(), 2);
        assert_eq!(db.search_messages("(sleep)").unwrap().len(), 2);
        // Adversarial / punctuation-only queries must return Ok, never Err.
        for query in ["\"unbalanced", "a*(b)", "!!!", "*", "?", "---", "sleep *", "(sleep", "NEAR(sleep study)"] {
            assert!(db.search_messages(query).is_ok(), "query should not error: {query:?}");
        }
        assert!(db.search_messages("!!!").unwrap().is_empty());
        assert!(db.search_messages("\"").unwrap().is_empty());
    }

    #[test]
    fn artifact_crud_versions_and_comments() {
        let db = Database::open_in_memory().expect("in-memory db");
        let conv = db.create_conversation(CreateConversationInput { title: Some("Doc chat".to_string()), project_id: None, model_id: None }).unwrap();
        // Create + get.
        let artifact = db.create_artifact(Some(conv.id.clone()), None, "doc", "My Report", r#"{"html":"<p>v1</p>"}"#).unwrap();
        assert_eq!(db.get_artifact(&artifact.id).unwrap().unwrap().title, "My Report");
        assert_eq!(db.list_artifact_versions(&artifact.id).unwrap().len(), 1);
        // Update without version bump, then with version bump.
        let updated = db.update_artifact(&artifact.id, Some("Renamed".to_string()), Some(r#"{"html":"<p>v2</p>"}"#.to_string()), false).unwrap();
        assert_eq!(updated.title, "Renamed");
        assert_eq!(db.list_artifact_versions(&artifact.id).unwrap().len(), 1);
        db.update_artifact(&artifact.id, None, Some(r#"{"html":"<p>v3</p>"}"#.to_string()), true).unwrap();
        let versions = db.list_artifact_versions(&artifact.id).unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].version, 2);
        // Restore first version (newest-first list: versions[1] is v1).
        let v1_id = versions[1].id.clone();
        let restored = db.restore_artifact_version(&artifact.id, &v1_id).unwrap();
        assert!(restored.content_json.contains("v1"));
        assert_eq!(db.list_artifact_versions(&artifact.id).unwrap().len(), 3);
        // Duplicate.
        let dup = db.duplicate_artifact(&artifact.id).unwrap();
        assert!(dup.title.contains("(Copy)"));
        assert_ne!(dup.id, artifact.id);
        // Comments CRUD.
        assert!(db.list_artifact_comments(&artifact.id).unwrap().is_empty());
        let comment = db.add_artifact_comment(&artifact.id, "anchor text", "please clarify", "You").unwrap();
        assert!(!comment.resolved);
        assert_eq!(db.list_artifact_comments(&artifact.id).unwrap().len(), 1);
        let resolved = db.resolve_artifact_comment(&comment.id, true).unwrap();
        assert!(resolved.resolved);
        db.delete_artifact_comment(&comment.id).unwrap();
        assert!(db.list_artifact_comments(&artifact.id).unwrap().is_empty());
        // Delete cascades versions + comments.
        let c2 = db.add_artifact_comment(&artifact.id, "a", "b", "You").unwrap();
        assert!(!c2.id.is_empty());
        db.delete_artifact(&artifact.id).unwrap();
        assert!(db.get_artifact(&artifact.id).unwrap().is_none());
        assert!(db.list_artifact_versions(&artifact.id).unwrap().is_empty());
        assert!(db.list_artifact_comments(&artifact.id).unwrap().is_empty());
    }

    #[test]
    fn memories_crud() {
        let db = Database::open_in_memory().expect("in-memory db");
        assert!(db.list_memories().unwrap().is_empty());
        let m1 = db.add_memory("Prefers concise APA-style summaries with bulleted takeaways", "preferences").unwrap();
        assert_eq!(m1.content, "Prefers concise APA-style summaries with bulleted takeaways");
        assert_eq!(m1.category, "preferences");
        let m2 = db.add_memory("  Works on Windows desktop with Rust and TypeScript  ", "").unwrap();
        assert_eq!(m2.category, "general");
        assert_eq!(db.list_memories().unwrap().len(), 2);
        let updated = db.update_memory(&m1.id, "Prefers detailed summaries", "preferences").unwrap();
        assert_eq!(updated.content, "Prefers detailed summaries");
        assert!(db.update_memory("missing-id", "x", "general").is_err());
        assert!(db.add_memory("   ", "general").is_err());
        db.delete_memory(&m2.id).unwrap();
        assert_eq!(db.list_memories().unwrap().len(), 1);
    }

    #[test]
    fn mcp_servers_crud() {
        let db = Database::open_in_memory().expect("in-memory db");
        assert!(db.list_mcp_servers().unwrap().is_empty());
        let fs = db.upsert_mcp_server(UpsertMcpServerInput { id: None, name: "Filesystem".to_string(), description: Some("Access local files".to_string()), command: "npx".to_string(), args_json: Some("[\"-y\"]".to_string()), env_json: None, enabled: Some(true) }).unwrap();
        assert_eq!(fs.name, "Filesystem");
        assert!(fs.enabled);
        let ws = db.upsert_mcp_server(UpsertMcpServerInput { id: None, name: "Web Search".to_string(), description: None, command: "node".to_string(), args_json: None, env_json: None, enabled: None }).unwrap();
        assert_eq!(db.list_mcp_servers().unwrap().len(), 2);
        // Toggle off.
        let toggled = db.set_mcp_server_enabled(&fs.id, false).unwrap();
        assert!(!toggled.enabled);
        assert!(db.set_mcp_server_enabled("missing-id", true).is_err());
        // Update via upsert with id.
        let updated = db.upsert_mcp_server(UpsertMcpServerInput { id: Some(fs.id.clone()), name: "Filesystem Updated".to_string(), description: Some("New desc".to_string()), command: "uvx".to_string(), args_json: Some("[]".to_string()), env_json: Some("{}".to_string()), enabled: Some(true) }).unwrap();
        assert_eq!(updated.id, fs.id);
        assert_eq!(updated.name, "Filesystem Updated");
        assert_eq!(updated.command, "uvx");
        assert_eq!(db.list_mcp_servers().unwrap().len(), 2);
        db.delete_mcp_server(&ws.id).unwrap();
        assert_eq!(db.list_mcp_servers().unwrap().len(), 1);
        assert!(db.upsert_mcp_server(UpsertMcpServerInput { id: None, name: "  ".to_string(), description: None, command: "npx".to_string(), args_json: None, env_json: None, enabled: None }).is_err());
    }

    #[test]
    fn scheduled_tasks_crud() {
        let db = Database::open_in_memory().expect("in-memory db");
        assert!(db.list_scheduled_tasks().unwrap().is_empty());
        let task = db.create_scheduled_task(CreateScheduledTaskInput { name: "Morning AI Research Briefing".to_string(), prompt: "Research top AI news.".to_string(), schedule_label: "Every weekday at 8:00 AM".to_string(), cron_expr: "0 8 * * 1-5".to_string() }).unwrap();
        assert_eq!(task.name, "Morning AI Research Briefing");
        assert!(task.enabled);
        assert!(task.last_run_at.is_none());
        assert_eq!(db.list_scheduled_tasks().unwrap().len(), 1);
        assert!(db.get_scheduled_task(&task.id).unwrap().is_some());
        let disabled = db.set_scheduled_task_enabled(&task.id, false).unwrap();
        assert!(!disabled.enabled);
        let marked = db.mark_scheduled_task_run(&task.id).unwrap();
        assert!(marked.last_run_at.is_some());
        assert!(db.mark_scheduled_task_run("missing-id").is_err());
        db.delete_scheduled_task(&task.id).unwrap();
        assert!(db.list_scheduled_tasks().unwrap().is_empty());
        assert!(db.create_scheduled_task(CreateScheduledTaskInput { name: "  ".to_string(), prompt: "x".to_string(), schedule_label: "y".to_string(), cron_expr: "z".to_string() }).is_err());
    }

    #[test]
    fn truncate_messages_from_deletes_target_and_later() {
        let db = Database::open_in_memory().expect("in-memory db");
        let conv = db.create_conversation(CreateConversationInput { title: Some("Truncate chat".to_string()), project_id: None, model_id: None }).unwrap();
        let m1 = db.insert_message(&conv.id, "user", "alpha keepme").unwrap();
        let m2 = db.insert_message(&conv.id, "assistant", "beta keepme").unwrap();
        let m3 = db.insert_message(&conv.id, "user", "gamma deletetoken").unwrap();
        let m4 = db.insert_message(&conv.id, "assistant", "delta deletetoken").unwrap();
        let other = db.create_conversation(CreateConversationInput { title: Some("Other chat".to_string()), project_id: None, model_id: None }).unwrap();
        let other_msg = db.insert_message(&other.id, "user", "other keepme").unwrap();
        // Truncate from the third message: deletes m3 + m4 only.
        let deleted = db.truncate_messages_from(&conv.id, &m3.id).unwrap();
        assert_eq!(deleted, 2);
        let remaining = db.list_messages(&conv.id).unwrap();
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].id, m1.id);
        assert_eq!(remaining[1].id, m2.id);
        // FTS stays in sync with deletions (trigger-driven).
        assert!(db.search_messages("deletetoken").unwrap().is_empty());
        assert_eq!(db.search_messages("keepme").unwrap().len(), 3);
        // Other conversations are untouched.
        assert_eq!(db.list_messages(&other.id).unwrap().len(), 1);
        // Truncating at the first message clears the conversation.
        let deleted_all = db.truncate_messages_from(&conv.id, &m1.id).unwrap();
        assert_eq!(deleted_all, 2);
        assert!(db.list_messages(&conv.id).unwrap().is_empty());
        // Unknown message / message from another conversation errors.
        assert!(db.truncate_messages_from(&conv.id, "missing-id").is_err());
        assert!(db.truncate_messages_from(&conv.id, &other_msg.id).is_err());
        let _ = m4;
    }

    #[test]
    fn fork_conversation_from_copies_up_to_message() {
        let db = Database::open_in_memory().expect("in-memory db");
        let project = db.create_project(CreateProjectInput { name: "Fork Project".to_string(), path: None, color: None }).unwrap();
        let conv = db.create_conversation(CreateConversationInput { title: Some("Original chat".to_string()), project_id: Some(project.id.clone()), model_id: Some("model-x".to_string()) }).unwrap();
        let m1 = db.insert_message(&conv.id, "user", "first message").unwrap();
        let m2 = db.insert_message(&conv.id, "assistant", "second message").unwrap();
        db.update_message_content(&m2.id, "second message", Some("thinking draft"), Some(r#"[{"name":"search"}]"#)).unwrap();
        let m3 = db.insert_message(&conv.id, "user", "third message").unwrap();
        // Fork up to m2: only the first two messages are copied.
        let fork = db.fork_conversation_from(&conv.id, &m2.id).unwrap();
        assert_ne!(fork.id, conv.id);
        assert_eq!(fork.title, "Fork: Original chat");
        assert_eq!(fork.project_id, Some(project.id.clone()));
        assert_eq!(fork.model_id, Some("model-x".to_string()));
        assert!(!fork.pinned);
        let copied = db.list_messages(&fork.id).unwrap();
        assert_eq!(copied.len(), 2);
        assert_eq!(copied[0].content, "first message");
        assert_eq!(copied[1].content, "second message");
        assert_eq!(copied[0].created_at, m1.created_at);
        assert_eq!(copied[1].created_at, m2.created_at);
        assert_eq!(copied[1].thinking.as_deref(), Some("thinking draft"));
        assert_eq!(copied[1].tool_calls_json.as_deref(), Some(r#"[{"name":"search"}]"#));
        assert!(copied.iter().all(|m| m.id != m1.id && m.id != m2.id && m.id != m3.id));
        assert!(copied.iter().all(|m| m.conversation_id == fork.id));
        // Source conversation is unchanged.
        assert_eq!(db.list_messages(&conv.id).unwrap().len(), 3);
        // Forking a fork must not double the prefix.
        let fork_of_fork = db.fork_conversation_from(&fork.id, &copied[1].id).unwrap();
        assert_eq!(fork_of_fork.title, "Fork: Original chat");
        // Forking up to the last message copies everything.
        let full = db.fork_conversation_from(&conv.id, &m3.id).unwrap();
        assert_eq!(db.list_messages(&full.id).unwrap().len(), 3);
        // Unknown conversation / message errors.
        assert!(db.fork_conversation_from("missing-conv", &m1.id).is_err());
        assert!(db.fork_conversation_from(&conv.id, "missing-id").is_err());
        assert!(db.fork_conversation_from(&fork.id, &m3.id).is_err());
    }

    #[test]
    fn seed_qa_includes_mock_studio_with_3_enabled_models() {
        let db = Database::open_in_memory().expect("in-memory db");
        db.seed_qa().unwrap();
        let providers = db.list_providers().unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].kind, "mock_studio");
        let models = db.list_models().unwrap();
        assert_eq!(models.len(), 3);
        assert!(models.iter().all(|m| m.enabled));
        let memories = db.list_memories().unwrap();
        assert_eq!(memories.len(), 2);
        assert!(memories.iter().any(|m| m.content == "Prefers concise APA-style summaries with bulleted takeaways"));
        assert!(memories.iter().any(|m| m.content == "Works on Windows desktop with Rust and TypeScript"));
        let mcp = db.list_mcp_servers().unwrap();
        assert_eq!(mcp.len(), 2);
        assert!(mcp.iter().any(|s| s.name == "Filesystem" && s.enabled));
        assert!(mcp.iter().any(|s| s.name == "Web Search" && s.enabled));
        let tasks = db.list_scheduled_tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].name, "Morning AI Research Briefing");
        assert_eq!(tasks[0].schedule_label, "Every weekday at 8:00 AM");
        assert_eq!(tasks[0].cron_expr, "0 8 * * 1-5");
        db.seed_empty().unwrap();
        assert!(db.list_providers().unwrap().is_empty());
        assert!(db.list_memories().unwrap().is_empty());
        assert!(db.list_mcp_servers().unwrap().is_empty());
        assert!(db.list_scheduled_tasks().unwrap().is_empty());
    }

    #[test]
    fn migration_v6_adds_mount_mode_embedding_and_skills() {
        let db = Database::open_in_memory().expect("in-memory db");
        // Column checks via PRAGMA table_info.
        let project_cols: Vec<String> = {
            let conn = db.lock_conn();
            let mut stmt = conn.prepare("PRAGMA table_info(projects)").expect("projects pragma");
            let rows = stmt.query_map([], |row| row.get::<_, String>(1)).expect("projects pragma query");
            let mut cols = Vec::new();
            for r in rows {
                cols.push(r.expect("projects pragma row"));
            }
            cols
        };
        assert!(project_cols.iter().any(|c| c == "mount_mode"), "projects.mount_mode missing");
        let kc_cols: Vec<String> = {
            let conn = db.lock_conn();
            let mut stmt = conn.prepare("PRAGMA table_info(knowledge_chunks)").expect("knowledge_chunks pragma");
            let rows = stmt.query_map([], |row| row.get::<_, String>(1)).expect("knowledge_chunks pragma query");
            let mut cols = Vec::new();
            for r in rows {
                cols.push(r.expect("knowledge_chunks pragma row"));
            }
            cols
        };
        assert!(kc_cols.iter().any(|c| c == "embedding"), "knowledge_chunks.embedding missing");
        let skill_cols: Vec<String> = {
            let conn = db.lock_conn();
            let mut stmt = conn.prepare("PRAGMA table_info(skills)").expect("skills pragma");
            let rows = stmt.query_map([], |row| row.get::<_, String>(1)).expect("skills pragma query");
            let mut cols = Vec::new();
            for r in rows {
                cols.push(r.expect("skills pragma row"));
            }
            cols
        };
        for expected in ["id", "name", "slug", "description", "instructions", "enabled", "created_at", "updated_at"] {
            assert!(skill_cols.iter().any(|c| c == expected), "skills.{expected} missing");
        }
        // New projects default to read_only and the mode round-trips.
        let project = db.create_project(CreateProjectInput { name: "V6 Project".to_string(), path: None, color: None }).unwrap();
        assert_eq!(project.mount_mode, "read_only");
        let listed = db.list_projects().unwrap();
        assert_eq!(listed.iter().find(|p| p.id == project.id).unwrap().mount_mode, "read_only");
        let updated = db.set_project_mount_mode(&project.id, "read_write").unwrap();
        assert_eq!(updated.mount_mode, "read_write");
        assert!(db.set_project_mount_mode(&project.id, "bogus").is_err());
        assert!(db.set_project_mount_mode("missing-id", "read_only").is_err());
        // Idempotent: re-running migrations is a no-op for schema state.
        db.migrate().expect("migrate idempotent");
        assert_eq!(db.list_projects().unwrap().len(), 1);
        // Skills table is usable after migration.
        assert!(db.list_skills().unwrap().is_empty());
    }

    #[test]
    fn skills_crud_create_list_update_delete() {
        let db = Database::open_in_memory().expect("in-memory db");
        assert!(db.list_skills().unwrap().is_empty());
        let skill = db.create_skill("Researcher", "researcher", "Does research", "Follow the protocol").unwrap();
        assert_eq!(skill.name, "Researcher");
        assert_eq!(skill.slug, "researcher");
        assert_eq!(skill.description, "Does research");
        assert_eq!(skill.instructions, "Follow the protocol");
        assert!(skill.enabled);
        let coder = db.create_skill("Coder", "coder", "Codes", "Write code").unwrap();
        assert_eq!(db.list_skills().unwrap().len(), 2);
        // Partial update: rename + describe + disable, keep slug/instructions.
        let updated = db.update_skill(&skill.id, Some("Researcher Pro".to_string()), None, Some("Updated desc".to_string()), None, Some(false)).unwrap();
        assert_eq!(updated.id, skill.id);
        assert_eq!(updated.name, "Researcher Pro");
        assert_eq!(updated.slug, "researcher");
        assert_eq!(updated.description, "Updated desc");
        assert_eq!(updated.instructions, "Follow the protocol");
        assert!(!updated.enabled);
        // Validation and uniqueness.
        assert!(db.create_skill("", "empty", "", "x").is_err());
        assert!(db.create_skill("Dup", "coder", "", "x").is_err(), "duplicate slug must fail");
        assert!(db.update_skill("missing-id", Some("x".to_string()), None, None, None, None).is_err());
        assert!(db.update_skill(&coder.id, Some("   ".to_string()), None, None, None, None).is_err());
        // Delete.
        db.delete_skill(&skill.id).unwrap();
        assert_eq!(db.list_skills().unwrap().len(), 1);
        db.delete_skill(&coder.id).unwrap();
        assert!(db.list_skills().unwrap().is_empty());
    }

    #[test]
    fn knowledge_remount_dedup_by_source_path() {
        let db = Database::open_in_memory().expect("in-memory db");
        let proj = db.create_project(CreateProjectInput { name: "Remount".to_string(), path: None, color: None }).unwrap();
        let chunks_v1 = vec!["hello world oldcontent".to_string()];
        let f1 = db.add_knowledge_file_with_chunks(&proj.id, "a.txt", Some("/tmp/a.txt".to_string()), "hello world oldcontent", &chunks_v1).unwrap();
        assert_eq!(db.list_knowledge_files(&proj.id).unwrap().len(), 1);
        // Re-ingest the same (project_id, source_path) -> replaces, no duplicate.
        let chunks_v2 = vec!["hello updated newcontent".to_string()];
        let f2 = db.add_knowledge_file_with_chunks(&proj.id, "a.txt", Some("/tmp/a.txt".to_string()), "hello updated newcontent", &chunks_v2).unwrap();
        assert_ne!(f1.id, f2.id);
        let files = db.list_knowledge_files(&proj.id).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].id, f2.id);
        assert!(db.search_project_knowledge(&proj.id, "newcontent", 10).unwrap().iter().any(|h| h.content.contains("newcontent")));
        assert!(db.search_project_knowledge(&proj.id, "oldcontent", 10).unwrap().is_empty(), "old chunk and FTS row must be removed");
        // A different source_path does not dedup.
        let chunks_b = vec!["other file content".to_string()];
        db.add_knowledge_file_with_chunks(&proj.id, "b.txt", Some("/tmp/b.txt".to_string()), "other file content", &chunks_b).unwrap();
        assert_eq!(db.list_knowledge_files(&proj.id).unwrap().len(), 2);
        // Missing/empty source_path never dedups.
        let c = vec!["ccontent".to_string()];
        db.add_knowledge_file_with_chunks(&proj.id, "c.txt", None, "ccontent", &c).unwrap();
        db.add_knowledge_file_with_chunks(&proj.id, "c.txt", None, "ccontent2", &vec!["ccontent2".to_string()]).unwrap();
        assert_eq!(db.list_knowledge_files(&proj.id).unwrap().len(), 4);
    }

    #[test]
    fn search_project_knowledge_hybrid_combines_fts_and_vectors() {
        let db = Database::open_in_memory().expect("in-memory db");
        let proj = db.create_project(CreateProjectInput { name: "Hybrid".to_string(), path: None, color: None }).unwrap();
        db.add_knowledge_file_with_chunks(&proj.id, "sleep.txt", None, "sleep consolidation improves recall", &vec!["sleep consolidation improves recall".to_string()]).unwrap();
        db.add_knowledge_file_with_chunks(&proj.id, "cook.txt", None, "zxqv unrelated tokenzz cooking", &vec!["zxqv unrelated tokenzz cooking".to_string()]).unwrap();
        let h_sleep = db.search_project_knowledge(&proj.id, "sleep", 10).unwrap();
        assert!(!h_sleep.is_empty());
        let chunk_sleep = h_sleep[0].chunk_id.clone();
        let h_cook = db.search_project_knowledge(&proj.id, "zxqv", 10).unwrap();
        assert!(!h_cook.is_empty());
        let chunk_cook = h_cook[0].chunk_id.clone();
        let encode = |v: &[f32]| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
        db.save_chunk_embedding(&chunk_sleep, &encode(&[1.0, 0.0])).unwrap();
        db.save_chunk_embedding(&chunk_cook, &encode(&[0.0, 1.0])).unwrap();
        // Text + vector fusion finds the FTS hit.
        let hits = db.search_project_knowledge_hybrid(&proj.id, "sleep", &[1.0, 0.0], 10).unwrap();
        assert!(hits.iter().any(|h| h.chunk_id == chunk_sleep));
        // Vector-only discovery: text matches nothing, cosine finds cook chunk.
        let vec_only = db.search_project_knowledge_hybrid(&proj.id, "nomatchxyzqqq", &[0.0, 1.0], 10).unwrap();
        assert!(vec_only.iter().any(|h| h.chunk_id == chunk_cook));
        assert_eq!(vec_only[0].chunk_id, chunk_cook);
        // Limit respected.
        let limited = db.search_project_knowledge_hybrid(&proj.id, "sleep", &[1.0, 0.0], 1).unwrap();
        assert_eq!(limited.len(), 1);
        // Empty query_vec falls back to text-only.
        let text_only = db.search_project_knowledge_hybrid(&proj.id, "sleep", &[], 10).unwrap();
        assert!(text_only.iter().any(|h| h.chunk_id == chunk_sleep));
        // Empty everything returns empty.
        assert!(db.search_project_knowledge_hybrid(&proj.id, "", &[], 10).unwrap().is_empty());
        assert!(db.search_project_knowledge_hybrid(&proj.id, "sleep", &[1.0, 0.0], 0).unwrap().is_empty());
    }

    #[test]
    fn usage_summary_conversation_and_global() {
        let db = Database::open_in_memory().expect("in-memory db");
        let conv = db.create_conversation(CreateConversationInput { title: Some("Usage".to_string()), project_id: None, model_id: None }).unwrap();
        let conv2 = db.create_conversation(CreateConversationInput { title: Some("Usage2".to_string()), project_id: None, model_id: None }).unwrap();
        db.record_usage(&conv.id, "m1", 100, 50).unwrap();
        db.record_usage(&conv.id, "m1", 200, 100).unwrap();
        db.record_usage(&conv2.id, "m1", 10, 5).unwrap();
        let sum = db.get_conversation_usage_summary(&conv.id).unwrap();
        assert_eq!(sum.total_input_tokens, 300);
        assert_eq!(sum.total_output_tokens, 150);
        assert_eq!(sum.total_calls, 2);
        assert_eq!(sum.estimated_cost_usd, 0.0);
        // Legacy getters mirror the new names.
        let old = db.get_conversation_usage(&conv.id).unwrap();
        assert_eq!(old.total_tokens_in, 300);
        assert_eq!(old.total_tokens_out, 150);
        assert_eq!(old.event_count, 2);
        let global = db.get_global_usage_summary().unwrap();
        assert_eq!(global.total_input_tokens, 310);
        assert_eq!(global.total_output_tokens, 155);
        assert_eq!(global.total_calls, 3);
        assert_eq!(global.estimated_cost_usd, 0.0);
        // Empty conversation sums to zero.
        let conv3 = db.create_conversation(CreateConversationInput { title: Some("Empty".to_string()), project_id: None, model_id: None }).unwrap();
        let empty = db.get_conversation_usage_summary(&conv3.id).unwrap();
        assert_eq!(empty.total_input_tokens, 0);
        assert_eq!(empty.total_calls, 0);
    }

    #[test]
    fn delete_conversation_cleans_up_attachments_and_usage() {
        let db = Database::open_in_memory().expect("in-memory db");
        let conv = db.create_conversation(CreateConversationInput { title: Some("Cleanup".to_string()), project_id: None, model_id: None }).unwrap();
        db.add_attachment(Some(conv.id.clone()), None, "a.txt", "text/plain", None, "hello", None, 5).unwrap();
        db.add_attachment(Some(conv.id.clone()), None, "b.txt", "text/plain", None, "world", None, 5).unwrap();
        db.record_usage(&conv.id, "m1", 100, 50).unwrap();
        assert_eq!(db.list_attachments_for_conversation(&conv.id).unwrap().len(), 2);
        assert_eq!(db.get_conversation_usage(&conv.id).unwrap().event_count, 1);
        db.delete_conversation(&conv.id).unwrap();
        assert!(db.list_attachments_for_conversation(&conv.id).unwrap().is_empty(), "attachments must be deleted with the conversation");
        let orphan_usage = db.get_conversation_usage(&conv.id).unwrap();
        assert_eq!(orphan_usage.event_count, 0);
        assert_eq!(orphan_usage.total_tokens_in, 0);
        assert_eq!(db.get_global_usage_summary().unwrap().total_calls, 0, "usage_events must not orphan");
        // Other conversations are untouched by the cleanup.
        let keep = db.create_conversation(CreateConversationInput { title: Some("Keep".to_string()), project_id: None, model_id: None }).unwrap();
        db.record_usage(&keep.id, "m1", 10, 5).unwrap();
        db.delete_conversation(&conv.id).unwrap();
        assert_eq!(db.get_conversation_usage_summary(&keep.id).unwrap().total_calls, 1);
    }

    /// P1: an attachment is consumed by exactly one user turn. The image
    /// uploaded for turn 1 must not be handed back for the text-only turn 2.
    #[test]
    fn attachments_are_claimed_by_one_turn_only() {
        let db = Database::open_in_memory().expect("in-memory db");
        let conv = db.create_conversation(CreateConversationInput { title: Some("Vision".to_string()), project_id: None, model_id: None }).unwrap();
        let uploaded = db
            .add_attachment(Some(conv.id.clone()), None, "shot.png", "image/png", None, "", Some("cG5n".to_string()), 3)
            .unwrap();
        assert_eq!(uploaded.message_id, None, "a fresh upload starts unclaimed");

        // Upload happens before the user message is sent, as in the UI flow.
        let turn_one = db.insert_message(&conv.id, "user", "what is in this image?").unwrap();
        let first = db.claim_unclaimed_attachments(&conv.id, &turn_one.id).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, uploaded.id);
        assert_eq!(first[0].message_id.as_deref(), Some(turn_one.id.as_str()));

        // Turn 2 is text-only: nothing left to attach, and the stored row keeps
        // pointing at turn 1 instead of leaking into later prompts.
        let turn_two = db.insert_message(&conv.id, "user", "and the text only?").unwrap();
        assert!(db.claim_unclaimed_attachments(&conv.id, &turn_two.id).unwrap().is_empty());
        let stored = db.list_attachments_for_conversation(&conv.id).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].message_id.as_deref(), Some(turn_one.id.as_str()));

        // A later upload is claimed by the next turn.
        db.add_attachment(Some(conv.id.clone()), None, "chart.png", "image/png", None, "", Some("cG5n".to_string()), 3).unwrap();
        let third = db.insert_message(&conv.id, "user", "and this chart?").unwrap();
        let claimed = db.claim_unclaimed_attachments(&conv.id, &third.id).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].filename, "chart.png");
    }
}
