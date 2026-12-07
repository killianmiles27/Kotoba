//! SQLite DDL and idempotent schema migrations.
//!
//! New databases get the full schema from `BASE_SCHEMA`; older databases are
//! upgraded in version order. Column additions ignore duplicate-column errors
//! or check `PRAGMA table_info` first, so re-opening is always a no-op.

use rusqlite::Connection;

const BASE_SCHEMA: &str = r#"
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
"#;

const MIGRATION_V3: &str = r#"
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
"#;

const MIGRATION_V4: &str = r#"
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
"#;

const MIGRATION_V5: &str = r#"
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
"#;

const MIGRATION_V6: &str = r#"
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
"#;

const ADD_MESSAGES_THINKING: &str = "ALTER TABLE messages ADD COLUMN thinking TEXT";
const ADD_MESSAGES_TOOL_CALLS: &str = "ALTER TABLE messages ADD COLUMN tool_calls_json TEXT";
const ADD_MODELS_IS_RECOMMENDED: &str =
    "ALTER TABLE models ADD COLUMN is_recommended INTEGER NOT NULL DEFAULT 0";
const ADD_MEMORIES_CATEGORY: &str =
    "ALTER TABLE memories ADD COLUMN category TEXT NOT NULL DEFAULT 'general'";
const ADD_ATTACHMENTS_MESSAGE_ID: &str = "ALTER TABLE attachments ADD COLUMN message_id TEXT";
const ADD_ATTACHMENTS_MESSAGE_ID_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS idx_attachments_message ON attachments(message_id)";
const PROJECTS_TABLE_INFO: &str = "PRAGMA table_info(projects)";
const KNOWLEDGE_CHUNKS_TABLE_INFO: &str = "PRAGMA table_info(knowledge_chunks)";
const ADD_PROJECTS_MOUNT_MODE: &str =
    "ALTER TABLE projects ADD COLUMN mount_mode TEXT NOT NULL DEFAULT 'read_only'";
const ADD_KNOWLEDGE_CHUNKS_EMBEDDING: &str = "ALTER TABLE knowledge_chunks ADD COLUMN embedding BLOB";

pub(super) fn migrate(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(BASE_SCHEMA)?;

    // v2: message thinking / tool calls and model recommendation flag.
    let _ = conn.execute(ADD_MESSAGES_THINKING, []);
    let _ = conn.execute(ADD_MESSAGES_TOOL_CALLS, []);
    let _ = conn.execute(ADD_MODELS_IS_RECOMMENDED, []);

    // v3: inline artifact comments.
    conn.execute_batch(MIGRATION_V3)?;

    // v4: editable memories, MCP hub, scheduled tasks.
    let _ = conn.execute(ADD_MEMORIES_CATEGORY, []);
    conn.execute_batch(MIGRATION_V4)?;

    // v5: attachments, project knowledge + FTS5, usage events.
    conn.execute_batch(MIGRATION_V5)?;

    // v7: attachments belong to the user turn that consumed them.
    let _ = conn.execute(ADD_ATTACHMENTS_MESSAGE_ID, []);
    let _ = conn.execute(ADD_ATTACHMENTS_MESSAGE_ID_INDEX, []);

    // v6: mount mode, chunk embeddings, skills. Checked against PRAGMA so
    // re-running on an already-migrated database is a no-op.
    add_column_if_missing(
        conn,
        PROJECTS_TABLE_INFO,
        "mount_mode",
        ADD_PROJECTS_MOUNT_MODE,
    )?;
    add_column_if_missing(
        conn,
        KNOWLEDGE_CHUNKS_TABLE_INFO,
        "embedding",
        ADD_KNOWLEDGE_CHUNKS_EMBEDDING,
    )?;
    conn.execute_batch(MIGRATION_V6)?;
    Ok(())
}

fn add_column_if_missing(
    conn: &Connection,
    table_info_sql: &str,
    column: &str,
    alter_sql: &str,
) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare(table_info_sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut columns = Vec::new();
    for row in rows {
        columns.push(row?);
    }
    if columns.iter().any(|name| name == column) {
        return Ok(());
    }
    conn.execute(alter_sql, [])?;
    Ok(())
}
