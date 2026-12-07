//! Serializable DTOs and frontend input patches for the storage layer.
//!
//! These types mirror the TypeScript models in `src/lib/types.ts`.

use std::collections::HashMap;
use serde::{Deserialize, Serialize};

fn default_mount_mode() -> String {
    "read_only".to_string()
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
    /// next user turn (see [`super::Database::claim_unclaimed_attachments`]).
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
