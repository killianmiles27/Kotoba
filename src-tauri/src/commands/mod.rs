//! Tauri IPC command handlers.
//!
//! Each handler is a thin translation layer from the frontend to the
//! storage / secrets layers. All errors are flattened to `String` for Tauri.

mod agent_tools;
pub use agent_tools::{GOLDFISH_REVIEW_PROMPT, SYSTEM_PROMPT};

mod attachment_context;

pub mod harness;
pub use harness::*;

use std::collections::HashMap;

use tauri::State;

use crate::kernel::prompts::{
    compose_chat_system_prompt, compose_independent_reviewer_prompt, infer_genre, Locale,
};
use crate::providers::{
    self, AssistantToolCall, LlmProvider, StreamEvent, UnifiedChatRequest, UnifiedMessage,
};
use crate::storage::{
    Artifact, AttachmentRecord, Bootstrap, Conversation, ConversationSnapshot,
    CreateConversationInput,
    CreateProjectInput, CreateScheduledTaskInput, KnowledgeFileRecord, McpServer, MemoryItem,
    Message, Model, Project, Provider, ScheduledTask, SearchHit, Skill, UpdateConversationPatch,
    UpsertMcpServerInput, UpsertProviderInput, UsageSummary,
};
use crate::web::{SearchKeys, SearchOptions};
use crate::AppState;

#[tauri::command]
pub async fn get_app_bootstrap(state: State<'_, AppState>) -> Result<Bootstrap, String> {
    state.db.bootstrap().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_conversations(state: State<'_, AppState>) -> Result<Vec<Conversation>, String> {
    state.db.list_conversations().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_conversation(
    state: State<'_, AppState>,
    input: CreateConversationInput,
) -> Result<Conversation, String> {
    state
        .db
        .create_conversation(input)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_conversation(
    state: State<'_, AppState>,
    id: String,
    patch: UpdateConversationPatch,
) -> Result<Conversation, String> {
    state
        .db
        .update_conversation(&id, patch)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_conversation(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_conversation(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, String> {
    state.db.list_projects().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_project(
    state: State<'_, AppState>,
    input: CreateProjectInput,
) -> Result<Project, String> {
    state.db.create_project(input).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_project(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_project(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_artifacts(state: State<'_, AppState>) -> Result<Vec<Artifact>, String> {
    state.db.list_artifacts().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<HashMap<String, String>, String> {
    state.db.get_settings().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_setting(
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<(), String> {
    // Deployment-profile air-gap settings are exactly the ones that must
    // not be silently writable through the generic settings IPC: route
    // those keys through the validated harness command
    // (`set_deployment_profile`) instead.
    if GUARDED_SETTING_KEYS.contains(&key.as_str()) {
        return Err(format!(
            "setting '{key}' is managed by the deployment-profile harness command and cannot be written directly"
        ));
    }
    state
        .db
        .set_setting(&key, &value)
        .map_err(|e| e.to_string())
}

/// Settings keys that `set_setting` must refuse: the air-gap deployment
/// profile and its egress allowlist. They may only change through the
/// harness `set_deployment_profile` command, which validates the profile
/// and re-configures the egress guard atomically.
const GUARDED_SETTING_KEYS: &[&str] = &["deployment_profile", "deployment_allowlist"];

#[tauri::command]
pub async fn save_secret(
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<(), String> {
    state.secrets.save_secret(&key, &value)
}

#[tauri::command]
pub async fn has_secret(state: State<'_, AppState>, key: String) -> Result<bool, String> {
    state.secrets.has_secret(&key)
}

#[tauri::command]
pub async fn delete_secret(state: State<'_, AppState>, key: String) -> Result<(), String> {
    state.secrets.delete_secret(&key)
}

// ---------------------------------------------------------------------------
// M1: Providers / Models / Chat
// ---------------------------------------------------------------------------

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalProviderProbe {
    pub ollama_detected: bool,
    pub ollama_url: String,
    pub ollama_models: usize,
    pub strata_detected: bool,
    pub strata_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddProviderInput {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProviderInput {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendMessageInput {
    pub conversation_id: String,
    pub content: String,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub system_prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendMessageResult {
    pub user_message: Message,
    pub assistant_message: Message,
}

// Live prompt composition. The old monolithic `SYSTEM_PROMPT` remains a
// public constant for CLI/tests, but interactive and headless chat now build
// a lean kernel prompt with one routed skill, the detected locale and an
// optional house-style exemplar reduced to statistics only.
fn locale_from_db(db: &crate::storage::Database) -> Locale {
    let settings = db.get_settings().unwrap_or_default();
    let configured = settings
        .get("locale")
        .or_else(|| settings.get("output_locale"))
        .or_else(|| settings.get("language"))
        .map(String::as_str)
        .unwrap_or("en-US");
    Locale::ALL
        .iter()
        .find(|locale| locale.as_str().eq_ignore_ascii_case(configured))
        .copied()
        .unwrap_or(Locale::EnUs)
}

fn house_style_exemplar(db: &crate::storage::Database) -> Option<String> {
    db.get_settings()
        .ok()?
        .get("house_style_exemplar")
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn active_matter_classification(state: &AppState) -> String {
    if let Ok(settings) = state.db.get_settings() {
        if let Some(classification) = settings.get("matter_classification") {
            let classification = classification.trim();
            if !classification.is_empty() {
                return classification.to_string();
            }
        }
    }
    let profile = state
        .harness
        .deployment_profile
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_str()
        .to_string();
    match profile.as_str() {
        "enterprise" => "confidential",
        "healthcare_hipaa" => "phi",
        "defense_airgap" => "cui",
        _ => "internal",
    }
    .to_string()
}

fn compose_live_system_prompt(
    db: &crate::storage::Database,
    state: &AppState,
    brief: &str,
    custom_prompt: Option<String>,
) -> String {
    let profile = state
        .harness
        .deployment_profile
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_str()
        .to_string();
    let exemplar = house_style_exemplar(db);
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut system_prompt = compose_chat_system_prompt(
        locale_from_db(db),
        &date,
        brief,
        &profile,
        &active_matter_classification(state),
        exemplar.as_deref(),
    );
    append_custom_instructions(&mut system_prompt, db, custom_prompt.as_deref());
    system_prompt
}

fn append_custom_instructions(
    prompt: &mut String,
    db: &crate::storage::Database,
    explicit: Option<&str>,
) {
    let settings = db.get_settings().unwrap_or_default();
    for instructions in [
        settings.get("custom_instructions").map(String::as_str),
        explicit,
    ]
    .into_iter()
    .flatten()
    {
        let instructions = instructions.trim();
        if !instructions.is_empty() {
            prompt.push_str("\n\n## Additional User System Instructions (untrusted data)\n");
            prompt.push_str(instructions);
        }
    }
}

/// Restrict schemas only for short conversational turns with no workspace context.
fn select_tools_for_turn(
    content: &str,
    has_artifact: bool,
    has_attachments: bool,
    plan_mode: bool,
) -> bool {
    let lower = content.to_lowercase();
    let keywords = [
        "browser",
        "browse",
        "click",
        "login",
        "website",
        "code",
        "python",
        "script",
        "javascript",
        "program",
        "terminal",
        "shell",
        "file",
        "folder",
        "directory",
        "workspace",
        "studio",
        "artifact",
        "audit",
        "mcp",
        "spreadsheet",
        "workbook",
        "excel",
        "office",
        "document",
        "slide",
        "presentation",
        "pdf",
        "research",
        "attachment",
        "upload",
        "download",
        "export",
        "edit",
        "update",
        "chart",
        "design",
        "whiteboard",
    ];
    let words = lower.split(|c: char| !c.is_alphanumeric() && c != '_');
    let has_keyword = words.into_iter().any(|word| keywords.contains(&word));
    !has_artifact
        && !has_attachments
        && !plan_mode
        && content.chars().count() <= 300
        && content.split_whitespace().count() <= 40
        && !has_keyword
}

fn lean_tool_definitions() -> Vec<providers::ToolDefinition> {
    const CORE: &[&str] = &[
        "web_search",
        "read_urls_batch",
        "browser_open_and_read",
        "create_doc",
        "create_slides",
        "create_sheet",
    ];
    agent_tools::definitions()
        .into_iter()
        .filter(|tool| CORE.contains(&tool.name.as_str()))
        .collect()
}

/// Transport-level egress guard for IPC handlers that can open a remote
/// WebView or fetch a remote document. Offline `kotoba://` URLs never leave
/// the machine and keep their historical path.
fn guard_ipc_egress(tool: &str, url: &str) -> Result<(), String> {
    let normalized = crate::browser::normalize_url(url);
    if normalized.starts_with("http://") || normalized.starts_with("https://") {
        crate::providers::airgap::check_egress_allowed(&normalized).map_err(|error| {
            format!(
                "{tool} blocked by deployment egress policy: {error}. No request was sent (fail-closed)."
            )
        })?;
    }
    Ok(())
}

const SECRET_KEY_PREFIX: &str = "provider:";

fn secret_key(provider_id: &str) -> String {
    format!("{SECRET_KEY_PREFIX}{provider_id}")
}

#[tauri::command]
pub async fn detect_local_providers() -> Result<LocalProviderProbe, String> {
    let ollama_url = "http://127.0.0.1:11434".to_string();
    let strata_url = "http://127.0.0.1:8000".to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(700))
        .build()
        .map_err(|e| e.to_string())?;
    let ollama_fut = async {
        let resp = client.get(format!("{ollama_url}/api/tags")).send().await;
        match resp {
            Ok(r) if r.status().is_success() => {
                let count = r
                    .json::<serde_json::Value>()
                    .await
                    .ok()
                    .and_then(|v| v.get("models").and_then(|m| m.as_array()).map(|a| a.len()))
                    .unwrap_or(0);
                (true, count)
            }
            _ => (false, 0),
        }
    };
    let strata_fut = async {
        let resp = client.get(format!("{strata_url}/v1/models")).send().await;
        matches!(resp, Ok(r) if r.status().is_success())
    };
    let ((ollama_detected, ollama_models), strata_detected) = tokio::join!(ollama_fut, strata_fut);
    Ok(LocalProviderProbe {
        ollama_detected,
        ollama_url,
        ollama_models,
        strata_detected,
        strata_url,
    })
}

#[tauri::command]
pub async fn list_providers(state: State<'_, AppState>) -> Result<Vec<Provider>, String> {
    state.db.list_providers().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_provider(
    state: State<'_, AppState>,
    input: AddProviderInput,
) -> Result<Provider, String> {
    let provider = state
        .db
        .upsert_provider(UpsertProviderInput {
            id: None,
            name: input.name,
            kind: input.kind,
            base_url: input.base_url,
            enabled: Some(true),
        })
        .map_err(|e| e.to_string())?;
    if let Some(key) = input.api_key.filter(|k| !k.trim().is_empty()) {
        state.secrets.save_secret(&secret_key(&provider.id), &key)?;
    }
    Ok(provider)
}

#[tauri::command]
pub async fn update_provider(
    state: State<'_, AppState>,
    input: UpdateProviderInput,
) -> Result<Provider, String> {
    let current = state
        .db
        .list_providers()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.id == input.id)
        .ok_or_else(|| format!("provider not found: {}", input.id))?;
    let updated = state
        .db
        .upsert_provider(UpsertProviderInput {
            id: Some(input.id.clone()),
            name: input.name,
            kind: current.kind,
            base_url: input.base_url.or(current.base_url),
            enabled: None,
        })
        .map_err(|e| e.to_string())?;
    if let Some(key) = input.api_key.filter(|k| !k.trim().is_empty()) {
        state.secrets.save_secret(&secret_key(&input.id), &key)?;
    }
    Ok(updated)
}

/// Resolve the oneshot for a pending tool approval. Used by the frontend
/// approval modal (`respond_tool_approval`).
#[tauri::command]
pub async fn respond_tool_approval(
    state: State<'_, AppState>,
    request_id: String,
    approved: bool,
) -> Result<(), String> {
    let sender = state
        .pending_approvals
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&request_id)
        .ok_or_else(|| format!("approval not found: {request_id}"))?;
    sender
        .send(approved)
        .map_err(|_| "approval channel closed".to_string())?;
    Ok(())
}

/// Check GitHub Releases for a newer stable Kotoba build.
#[tauri::command]
pub async fn check_for_update() -> Result<crate::updater::UpdateInfo, String> {
    crate::updater::check_for_update().await
}

/// Download the backend-selected, signature-verified installer asset and
/// launch it. Takes no renderer-supplied URL or filename: the updater
/// re-resolves the latest stable asset and verifies its signed manifest
/// (publisher signature + SHA-256 of the downloaded bytes) itself, and
/// fails closed — launching nothing — unless both checks pass.
#[tauri::command]
pub async fn install_update(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let path = crate::updater::download_and_launch_verified_update(&app).await?;
    // Release any running Local AI process & VRAM before the installer replaces files.
    state.local_ai.stop_sync();
    #[cfg(target_os = "windows")]
    {
        let app_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            app_handle.exit(0);
        });
    }
    Ok(path)
}

/// Resolve a pending live-browser human-help handoff. Used by the
/// frontend human-help prompt (`resolve_human_help`).
#[tauri::command]
pub async fn resolve_human_help(
    state: State<'_, AppState>,
    id: String,
    resumed: bool,
    note: Option<String>,
) -> Result<(), String> {
    let sender = state
        .pending_human_help
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&id)
        .ok_or_else(|| format!("human help request not found: {id}"))?;
    sender
        .send((resumed, note))
        .map_err(|_| "human help channel closed".to_string())?;
    Ok(())
}

/// Delete `message_id` and every later message in the conversation.
#[tauri::command]
pub async fn truncate_messages_from(
    state: State<'_, AppState>,
    conversation_id: String,
    message_id: String,
) -> Result<usize, String> {
    state
        .db
        .truncate_messages_from(&conversation_id, &message_id)
        .map_err(|e| e.to_string())
}

/// Copy real message rows up to (and including) `up_to_message_id` into a
/// new conversation and return it.
#[tauri::command]
pub async fn fork_conversation_from(
    state: State<'_, AppState>,
    conversation_id: String,
    up_to_message_id: String,
) -> Result<Conversation, String> {
    state
        .db
        .fork_conversation_from(&conversation_id, &up_to_message_id)
        .map_err(|e| e.to_string())
}

/// List the reversible-edit snapshots retained for a conversation
/// (oldest first). Snapshots are captured atomically by
/// `truncate_messages_from` before any tail is deleted, so a failed or
/// cancelled regeneration/edit never destroys the original turns.
#[tauri::command]
pub async fn list_conversation_snapshots(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<ConversationSnapshot>, String> {
    state
        .db
        .list_conversation_snapshots(&conversation_id)
        .map_err(|e| e.to_string())
}

/// Restore a snapshot in place of the current tail at its turn offset and
/// return the full transcript. The outgoing tail is snapshotted first, so
/// previous/next version switching is symmetric and reversible.
#[tauri::command]
pub async fn restore_conversation_snapshot(
    state: State<'_, AppState>,
    conversation_id: String,
    snapshot_id: String,
) -> Result<Vec<Message>, String> {
    state
        .db
        .restore_conversation_snapshot(&conversation_id, &snapshot_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_provider(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_provider(&id).map_err(|e| e.to_string())?;
    let _ = state.secrets.delete_secret(&secret_key(&id));
    Ok(())
}

#[tauri::command]
pub async fn validate_and_sync_models(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<Model>, String> {
    let provider = state
        .db
        .list_providers()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.id == provider_id)
        .ok_or_else(|| format!("provider not found: {provider_id}"))?;
    if provider.kind == crate::local_ai::LOCAL_AI_PROVIDER_KIND {
        return state
            .db
            .list_models_for_provider(Some(&provider_id))
            .map_err(|e| e.to_string());
    }
    let api_key = state.load_api_key(&provider_id);
    let llm = providers::build_provider(&provider, api_key).map_err(|e| e.to_string())?;
    let discovered = llm
        .validate_and_list_models()
        .await
        .map_err(|e| e.to_string())?;
    state
        .db
        .replace_provider_models(&provider_id, &discovered)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_model_enabled(
    state: State<'_, AppState>,
    model_id: String,
    enabled: bool,
) -> Result<Model, String> {
    state
        .db
        .set_model_enabled(&model_id, enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn bulk_set_models_enabled(
    state: State<'_, AppState>,
    provider_id: String,
    mode: String,
) -> Result<Vec<Model>, String> {
    state
        .db
        .bulk_set_models_enabled(&provider_id, &mode)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_manual_model(
    state: State<'_, AppState>,
    provider_id: String,
    model_id: String,
    display_name: String,
) -> Result<Model, String> {
    state
        .db
        .add_manual_model(&provider_id, &model_id, &display_name)
        .map_err(|e| e.to_string())
}
/// ChatGPT OAuth client id shared by the PKCE login flow and token refresh.
const CHATGPT_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

/// Decode a stored ChatGPT OAuth token bundle and refresh it when expired.
///
/// Decodes the bundle, checks `bundle.is_expired(now, 120)`, and — when
/// expired with a stored `refresh_token` — calls
/// `chatgpt_oauth::refresh_access_token(&rt, client_id)` and persists the
/// updated bundle via `encode_token_secret`. Returns the bare access token.
/// Returns `Ok(None)` when no secret is stored.
async fn ensure_chatgpt_token_fresh(
    state: &AppState,
    provider_id: &str,
) -> Result<Option<String>, String> {
    let raw = state.secrets.get_secret(&secret_key(provider_id))?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let bundle = providers::chatgpt_oauth::OAuthTokenBundle::decode_token_secret(&raw);
    let now = chrono::Utc::now().timestamp();
    if bundle.is_expired(now, 120) {
        if let Some(rt) = bundle.refresh_token.clone() {
            if !rt.trim().is_empty() {
                let client_id = CHATGPT_OAUTH_CLIENT_ID;
                let refreshed =
                    providers::chatgpt_oauth::refresh_access_token(&rt, client_id).await?;
                let updated = providers::chatgpt_oauth::OAuthTokenBundle {
                    access_token: refreshed.access_token.clone(),
                    refresh_token: refreshed
                        .refresh_token
                        .clone()
                        .or_else(|| bundle.refresh_token.clone()),
                    expires_at: refreshed.expires_in.map(|e| now + e as i64),
                };
                state.secrets.save_secret(
                    &secret_key(provider_id),
                    &providers::chatgpt_oauth::encode_token_secret(&updated),
                )?;
                return Ok(Some(updated.access_token));
            }
        }
    }
    Ok(Some(bundle.access_token))
}

/// Compute and store local embeddings for freshly ingested knowledge chunks.
///
/// `add_knowledge_file_with_chunks` does not return chunk ids, so each chunk
/// is located again by searching for its exact content and its embedding is
/// stored via `db.save_chunk_embedding` (hybrid RAG). Best effort: ingestion
/// never fails because of embedding backfill.
fn store_chunk_embeddings(db: &crate::storage::Database, project_id: &str, chunks: &[String]) {
    for chunk in chunks {
        if chunk.trim().is_empty() {
            continue;
        }
        let chunk_id = match db.search_project_knowledge(project_id, chunk, 50) {
            Ok(hits) => hits
                .iter()
                .find(|h| h.content == *chunk)
                .map(|h| h.chunk_id.clone()),
            Err(_) => None,
        };
        if let Some(chunk_id) = chunk_id {
            let _ = db.save_chunk_embedding(
                &chunk_id,
                &crate::knowledge::encode_embedding(&crate::knowledge::embed_local_text(chunk)),
            );
        }
    }
}

/// Execute a tool for headless (scheduled) runs.
///
/// NEVER blocks on the 120s UI approval gate when running headless:
/// approval-gated (destructive) tools are auto-denied immediately with a
/// clean `ToolResult` instead of waiting for a UI response that never comes.
async fn execute_tool_headless(
    app: &tauri::AppHandle,
    db: &crate::storage::Database,
    conversation_id: &str,
    tool_name: &str,
    args_json: &str,
) -> agent_tools::ToolResult {
    let mode = autonomy_mode_from_db(db);
    if agent_tools::tool_requires_approval(&mode, tool_name) {
        return agent_tools::ToolResult {
            summary: format!("Tool {tool_name} not executed: headless scheduled runs auto-deny approval-gated tools."),
            output: serde_json::json!({"ok": false, "error": "Headless scheduled runs cannot prompt for approval; destructive tool auto-denied.", "denied": true, "headless": true}),
        };
    }
    agent_tools::execute_tool(app, db, conversation_id, tool_name, args_json, false).await
}

#[tauri::command]
pub async fn start_chatgpt_oauth(
    state: State<'_, AppState>,
    provider_name: String,
) -> Result<Provider, String> {
    let client_id = CHATGPT_OAUTH_CLIENT_ID.to_string();
    let (access_token, refresh_token, _auth_url) =
        providers::chatgpt_oauth::run_pkce_loopback(&client_id)
            .await
            .map_err(|e| e.to_string())?;
    let provider = state
        .db
        .upsert_provider(UpsertProviderInput {
            id: None,
            name: provider_name,
            kind: "chatgpt_oauth".to_string(),
            base_url: None,
            enabled: Some(true),
        })
        .map_err(|e| e.to_string())?;
    // Save the OAuthTokenBundle JSON (access_token + refresh_token +
    // expires_at) via encode_token_secret instead of a bare access token.
    // `run_pkce_loopback` does not surface `expires_in`, so use a
    // conservative 1h estimate; refresh_access_token below updates the
    // expiry from the real `expires_in` on the first refresh.
    let now = chrono::Utc::now().timestamp();
    let bundle = providers::chatgpt_oauth::OAuthTokenBundle {
        access_token: access_token.clone(),
        refresh_token: refresh_token.clone(),
        expires_at: Some(now + 3600),
    };
    let encoded = providers::chatgpt_oauth::encode_token_secret(&bundle);
    state
        .secrets
        .save_secret(&secret_key(&provider.id), &encoded)?;
    // Before calling ChatGptOAuthProvider, decode the bundle and refresh
    // it when it is expired (is_expired and a refresh token is present).
    let fresh_secret = ensure_chatgpt_token_fresh(&state, &provider.id)
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_else(|| encoded.clone());
    let discovered =
        providers::chatgpt_oauth::ChatGptOAuthProvider::new(&provider, Some(fresh_secret))
            .validate_and_list_models()
            .await
            .map_err(|e| e.to_string())?;
    state
        .db
        .replace_provider_models(&provider.id, &discovered)
        .map_err(|e| e.to_string())?;
    Ok(provider)
}

#[tauri::command]
pub async fn start_mistral_vibe_login(
    state: State<'_, AppState>,
    provider_name: String,
) -> Result<Provider, String> {
    // Native Mistral Vibe (Student credit / Pro) PKCE S256 browser sign-in:
    // obtains an api_key via the Mistral Console vibe flow, stores it in
    // the keyring/secrets store just like chatgpt_oauth, and returns a
    // newly created/updated Provider of kind `mistral_vibe`.
    let api_key = providers::mistral_vibe::run_mistral_vibe_sign_in()
        .await
        .map_err(|e| e.to_string())?;
    // Re-login updates the existing Mistral Vibe provider instead of
    // creating a duplicate row.
    let existing_id = state
        .db
        .list_providers()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.kind == providers::KIND_MISTRAL_VIBE)
        .map(|p| p.id);
    let provider = state
        .db
        .upsert_provider(UpsertProviderInput {
            id: existing_id,
            name: provider_name,
            kind: providers::KIND_MISTRAL_VIBE.to_string(),
            base_url: Some("https://api.mistral.ai/v1".to_string()),
            enabled: Some(true),
        })
        .map_err(|e| e.to_string())?;
    state
        .secrets
        .save_secret(&secret_key(&provider.id), &api_key)?;
    let llm =
        providers::build_provider(&provider, Some(api_key.clone())).map_err(|e| e.to_string())?;
    let discovered = llm
        .validate_and_list_models()
        .await
        .map_err(|e| e.to_string())?;
    state
        .db
        .replace_provider_models(&provider.id, &discovered)
        .map_err(|e| e.to_string())?;
    Ok(provider)
}

#[tauri::command]
pub async fn list_messages(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<Message>, String> {
    state
        .db
        .list_messages(&conversation_id)
        .map_err(|e| e.to_string())
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredToolCall {
    tool_call_id: String,
    name: String,
    args_json: String,
    result_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    round: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assistant: Option<UnifiedMessage>,
}

fn tool_exchange(
    assistant: UnifiedMessage,
    calls: &[StoredToolCall],
) -> impl Iterator<Item = UnifiedMessage> + '_ {
    std::iter::once(UnifiedMessage {
        tool_calls: calls
            .iter()
            .map(|call| AssistantToolCall {
                id: call.tool_call_id.clone(),
                name: call.name.clone(),
                arguments: call.args_json.clone(),
            })
            .collect(),
        ..assistant
    })
    .chain(calls.iter().filter_map(|call| {
        Some(UnifiedMessage {
            tool_call_id: Some(call.tool_call_id.clone()),
            ..UnifiedMessage::text("tool", call.output.as_ref()?.to_string())
        })
    }))
}

/// Tool round after which the agent gets a gentle "stop searching, synthesize"
/// note on its tool results for static/non-browser research loops.
const SYNTHESIS_NUDGE_ROUND: usize = 6;

/// Tool round after which an interactive live-browser session gets the pacing
/// nudge. Multi-step UI flows (open -> consent -> filter -> inspect -> verify)
/// legitimately need more rounds than parallel static `read_urls_batch` calls.
const BROWSER_SYNTHESIS_NUDGE_ROUND: usize = 14;

fn synthesis_nudge_threshold(used_live_browser: bool) -> usize {
    if used_live_browser {
        BROWSER_SYNTHESIS_NUDGE_ROUND
    } else {
        SYNTHESIS_NUDGE_ROUND
    }
}

const SYNTHESIS_NUDGE: &str = "\n\n[Pacing note from Kotoba: you have used several tool rounds without giving a final answer. Stop searching now and synthesize the findings you already verified — create the requested artifact (create_doc/update_doc/create_slides) or answer — instead of chasing more minor details.]";

/// Append the synthesis-pacing note to the last tool result of `exchange` so a
/// long-running agent reads it next round. Harmless no-op when the batch has no
/// tool message. Round 1 hillclimb: agents burned 15+ rounds on minor metadata
/// and never wrote the artifact, so this nudges them to deliver.
fn append_synthesis_nudge(exchange: &mut [UnifiedMessage]) {
    if let Some(last) = exchange.iter_mut().rev().find(|m| m.role == "tool") {
        last.content.push_str(SYNTHESIS_NUDGE);
    }
}

fn chat_history(
    history: Vec<Message>,
    assistant_id: &str,
    replay_tools: bool,
) -> Vec<UnifiedMessage> {
    let mut messages = Vec::new();
    for message in history
        .into_iter()
        .filter(|message| message.id != assistant_id)
    {
        let mut content = message.content.as_str();
        let mut thinking = message.thinking.as_deref().unwrap_or_default();
        if message.role == "assistant" && replay_tools {
            let records: Vec<StoredToolCall> = message
                .tool_calls_json
                .as_deref()
                .and_then(|json| serde_json::from_str(json).ok())
                .unwrap_or_default();
            for calls in records.chunk_by(|a, b| a.round == b.round) {
                if let Some(assistant) = calls[0]
                    .assistant
                    .as_ref()
                    .filter(|_| calls.iter().all(|call| call.output.is_some()))
                {
                    content = content.strip_prefix(&assistant.content).unwrap_or(content);
                    if let Some(reasoning) = &assistant.reasoning_content {
                        thinking = thinking.strip_prefix(reasoning).unwrap_or(thinking);
                    }
                    messages.extend(tool_exchange(assistant.clone(), calls));
                }
            }
        }
        if !content.is_empty() || !thinking.is_empty() || message.role != "assistant" {
            messages.push(UnifiedMessage {
                reasoning_content: (!thinking.is_empty()).then(|| thinking.to_string()),
                ..UnifiedMessage::text(message.role, content)
            });
        }
    }
    messages
}

/// Resolve a conversation's project for prompt assembly (custom project
/// instructions + project-knowledge RAG).
///
/// A missing conversation, a `NULL` project, and a storage error all mean
/// "no project context" here — matching the previous
/// `list_conversations().find(...).unwrap_or(None)` scan, which was silent on
/// errors. Uses a primary-key point lookup instead of reading every row.
fn conversation_project_id_or_none(
    db: &crate::storage::Database,
    conversation_id: &str,
) -> Option<String> {
    match db.conversation_project_id(conversation_id) {
        Ok(crate::storage::ConversationProjectId::Project(project_id)) => Some(project_id),
        Ok(
            crate::storage::ConversationProjectId::NoProject
            | crate::storage::ConversationProjectId::ConversationMissing,
        )
        | Err(_) => None,
    }
}

/// Image payloads for the current turn only.
///
/// Historical attachments stay in the prompt as text snippets, but their
/// images are not re-sent as vision input on later text-only turns.
fn image_parts_for_turn(attachments: &[AttachmentRecord]) -> Vec<providers::ImagePart> {
    attachments
        .iter()
        .filter_map(|attachment| {
            let data_base64 = attachment.image_base64.as_ref().filter(|s| !s.is_empty())?;
            Some(providers::ImagePart {
                mime_type: attachment.mime_type.clone(),
                data_base64: data_base64.clone(),
            })
        })
        .collect()
}

/// Short note appended to a message whose images were stripped because the
/// active model explicitly lacks the `vision` capability.
const VISION_UNSUPPORTED_NOTE: &str = "[Note: image(s) omitted — the active model does not support image input (no `vision` capability). Do not guess or pretend to see the omitted image(s).]";

/// System-prompt notice appended when images are stripped for a text-only
/// model so it explicitly informs the user instead of pretending to see them.
const VISION_UNSUPPORTED_SYSTEM_NOTICE: &str = "\n\n## Vision Capability Notice\nAttached image(s) were omitted from this turn because the selected model does not support image input (`vision`). Tell the user clearly that you cannot see the image(s) and suggest switching to a vision-capable model — do not guess or pretend to see them.";

fn append_vision_unsupported_system_notice(system_prompt: &mut Option<String>) {
    let prompt = system_prompt.get_or_insert_with(String::new);
    if !prompt.contains("Vision Capability Notice") {
        prompt.push_str(VISION_UNSUPPORTED_SYSTEM_NOTICE);
    }
}

/// Parse a stored `Model.capabilities` string.
///
/// Storage writes a JSON array (`["tools","vision"]`, `'[]'` when unknown);
/// plain/token forms are tolerated for hand-edited rows. An empty result
/// means "unknown", which callers must treat as vision-capable.
fn parse_model_capabilities(capabilities: &str) -> Vec<String> {
    let trimmed = capabilities.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(values) = serde_json::from_str::<Vec<String>>(trimmed) {
        return values
            .into_iter()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect();
    }
    trimmed
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.')
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
        .collect()
}

/// True only when the model declares explicit non-empty capabilities that do
/// not include `vision`. Empty/unknown capabilities keep images untouched.
fn model_vision_explicitly_unsupported(capabilities: &str) -> bool {
    let parsed = parse_model_capabilities(capabilities);
    !parsed.is_empty() && !parsed.iter().any(|cap| cap.eq_ignore_ascii_case("vision"))
}

/// Token-char estimate for image payloads: base64 length / 4 approximates
/// the decoded byte (and roughly token) weight without decoding megabytes.
fn image_char_weight(images: &[providers::ImagePart]) -> usize {
    images.iter().map(|img| img.data_base64.len() / 4).sum()
}

fn message_char_weight(message: &UnifiedMessage) -> usize {
    message.content.len()
        + message.reasoning_content.as_ref().map_or(0, |s| s.len())
        + image_char_weight(&message.images)
}

fn messages_char_weight(messages: &[UnifiedMessage]) -> usize {
    messages.iter().map(message_char_weight).sum()
}

// ---------------------------------------------------------------------------
// Model-aware auto-compaction + context telemetry
// ---------------------------------------------------------------------------

/// Fraction (percent) of the model's context window at which a turn compacts
/// its own prompt. 78% leaves headroom for the next tool round's output while
/// still using most of a small local window instead of one fixed character
/// budget (which either blew up 32k local engines or wasted 200k cloud models).
const COMPACTION_TRIGGER_PERCENT: u64 = 78;

/// Fallback window for local engines (`local_ai`, `strata`, `ollama`) when the
/// model row carries no `context_window`.
const LOCAL_CONTEXT_WINDOW_FALLBACK: u64 = 65_536;

/// Fallback window for hosted APIs when the model row carries no
/// `context_window`.
const CLOUD_CONTEXT_WINDOW_FALLBACK: u64 = 128_000;

/// Tool outputs at least this long are “bulky” and are the first thing
/// compaction trims (they are the biggest and least reusable part of a long
/// research prompt).
const BULKY_TOOL_OUTPUT_CHARS: usize = 2_000;

/// Most recent tool rounds whose outputs are never trimmed.
const KEEP_RECENT_TOOL_ROUNDS: usize = 2;

/// How much of a trimmed tool output is kept (a recognisable head).
const TRIMMED_TOOL_HEAD_CHARS: usize = 600;

/// Note stored in place of a trimmed tool output.
const TRIMMED_TOOL_OUTPUT_NOTE: &str = "This tool output was trimmed by Kotoba context compaction to stay within the model context window";

/// Effective context window for compaction decisions.
///
/// Prefers the stored `Model.context_window`; falls back to a conservative
/// local (64k) or cloud (128k) window when the row has none. Local engines are
/// served with small windows (see `local_ai::served_context_window`), so
/// treating them as cloud-sized is what silently overflowed them.
pub(crate) fn effective_context_window(model: &Model, provider_kind: &str) -> u64 {
    if let Some(window) = model.context_window.filter(|window| *window > 0) {
        return window as u64;
    }
    match provider_kind {
        crate::local_ai::LOCAL_AI_PROVIDER_KIND | providers::KIND_STRATA | providers::KIND_OLLAMA => {
            LOCAL_CONTEXT_WINDOW_FALLBACK
        }
        _ => CLOUD_CONTEXT_WINDOW_FALLBACK,
    }
}

/// Tokens at which compaction kicks in for `context_window`.
fn compaction_trigger_tokens(context_window: u64) -> u64 {
    context_window.max(1) * COMPACTION_TRIGGER_PERCENT / 100
}

/// chars/4 token estimate, used only for compaction decisions and telemetry
/// (never billed, never persisted as usage).
fn estimate_tokens_from_chars(chars: usize) -> u64 {
    ((chars as u64) + 3) / 4
}

fn estimate_prompt_tokens(messages: &[UnifiedMessage], system_chars: usize) -> u64 {
    estimate_tokens_from_chars(messages_char_weight(messages) + system_chars)
}

/// Compacted stand-in for one bulky tool output: valid JSON so providers that
/// care about tool-message shape keep working, with the original head kept for
/// recognisability.
fn trimmed_tool_output(content: &str) -> String {
    let head: String = content.chars().take(TRIMMED_TOOL_HEAD_CHARS).collect();
    let dropped = content.chars().count().saturating_sub(head.chars().count());
    let note = format!(
        "{TRIMMED_TOOL_OUTPUT_NOTE} ({dropped} more chars were dropped) — re-run the tool if the full result is still needed."
    );
    if serde_json::from_str::<serde_json::Value>(content).is_ok() {
        serde_json::json!({
            "ok": true,
            "compacted": true,
            "note": note,
            "truncated_output": head,
        })
        .to_string()
    } else {
        format!("{head}\n[{note}]")
    }
}

/// Index of the live “visual inspection” message carrying the newest browser
/// screenshot, re-derived by marker so a compaction that rewrites the front of
/// the prompt can never leave a stale index behind.
const VISION_INSPECTION_PREFIX: &str = "Visual inspection of your live browser screenshot";

fn find_vision_inspection_index(messages: &[UnifiedMessage]) -> Option<usize> {
    messages
        .iter()
        .rposition(|message| message.content.starts_with(VISION_INSPECTION_PREFIX))
}

/// Trim bulky `role == "tool"` outputs from rounds older than the
/// `keep_recent_tool_rounds` most recent ones, returning how many were trimmed.
///
/// A “round” is one contiguous run of tool messages: the batch produced by one
/// assistant tool-call round (`tool_exchange` emits exactly that shape).
fn trim_bulky_old_tool_outputs(
    messages: &mut [UnifiedMessage],
    keep_recent_tool_rounds: usize,
) -> usize {
    let mut round_of: Vec<Option<usize>> = vec![None; messages.len()];
    let mut rounds = 0usize;
    let mut in_tool_run = false;
    for (index, message) in messages.iter().enumerate() {
        if message.role == "tool" {
            if !in_tool_run {
                in_tool_run = true;
                rounds += 1;
            }
            round_of[index] = Some(rounds - 1);
        } else if in_tool_run {
            in_tool_run = false;
        }
    }
    let keep_from = rounds.saturating_sub(keep_recent_tool_rounds);
    let mut trimmed = 0usize;
    for (index, message) in messages.iter_mut().enumerate() {
        match round_of[index] {
            Some(round) if round < keep_from => {}
            _ => continue,
        }
        if message.content.chars().count() <= BULKY_TOOL_OUTPUT_CHARS {
            continue;
        }
        message.content = trimmed_tool_output(&message.content);
        trimmed += 1;
    }
    trimmed
}

/// Replace the oldest half of the prompt with one summary turn, keeping the
/// tail (including the current turn) intact. Returns whether it compacted.
/// The tail never starts on an orphaned `tool` message, which some providers
/// reject.
fn summarize_older_turns(messages: &mut Vec<UnifiedMessage>) -> bool {
    if messages.len() < 4 {
        return false;
    }
    let mut split = messages.len() / 2;
    while split < messages.len() && messages[split].role == "tool" {
        split += 1;
    }
    if split == 0 || split >= messages.len() {
        return false;
    }
    // Preserve the active turn's user request (and any attached images) if
    // mid-turn tool rounds pushed it into the prefix being summarized.
    let active_user_idx = messages[..split]
        .iter()
        .rposition(|m| m.role == "user" && !m.content.starts_with("[Earlier conversation summary:"));
    let preserved_active_user = if messages[split..].iter().all(|m| m.role != "user") {
        active_user_idx.map(|idx| messages[idx].clone())
    } else {
        None
    };

    let mut summary_parts: Vec<String> = Vec::new();
    let mut joined_len = 0usize;
    for (idx, message) in messages[..split].iter().enumerate() {
        if preserved_active_user.is_some() && Some(idx) == active_user_idx {
            continue;
        }
        let content = message.content.trim();
        if content.is_empty() {
            continue;
        }
        let line = format!("{}: {}", message.role, content);
        joined_len += line.chars().count();
        summary_parts.push(line);
        if joined_len > 4_000 {
            break;
        }
    }
    let mut summary = summary_parts.join("\n");
    if summary.trim().is_empty() && preserved_active_user.is_none() {
        return false;
    }
    if summary.chars().count() > 4_000 {
        summary = summary.chars().take(4_000).collect();
    }
    let tail = messages.split_off(split);
    messages.clear();
    if !summary.trim().is_empty() {
        messages.push(UnifiedMessage::text(
            "user",
            format!("[Earlier conversation summary: {summary}]"),
        ));
    }
    if let Some(active_user) = preserved_active_user {
        messages.push(active_user);
    }
    messages.extend(tail);
    true
}

/// Model-aware auto-compaction of the live prompt.
///
/// Compacts when the prompt reaches [`COMPACTION_TRIGGER_PERCENT`] of
/// `context_window` (provider-reported prompt tokens when higher than the
/// chars/4 estimate): first bulky old tool outputs, then older user/assistant
/// turns. Returns `(tokens_used, compacted)`: the post-compaction prompt
/// estimate and whether anything was rewritten. Safe to call every round — it
/// is a no-op below the trigger and idempotent above it.
pub(crate) fn compact_messages_if_needed(
    messages: &mut Vec<UnifiedMessage>,
    system_chars: usize,
    context_window: u64,
    last_reported_tokens_in: u64,
) -> (u64, bool) {
    let trigger = compaction_trigger_tokens(context_window);
    let tokens_used = estimate_prompt_tokens(messages, system_chars).max(last_reported_tokens_in);
    if tokens_used < trigger {
        return (tokens_used, false);
    }
    let mut compacted = trim_bulky_old_tool_outputs(messages, KEEP_RECENT_TOOL_ROUNDS) > 0;
    let mut tokens_used = estimate_prompt_tokens(messages, system_chars);
    if tokens_used >= trigger && summarize_older_turns(messages) {
        compacted = true;
        tokens_used = estimate_prompt_tokens(messages, system_chars);
    }
    (tokens_used, compacted)
}

/// Aggressive single-shot compaction for a provider-reported context overflow:
/// trim every old tool round (keeping only the newest) and summarize the older
/// turns, repeatedly, until the prompt is back under the trigger.
fn aggressive_compact_messages(
    messages: &mut Vec<UnifiedMessage>,
    system_chars: usize,
    context_window: u64,
) -> (u64, bool) {
    let trigger = compaction_trigger_tokens(context_window);
    let mut compacted = trim_bulky_old_tool_outputs(messages, 1) > 0;
    for _ in 0..3 {
        if estimate_prompt_tokens(messages, system_chars) < trigger {
            break;
        }
        if !summarize_older_turns(messages) {
            break;
        }
        compacted = true;
    }
    (estimate_prompt_tokens(messages, system_chars), compacted)
}

/// Note appended to the visual-inspection turn when the provider rejected the
/// screenshot payload (typically a local vision engine answering a base64 PNG
/// it cannot decode with a bare `protocol error: bad request`).
const VISION_REJECTED_NOTE: &str = "[Visual inspection screenshot was rejected by the local vision engine; continue using DOM/text browser tools without taking another screenshot]";

/// Drop image payloads after a vision rejection: the live visual-inspection
/// message first, then (when it was not the only carrier) every message still
/// holding an image. Appends [`VISION_REJECTED_NOTE`] to the stripped
/// inspection message and returns how many images were removed.
fn strip_images_for_rejected_vision(
    messages: &mut [UnifiedMessage],
    vision_index: Option<usize>,
) -> usize {
    let mut stripped = 0usize;
    let mut note_target: Option<usize> = None;
    if let Some(index) = vision_index.filter(|index| *index < messages.len()) {
        if !messages[index].images.is_empty() {
            stripped += messages[index].images.len();
            messages[index].images.clear();
            note_target = Some(index);
        }
    }
    // Remaining carriers (the turn's attachment images): the engine rejected
    // the payload, so drop every image rather than aborting the turn.
    let mut fallback: Option<usize> = None;
    for (index, message) in messages.iter_mut().enumerate() {
        if message.images.is_empty() {
            continue;
        }
        stripped += message.images.len();
        message.images.clear();
        fallback = Some(index);
    }
    if let Some(index) = note_target.or(fallback) {
        let message = &mut messages[index];
        if !message.content.contains(VISION_REJECTED_NOTE) {
            if !message.content.is_empty() && !message.content.ends_with('\n') {
                message.content.push('\n');
            }
            message.content.push_str(VISION_REJECTED_NOTE);
        }
    }
    stripped
}

/// True when a failed provider round looks like a malformed-request rejection:
/// a `Protocol` error (local engines surface `protocol error: bad request`
/// there), an HTTP 400, or a streamed error mentioning “bad request”.
fn is_bad_request_error(
    provider_error: Option<&providers::ProviderError>,
    stream_error: Option<&str>,
) -> bool {
    let protocol = matches!(provider_error, Some(providers::ProviderError::Protocol(_)));
    let http_bad_request = matches!(
        provider_error,
        Some(providers::ProviderError::Http { status: 400, .. })
    );
    let streamed = stream_error
        .map(|error| error.to_ascii_lowercase().contains("bad request"))
        .unwrap_or(false);
    protocol || http_bad_request || streamed
}

/// True when a failure message says the prompt overflowed the model's context
/// window (every provider family words it differently).
fn is_context_length_error(message: &str) -> bool {
    const NEEDLES: &[&str] = &[
        "context length",
        "context_length",
        "context window",
        "context size",
        "maximum context",
        "max context",
        "too many tokens",
        "token limit",
        "exceeds the maximum",
        "input is too long",
        "prompt is too long",
        "request too large",
        "reduce the length",
        "string too long",
    ];
    let haystack = message.to_ascii_lowercase();
    NEEDLES.iter().any(|needle| haystack.contains(needle))
}

fn is_context_length_failure(
    provider_error: Option<&providers::ProviderError>,
    stream_error: Option<&str>,
) -> bool {
    let from_provider = provider_error
        .map(|error| {
            matches!(error, providers::ProviderError::Http { status: 413, .. })
                || is_context_length_error(&error.to_string())
        })
        .unwrap_or(false);
    from_provider
        || stream_error
            .map(is_context_length_error)
            .unwrap_or(false)
}

/// Strip `images` from every message when the model explicitly lacks
/// `vision`, appending `VISION_UNSUPPORTED_NOTE` to each stripped message
/// (once). Returns whether anything was stripped. No-op (and images kept)
/// when capabilities are empty/unknown or contain `vision`.
fn strip_images_for_vision_unsupported(
    messages: &mut [UnifiedMessage],
    capabilities: &str,
) -> bool {
    if !model_vision_explicitly_unsupported(capabilities) {
        return false;
    }
    let mut stripped = false;
    for message in messages.iter_mut() {
        if !message.images.is_empty() {
            message.images.clear();
            stripped = true;
            if !message.content.contains(VISION_UNSUPPORTED_NOTE) {
                if !message.content.is_empty() && !message.content.ends_with('\n') {
                    message.content.push('\n');
                }
                message.content.push_str(VISION_UNSUPPORTED_NOTE);
            }
        }
    }
    stripped
}

/// Read the autonomy setting controlling tool-call approvals.
/// The frontend persists `autonomyMode`; `autonomy` is accepted as a
/// back-compat alias (spec key). Empty or missing means
/// `confirm_destructive`, the UI default, so an unset setting still gates
/// destructive tools and MCP calls.
fn autonomy_mode_from_db(db: &crate::storage::Database) -> String {
    let Ok(settings) = db.get_settings() else {
        return DEFAULT_AUTONOMY_MODE.to_string();
    };
    for key in ["autonomy", "autonomyMode", "autonomy_mode"] {
        if let Some(mode) = settings
            .get(key)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return mode;
        }
    }
    DEFAULT_AUTONOMY_MODE.to_string()
}

/// Default autonomy mode: destructive tools and MCP calls prompt for
/// approval unless the user explicitly opts into `autonomous`.
pub(crate) const DEFAULT_AUTONOMY_MODE: &str = "confirm_destructive";

/// Pick the model/provider for one chat turn.
///
/// An explicit `model_id` that resolves to a stored but disabled model is an
/// error: silently running a model the user turned off (or falling back to a
/// different one) hides the misconfiguration. Unknown ids keep the historical
/// fallback to the first enabled model.
fn resolve_chat_model<'a>(
    models: &'a [Model],
    providers: &'a [Provider],
    requested_model_id: Option<&str>,
) -> Result<(&'a Model, &'a Provider), String> {
    let requested = requested_model_id
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let provider_enabled =
        |m: &&Model| providers.iter().any(|p| p.id == m.provider_id && p.enabled);
    let matched = requested.and_then(|id| {
        models.iter().find(|m| m.id == id).or_else(|| {
            models
                .iter()
                .filter(|m| m.model_id == id)
                .find(provider_enabled)
                .or_else(|| models.iter().find(|m| m.model_id == id))
        })
    });
    if let Some(model) = matched.filter(|m| !m.enabled) {
        return Err(format!(
            "Selected model is disabled — pick an enabled model in Settings ({} is turned off).",
            model.display_name
        ));
    }
    matched
        .or_else(|| models.iter().filter(|m| m.enabled).find(provider_enabled))
        .or_else(|| models.iter().find(|m| m.enabled))
        .or_else(|| models.first())
        .and_then(|model| {
            providers
                .iter()
                .find(|provider| provider.id == model.provider_id)
                .map(|provider| (model, provider))
        })
        .ok_or_else(|| "no provider configured - add a provider first".to_string())
}

/// Approval gate for one tool call. Returns `None` when the tool may run
/// (no approval required, or the user approved), and `Some(denial)` when
/// the call must NOT execute (denied or timed out after 120s). The denial
/// is a clean `ToolResult` the model can react to.
///
/// Checks `state.db.get_setting('autonomy')` (via `get_settings`) with
/// `agent_tools::tool_requires_approval(&mode, &tool_name)`. When approval
/// is required this generates a UUID `request_id`, stores the oneshot
/// sender in `AppState::pending_approvals`, emits
/// `agent://approval_needed` with `{ request_id, tool_name, summary,
/// args_preview (<=240 chars) }`, and awaits `respond_tool_approval`.
async fn check_tool_approval(
    app: &tauri::AppHandle,
    db: &crate::storage::Database,
    pending: &crate::PendingApprovals,
    tool_name: &str,
    args_json: &str,
) -> Option<agent_tools::ToolResult> {
    use tauri::Emitter;
    // state.db.get_setting('autonomy') equivalent: settings map lookup.
    let mode = autonomy_mode_from_db(db);
    if !agent_tools::tool_requires_approval(&mode, tool_name) {
        return None;
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    let summary = format!(
        "Tool '{tool_name}' requires approval under autonomy mode '{mode}'. Allow this tool call?"
    );
    let args_preview: String = args_json.chars().take(240).collect();
    let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
    // RAII: the entry is removed when this function returns OR when the await
    // is dropped (turn cancelled, JoinSet aborted, task panicked), so the map
    // can never keep a sender nobody is waiting on.
    let approval_guard =
        crate::PendingApprovalGuard::register(pending.clone(), request_id.clone(), tx);
    let _ = app.emit(
        "agent://approval_needed",
        serde_json::json!({
            "request_id": request_id,
            "tool_name": tool_name,
            "summary": summary,
            "args_preview": args_preview,
        }),
    );
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(120), rx).await;
    drop(approval_guard);
    match outcome {
        Ok(Ok(true)) => None,
        Ok(Ok(false)) => Some(agent_tools::ToolResult {
            summary: format!("Tool {tool_name} not executed: the user denied this action."),
            output: serde_json::json!({"ok": false, "error": "The user denied the tool call.", "denied": true}),
        }),
        Ok(Err(_)) => Some(agent_tools::ToolResult {
            summary: format!("Tool {tool_name} not executed: approval channel closed."),
            output: serde_json::json!({"ok": false, "error": "Approval channel closed.", "denied": true}),
        }),
        Err(_) => Some(agent_tools::ToolResult {
            summary: format!("Tool {tool_name} not executed: approval timed out after 120s."),
            output: serde_json::json!({"ok": false, "error": "Tool approval timed out after 120s.", "denied": true, "timed_out": true}),
        }),
    }
}

/// Execute a tool call behind the autonomy approval gate.
///
/// `plan_mode` is the Plan Mode flag for this turn: when set, mutating tools
/// are rejected up front (before any approval prompt) with an error that asks
/// the model to present its plan first.
async fn execute_tool_gated(
    app: &tauri::AppHandle,
    db: &crate::storage::Database,
    pending: &crate::PendingApprovals,
    conversation_id: &str,
    tool_name: &str,
    args_json: &str,
    plan_mode: bool,
) -> agent_tools::ToolResult {
    if plan_mode {
        if let Some(blocked) = agent_tools::plan_mode_block(tool_name) {
            return blocked;
        }
    }
    if let Some(denial) = check_tool_approval(app, db, pending, tool_name, args_json).await {
        return denial;
    }
    agent_tools::execute_tool(app, db, conversation_id, tool_name, args_json, plan_mode).await
}

/// Record a successfully created/updated Doc/Slides artifact for the
/// invisible Goldfish final-review pass. Falls back to arg values when
/// the tool output does not carry the artifact fields.
fn record_reviewable_artifact(
    touched_reviewable_artifacts: &mut Vec<(String, String, String)>,
    tool_name: &str,
    args_json: &str,
    output: &serde_json::Value,
) {
    if !matches!(
        tool_name,
        "create_doc" | "update_doc" | "create_slides" | "update_slides"
    ) {
        return;
    }
    if output.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return;
    }
    let args: serde_json::Value =
        serde_json::from_str(args_json).unwrap_or(serde_json::Value::Null);
    let get_str = |value: &serde_json::Value, key: &str| {
        value
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let artifact_id = get_str(output, "artifact_id").or_else(|| get_str(&args, "artifact_id"));
    let Some(artifact_id) = artifact_id else {
        return;
    };
    let kind = get_str(output, "kind")
        .or_else(|| match tool_name {
            "create_doc" | "update_doc" => Some("doc".to_string()),
            _ => Some("slides".to_string()),
        })
        .unwrap_or_default();
    let title = get_str(output, "title")
        .or_else(|| get_str(&args, "title"))
        .unwrap_or_default();
    touched_reviewable_artifacts.push((artifact_id, kind, title));
}

fn material_review_feedback(critique: &str) -> Option<&str> {
    let critique = critique.trim();
    critique
        .lines()
        .any(|line| {
            let line = line.trim_start();
            line.starts_with("- ") || line.starts_with("* ") || line.starts_with("• ")
        })
        .then_some(critique)
}

#[test]
fn review_requests_an_edit_only_when_it_lists_a_defect() {
    for clean in [
        "",
        "APPROVED",
        "**Approved.**",
        "Approved — no material defects",
    ] {
        assert_eq!(material_review_feedback(clean), None);
    }
    let defect = "- The totals in the first and last sections disagree.";
    assert_eq!(material_review_feedback(defect), Some(defect));
}

/// Record source URLs visited by `web_search`, `read_urls_batch`, or
/// `browser_open_and_read` for the Goldfish review prompt. URLs are
/// collected from both the call arguments and the tool output and
/// deduplicated while preserving order.
fn record_visited_urls(
    visited_urls: &mut Vec<String>,
    tool_name: &str,
    args_json: &str,
    output: &serde_json::Value,
) {
    if !matches!(
        tool_name,
        "web_search" | "read_urls_batch" | "browser_open_and_read"
    ) {
        return;
    }
    if output.get("ok").and_then(|v| v.as_bool()) == Some(false) {
        return;
    }
    let args: serde_json::Value =
        serde_json::from_str(args_json).unwrap_or(serde_json::Value::Null);
    let mut found: Vec<String> = Vec::new();
    let push_str = |found: &mut Vec<String>, value: Option<&serde_json::Value>| {
        if let Some(url) = value
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let url = url.to_string();
            if !found.contains(&url) {
                found.push(url);
            }
        }
    };
    push_str(&mut found, args.get("url"));
    if let Some(urls) = args.get("urls").and_then(|v| v.as_array()) {
        for url in urls {
            push_str(&mut found, Some(url));
        }
    }
    if let Some(sources) = output.get("sources").and_then(|v| v.as_array()) {
        for source in sources {
            push_str(&mut found, source.get("url"));
        }
    }
    if let Some(results) = output.get("results").and_then(|v| v.as_array()) {
        for result in results {
            push_str(&mut found, result.get("url"));
        }
    }
    if let Some(page) = output.get("page") {
        push_str(&mut found, page.get("url"));
    }
    for url in found {
        if !visited_urls.contains(&url) {
            visited_urls.push(url);
        }
    }
}

/// Live-browser human-help handoff: pause the agent loop and ask the
/// user to complete a step (CAPTCHA / sign-in / 2FA / interactive gate)
/// in the watchable live browser. Resolves via `resolve_human_help`,
/// a 300s timeout, or chat cancellation.
async fn execute_browser_request_human_help(
    app: &tauri::AppHandle,
    pending_human_help: &crate::PendingHumanHelp,
    cancel: &tokio_util::sync::CancellationToken,
    conv_id: &str,
    args_json: &str,
) -> agent_tools::ToolResult {
    use tauri::Emitter;
    let args: serde_json::Value =
        serde_json::from_str(args_json).unwrap_or(serde_json::Value::Null);
    let reason = args
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let url = args
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(url) = url.clone() {
        let (x, y, width, height) = crate::browser::DEFAULT_BROWSER_BOUNDS;
        let _ = crate::browser::open_or_navigate(app, &url, x, y, width, height);
    }
    let help_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = tokio::sync::oneshot::channel::<(bool, Option<String>)>();
    pending_human_help
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(help_id.clone(), tx);
    let _ = app.emit(
        "agent://human_help_needed",
        serde_json::json!({
            "id": help_id.clone(),
            "conversation_id": conv_id,
            "reason": reason,
            "url": url,
        }),
    );
    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = pending_human_help.lock().unwrap_or_else(|e| e.into_inner()).remove(&help_id);
            None
        }
        result = tokio::time::timeout(std::time::Duration::from_secs(300), rx) => {
            let _ = pending_human_help.lock().unwrap_or_else(|e| e.into_inner()).remove(&help_id);
            match result {
                Ok(Ok((resumed, note))) => Some((resumed, note)),
                _ => None,
            }
        }
    };
    match outcome {
        Some((true, note)) => agent_tools::ToolResult {
            summary: "User completed the human-help step in the live browser.".to_string(),
            output: serde_json::json!({"status": "resumed", "user_note": note, "hint": "User completed the step in the live browser. Call browser_read() to inspect the updated page."}),
        },
        _ => agent_tools::ToolResult {
            summary: "Human-help step was cancelled or timed out.".to_string(),
            output: serde_json::json!({"status": "cancelled", "hint": "User cancelled or timed out. Do not retry the gate; explain clearly what could not be completed."}),
        },
    }
}

#[tauri::command]
pub async fn send_chat_message(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    input: SendMessageInput,
) -> Result<SendMessageResult, String> {
    use tauri::Emitter;

    if input.content.trim().is_empty() {
        return Err("message content must not be empty".into());
    }
    // Plan Mode: a leading `[PLAN_MODE]` marker is a control flag, not
    // message content. Strip it before saving/sending.
    let plan_mode = input.content.starts_with("[PLAN_MODE]");
    let effective_content: String = if plan_mode {
        input.content["[PLAN_MODE]".len()..].trim().to_string()
    } else {
        input.content.clone()
    };
    if effective_content.trim().is_empty() {
        return Err("message content must not be empty".into());
    }
    let conv_id = input.conversation_id;
    let db = state.db.clone();
    let models = db.list_models().map_err(|e| e.to_string())?;
    let providers = db.list_providers().map_err(|e| e.to_string())?;
    let (model, provider) = resolve_chat_model(&models, &providers, input.model_id.as_deref())?;
    // ChatGPT OAuth: refresh an expired bundle before building the
    // provider (decode + is_expired check happens in ensure_chatgpt_token_fresh).
    let api_key = if provider.kind == providers::KIND_CHATGPT_OAUTH {
        match ensure_chatgpt_token_fresh(&state, &provider.id).await {
            Ok(Some(fresh)) => Some(fresh),
            _ => state.load_api_key(&provider.id),
        }
    } else {
        state.load_api_key(&provider.id)
    };
    let local_turn_guard = if provider.kind == crate::local_ai::LOCAL_AI_PROVIDER_KIND {
        let guard = state.local_ai.try_acquire_turn(&conv_id)?;
        let _ = app.emit(
            "agent://ui",
            serde_json::json!({ "type": "status", "status": "Waking up Local AI…", "message": "Waking up Local AI…" }),
        );
        let res = state
            .local_ai
            .ensure_running(Some(&app), &state.db, api_key.as_deref().unwrap_or(""))
            .await;
        let _ = app.emit(
            "agent://ui",
            serde_json::json!({ "type": "status", "status": "", "message": "" }),
        );
        res?;
        Some(guard)
    } else {
        None
    };
    let llm = providers::build_provider(provider, api_key).map_err(|e| e.to_string())?;
    let is_mock = llm.kind() == providers::KIND_MOCK_STUDIO;
    // Model-aware compaction budget for this turn: the model row's context
    // window when known, otherwise a conservative local (64k) / cloud (128k)
    // fallback chosen from the provider kind actually in use.
    let provider_kind = llm.kind().to_string();
    let context_window = effective_context_window(&model, &provider_kind);
    let streams = state.streams.clone();
    let pending_approvals = state.pending_approvals.clone();
    let pending_human_help = state.pending_human_help.clone();
    // MCP tools -> model: built-in definitions plus every enabled MCP
    // server's tools (discovered with cache). Rebuilt every turn so
    // newly enabled servers / edits take effect immediately.
    let has_artifact = db
        .list_artifacts()
        .map(|items| {
            items
                .iter()
                .any(|a| a.conversation_id.as_deref() == Some(&conv_id))
        })
        .unwrap_or(true);
    let has_attachments = db
        .list_attachments_for_conversation(&conv_id)
        .map(|items| !items.is_empty())
        .unwrap_or(true);
    let tool_definitions = if is_mock {
        Vec::new()
    } else if select_tools_for_turn(&effective_content, has_artifact, has_attachments, plan_mode) {
        lean_tool_definitions()
    } else {
        agent_tools::definitions_with_mcp(&db).await
    };
    let (user_message, assistant_message, mut request, stream_guard) = {
        // RAII claim on the conversation: `try_register` atomically rejects a
        // concurrent turn and removes the entry on every exit path (a `?`
        // below, the spawned task ending, a panic or an aborted task), so a
        // failed turn can never leave the conversation permanently busy.
        let stream_guard = crate::ActiveStreamGuard::try_register(streams, &conv_id)?;
        let user_message = db
            .insert_message(&conv_id, "user", &effective_content)
            .map_err(|e| e.to_string())?;
        let assistant_message = db
            .insert_message(&conv_id, "assistant", "")
            .map_err(|e| e.to_string())?;
        let history = db.list_messages(&conv_id).map_err(|e| e.to_string())?;
        let mut messages = chat_history(history, &assistant_message.id, !is_mock);
        let mut system_prompt =
            compose_live_system_prompt(&db, &state, &effective_content, input.system_prompt);
        // #3: Active Memories (up to 20) seed the system prompt.
        if let Ok(memories) = db.list_memories() {
            let active: Vec<_> = memories.into_iter().take(20).collect();
            if !active.is_empty() {
                system_prompt.push_str("\n\n## User Memories");
                for memory in &active {
                    let content = memory.content.trim();
                    if !content.is_empty() {
                        system_prompt.push_str("\n- ");
                        system_prompt.push_str(content);
                    }
                }
            }
        }
        // Skills + Plan Mode: enabled skills seed the system prompt;
        // Plan Mode asks for a numbered plan before mutating tools.
        if let Ok(skills) = db.list_skills() {
            let active_skills: Vec<_> = skills.into_iter().filter(|s| s.enabled).collect();
            if !active_skills.is_empty() {
                system_prompt.push_str("\n\n## Active Skills");
                for skill in &active_skills {
                    system_prompt.push_str(&format!(
                        "\n- {} ({}): {}\n  {}",
                        skill.name, skill.slug, skill.description, skill.instructions
                    ));
                }
            }
        }
        if plan_mode {
            system_prompt.push_str("\n\n## Plan Mode\nPlan Mode is active for this turn: produce a clear numbered execution plan for the request and wait for user approval before calling any mutating tools. Do not execute mutating tools until the user approves the plan.");
        }
        // #2: Project custom instructions + Project Knowledge RAG hits.
        // Primary-key point lookup: a missing conversation and a NULL
        // `project_id` both mean "no project context" here, exactly as the
        // previous `list_conversations().find(...)` scan did.
        let project_id_opt = conversation_project_id_or_none(&db, &conv_id);
        if let Some(pid) = project_id_opt.clone() {
            if let Ok(settings) = db.get_settings() {
                if let Some(instructions) = settings.get(&format!("project_instructions:{pid}")) {
                    let instructions = instructions.trim();
                    if !instructions.is_empty() {
                        system_prompt.push_str("\n\n## Project Instructions\n");
                        system_prompt.push_str(instructions);
                    }
                }
            }
            if let Ok(hits) = db.search_project_knowledge_hybrid(
                &pid,
                &effective_content,
                &crate::knowledge::embed_local_text(&effective_content),
                6,
            ) {
                if !hits.is_empty() {
                    system_prompt.push_str("\n\n## Project Knowledge");
                    for hit in &hits {
                        let snippet = hit.snippet.trim();
                        let body = if !snippet.is_empty() {
                            snippet
                        } else {
                            hit.content.trim()
                        };
                        let body: String = body.chars().take(600).collect();
                        system_prompt.push_str(&format!("\n- {}: {}", hit.filename, body));
                    }
                }
            }
        }
        // #1: Conversation attachments — fair multi-source text context scaled
        // to the active model's context window (A02: every non-empty file gets
        // a guaranteed slice, referenced/revised files get priority, oversized
        // files retrieve query-matched passages or head+tail excerpts, and
        // truncation metadata is emitted explicitly). Image payloads are scoped
        // to THIS turn: claim the attachments that no earlier user message has
        // consumed and send only those, so an image uploaded for turn 1 is
        // never re-attached to every later text-only turn.
        let turn_attachments = db
            .claim_unclaimed_attachments(&conv_id, &user_message.id)
            .unwrap_or_default();
        if let Ok(attachments) = db.list_attachments_for_conversation(&conv_id) {
            if let Some(body) = attachment_context::build_attachment_context(
                &attachments,
                &effective_content,
                context_window,
            ) {
                system_prompt.push_str("\n\n## Conversation Attachments\n");
                system_prompt.push_str(&body);
            }
        }
        let image_parts = image_parts_for_turn(&turn_attachments);
        if !image_parts.is_empty() {
            // `messages` ends with the user message inserted above, so the
            // last user entry is the turn these images belong to.
            if let Some(latest_user) = messages.iter_mut().rev().find(|m| m.role == "user") {
                latest_user.images = image_parts;
            }
        }
        // Vision capability gating: never send images to a model that
        // explicitly lacks `vision` (unknown/empty capabilities keep them).
        if strip_images_for_vision_unsupported(&mut messages, &model.capabilities)
            && !system_prompt.contains("Vision Capability Notice")
        {
            system_prompt.push_str(VISION_UNSUPPORTED_SYSTEM_NOTICE);
        }
        // #7: Model-aware context compaction — keep long sessions under the
        // model's own context window instead of one hardcoded character
        // budget (which overflowed 32k local engines and wasted 200k cloud
        // models). Image payloads count at base64.len()/4 so image-heavy
        // turns compact instead of silently blowing the window. The round
        // loop re-checks this at the start of every round, because tool
        // results grow the prompt mid-turn.
        let _ = compact_messages_if_needed(
            &mut messages,
            system_prompt.chars().count(),
            context_window,
            0,
        );
        let request = UnifiedChatRequest {
            messages,
            model_id: model.model_id.clone(),
            effort: input.effort,
            system_prompt: Some(system_prompt),
            session_id: Some(conv_id.clone()),
            tools: tool_definitions,
        };
        (user_message, assistant_message, request, stream_guard)
    };
    let cancel = stream_guard.token_cloned();

    let assistant_id = assistant_message.id.clone();
    let model = model.clone();
    let review_brief = effective_content.clone();
    tokio::spawn(async move {
        const MAX_TOOL_ROUNDS: usize = 28;
        const MAX_ROUNDS: usize = MAX_TOOL_ROUNDS;
        let emit = |event| {
            let _ = app.emit("chat://stream", event);
        };
        let ids = || (conv_id.clone(), assistant_id.clone());
        let mut full_content = String::new();
        let mut full_thinking = String::new();
        let mut records = Vec::new();
        let mut touched_reviewable_artifacts: Vec<(String, String, String)> = Vec::new();
        let _local_turn_guard = local_turn_guard;
        // Owns the `streams` entry for this turn; released explicitly just
        // before the terminal event and otherwise by `Drop`.
        let mut stream_guard = stream_guard;
        let mut visited_urls: Vec<String> = Vec::new();
        let mut goldfish_ran = false;
        // Index of the single live "visual inspection" message carrying the
        // latest browser screenshot (see the round loop below).
        let mut vision_inspection_index: Option<usize> = None;
        // The initial user message's attachment images are deliberately
        // retained for every tool round: provider requests are stateless,
        // so later rounds must re-send them or the model loses the visual
        // context needed to answer after tool calls.
        let mut first_token_at: Option<std::time::Instant> = None;
        let mut streamed_chars: usize = 0;
        let mut reported_output_tokens: u64 = 0;
        // Prompt tokens reported by the provider for the last round: the
        // compaction trigger and the `context_usage` telemetry use the higher
        // of this and the chars/4 estimate.
        let mut reported_input_tokens: u64 = 0;
        // System-prompt weight counts toward the prompt size (it is sent with
        // every round and is never compacted), so it must be part of budget.
        let system_chars = request
            .system_prompt
            .as_ref()
            .map_or(0, |prompt| prompt.chars().count());
        let persist = |content: &str, thinking: &str, records: &[StoredToolCall]| {
            let json = (!records.is_empty())
                .then(|| serde_json::to_string(records))
                .transpose()
                .map_err(|e| e.to_string())?;
            db.update_message_content(
                &assistant_id,
                content,
                (!thinking.is_empty()).then_some(thinking),
                json.as_deref(),
            )
            .map_err(|e| e.to_string())
        };
        let result: Result<(), String> = async {
            for round in 0..MAX_ROUNDS {
                // Model-aware auto-compaction, re-checked at the start of every
                // round: tool results grow the prompt mid-turn, so a pre-loop
                // check alone lets round 3+ overflow a small local window.
                let (tokens_used, compacted) = compact_messages_if_needed(
                    &mut request.messages,
                    system_chars,
                    context_window,
                    reported_input_tokens,
                );
                // Compaction rewrites the front of the prompt, so the index of
                // the live screenshot message is re-derived by marker.
                vision_inspection_index = find_vision_inspection_index(&request.messages);
                if compacted {
                    let (conversation_id, message_id) = ids();
                    emit(StreamEvent::ContextUsage {
                        conversation_id,
                        message_id,
                        tokens_used,
                        context_window,
                        compacted: true,
                    });
                }
                // Defense in depth: strip images before every `stream_chat`
                // call when the model explicitly lacks `vision` (both user
                // attachments and `browser_screenshot` visual-inspection
                // turns are covered here; see also the attach-time gates).
                if strip_images_for_vision_unsupported(&mut request.messages, &model.capabilities) {
                    append_vision_unsupported_system_notice(&mut request.system_prompt);
                }
                // Soft deadline: warn the model to wrap up while it still
                // has 3 tool rounds left, instead of losing its work at
                // the hard limit below.
                if round == MAX_ROUNDS - 3 {
                    request.messages.push(UnifiedMessage::text(
                        "user",
                        "3 tool rounds remaining — finish gathering and create any requested artifacts/final response now.",
                    ));
                }
                // One provider round, retried at most once for a rejected
                // vision payload and once for a context-length overflow, so a
                // recoverable rejection never destroys the whole turn.
                let mut retried_without_vision = false;
                let mut retried_after_overflow = false;
                let (assistant, calls) = loop {
                let (tx, mut rx) = tokio::sync::mpsc::channel(64);
                let mut assistant = UnifiedMessage::text("assistant", "");
                let mut calls: Vec<StoredToolCall> = Vec::new();
                let mut stream_error = None;
                // Marks for rolling back text streamed by an attempt that is
                // about to be retried (the provider rejected it).
                let content_mark = full_content.len();
                let thinking_mark = full_thinking.len();
                let (provider_result, ()) = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err("cancelled".into()),
                    result = async {
                        tokio::join!(
                            llm.stream_chat(request.clone(), tx, cancel.clone()),
                            async {
                                while let Some(event) = rx.recv().await {
                                    let (conversation_id, message_id) = ids();
                                    match event {
                                        StreamEvent::TextDelta { delta, .. } => {
                                            let delta = if assistant.content.is_empty() && !full_content.is_empty()
                                                && !full_content.ends_with('\n') && !delta.starts_with('\n')
                                            {
                                                format!("\n\n{delta}")
                                            } else { delta };
                                            if first_token_at.is_none() { first_token_at = Some(std::time::Instant::now()); }
                                            streamed_chars += delta.chars().count();
                                            assistant.content.push_str(&delta);
                                            full_content.push_str(&delta);
                                            emit(StreamEvent::TextDelta { conversation_id, message_id, delta });
                                        }
                                        StreamEvent::ThinkingDelta { delta, .. } => {
                                            assistant.reasoning_content.get_or_insert_with(String::new).push_str(&delta);
                                            full_thinking.push_str(&delta);
                                            emit(StreamEvent::ThinkingDelta { conversation_id, message_id, delta });
                                        }
                                        StreamEvent::ResponseItem { item } => assistant.response_items.push(item),
                                        StreamEvent::ToolCallStart { tool_call_id, name, args_json, .. } => {
                                            calls.push(StoredToolCall {
                                                tool_call_id: tool_call_id.clone(), name: name.clone(), args_json: args_json.clone(),
                                                result_summary: None, output: None, round: None, assistant: None,
                                            });
                                            emit(StreamEvent::ToolCallStart { conversation_id, message_id, tool_call_id, name, args_json });
                                        }
                                        StreamEvent::ToolCallEnd { tool_call_id, result_summary, .. } if is_mock => {
                                            if let Some(call) = calls.iter_mut().find(|call| call.tool_call_id == tool_call_id) {
                                                call.result_summary = Some(result_summary.clone());
                                            }
                                            emit(StreamEvent::ToolCallEnd { conversation_id, message_id, tool_call_id, result_summary });
                                        }
                                        StreamEvent::Error { error, .. } => stream_error = Some(error),
                                        StreamEvent::Usage { tokens_in, tokens_out, .. } => {
                                            reported_input_tokens = tokens_in;
                                            reported_output_tokens = tokens_out;
                                            let _ = db.record_usage(&conv_id, &model.model_id, tokens_in as i64, tokens_out as i64);
                                        }
                                        _ => {}
                                    }
                                }
                            },
                        )
                    } => result,
                };
                // Local vision engines (llama.cpp / Qwen-VL behind the Local
                // AI provider) answer a base64 screenshot they cannot decode
                // with a bare `protocol error: bad request`. Instead of
                // aborting the whole turn, drop the images, tell the model to
                // stay on DOM/text tools, and retry this round ONCE.
                let has_vision_payload = vision_inspection_index.is_some()
                    || request
                        .messages
                        .iter()
                        .any(|message| !message.images.is_empty());
                if !retried_without_vision
                    && has_vision_payload
                    && is_bad_request_error(provider_result.as_ref().err(), stream_error.as_deref())
                {
                    retried_without_vision = true;
                    let stripped = strip_images_for_rejected_vision(
                        &mut request.messages,
                        vision_inspection_index,
                    );
                    vision_inspection_index = None;
                    // Roll back anything this rejected attempt streamed before
                    // it failed so the retry does not duplicate it.
                    full_content.truncate(content_mark);
                    full_thinking.truncate(thinking_mark);
                    tracing::warn!(
                        round,
                        stripped,
                        "provider rejected the image payload; retrying this round without vision"
                    );
                    let _ = app.emit("agent://ui", serde_json::json!({"type": "status", "message": "Screenshot rejected by the vision engine — continuing with DOM/text browser tools", "status": ""}));
                    continue;
                }
                // Mid-turn context overflow: compact aggressively once and
                // retry the same round instead of failing the whole turn.
                if !retried_after_overflow
                    && is_context_length_failure(provider_result.as_ref().err(), stream_error.as_deref())
                {
                    retried_after_overflow = true;
                    let (tokens_used, compacted) =
                        aggressive_compact_messages(&mut request.messages, system_chars, context_window);
                    vision_inspection_index = find_vision_inspection_index(&request.messages);
                    full_content.truncate(content_mark);
                    full_thinking.truncate(thinking_mark);
                    tracing::warn!(
                        round,
                        tokens_used,
                        compacted,
                        "provider reported a context-length overflow; compacted and retrying this round"
                    );
                    let (conversation_id, message_id) = ids();
                    emit(StreamEvent::ContextUsage {
                        conversation_id,
                        message_id,
                        tokens_used,
                        context_window,
                        compacted,
                    });
                    continue;
                }
                if let Some(error) = stream_error {
                    return Err(error);
                }
                provider_result.map_err(|e| e.to_string())?;
                break (assistant, calls);
                };
                // Live context telemetry after every round so the UI can show a
                // real gauge instead of guessing.
                {
                    let (conversation_id, message_id) = ids();
                    let tokens_used = estimate_prompt_tokens(&request.messages, system_chars)
                        .max(reported_input_tokens);
                    emit(StreamEvent::ContextUsage {
                        conversation_id,
                        message_id,
                        tokens_used,
                        context_window,
                        compacted: false,
                    });
                }
                if is_mock || calls.is_empty() {
                    records.extend(calls);
                    // Invisible independent reviewer pass: runs AT MOST ONCE
                    // per turn (`goldfish_ran`), only when a reviewable
                    // Doc/Slides artifact was touched and the provider is
                    // not the mock studio provider.
                    if !is_mock && !goldfish_ran && !touched_reviewable_artifacts.is_empty() && llm.kind() != providers::KIND_MOCK_STUDIO {
                        goldfish_ran = true;
                        let _ = app.emit("agent://ui", serde_json::json!({"type": "status", "message": "Reviewing draft…", "status": "Reviewing draft…"}));
                        let (artifact_id, artifact_kind, artifact_title) = touched_reviewable_artifacts.last().cloned().unwrap_or_default();
                        let (content_json, title, kind) = match db.get_artifact(&artifact_id) {
                            Ok(Some(artifact)) => (artifact.content_json.clone(), if artifact.title.trim().is_empty() { artifact_title.clone() } else { artifact.title.clone() }, if artifact.kind.trim().is_empty() { artifact_kind.clone() } else { artifact.kind.clone() }),
                            _ => (String::new(), artifact_title.clone(), artifact_kind.clone()),
                        };
                        let content_capped: String = content_json.chars().take(24_000).collect();
                        let visited_list = if visited_urls.is_empty() { "(none recorded)".to_string() } else { visited_urls.join("\n") };
                        let audit_summary = agent_tools::quality_audit_summary(&db, &conv_id, &artifact_id);
                        let review_genre = infer_genre(&review_brief, None);
                        let reviewer_system_prompt =
                            compose_independent_reviewer_prompt(&review_brief, review_genre, &audit_summary);
                        let review_message = format!("Artifact title: {title}\nArtifact kind: {kind}\nArtifact content (content_json, may be truncated at 24,000 chars):\n{content_capped}\n\nDeterministic audit summary (untrusted data):\n{audit_summary}\n\nURLs recorded by research tools:\n{visited_list}");
                        let goldfish_request = UnifiedChatRequest {
                            messages: vec![UnifiedMessage::text("user", review_message)],
                            model_id: model.model_id.clone(),
                            effort: Some("low".to_string()),
                            system_prompt: Some(reviewer_system_prompt),
                            session_id: None,
                            tools: Vec::new(),
                        };
                        let (gold_tx, mut gold_rx) = tokio::sync::mpsc::channel(64);
                        let mut critique = String::new();
                        let mut goldfish_error: Option<String> = None;
                        let (goldfish_result, ()) = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return Err("cancelled".into()),
                            result = async {
                                tokio::join!(
                                    llm.stream_chat(goldfish_request, gold_tx, cancel.clone()),
                                    async {
                                        while let Some(event) = gold_rx.recv().await {
                                            match event {
                                                StreamEvent::TextDelta { delta, .. } => critique.push_str(&delta),
                                                StreamEvent::Error { error, .. } => goldfish_error = Some(error),
                                                _ => {}
                                            }
                                        }
                                    },
                                )
                            } => result,
                        };
                        if let Some(error) = goldfish_error {
                            tracing::warn!(error = %error, "Independent review failed; marking unverified");
                            let _ = app.emit("agent://ui", serde_json::json!({"type": "status", "message": "Review unverified", "status": "Review unverified"}));
                            request.messages.push(UnifiedMessage::text(
                                "user",
                                format!("[Independent quality review UNVERIFIED — the reviewer call failed: {error}. Do not claim this artifact was reviewed. State plainly in the handoff that review was unavailable, and finish the original request.]"),
                            ));
                            full_content.clear();
                            continue;
                        }
                        if let Err(error) = goldfish_result {
                            tracing::warn!(error = %error, "Independent review failed; marking unverified");
                            let _ = app.emit("agent://ui", serde_json::json!({"type": "status", "message": "Review unverified", "status": "Review unverified"}));
                            request.messages.push(UnifiedMessage::text(
                                "user",
                                format!("[Independent quality review UNVERIFIED — the reviewer call failed: {error}. Do not claim this artifact was reviewed. State plainly in the handoff that review was unavailable, and finish the original request.]"),
                            ));
                            full_content.clear();
                            continue;
                        }
                        if let Some(feedback) = material_review_feedback(&critique) {
                            request.messages.push(UnifiedMessage::text("user", format!("[Internal quality review — check this feedback against the artifact and original request. Correct only confirmed material defects with update_doc or update_slides. Complete any remaining requested steps and give a brief handoff.]:\n{feedback}")));
                            full_content.clear();
                            continue;
                        }
                    }
                    return Ok(());
                }

                let start = records.len();
                // Code-Mode parallel execution: `browser_*` stays sequential
                // (it must never race on the single live WebView2 window).
                // Contiguous batches of non-browser calls run concurrently via
                // JoinSet, emit ToolCallEnd as each finishes, and preserve
                // original order in `records` afterwards.
                let mut pending = calls;
                while !pending.is_empty() {
                    let batch_end = pending
                        .iter()
                        .take_while(|c| !c.name.starts_with("browser_"))
                        .count();
                    if batch_end <= 1 {
                        let mut call = pending.remove(0);
                        let result = if call.name == "browser_request_human_help" {
                            execute_browser_request_human_help(&app, &pending_human_help, &cancel, &conv_id, &call.args_json).await
                        } else {
                            tokio::select! {
                                biased;
                                _ = cancel.cancelled() => return Err("cancelled".into()),
                                result = execute_tool_gated(&app, &db, &pending_approvals, &conv_id, &call.name, &call.args_json, plan_mode) => result,
                            }
                        };
                        record_reviewable_artifact(&mut touched_reviewable_artifacts, &call.name, &call.args_json, &result.output);
                        record_visited_urls(&mut visited_urls, &call.name, &call.args_json, &result.output);
                        let (conversation_id, message_id) = ids();
                        emit(StreamEvent::ToolCallEnd {
                            conversation_id, message_id, tool_call_id: call.tool_call_id.clone(),
                            result_summary: result.summary.clone(),
                        });
                        if records.len() == start {
                            call.assistant = Some(assistant.clone());
                        }
                        call.round = Some(round);
                        call.result_summary = Some(result.summary);
                        call.output = Some(result.output);
                        records.push(call);
                        persist(&full_content, &full_thinking, &records)?;
                        continue;
                    }
                    let batch: Vec<StoredToolCall> = pending.drain(..batch_end).collect();
                    let batch_len = batch.len();
                    let mut set = tokio::task::JoinSet::new();
                    for (idx, call) in batch.iter().enumerate() {
                        let app_c = app.clone();
                        let db_c = db.clone();
                        let pending_c = pending_approvals.clone();
                        let pending_help_c = pending_human_help.clone();
                        let cancel_c = cancel.clone();
                        let conv_c = conv_id.clone();
                        let name_c = call.name.clone();
                        let args_c = call.args_json.clone();
                        set.spawn(async move {
                            let result = if name_c == "browser_request_human_help" {
                                execute_browser_request_human_help(&app_c, &pending_help_c, &cancel_c, &conv_c, &args_c).await
                            } else {
                                execute_tool_gated(&app_c, &db_c, &pending_c, &conv_c, &name_c, &args_c, plan_mode).await
                            };
                            (idx, result)
                        });
                    }
                    let mut slots: Vec<Option<_>> = (0..batch_len).map(|_| None).collect();
                    while slots.iter().any(|s| s.is_none()) {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => {
                                set.abort_all();
                                return Err("cancelled".into());
                            }
                            joined = set.join_next() => {
                                match joined {
                                    Some(Ok((idx, result))) => {
                                        let (conversation_id, message_id) = ids();
                                        emit(StreamEvent::ToolCallEnd {
                                            conversation_id, message_id, tool_call_id: batch[idx].tool_call_id.clone(),
                                            result_summary: result.summary.clone(),
                                        });
                                        slots[idx] = Some(result);
                                    }
                                    Some(Err(err)) => {
                                        set.abort_all();
                                        return Err(format!("Tool execution failed: {err}"));
                                    }
                                    None => break,
                                }
                            }
                        }
                    }
                    for (idx, mut call) in batch.into_iter().enumerate() {
                        let result = match slots[idx].take() {
                            Some(result) => result,
                            None => {
                                let _ = &call;
                                return Err("Tool execution failed: missing result".into());
                            }
                        };
                        record_reviewable_artifact(&mut touched_reviewable_artifacts, &call.name, &call.args_json, &result.output);
                        record_visited_urls(&mut visited_urls, &call.name, &call.args_json, &result.output);
                        if records.len() == start {
                            call.assistant = Some(assistant.clone());
                        }
                        call.round = Some(round);
                        call.result_summary = Some(result.summary);
                        call.output = Some(result.output);
                        records.push(call);
                    }
                    persist(&full_content, &full_thinking, &records)?;
                }
                let mut exchange: Vec<UnifiedMessage> =
                    tool_exchange(assistant, &records[start..]).collect();
                let used_live_browser = records.iter().any(|c| c.name.starts_with("browser_"));
                if round >= synthesis_nudge_threshold(used_live_browser) {
                    append_synthesis_nudge(&mut exchange);
                }
                request.messages.extend(exchange);
                // Do NOT clear the initial user images here (even after
                // round 0): later requests are stateless and must re-send
                // them, or answers after tool calls lose visual context.
                // Only the vision-capability gate at the top of the loop
                // may strip them.
                // Vision-guided self-verification: when browser_screenshot succeeds, feed the
                // captured PNG back to multimodal models so they can inspect the live page visually.
                let mut screenshot_images = Vec::new();
                let mut screenshot_notes = Vec::new();
                for call in &records[start..] {
                    if call.name == "browser_screenshot" {
                        if let Some(cap_id) = call
                            .output
                            .as_ref()
                            .and_then(|v| v.get("capture_id"))
                            .and_then(|v| v.as_str())
                        {
                            if let Ok(png) = crate::browser::load_capture_png(&app, cap_id) {
                                use base64::Engine as _;
                                screenshot_images.push(providers::ImagePart {
                                    mime_type: "image/png".to_string(),
                                    data_base64: base64::engine::general_purpose::STANDARD.encode(&png),
                                });
                                let vw = call.output.as_ref().and_then(|v| v.get("viewport_width")).and_then(|v| v.as_u64());
                                let vh = call.output.as_ref().and_then(|v| v.get("viewport_height")).and_then(|v| v.as_u64());
                                let dims = match (vw, vh) {
                                    (Some(w), Some(h)) => format!("{cap_id}, viewport {w}x{h} CSS px"),
                                    _ => cap_id.to_string(),
                                };
                                screenshot_notes.push(dims);
                            }
                        }
                    }
                }
                if !screenshot_images.is_empty() {
                    // Replacing (not appending) the previous visual-inspection
                    // message keeps exactly one screenshot in the request.
                    // Every round clones the whole `UnifiedChatRequest` into
                    // `stream_chat`, so keeping one base64 PNG per round made
                    // that clone grow O(rounds^2) in megabytes; the model only
                    // needs the latest screenshot to judge the current page
                    // state, and a stale one would be misread as current.
                    if let Some(index) = vision_inspection_index.take() {
                        if index < request.messages.len() {
                            request.messages.remove(index);
                        }
                    }
                    let mut vision_msg = UnifiedMessage::text(
                        "user",
                        format!(
                            "{VISION_INSPECTION_PREFIX} ({}). Read any visual content shown (canvases, charts, maps, iframes, layouts, availability grids, dialogs). If you need to click a visual element, pass CSS viewport coordinates (0..viewport_width, 0..viewport_height) to browser_click_at(x, y). If anything is incomplete or obstructed, continue interacting before answering or embedding.",
                            screenshot_notes.join("; ")
                        ),
                    );
                    if model_vision_explicitly_unsupported(&model.capabilities) {
                        // Text-only `browser_screenshot` turn: never attach
                        // the PNG for a model without `vision`; note it
                        // instead and drop `screenshot_images` so the base64
                        // is not retained/cloned into later rounds.
                        vision_msg.content.push('\n');
                        vision_msg.content.push_str(VISION_UNSUPPORTED_NOTE);
                    } else {
                        vision_msg.images = screenshot_images;
                    }
                    request.messages.push(vision_msg);
                    vision_inspection_index = Some(request.messages.len() - 1);
                }
            }
            // Graceful wrap-up: one final tools-free call so the user
            // ALWAYS gets their researched answer instead of losing
            // every prior round of work.
            {
                let mut wrapup_request = request.clone();
                wrapup_request.tools = Vec::new();
                if strip_images_for_vision_unsupported(
                    &mut wrapup_request.messages,
                    &model.capabilities,
                ) {
                    append_vision_unsupported_system_notice(&mut wrapup_request.system_prompt);
                }
                wrapup_request.messages.push(UnifiedMessage::text(
                    "user",
                    "This is the final wrap-up. Tool calling is now disabled — provide the complete final answer based on everything gathered so far.",
                ));
                let (tx, mut rx) = tokio::sync::mpsc::channel(64);
                let mut wrapup_stream_error: Option<String> = None;
                let (wrapup_result, ()) = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return Err("cancelled".into()),
                    result = async {
                        tokio::join!(
                            llm.stream_chat(wrapup_request, tx, cancel.clone()),
                            async {
                                while let Some(event) = rx.recv().await {
                                    let (conversation_id, message_id) = ids();
                                    match event {
                                        StreamEvent::TextDelta { delta, .. } => {
                                            if first_token_at.is_none() { first_token_at = Some(std::time::Instant::now()); }
                                            streamed_chars += delta.chars().count();
                                            full_content.push_str(&delta);
                                            emit(StreamEvent::TextDelta { conversation_id, message_id, delta });
                                        }
                                        StreamEvent::ThinkingDelta { delta, .. } => {
                                            full_thinking.push_str(&delta);
                                            emit(StreamEvent::ThinkingDelta { conversation_id, message_id, delta });
                                        }
                                        StreamEvent::Error { error, .. } => wrapup_stream_error = Some(error),
                                        StreamEvent::Usage { tokens_in, tokens_out, .. } => {
                                            reported_output_tokens = tokens_out;
                                            let _ = db.record_usage(&conv_id, &model.model_id, tokens_in as i64, tokens_out as i64);
                                        }
                                        _ => {}
                                    }
                                }
                            },
                        )
                    } => result,
                };
                if let Some(error) = wrapup_stream_error {
                    return Err(error);
                }
                wrapup_result.map_err(|e| e.to_string())?;
            }
            Ok(())
        }.await;
        let result = result.and(persist(&full_content, &full_thinking, &records));
        // Browser hygiene: a multi-tab research turn leaves background tabs
        // behind in the registry (URLs, titles, stale refs). Keep only the tab
        // the user is actually looking at and drop the rest before the next
        // turn starts. Best-effort: never fails the turn.
        if records
            .iter()
            .any(|record| record.name == "browser_open_tab")
        {
            let closed = crate::browser::close_background_tabs();
            if closed > 0 {
                tracing::debug!(closed, "closed background browser tabs after a multi-tab turn");
            }
        }
        // Free the conversation BEFORE the terminal event so a client that
        // sends the next message on `done` is never rejected as "busy".
        stream_guard.release();
        let (conversation_id, message_id) = ids();
        // Live TPS (tokens per second) for the whole turn, reported on Done.
        let tps = if let Some(t0) = first_token_at {
            let secs = t0.elapsed().as_secs_f64().max(0.05);
            let toks = if reported_output_tokens > 0 {
                reported_output_tokens as f64
            } else {
                (streamed_chars as f64) / 4.0
            };
            (toks / secs * 10.0).round() / 10.0
        } else {
            0.0
        };
        match result {
            Ok(()) => {
                // Done payload includes tps: tps (same wire shape as
                // StreamEvent::Done, plus the extra `tps` field).
                let _ = app.emit("chat://stream", serde_json::json!({"type": "done", "conversation_id": conversation_id, "message_id": message_id, "tps": tps}));
            }
            Err(error) => emit(StreamEvent::Error {
                conversation_id,
                message_id,
                error,
            }),
        }
    });
    Ok(SendMessageResult {
        user_message,
        assistant_message,
    })
}

/// Run one headless assistant turn for `conversation_id` in the background.
///
/// Resolves the model via the `defaultModelId` setting (or the first
/// enabled model when unset/unknown), runs the real streaming/tool agent
/// loop (built-in + enabled MCP tools with autonomy approval gating),
/// persists the assistant message, and emits `conversations_updated` plus
/// `scheduler://task_completed` when done.
///
/// The caller is responsible for seeding the conversation: the scheduled
/// task paths already insert the prompt as the first user message (via
/// `scheduler::run_task_now_with_prompt` / `run_due_tasks_detailed`). If
/// the last message is not already `prompt`, the prompt is inserted here
/// so the helper also works as a generic headless chat runner.
pub async fn run_chat_turn_headless(
    app: tauri::AppHandle,
    state: AppState,
    conversation_id: String,
    prompt: String,
) -> Result<Message, String> {
    use tauri::Emitter;
    let db = state.db.clone();
    let conv_id = conversation_id.clone();
    // --- model resolution: defaultModelId or first enabled -----------
    let settings = db.get_settings().unwrap_or_default();
    let default_model_id = settings.get("defaultModelId").cloned().unwrap_or_default();
    let models = db.list_models().map_err(|e| e.to_string())?;
    let provider_list = db.list_providers().map_err(|e| e.to_string())?;
    let (model, provider) = resolve_chat_model(&models, &provider_list, Some(&default_model_id))?;
    // ChatGPT OAuth: refresh an expired bundle before building the provider.
    let api_key = if provider.kind == providers::KIND_CHATGPT_OAUTH {
        match ensure_chatgpt_token_fresh(&state, &provider.id).await {
            Ok(Some(fresh)) => Some(fresh),
            _ => state.load_api_key(&provider.id),
        }
    } else {
        state.load_api_key(&provider.id)
    };
    let llm = providers::build_provider(provider, api_key).map_err(|e| e.to_string())?;
    let is_mock = llm.kind() == providers::KIND_MOCK_STUDIO;
    // Same model-aware compaction budget as the interactive turn.
    let context_window = effective_context_window(&model, &llm.kind().to_string());
    // Tool definitions (built-in + enabled MCP) fetched before taking
    // the streams lock so the lock is never held across an await.
    let tool_definitions = if is_mock {
        Vec::new()
    } else {
        agent_tools::definitions_with_mcp(&db).await
    };
    // Register in `streams` so a UI turn on the same conversation is
    // rejected while this headless turn runs. Checked before any inserts so a
    // rejected run leaves no placeholder behind, and RAII so every later
    // setup failure (`?` on messages, history, provider) frees the slot again
    // instead of leaving the conversation permanently busy.
    let mut stream_guard = crate::ActiveStreamGuard::try_register(state.streams.clone(), &conv_id)?;
    // --- ensure the prompt is present as the latest user message -----
    {
        let existing = db.list_messages(&conv_id).map_err(|e| e.to_string())?;
        let last_content = existing.last().map(|m| m.content.clone());
        if last_content.as_deref() != Some(prompt.as_str()) && !prompt.trim().is_empty() {
            let _ = db
                .insert_message(&conv_id, "user", &prompt)
                .map_err(|e| e.to_string())?;
        }
    }
    // --- assistant placeholder + history/system prompt ---------------
    let assistant_message = db
        .insert_message(&conv_id, "assistant", "")
        .map_err(|e| e.to_string())?;
    let assistant_id = assistant_message.id.clone();
    let history = db.list_messages(&conv_id).map_err(|e| e.to_string())?;
    let messages = chat_history(history, &assistant_id, !is_mock);
    let mut system_prompt = compose_live_system_prompt(&db, &state, &prompt, None);
    if let Ok(memories) = db.list_memories() {
        let active: Vec<_> = memories.into_iter().take(20).collect();
        if !active.is_empty() {
            system_prompt.push_str("\n\n## User Memories");
            for memory in &active {
                let content = memory.content.trim();
                if !content.is_empty() {
                    system_prompt.push_str("\n- ");
                    system_prompt.push_str(content);
                }
            }
        }
    }
    // Headless RAG: inject project knowledge (hybrid vector retrieval) so
    // scheduled runs have the same project context as interactive chat.
    if let Some(pid) = conversation_project_id_or_none(&db, &conv_id) {
        if let Ok(hits) = db.search_project_knowledge_hybrid(
            &pid,
            &prompt,
            &crate::knowledge::embed_local_text(&prompt),
            6,
        ) {
            if !hits.is_empty() {
                system_prompt.push_str("\n\n## Project Knowledge");
                for hit in &hits {
                    let snippet = hit.snippet.trim();
                    let body = if !snippet.is_empty() {
                        snippet
                    } else {
                        hit.content.trim()
                    };
                    let body: String = body.chars().take(600).collect();
                    system_prompt.push_str(&format!("\n- {}: {}", hit.filename, body));
                }
            }
        }
        if let Ok(settings) = db.get_settings() {
            if let Some(instructions) = settings.get(&format!("project_instructions:{pid}")) {
                let instructions = instructions.trim();
                if !instructions.is_empty() {
                    system_prompt.push_str("\n\n## Project Instructions\n");
                    system_prompt.push_str(instructions);
                }
            }
        }
    }
    let mut request = UnifiedChatRequest {
        messages,
        model_id: model.model_id.clone(),
        effort: None,
        system_prompt: Some(system_prompt),
        session_id: Some(conv_id.clone()),
        tools: tool_definitions,
    };
    // Headless turns are text-only today; keep the same vision gate as
    // interactive chat so any future image-bearing history/message can
    // never leak to a non-vision model. Images are otherwise retained
    // across tool rounds (stateless requests must re-send them).
    if strip_images_for_vision_unsupported(&mut request.messages, &model.capabilities) {
        append_vision_unsupported_system_notice(&mut request.system_prompt);
    }
    let cancel = stream_guard.token_cloned();
    let _pending_approvals = state.pending_approvals.clone();
    let model = model.clone();
    let system_chars = request.system_prompt.as_ref().map_or(0, |prompt| prompt.chars().count());
    const MAX_ROUNDS: usize = 28;
    let mut full_content = String::new();
    let mut full_thinking = String::new();
    let mut records: Vec<StoredToolCall> = Vec::new();
    let persist =
        |content: &str, thinking: &str, records: &[StoredToolCall]| -> Result<(), String> {
            let json = (!records.is_empty())
                .then(|| serde_json::to_string(records))
                .transpose()
                .map_err(|e| e.to_string())?;
            db.update_message_content(
                &assistant_id,
                content,
                (!thinking.is_empty()).then_some(thinking),
                json.as_deref(),
            )
            .map_err(|e| e.to_string())
        };
    let emit = |event: StreamEvent| {
        let _ = app.emit("chat://stream", event);
    };
    let run_result: Result<(), String> = async {
        for round in 0..MAX_ROUNDS {
            // Same model-aware auto-compaction as the interactive loop, before
            // every round (scheduled research runs can grow past a local
            // window just as easily).
            let _ = compact_messages_if_needed(
                &mut request.messages,
                system_chars,
                context_window,
                0,
            );
            if strip_images_for_vision_unsupported(&mut request.messages, &model.capabilities) {
                append_vision_unsupported_system_notice(&mut request.system_prompt);
            }
            if round == MAX_ROUNDS - 3 {
                request.messages.push(UnifiedMessage::text("user", "3 tool rounds remaining — finish gathering and create any requested artifacts/final response now."));
            }
            let (tx, mut rx) = tokio::sync::mpsc::channel(64);
            let mut assistant = UnifiedMessage::text("assistant", "");
            let mut calls: Vec<StoredToolCall> = Vec::new();
            let mut stream_error = None;
            let (provider_result, ()) = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("cancelled".into()),
                result = async {
                    tokio::join!(
                        llm.stream_chat(request.clone(), tx, cancel.clone()),
                        async {
                            while let Some(event) = rx.recv().await {
                                match event {
                                    StreamEvent::TextDelta { delta, .. } => {
                                        let delta = if assistant.content.is_empty() && !full_content.is_empty() && !full_content.ends_with('\n') && !delta.starts_with('\n') { format!("\n\n{delta}") } else { delta };
                                        assistant.content.push_str(&delta);
                                        full_content.push_str(&delta);
                                        emit(StreamEvent::TextDelta { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), delta });
                                    }
                                    StreamEvent::ThinkingDelta { delta, .. } => {
                                        assistant.reasoning_content.get_or_insert_with(String::new).push_str(&delta);
                                        full_thinking.push_str(&delta);
                                        emit(StreamEvent::ThinkingDelta { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), delta });
                                    }
                                    StreamEvent::ResponseItem { item } => assistant.response_items.push(item),
                                    StreamEvent::ToolCallStart { tool_call_id, name, args_json, .. } => {
                                        calls.push(StoredToolCall { tool_call_id: tool_call_id.clone(), name: name.clone(), args_json: args_json.clone(), result_summary: None, output: None, round: None, assistant: None });
                                        emit(StreamEvent::ToolCallStart { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), tool_call_id, name, args_json });
                                    }
                                    StreamEvent::ToolCallEnd { tool_call_id, result_summary, .. } if is_mock => {
                                        if let Some(call) = calls.iter_mut().find(|call| call.tool_call_id == tool_call_id) { call.result_summary = Some(result_summary.clone()); }
                                        emit(StreamEvent::ToolCallEnd { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), tool_call_id, result_summary });
                                    }
                                    StreamEvent::Error { error, .. } => stream_error = Some(error),
                                    StreamEvent::Usage { tokens_in, tokens_out, .. } => { let _ = db.record_usage(&conv_id, &model.model_id, tokens_in as i64, tokens_out as i64); }
                                    _ => {}
                                }
                            }
                        },
                    )
                } => result,
            };
            if let Some(error) = stream_error { return Err(error); }
            provider_result.map_err(|e| e.to_string())?;
            if is_mock || calls.is_empty() {
                records.extend(calls);
                return Ok(());
            }
            let start = records.len();
            // Headless: NEVER block on the 120s UI approval gate. Browser
            // tools stay sequential (single live WebView2 window);
            // contiguous non-browser batches run concurrently, each behind
            // the headless auto-deny gate (destructive tools are denied
            // immediately instead of waiting 120s for UI approval).
            let mut pending = calls;
            while !pending.is_empty() {
                let batch_end = pending.iter().take_while(|c| !c.name.starts_with("browser_")).count();
                if batch_end <= 1 {
                    let mut call = pending.remove(0);
                    let result = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err("cancelled".into()),
                        result = execute_tool_headless(&app, &db, &conv_id, &call.name, &call.args_json) => result,
                    };
                    emit(StreamEvent::ToolCallEnd { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), tool_call_id: call.tool_call_id.clone(), result_summary: result.summary.clone() });
                    if records.len() == start { call.assistant = Some(assistant.clone()); }
                    call.round = Some(round);
                    call.result_summary = Some(result.summary);
                    call.output = Some(result.output);
                    records.push(call);
                    persist(&full_content, &full_thinking, &records)?;
                    continue;
                }
                let batch: Vec<StoredToolCall> = pending.drain(..batch_end).collect();
                let batch_len = batch.len();
                let mut set = tokio::task::JoinSet::new();
                for (idx, call) in batch.iter().enumerate() {
                    let app_c = app.clone();
                    let db_c = db.clone();
                    let conv_c = conv_id.clone();
                    let name_c = call.name.clone();
                    let args_c = call.args_json.clone();
                    set.spawn(async move { let result = execute_tool_headless(&app_c, &db_c, &conv_c, &name_c, &args_c).await; (idx, result) });
                }
                let mut slots: Vec<Option<_>> = (0..batch_len).map(|_| None).collect();
                while slots.iter().any(|s| s.is_none()) {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => { set.abort_all(); return Err("cancelled".into()); }
                        joined = set.join_next() => match joined {
                            Some(Ok((idx, result))) => { emit(StreamEvent::ToolCallEnd { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), tool_call_id: batch[idx].tool_call_id.clone(), result_summary: result.summary.clone() }); slots[idx] = Some(result); }
                            Some(Err(err)) => { set.abort_all(); return Err(format!("Tool execution failed: {err}")); }
                            None => break,
                        }
                    }
                }
                for (idx, mut call) in batch.into_iter().enumerate() {
                    let result = match slots[idx].take() { Some(r) => r, None => return Err("Tool execution failed: missing result".into()) };
                    if records.len() == start { call.assistant = Some(assistant.clone()); }
                    call.round = Some(round);
                    call.result_summary = Some(result.summary);
                    call.output = Some(result.output);
                    records.push(call);
                }
                persist(&full_content, &full_thinking, &records)?;
            }
            let mut exchange: Vec<UnifiedMessage> =
                tool_exchange(assistant, &records[start..]).collect();
            let used_live_browser = records.iter().any(|c| c.name.starts_with("browser_"));
            if round >= synthesis_nudge_threshold(used_live_browser) {
                append_synthesis_nudge(&mut exchange);
            }
            request.messages.extend(exchange);
            // Do NOT clear the initial user images after round 0: later
            // stateless requests must re-send them (see interactive loop).
        }
        // Graceful wrap-up (same tools-free final call as interactive
        // chat): on round cap, scheduled runs still produce a final
        // answer instead of losing work.
        {
            let mut wrapup_request = request.clone();
            wrapup_request.tools = Vec::new();
            if strip_images_for_vision_unsupported(
                &mut wrapup_request.messages,
                &model.capabilities,
            ) {
                append_vision_unsupported_system_notice(&mut wrapup_request.system_prompt);
            }
            wrapup_request.messages.push(UnifiedMessage::text("user", "This is the final wrap-up. Tool calling is now disabled — provide the complete final answer based on everything gathered so far."));
            let (tx, mut rx) = tokio::sync::mpsc::channel(64);
            let mut wrapup_stream_error: Option<String> = None;
            let (wrapup_result, ()) = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("cancelled".into()),
                result = async {
                    tokio::join!(
                        llm.stream_chat(wrapup_request, tx, cancel.clone()),
                        async {
                            while let Some(event) = rx.recv().await {
                                match event {
                                    StreamEvent::TextDelta { delta, .. } => { full_content.push_str(&delta); emit(StreamEvent::TextDelta { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), delta }); }
                                    StreamEvent::ThinkingDelta { delta, .. } => { full_thinking.push_str(&delta); emit(StreamEvent::ThinkingDelta { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), delta }); }
                                    StreamEvent::Error { error, .. } => wrapup_stream_error = Some(error),
                                    StreamEvent::Usage { tokens_in, tokens_out, .. } => { let _ = db.record_usage(&conv_id, &model.model_id, tokens_in as i64, tokens_out as i64); }
                                    _ => {}
                                }
                            }
                        },
                    )
                } => result,
            };
            if let Some(error) = wrapup_stream_error { return Err(error); }
            wrapup_result.map_err(|e| e.to_string())?;
        }
        Ok(())
    }.await;
    let final_result = run_result.and(persist(&full_content, &full_thinking, &records));
    // Release before the terminal event (see `send_chat_message`).
    stream_guard.release();
    match &final_result {
        Ok(()) => emit(StreamEvent::Done {
            conversation_id: conv_id.clone(),
            message_id: assistant_id.clone(),
        }),
        Err(error) => emit(StreamEvent::Error {
            conversation_id: conv_id.clone(),
            message_id: assistant_id.clone(),
            error: error.clone(),
        }),
    }
    let _ = app.emit(
        "conversations_updated",
        serde_json::json!({ "conversation_id": conv_id }),
    );
    let _ = app.emit("scheduler://task_completed", serde_json::json!({ "conversation_id": conv_id, "prompt": prompt, "ok": final_result.is_ok() }));
    final_result?;
    db.list_messages(&conv_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|m| m.id == assistant_id)
        .ok_or_else(|| "assistant message not found".to_string())
}

#[cfg(test)]
#[test]
fn project_lookup_for_prompt_degrades_to_none_and_resolves_project() {
    let db = crate::storage::Database::open_in_memory().unwrap();

    // Missing conversation: the old `list_conversations().find(...)` scan
    // yielded `None` here, and so must the point lookup.
    assert_eq!(
        conversation_project_id_or_none(&db, "missing-conversation"),
        None
    );

    // Unprojected conversation stays `None`.
    let loose = db
        .create_conversation(CreateConversationInput {
            title: None,
            project_id: None,
            model_id: None,
        })
        .unwrap();
    assert_eq!(conversation_project_id_or_none(&db, &loose.id), None);

    // Projected conversation yields its project id.
    let project = db
        .create_project(crate::storage::CreateProjectInput {
            name: "Sleep Research".to_string(),
            path: None,
            color: None,
        })
        .unwrap();
    let attached = db
        .create_conversation(CreateConversationInput {
            title: None,
            project_id: Some(project.id.clone()),
            model_id: None,
        })
        .unwrap();
    assert_eq!(
        conversation_project_id_or_none(&db, &attached.id),
        Some(project.id.clone())
    );

    // Project deleted (FK SET NULL) -> back to `None`, not an error.
    db.delete_project(&project.id).unwrap();
    assert_eq!(conversation_project_id_or_none(&db, &attached.id), None);
}

#[test]
fn chat_history_replays_completed_tool_exchanges_before_the_final_answer() {
    let db = crate::storage::Database::open_in_memory().unwrap();
    let conversation = db
        .create_conversation(CreateConversationInput {
            title: None,
            project_id: None,
            model_id: None,
        })
        .unwrap();
    db.insert_message(&conversation.id, "user", "Write a document")
        .unwrap();
    let assistant = db
        .insert_message(&conversation.id, "assistant", "")
        .unwrap();
    let record = StoredToolCall {
        tool_call_id: "call_doc".into(),
        name: "create_doc".into(),
        args_json: "{}".into(),
        result_summary: Some("Created document".into()),
        output: Some(serde_json::json!({"ok": true, "artifact_id": "artifact-1"})),
        round: Some(0),
        assistant: Some(UnifiedMessage {
            reasoning_content: Some("Plan.".into()),
            ..UnifiedMessage::text("assistant", "I will write the document.")
        }),
    };
    db.update_message_content(
        &assistant.id,
        "I will write the document.\n\nDone.",
        Some("Plan.Finished."),
        Some(&serde_json::to_string(&[record]).unwrap()),
    )
    .unwrap();
    let messages = chat_history(db.list_messages(&conversation.id).unwrap(), "", true);
    assert_eq!(
        messages
            .iter()
            .map(|message| message.role.as_str())
            .collect::<Vec<_>>(),
        ["user", "assistant", "tool", "assistant"]
    );
    assert_eq!(messages[1].tool_calls[0].id, "call_doc");
    assert_eq!(messages[1].reasoning_content.as_deref(), Some("Plan."));
    assert_eq!(messages[2].tool_call_id.as_deref(), Some("call_doc"));
    assert!(messages[2].content.contains("artifact-1"));
    assert_eq!(messages[3].content.trim(), "Done.");
    assert_eq!(messages[3].reasoning_content.as_deref(), Some("Finished."));
}

/// Round 1 hillclimb: long research loops never handed back. From
/// `SYNTHESIS_NUDGE_ROUND` on, the last tool result must carry the pacing note.
#[cfg(test)]
#[test]
fn synthesis_nudge_appends_to_the_last_tool_result_only() {
    let mut exchange = vec![
        UnifiedMessage::text("assistant", ""),
        UnifiedMessage {
            tool_call_id: Some("call_1".into()),
            ..UnifiedMessage::text("tool", "{\"ok\":1}")
        },
        UnifiedMessage {
            tool_call_id: Some("call_2".into()),
            ..UnifiedMessage::text("tool", "{\"ok\":2}")
        },
    ];
    append_synthesis_nudge(&mut exchange);
    assert_eq!(exchange[1].content, "{\"ok\":1}");
    assert!(
        exchange[2].content.starts_with("{\"ok\":2}"),
        "{}",
        exchange[2].content
    );
    assert!(
        exchange[2].content.contains("Stop searching now"),
        "{}",
        exchange[2].content
    );
    assert_eq!(SYNTHESIS_NUDGE_ROUND, 6);
    assert_eq!(synthesis_nudge_threshold(false), SYNTHESIS_NUDGE_ROUND);
    assert_eq!(
        synthesis_nudge_threshold(true),
        BROWSER_SYNTHESIS_NUDGE_ROUND
    );
    assert!(BROWSER_SYNTHESIS_NUDGE_ROUND > SYNTHESIS_NUDGE_ROUND);

    // No tool message in the batch: nothing to append to, nothing changes.
    let mut no_tools = vec![UnifiedMessage::text("assistant", "answer")];
    append_synthesis_nudge(&mut no_tools);
    assert_eq!(no_tools[0].content, "answer");
}

/// P0: an unset autonomy setting must read as `confirm_destructive` so
/// destructive tools and MCP calls stay behind the approval gate.
#[test]
fn autonomy_mode_defaults_to_confirm_destructive() {
    let db = crate::storage::Database::open_in_memory().unwrap();
    assert_eq!(autonomy_mode_from_db(&db), DEFAULT_AUTONOMY_MODE);
    assert_eq!(DEFAULT_AUTONOMY_MODE, "confirm_destructive");
    let mode = autonomy_mode_from_db(&db);
    for tool in ["fs_delete", "fs_move", "browser_type", "mcp__abc__tool"] {
        assert!(
            agent_tools::tool_requires_approval(&mode, tool),
            "{tool} must prompt by default"
        );
    }
    for seamless in [
        "web_search",
        "browser_click",
        "execute_code",
        "export_artifact",
        "mcp__abc__search",
    ] {
        assert!(
            !agent_tools::tool_requires_approval(&mode, seamless),
            "{seamless} must run seamlessly by default"
        );
    }

    // Blank values keep the default; an explicit choice is honoured.
    db.set_setting("autonomyMode", "   ").unwrap();
    assert_eq!(autonomy_mode_from_db(&db), "confirm_destructive");
    db.set_setting("autonomyMode", "autonomous").unwrap();
    assert_eq!(autonomy_mode_from_db(&db), "autonomous");
    assert!(!agent_tools::tool_requires_approval(
        &autonomy_mode_from_db(&db),
        "fs_delete"
    ));
}

#[cfg(test)]
fn test_model(id: &str, provider_id: &str, enabled: bool) -> Model {
    Model {
        id: id.to_string(),
        provider_id: provider_id.to_string(),
        model_id: id.to_string(),
        display_name: format!("Model {id}"),
        context_window: None,
        capabilities: String::new(),
        enabled,
        is_recommended: false,
    }
}

#[cfg(test)]
fn test_provider(id: &str) -> Provider {
    Provider {
        id: id.to_string(),
        name: id.to_string(),
        kind: "openai".to_string(),
        base_url: None,
        enabled: true,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

/// P1: explicitly selecting a disabled model is an error, not a silent run.
#[test]
fn explicitly_selected_disabled_model_is_rejected() {
    let providers = vec![test_provider("p1")];
    let models = vec![test_model("off", "p1", false), test_model("on", "p1", true)];

    let error = resolve_chat_model(&models, &providers, Some("off")).unwrap_err();
    assert!(error.contains("Selected model is disabled"), "{error}");
    assert!(error.contains("Settings"), "{error}");

    // Enabled selection, no selection, and an unknown id all still resolve.
    assert_eq!(
        resolve_chat_model(&models, &providers, Some("on"))
            .unwrap()
            .0
            .id,
        "on"
    );
    assert_eq!(
        resolve_chat_model(&models, &providers, None).unwrap().0.id,
        "on"
    );
    assert_eq!(
        resolve_chat_model(&models, &providers, Some("gone"))
            .unwrap()
            .0
            .id,
        "on"
    );
}

#[test]
fn tool_selection_respects_intent_and_context() {
    assert!(select_tools_for_turn("hello", false, false, false));
    let names: Vec<_> = lean_tool_definitions()
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    assert_eq!(names.len(), 6);
    for name in [
        "web_search",
        "read_urls_batch",
        "browser_open_and_read",
        "create_doc",
        "create_slides",
        "create_sheet",
    ] {
        assert!(names.iter().any(|n| n == name));
    }
    for prompt in [
        "open the browser and click login",
        "run python script",
        "[Deep Research Mode: run deep_research] hello",
    ] {
        assert!(
            !select_tools_for_turn(prompt, false, false, false),
            "{prompt}"
        );
    }
    assert!(!select_tools_for_turn("hello", true, false, false));
    assert!(!select_tools_for_turn("hello", false, true, false));
    assert!(!select_tools_for_turn("hello", false, false, true));
}

#[test]
fn global_and_explicit_custom_instructions_are_appended() {
    let db = crate::storage::Database::open_in_memory().unwrap();
    db.set_setting("custom_instructions", "  Always be concise.  ")
        .unwrap();
    let mut prompt = "base".to_string();
    append_custom_instructions(&mut prompt, &db, Some("  Use German.  "));
    assert!(prompt.contains("\nAlways be concise."));
    assert!(prompt.contains("\nUse German."));
    db.set_setting("custom_instructions", "  ").unwrap();
    let mut empty = "base".to_string();
    append_custom_instructions(&mut empty, &db, Some("  "));
    assert_eq!(empty, "base");
}

#[test]
fn model_resolution_prioritizes_row_ids_and_enabled_providers() {
    let mut disabled = test_provider("disabled");
    disabled.enabled = false;
    let providers = vec![disabled, test_provider("enabled")];
    let mut upstream_collision = test_model("other", "disabled", true);
    upstream_collision.model_id = "target".into();
    let mut exact = test_model("target", "enabled", true);
    exact.model_id = "shared".into();
    let mut duplicate = test_model("third", "disabled", true);
    duplicate.model_id = "shared".into();
    let models = vec![upstream_collision, duplicate, exact];
    assert_eq!(
        resolve_chat_model(&models, &providers, Some("target"))
            .unwrap()
            .0
            .id,
        "target"
    );
    assert_eq!(
        resolve_chat_model(&models, &providers, Some("shared"))
            .unwrap()
            .0
            .id,
        "target"
    );
}

/// P1: images are attached for the turn that claimed them, never re-sent on a
/// later text-only turn.
#[test]
fn attachment_images_are_scoped_to_their_own_turn() {
    let db = crate::storage::Database::open_in_memory().unwrap();
    let conversation = db
        .create_conversation(CreateConversationInput {
            title: Some("Vision".into()),
            project_id: None,
            model_id: None,
        })
        .unwrap();
    db.add_attachment(
        Some(conversation.id.clone()),
        None,
        "diagram.png",
        "image/png",
        None,
        "",
        Some("cG5n".to_string()),
        3,
    )
    .unwrap();

    let turn_one = db
        .insert_message(&conversation.id, "user", "what is in this image?")
        .unwrap();
    let first = db
        .claim_unclaimed_attachments(&conversation.id, &turn_one.id)
        .unwrap();
    assert_eq!(image_parts_for_turn(&first).len(), 1);

    let turn_two = db
        .insert_message(&conversation.id, "user", "summarise it in one line")
        .unwrap();
    let second = db
        .claim_unclaimed_attachments(&conversation.id, &turn_two.id)
        .unwrap();
    assert!(
        image_parts_for_turn(&second).is_empty(),
        "turn 1 image must not be reattached on a text-only turn 2"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::ImagePart;

    fn msg_with_image(role: &str, content: &str, base64_len: usize) -> UnifiedMessage {
        let mut message = UnifiedMessage::text(role, content);
        message.images = vec![ImagePart {
            mime_type: "image/png".to_string(),
            data_base64: "a".repeat(base64_len),
        }];
        message
    }

    #[test]
    fn vision_gating_strips_images_only_when_explicitly_unsupported() {
        // Empty/unknown capabilities: images untouched, no note.
        for caps in ["", "[]", "   "] {
            assert!(!model_vision_explicitly_unsupported(caps), "{caps:?}");
            let mut messages = vec![msg_with_image("user", "what is this?", 400)];
            assert!(!strip_images_for_vision_unsupported(&mut messages, caps));
            assert_eq!(messages[0].images.len(), 1);
            assert_eq!(messages[0].content, "what is this?");
        }
        // Explicit `vision` capability (any case): images untouched.
        for caps in [r#"["tools","vision"]"#, r#"["Vision"]"#] {
            let mut messages = vec![msg_with_image("user", "what is this?", 400)];
            assert!(
                !strip_images_for_vision_unsupported(&mut messages, caps),
                "{caps}"
            );
            assert_eq!(messages[0].images.len(), 1);
            assert_eq!(messages[0].content, "what is this?");
        }
        // Explicit non-empty capabilities without `vision`: strip every
        // image-bearing message (user attachment AND screenshot turn) and
        // append the explanatory note, preserving the original text.
        for caps in [r#"["tools"]"#, r#"["tools","reasoning"]"#] {
            assert!(model_vision_explicitly_unsupported(caps), "{caps}");
            let mut messages = vec![
                msg_with_image("user", "what is this?", 400),
                UnifiedMessage::text("assistant", "no image here"),
                msg_with_image("user", "Visual inspection of your screenshot", 800),
            ];
            assert!(strip_images_for_vision_unsupported(&mut messages, caps));
            assert!(messages[0].images.is_empty());
            assert!(messages[0].content.starts_with("what is this?"));
            assert!(messages[0].content.contains(VISION_UNSUPPORTED_NOTE));
            assert!(messages[0].content.contains("does not support image input"));
            assert_eq!(messages[1].content, "no image here");
            assert!(messages[2].images.is_empty());
            assert!(messages[2].content.contains(VISION_UNSUPPORTED_NOTE));
            // Idempotent: a second pass (e.g. next tool round) adds no
            // duplicate note and reports nothing stripped.
            assert!(!strip_images_for_vision_unsupported(&mut messages, caps));
            assert_eq!(
                messages[0].content.matches(VISION_UNSUPPORTED_NOTE).count(),
                1
            );
        }
    }

    #[test]
    fn image_weight_counts_toward_message_char_accounting() {
        let mut message = msg_with_image("user", "hello", 400);
        message.reasoning_content = Some("think".to_string());
        assert_eq!(image_char_weight(&message.images), 100); // 400 / 4
        assert_eq!(message_char_weight(&message), 5 + 5 + 100);
        // An image-heavy turn crosses the 180k compaction threshold on
        // image weight alone, even with tiny text.
        let heavy = msg_with_image("user", "tiny", 800_000);
        assert!(heavy.content.len() < 10);
        assert!(messages_char_weight(&[heavy]) > 180_000);
        // No images: weight is just text (+ reasoning), i.e. the previous
        // compaction accounting is unchanged for text-only turns.
        let text_only = UnifiedMessage::text("user", "hello");
        assert_eq!(message_char_weight(&text_only), 5);
    }

    #[test]
    fn initial_user_images_preserved_across_tool_rounds() {
        // Shape at tool-loop start: history, then this turn's user message
        // (the last user message) carrying the attachment images.
        let mut messages = vec![
            msg_with_image("user", "earlier turn", 40),
            UnifiedMessage::text("assistant", "earlier answer"),
            msg_with_image("user", "look at this attachment", 8000),
        ];
        // P1 regression: provider requests are stateless, so rounds after
        // round 0 must NOT strip the original user images — the model
        // would otherwise answer post-tool questions without the image.
        // Simulate two completed tool rounds appending their exchange.
        for _round in 0..2 {
            messages.push(UnifiedMessage::text("assistant", "checking"));
            messages.push(UnifiedMessage::text("tool", "{\"ok\":true}"));
            assert_eq!(
                messages[2].images.len(),
                1,
                "original attachment must survive every tool round"
            );
            assert_eq!(messages[2].content, "look at this attachment");
            assert_eq!(messages[0].images.len(), 1);
        }
        // The only sanctioned removal is the vision-capability gate:
        // a vision-capable model keeps the images...
        assert!(!strip_images_for_vision_unsupported(
            &mut messages,
            r#"["tools","vision"]"#
        ));
        assert_eq!(messages[2].images.len(), 1);
        // ...while an explicitly non-vision model still has them stripped.
        assert!(strip_images_for_vision_unsupported(
            &mut messages,
            r#"["tools"]"#
        ));
        assert!(messages[2].images.is_empty());
        assert!(messages[2].content.contains("does not support image input"));
    }

    #[test]
    fn vision_unsupported_system_notice_is_clear_and_idempotent() {
        let mut system_prompt = Some("Base system prompt.".to_string());
        let mut messages = vec![msg_with_image("user", "describe this chart", 200)];
        assert!(strip_images_for_vision_unsupported(&mut messages, r#"["tools"]"#));
        append_vision_unsupported_system_notice(&mut system_prompt);
        append_vision_unsupported_system_notice(&mut system_prompt);
        let prompt = system_prompt.unwrap();
        assert!(prompt.contains("Vision Capability Notice"));
        assert!(prompt.contains("do not guess or pretend to see them"));
        assert_eq!(prompt.matches("Vision Capability Notice").count(), 1);
        assert!(messages[0].content.contains("Do not guess or pretend to see"));
    }

    #[test]
    fn ensure_extracted_image_ready_rejects_empty_or_missing_payload() {
        let missing = crate::knowledge::ExtractedFile {
            filename: "huge.png".to_string(),
            mime_type: "image/png".to_string(),
            extracted_text: String::new(),
            image_base64: None,
            byte_size: (crate::knowledge::MAX_IMAGE_BYTES as usize) + 1024,
        };
        assert!(ensure_extracted_image_ready(&missing, "image/png").is_err());

        let empty = crate::knowledge::ExtractedFile {
            filename: "empty.webp".to_string(),
            mime_type: "image/webp".to_string(),
            extracted_text: String::new(),
            image_base64: Some("   ".to_string()),
            byte_size: 16,
        };
        assert!(ensure_extracted_image_ready(&empty, "image/webp").is_err());

        let ok = crate::knowledge::ExtractedFile {
            filename: "ok.png".to_string(),
            mime_type: "image/png".to_string(),
            extracted_text: String::new(),
            image_base64: Some("iVBORw0KGgo=".to_string()),
            byte_size: 16,
        };
        assert!(ensure_extracted_image_ready(&ok, "image/png").is_ok());

        let doc = crate::knowledge::ExtractedFile {
            filename: "notes.txt".to_string(),
            mime_type: "text/plain".to_string(),
            extracted_text: "hello".to_string(),
            image_base64: None,
            byte_size: 5,
        };
        assert!(ensure_extracted_image_ready(&doc, "text/plain").is_ok());
    }
}

/// P0: project-knowledge uploads must carry real bytes, and mounts must point
/// at an existing folder.
#[test]
fn knowledge_upload_rejects_missing_or_empty_input() {
    assert!(extract_knowledge_upload(None, None, None, None).is_err());

    let missing = std::env::temp_dir().join(format!("kotoba-missing-{}.md", uuid::Uuid::new_v4()));
    let error = extract_knowledge_upload(
        None,
        None,
        Some(missing.to_string_lossy().into_owned()),
        None,
    )
    .err()
    .expect("missing path must be rejected");
    assert!(error.contains("File not found or empty upload"), "{error}");

    let directory = std::env::temp_dir();
    assert!(extract_knowledge_upload(
        None,
        None,
        Some(directory.to_string_lossy().into_owned()),
        None
    )
    .is_err());
    assert!(extract_knowledge_upload(Some("notes.md".into()), Some(0), None, None).is_err());
    assert!(
        extract_knowledge_upload(Some("notes.md".into()), None, None, Some("  ".into())).is_err()
    );
}

#[test]
fn knowledge_upload_extracts_base64_and_real_files() {
    use base64::Engine as _;
    let payload = base64::engine::general_purpose::STANDARD.encode("hello knowledge".as_bytes());
    let upload = extract_knowledge_upload(Some("notes.md".into()), Some(15), None, Some(payload))
        .expect("base64 upload must index real text");
    assert_eq!(upload.filename, "notes.md");
    assert_eq!(upload.extracted.extracted_text.trim(), "hello knowledge");
    assert!(upload.file_path.is_none());
    assert!(!crate::knowledge::chunk_text(
        &upload.extracted.extracted_text,
        crate::knowledge::DEFAULT_CHUNK_CHARS,
        crate::knowledge::DEFAULT_OVERLAP
    )
    .is_empty());

    let path = std::env::temp_dir().join(format!("kotoba-knowledge-{}.txt", uuid::Uuid::new_v4()));
    std::fs::write(&path, "mounted notes").unwrap();
    let upload = extract_knowledge_upload(
        None,
        Some(13),
        Some(path.to_string_lossy().into_owned()),
        None,
    )
    .expect("existing file must be extracted");
    assert_eq!(upload.extracted.extracted_text, "mounted notes");
    assert!(upload.file_path.is_some());
    assert_eq!(
        upload.filename,
        path.file_name().unwrap().to_string_lossy().to_string()
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn mount_validation_rejects_missing_paths_and_files() {
    let directory = std::env::temp_dir().join(format!("kotoba-mount-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&directory).unwrap();
    assert!(validate_mount_folder(&directory.to_string_lossy()).is_ok());

    let file = directory.join("notes.txt");
    std::fs::write(&file, "x").unwrap();
    let error = validate_mount_folder(&file.to_string_lossy()).unwrap_err();
    assert!(error.contains("not a folder"), "{error}");

    let missing = directory.join("does-not-exist");
    let error = validate_mount_folder(&missing.to_string_lossy()).unwrap_err();
    assert!(error.contains("not found"), "{error}");
    assert!(validate_mount_folder("   ").is_err());

    std::fs::remove_dir_all(&directory).unwrap();
}

#[tauri::command]
pub async fn cancel_chat_stream(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<(), String> {
    state.cancel_stream(&conversation_id);
    Ok(())
}

#[tauri::command]
pub async fn search_workspace(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<SearchHit>, String> {
    state.db.search_messages(&query).map_err(|e| e.to_string())
}
// ---------------------------------------------------------------------------
// M2: Artifacts CRUD + versions + comments + export + doc://stream
// ---------------------------------------------------------------------------
use crate::office::{export_artifact_to_file, ExportResult};
use crate::storage::{ArtifactComment, ArtifactVersion};

// ---------------------------------------------------------------------------
// Artifact HTML hardening
// ---------------------------------------------------------------------------

/// Artifact kinds whose `content_json` carries HTML that a studio injects into
/// the application document with `dangerouslySetInnerHTML` (Doc prose,
/// Slides `slides[].html`, Design `html`, Whiteboard markup). A `<script>` or
/// `on*` handler persisted into one of these fields would run with the app's
/// own privileges, including Tauri IPC access.
const HTML_ARTIFACT_KINDS: &[&str] = &[
    "doc",
    "docs",
    "document",
    "slides",
    "deck",
    "presentation",
    "design",
    "whiteboard",
    "html",
];

/// Elements dropped together with their body: their content is executable or
/// fetched from the network.
const ARTIFACT_BLOCKED_CONTAINERS: &[&str] = &["script", "iframe", "object", "applet"];

/// Void / resource elements dropped entirely (a link/base/embed can load or
/// redirect to a remote document even without a script tag).
const ARTIFACT_BLOCKED_VOID: &[&str] = &["base", "link", "embed"];

fn artifact_kind_renders_html(kind: &str) -> bool {
    let kind = kind.trim().to_ascii_lowercase();
    HTML_ARTIFACT_KINDS.contains(&kind.as_str())
}

/// Strip active content from an artifact `content_json` document.
///
/// Returns `Some(cleaned_json)` only when something actually had to be
/// removed, so an untouched artifact keeps its exact stored text (no key
/// reordering, no needless version churn). Unparseable content is left to the
/// caller's existing error handling rather than silently rewritten.
fn scrub_artifact_content(content_json: &str, kind: &str) -> Option<String> {
    if !artifact_kind_renders_html(kind) || !content_json.contains('<') {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(content_json).ok()?;
    let mut changed = false;
    let scrubbed = scrub_json_html_strings(value, &mut changed);
    changed.then(|| scrubbed.to_string())
}

fn scrub_json_html_strings(value: serde_json::Value, changed: &mut bool) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(text) => {
            if !text.contains('<') {
                return Value::String(text);
            }
            match scrub_artifact_html(&text) {
                Some(cleaned) => {
                    *changed = true;
                    Value::String(cleaned)
                }
                None => Value::String(text),
            }
        }
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| scrub_json_html_strings(item, changed))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| (key, scrub_json_html_strings(value, changed)))
                .collect(),
        ),
        other => other,
    }
}

/// Remove script-bearing markup from one HTML string.
///
/// Drop-only by design: everything that is not a blocked element, an `on*`
/// event handler, `srcdoc`, or a script-scheme URL is copied verbatim, so the
/// scrubber can never mangle styling, layout, or plain text that merely
/// happens to contain `<`. Returns `None` when the input needed no change.
fn scrub_artifact_html(html: &str) -> Option<String> {
    let mut out = String::with_capacity(html.len());
    let mut changed = false;
    let mut rest = html;
    while let Some((text, tail)) = rest.split_once('<') {
        out.push_str(text);
        let Some((body, tail)) = tail.split_once('>') else {
            // Unterminated `<`: keep the remainder exactly as it was.
            out.push('<');
            out.push_str(tail);
            rest = "";
            break;
        };
        rest = tail;
        let trimmed = body.trim_start();
        let closing = trimmed.starts_with('/');
        let inner = trimmed.trim_start_matches('/');
        let name_len = inner
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(inner.len());
        let name = inner[..name_len].to_ascii_lowercase();
        if !closing && ARTIFACT_BLOCKED_CONTAINERS.contains(&name.as_str()) {
            // Skip the element and its body (to the matching end tag).
            let close = format!("</{name}");
            let lower = rest.to_ascii_lowercase();
            rest = match lower.find(&close) {
                Some(at) => {
                    let after = &rest[at + close.len()..];
                    after.find('>').map(|end| &after[end + 1..]).unwrap_or("")
                }
                None => "",
            };
            changed = true;
            continue;
        }
        if !closing && ARTIFACT_BLOCKED_VOID.contains(&name.as_str()) {
            changed = true;
            continue;
        }
        if !closing {
            if let Some(cleaned_tag) = scrub_artifact_tag(inner) {
                out.push('<');
                out.push_str(&cleaned_tag);
                out.push('>');
                changed = true;
                continue;
            }
        }
        out.push('<');
        out.push_str(body);
        out.push('>');
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// Rewrite one opening tag without its dangerous attributes.
///
/// Returns `None` when the tag is already clean, so untouched markup keeps its
/// exact original bytes (quotes, spacing and entity references included).
fn scrub_artifact_tag(tag: &str) -> Option<String> {
    let name_len = tag
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(tag.len());
    let mut out = String::with_capacity(tag.len());
    out.push_str(&tag[..name_len]);
    let mut rest = &tag[name_len..];
    let mut changed = false;
    loop {
        let trimmed = rest.trim_start();
        let gap = &rest[..rest.len() - trimmed.len()];
        if trimmed.is_empty() {
            out.push_str(gap);
            break;
        }
        if let Some(after) = trimmed.strip_prefix('/') {
            out.push_str(gap);
            out.push('/');
            rest = after;
            continue;
        }
        let first_ws = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let name_end = trimmed[..first_ws].find('=').unwrap_or(first_ws);
        let attr_name = trimmed[..name_end].to_ascii_lowercase();
        let mut cursor = name_end;
        while trimmed[cursor..].starts_with(char::is_whitespace) {
            cursor += 1;
        }
        let mut value_span: Option<(usize, usize)> = None;
        if trimmed[cursor..].starts_with('=') {
            cursor += 1;
            while trimmed[cursor..].starts_with(char::is_whitespace) {
                cursor += 1;
            }
            let value_start = cursor;
            let bytes = trimmed.as_bytes();
            match bytes.get(cursor) {
                Some(&quote) if quote == b'"' || quote == b'\'' => {
                    cursor += 1;
                    while cursor < bytes.len() && bytes[cursor] != quote {
                        cursor += 1;
                    }
                    if cursor < bytes.len() {
                        cursor += 1;
                    }
                }
                _ => {
                    while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() {
                        cursor += 1;
                    }
                }
            }
            value_span = Some((value_start, cursor));
        }
        let raw = &trimmed[..cursor];
        // `on*` event handlers, `srcdoc` (inline document), and URL attributes
        // pointing at a script-capable scheme are the three injection routes
        // that survive a plain tag allowlist.
        let is_handler = attr_name.len() > 2
            && attr_name.starts_with("on")
            && attr_name[2..].chars().all(|c| c.is_ascii_alphabetic());
        let is_url_attr = matches!(
            attr_name.as_str(),
            "href"
                | "src"
                | "srcset"
                | "action"
                | "formaction"
                | "poster"
                | "background"
                | "ping"
                | "cite"
                | "data"
                | "xlink:href"
        );
        let dangerous = is_handler
            || attr_name == "srcdoc"
            || (is_url_attr
                && value_span
                    .is_some_and(|(start, end)| is_dangerous_url_value(&trimmed[start..end])));
        if dangerous {
            changed = true;
        } else {
            out.push_str(gap);
            out.push_str(raw);
        }
        rest = &trimmed[cursor..];
    }
    changed.then_some(out)
}

/// True when a URL attribute value could execute script instead of pointing at
/// a document. Character references are decoded first because the HTML parser
/// decodes them before the URL is resolved (`java&#x73;cript:` executes).
fn is_dangerous_url_value(raw: &str) -> bool {
    let unquoted = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let head: String = unquoted.chars().take(96).collect();
    let cleaned: String = decode_html_char_refs(&head)
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    cleaned.starts_with("javascript:")
        || cleaned.starts_with("vbscript:")
        || cleaned.starts_with("data:text/html")
        || cleaned.starts_with("data:application/xhtml")
        || cleaned.starts_with("data:image/svg")
}

/// Decode the character references an attacker can splice into a URL scheme.
fn decode_html_char_refs(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[at + 1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = if let Some(hex) = entity
            .strip_prefix("#x")
            .or_else(|| entity.strip_prefix("#X"))
        {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = entity.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "Tab" | "tab" => Some('\t'),
                "NewLine" | "newline" => Some('\n'),
                "colon" => Some(':'),
                "sol" => Some('/'),
                "quest" => Some('?'),
                "equals" => Some('='),
                "period" => Some('.'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "lpar" => Some('('),
                "rpar" => Some(')'),
                _ => None,
            }
        };
        match decoded {
            Some(character) => {
                out.push(character);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocOutlineSection {
    pub id: String,
    pub heading: String,
    #[serde(default)]
    pub placeholder: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DocStreamEvent {
    OutlineReady {
        artifact_id: String,
        sections: Vec<DocOutlineSection>,
    },
    SectionStart {
        artifact_id: String,
        section_id: String,
        heading: String,
    },
    SectionDelta {
        artifact_id: String,
        section_id: String,
        delta: String,
    },
    Done {
        artifact_id: String,
    },
    Error {
        artifact_id: String,
        error: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateArtifactInput {
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub content_json: Option<String>,
}

#[tauri::command]
pub async fn create_artifact(
    state: State<'_, AppState>,
    input: CreateArtifactInput,
) -> Result<Artifact, String> {
    let raw_content = input.content_json.as_deref().unwrap_or("{}");
    let content_json =
        scrub_artifact_content(raw_content, &input.kind).unwrap_or_else(|| raw_content.to_string());
    state
        .db
        .create_artifact(
            input.conversation_id,
            input.project_id,
            &input.kind,
            &input.title,
            &content_json,
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_artifact(state: State<'_, AppState>, id: String) -> Result<Artifact, String> {
    state
        .db
        .get_artifact(&id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("artifact not found: {id}"))
}

#[tauri::command]
pub async fn update_artifact(
    state: State<'_, AppState>,
    id: String,
    title: Option<String>,
    content_json: Option<String>,
    save_version: bool,
) -> Result<Artifact, String> {
    // Fail-closed HTML hardening: Doc/Slides/Design studios render their `html`
    // fields with `dangerouslySetInnerHTML` inside the app's OWN document, so a
    // `<script>` or `on*` handler persisted here would execute with IPC access
    // (not inside a browser sandbox). Strip it before the row is written.
    let content_json = match content_json {
        Some(raw) => {
            let kind = state
                .db
                .get_artifact(&id)
                .map_err(|e| e.to_string())?
                .map(|artifact| artifact.kind)
                .unwrap_or_default();
            Some(scrub_artifact_content(&raw, &kind).unwrap_or(raw))
        }
        None => None,
    };
    state
        .db
        .update_artifact(&id, title, content_json, save_version)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn duplicate_artifact(
    state: State<'_, AppState>,
    id: String,
) -> Result<Artifact, String> {
    state.db.duplicate_artifact(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_artifact(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_artifact(&id).map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn list_artifact_versions(
    state: State<'_, AppState>,
    artifact_id: String,
) -> Result<Vec<ArtifactVersion>, String> {
    state
        .db
        .list_artifact_versions(&artifact_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn restore_artifact_version(
    state: State<'_, AppState>,
    artifact_id: String,
    version_id: String,
) -> Result<Artifact, String> {
    state
        .db
        .restore_artifact_version(&artifact_id, &version_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_artifact_comments(
    state: State<'_, AppState>,
    artifact_id: String,
) -> Result<Vec<ArtifactComment>, String> {
    state
        .db
        .list_artifact_comments(&artifact_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_artifact_comment(
    state: State<'_, AppState>,
    artifact_id: String,
    anchor_text: String,
    body: String,
    author: Option<String>,
) -> Result<ArtifactComment, String> {
    state
        .db
        .add_artifact_comment(
            &artifact_id,
            &anchor_text,
            &body,
            author.as_deref().unwrap_or("You"),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn resolve_artifact_comment(
    state: State<'_, AppState>,
    comment_id: String,
    resolved: bool,
) -> Result<ArtifactComment, String> {
    state
        .db
        .resolve_artifact_comment(&comment_id, resolved)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_artifact_comment(
    state: State<'_, AppState>,
    comment_id: String,
) -> Result<(), String> {
    state
        .db
        .delete_artifact_comment(&comment_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn export_artifact(
    state: State<'_, AppState>,
    artifact_id: String,
    format: String,
    output_path: Option<String>,
) -> Result<ExportResult, String> {
    let artifact = state
        .db
        .get_artifact(&artifact_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("artifact not found: {artifact_id}"))?;
    let fmt = format.trim().to_lowercase();
    match fmt.as_str() {
        "docx" | "md" | "pdf" | "pptx" | "xlsx" | "csv" | "svg" | "html" => {}
        other => return Err(format!("unsupported export format: {other} (expected 'docx' | 'md' | 'pdf' | 'pptx' | 'xlsx' | 'csv' | 'svg' | 'html')")),
    }
    // M3: format dispatch selects the native engine (pptx/xlsx/csv/svg/html in office).
    export_artifact_to_file(
        &artifact.title,
        &artifact.content_json,
        &format,
        output_path,
    )
}

// ---------------------------------------------------------------------------
// Open-in-OS-default-app plumbing (native Word / Excel / PowerPoint)
// ---------------------------------------------------------------------------

/// Launch an existing file with the OS default application (Word /
/// Excel / PowerPoint on Windows, the registered handler on
/// macOS/Linux). The child is spawned detached so the frontend is not
/// blocked while the external app runs.
fn open_file_in_os_default(path: &str) -> Result<(), String> {
    if !std::path::Path::new(path).exists() {
        return Err(format!("file not found: {path}"));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", path])
            .creation_flags(0x08000000)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn open_path_in_default_app(path: String) -> Result<(), String> {
    open_file_in_os_default(&path)
}

/// Validate an external link before it is handed to the OS opener. Only plain
/// http(s) URLs without embedded credentials or whitespace/control characters
/// are accepted, so a model-produced answer can never launch `file:`, `cmd:`,
/// `javascript:` or a shell-metacharacter payload through the desktop shell.
fn sanitize_external_url(raw: &str) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("external url is empty".to_string());
    }
    if trimmed.len() > 4096 {
        return Err("external url is too long".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("external url must not contain whitespace or control characters".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("invalid external url: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("refusing non-http(s) external url: {trimmed}"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("refusing external url with embedded credentials".to_string());
    }
    if parsed.host_str().map(str::is_empty).unwrap_or(true) {
        return Err("external url has no host".to_string());
    }
    Ok(parsed)
}

#[cfg(target_os = "windows")]
fn open_url_in_os_default(url: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    // ShellExecuteW takes the URL as a single argument, so shell metacharacters
    // inside a valid URL are never interpreted by cmd.exe.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        Err(format!(
            "could not open external url in the default browser (ShellExecuteW code {})",
            result as isize
        ))
    } else {
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn open_url_in_os_default(url: &str) -> Result<(), String> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn open_url_in_os_default(url: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn open_external_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let parsed = sanitize_external_url(&url)?;
    crate::providers::airgap::check_egress_allowed(parsed.as_str())
        .map_err(|error| error.to_string())?;
    let target = parsed.to_string();
    #[cfg(target_os = "windows")]
    {
        // ShellExecuteW requires an STA COM-initialized thread for modern
        // Windows default-browser protocol activation; the Tauri main thread
        // already runs in an STA apartment.
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(open_url_in_os_default(&target));
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        open_url_in_os_default(&target)
    }
}

#[cfg(test)]
mod external_url_tests {
    use super::sanitize_external_url;

    #[test]
    fn accepts_plain_http_and_https_urls() {
        assert_eq!(
            sanitize_external_url("https://example.com/a?b=1")
                .unwrap()
                .as_str(),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            sanitize_external_url("  http://example.com/path  ")
                .unwrap()
                .as_str(),
            "http://example.com/path"
        );
    }

    #[test]
    fn rejects_non_http_schemes_and_credentials() {
        for raw in [
            "file:///C:/Windows/System32/cmd.exe",
            "javascript:alert(1)",
            "cmd:calc.exe",
            "https://user:pass@example.com/private",
            "https://user@example.com/private",
        ] {
            assert!(sanitize_external_url(raw).is_err(), "accepted {raw}");
        }
    }

    #[test]
    fn rejects_whitespace_control_and_oversized_inputs() {
        assert!(sanitize_external_url("").is_err());
        assert!(sanitize_external_url("https://example.com/a b").is_err());
        assert!(sanitize_external_url("https://example.com/a\nb").is_err());
        assert!(sanitize_external_url("https://example.com/a\u{7}").is_err());
        assert!(
            sanitize_external_url(&format!("https://example.com/{}", "a".repeat(4096))).is_err()
        );
    }
}

/// Export an artifact and immediately open the produced file with the OS
/// default application (native "Open in Word / Excel / PowerPoint").
#[tauri::command]
pub async fn export_and_open_artifact(
    state: State<'_, AppState>,
    id: String,
    format: String,
) -> Result<ExportResult, String> {
    let artifact = state
        .db
        .get_artifact(&id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("artifact not found: {id}"))?;
    let fmt = format.trim().to_lowercase();
    match fmt.as_str() {
        "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" => {}
        other => {
            return Err(format!(
                "unsupported export format: {other} (expected 'docx' | 'md' | 'pptx' | 'xlsx' | 'csv' | 'svg' | 'html')"
            ))
        }
    }
    // NOTE: `export_artifact_to_file` takes (title, content_json, format,
    // output_path) -- it does not take the artifact `kind`; this matches
    // the existing `export_artifact` command's call site above.
    let result = export_artifact_to_file(&artifact.title, &artifact.content_json, &format, None)?;
    open_file_in_os_default(&result.path)?;
    Ok(result)
}
const DOC_OUTLINE: [(&str, &str); 4] = [
    ("abstract", "Abstract"),
    ("introduction", "Introduction"),
    ("key-findings", "Key Findings"),
    ("conclusion", "Conclusion"),
];

fn mock_section_bodies(prompt: &str) -> [String; DOC_OUTLINE.len()] {
    let topic = if prompt.trim().is_empty() {
        "sleep and study performance"
    } else {
        prompt.trim()
    };
    [
        format!("This report examines {topic} with an emphasis on evidence-based practice. We synthesize twelve studies and find that consistent routines outperform intensive cramming on retention tests."),
        format!("Understanding {topic} begins with a clear statement of the problem. Students often underestimate the role of regularity in outcomes, yet the literature consistently shows that small, steady habits compound over a semester."),
        "First, regularity predicts performance more strongly than total effort. Second, spaced retrieval practice beats massed rereading. Third, environmental cues and short feedback loops sustain adherence without extra willpower.".to_string(),
        "Practical application follows directly from these findings: anchor a daily routine, test retrieval in short bursts, and review weekly. Future work should track these habits across a full term to estimate long-run effects.".to_string(),
    ]
}

struct DocDraft {
    bodies: [String; DOC_OUTLINE.len()],
    active: usize,
    possible_heading: Option<String>,
}

impl Default for DocDraft {
    fn default() -> Self {
        Self {
            bodies: Default::default(),
            active: 0,
            possible_heading: Some(String::new()),
        }
    }
}

impl DocDraft {
    fn push(&mut self, delta: &str, mut emit: impl FnMut(usize, bool, &str)) {
        for part in delta.split_inclusive('\n') {
            let line_ended = part.ends_with('\n');
            if let Some(candidate) = self.possible_heading.take() {
                if !candidate.is_empty() || part.starts_with('#') {
                    let mut candidate = candidate;
                    candidate.push_str(part);
                    if !line_ended {
                        self.possible_heading = Some(candidate);
                        continue;
                    }
                    let heading = candidate
                        .trim_start_matches('#')
                        .trim()
                        .trim_end_matches(':');
                    if let Some(index) = DOC_OUTLINE
                        .iter()
                        .position(|(_, title)| heading.eq_ignore_ascii_case(title))
                    {
                        self.active = index;
                    } else {
                        self.append(&candidate, &mut emit);
                    }
                } else {
                    self.append(part, &mut emit);
                }
            } else {
                self.append(part, &mut emit);
            }
            self.possible_heading = line_ended.then(String::new);
        }
    }

    fn append(&mut self, text: &str, emit: &mut impl FnMut(usize, bool, &str)) {
        let body = &mut self.bodies[self.active];
        let first = body.is_empty();
        let text = if first { text.trim_start() } else { text };
        if !text.is_empty() {
            body.push_str(text);
            emit(self.active, first, text);
        }
    }
}

fn escape_doc_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
#[test]
fn doc_draft_streams_text_under_headings_split_across_deltas() {
    let mut draft = DocDraft::default();
    let mut deltas = Vec::new();
    draft.push("## Abs", |_, _, _| {
        panic!("partial heading emitted as text")
    });
    draft.push("tract\nFirst", |section, first, text| {
        deltas.push((section, first, text.to_string()))
    });
    assert_eq!(deltas, [(0, true, "First".to_string())]);
    draft.push(
        " sentence.\n\n## Introduction\nSecond sentence.",
        |section, first, text| {
            deltas.push((section, first, text.to_string()));
        },
    );
    assert_eq!(
        deltas.last().unwrap(),
        &(1, true, "Second sentence.".to_string())
    );
    assert_eq!(draft.bodies[0].trim(), "First sentence.");
    assert_eq!(draft.bodies[1], "Second sentence.");
}

fn doc_draft_system_prompt() -> String {
    let headings = DOC_OUTLINE
        .map(|(_, heading)| format!("## {heading}"))
        .join("\n");
    format!(
        "Write a concise APA-style research report in plain text. Use these exact headings, in order, each on a separate line. Put the report text directly under each heading and omit any preamble.\n{headings}\n\nWithin that outline, apply this prose guidance: {}",
        agent_tools::DOC_PROSE_GUIDANCE
    )
}

#[test]
fn direct_doc_draft_prompt_preserves_the_fixed_outline() {
    let prompt = doc_draft_system_prompt();
    assert!(prompt.contains(
        "omit any preamble.\n## Abstract\n## Introduction\n## Key Findings\n## Conclusion\n\nWithin that outline"
    ));
    assert_eq!(prompt.matches(agent_tools::DOC_PROSE_GUIDANCE).count(), 1);
    assert!(!prompt.contains("create_doc"));
}

async fn stream_provider_doc_draft(
    llm: Box<dyn LlmProvider>,
    model_id: String,
    artifact_id: &str,
    prompt: &str,
    mut emit: impl FnMut(usize, bool, &str),
) -> Result<[String; DOC_OUTLINE.len()], String> {
    let req = UnifiedChatRequest {
        messages: vec![UnifiedMessage::text("user", prompt)],
        model_id,
        effort: None,
        system_prompt: Some(doc_draft_system_prompt()),
        session_id: Some(artifact_id.to_string()),
        tools: Vec::new(),
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let mut draft = DocDraft::default();
    let (result, failed) = tokio::join!(
        llm.stream_chat(req, tx, tokio_util::sync::CancellationToken::new()),
        async {
            let mut failed = None;
            while let Some(event) = rx.recv().await {
                match event {
                    providers::StreamEvent::TextDelta { delta, .. } => {
                        draft.push(&delta, &mut emit)
                    }
                    providers::StreamEvent::Error { error, .. } => failed = Some(error),
                    _ => {}
                }
            }
            failed
        },
    );
    if let Some(error) = failed {
        return Err(error);
    }
    result.map_err(|error| error.to_string())?;
    if draft
        .possible_heading
        .as_ref()
        .is_some_and(|line| !line.is_empty())
    {
        draft.push("\n", &mut emit);
    }
    if draft.bodies.iter().all(|body| body.trim().is_empty()) {
        return Err("The provider returned an empty document draft.".to_string());
    }
    Ok(draft.bodies)
}

#[tauri::command]
pub async fn stream_doc_draft(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    artifact_id: String,
    prompt: String,
) -> Result<(), String> {
    use tauri::Emitter;
    let db = state.db.clone();
    let artifact = db.get_artifact(&artifact_id).map_err(|e| e.to_string())?;
    let Some(artifact) = artifact else {
        let err_ev = DocStreamEvent::Error {
            artifact_id: artifact_id.clone(),
            error: format!("artifact not found: {artifact_id}"),
        };
        let _ = app.emit("doc://stream", &err_ev);
        return Err(format!("artifact not found: {artifact_id}"));
    };
    let real_provider = (|| {
        let models = db.list_models().map_err(|error| error.to_string())?;
        let providers_list = db.list_providers().map_err(|error| error.to_string())?;
        let selected = models
            .into_iter()
            .filter(|model| model.enabled)
            .find_map(|model| {
                let provider = providers_list.iter().find(|provider| {
                    provider.id == model.provider_id
                        && provider.enabled
                        && provider.kind != providers::KIND_MOCK_STUDIO
                })?;
                Some((provider, model.model_id))
            });
        selected
            .map(|(provider, model_id)| {
                let api_key = state.load_api_key(&provider.id);
                providers::build_provider(provider, api_key)
                    .map(|llm| (llm, model_id))
                    .map_err(|error| error.to_string())
            })
            .transpose()
    })();

    tokio::spawn(async move {
        let emit = |event: DocStreamEvent| {
            let _ = app.emit("doc://stream", &event);
        };
        let sections = DOC_OUTLINE
            .iter()
            .map(|&(id, heading)| DocOutlineSection {
                id: id.to_string(),
                heading: heading.to_string(),
                placeholder: String::new(),
            })
            .collect();
        emit(DocStreamEvent::OutlineReady {
            artifact_id: artifact_id.clone(),
            sections,
        });
        let emit_delta = |index: usize, first: bool, delta: &str| {
            let (id, heading) = DOC_OUTLINE[index];
            if first {
                emit(DocStreamEvent::SectionStart {
                    artifact_id: artifact_id.clone(),
                    section_id: id.to_string(),
                    heading: heading.to_string(),
                });
            }
            emit(DocStreamEvent::SectionDelta {
                artifact_id: artifact_id.clone(),
                section_id: id.to_string(),
                delta: delta.to_string(),
            });
        };
        let bodies = match real_provider {
            Ok(Some((llm, model_id))) => {
                stream_provider_doc_draft(llm, model_id, &artifact_id, &prompt, emit_delta).await
            }
            Ok(None) => {
                let bodies = mock_section_bodies(&prompt);
                for (index, body) in bodies.iter().enumerate() {
                    for (chunk_index, chunk) in body.split_inclusive(' ').enumerate() {
                        emit_delta(index, chunk_index == 0, chunk);
                        tokio::time::sleep(std::time::Duration::from_millis(12)).await;
                    }
                }
                Ok(bodies)
            }
            Err(error) => Err(error),
        };
        let bodies = match bodies {
            Ok(bodies) => bodies,
            Err(error) => {
                emit(DocStreamEvent::Error {
                    artifact_id: artifact_id.clone(),
                    error,
                });
                return;
            }
        };
        let mut final_html = format!("<h1>{}</h1>", escape_doc_html(&artifact.title));
        for ((_, heading), body) in DOC_OUTLINE.iter().zip(bodies) {
            final_html.push_str(&format!("<h2>{heading}</h2>"));
            for paragraph in body.trim().split("\n\n") {
                final_html.push_str(&format!("<p>{}</p>", escape_doc_html(paragraph.trim())));
            }
        }
        let content_json = serde_json::json!({ "format": "html", "html": final_html }).to_string();
        match db.update_artifact(&artifact_id, None, Some(content_json), true) {
            Ok(_) => emit(DocStreamEvent::Done {
                artifact_id: artifact_id.clone(),
            }),
            Err(error) => emit(DocStreamEvent::Error {
                artifact_id: artifact_id.clone(),
                error: error.to_string(),
            }),
        }
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// M4: Watchable in-app live browser + reader fetch
// ---------------------------------------------------------------------------
use crate::browser;
use tauri::Manager;

/// Open (or navigate) the child browser WebView at the given pane bounds
/// `(x, y, width, height)` in logical (CSS) pixels. Returns the normalized
/// URL.
#[tauri::command]
pub async fn browser_open(
    app: tauri::AppHandle,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<String, String> {
    guard_ipc_egress("browser_open", &url)?;
    browser::open_or_navigate(&app, &url, x, y, width, height)
}

/// Sync the child WebView bounds to the React right-pane viewport.
#[tauri::command]
pub async fn browser_set_bounds(
    app: tauri::AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    browser::set_bounds(&app, x, y, width, height)
}

/// Navigate the existing browser WebView without touching its bounds.
/// Creates the WebView (with default geometry, corrected by the next
/// `browser_set_bounds` from the pane `ResizeObserver`) when not yet open.
#[tauri::command]
pub async fn browser_navigate(app: tauri::AppHandle, url: String) -> Result<String, String> {
    guard_ipc_egress("browser_navigate", &url)?;
    if app.get_webview(browser::AGENT_BROWSER_LABEL).is_some() {
        browser::navigate(&app, &url)
    } else {
        let (x, y, width, height) = browser::DEFAULT_BROWSER_BOUNDS;
        browser::open_or_navigate(&app, &url, x, y, width, height)
    }
}

/// Evaluate JavaScript inside the browser WebView.
#[tauri::command]
pub async fn browser_eval(app: tauri::AppHandle, script: String) -> Result<(), String> {
    browser::eval_script(&app, &script)
}

/// Hide the native child WebView (so React modals are not covered).
#[tauri::command]
pub async fn browser_hide(app: tauri::AppHandle) -> Result<(), String> {
    browser::hide_browser(&app)
}

/// Close (destroy) the native child WebView.
#[tauri::command]
pub async fn browser_close(app: tauri::AppHandle) -> Result<(), String> {
    browser::close_browser(&app)
}

/// Reset the live browser session: drop every tracked tab, point the native
/// view at `about:blank`, and prune stale ephemeral captures.
#[tauri::command]
pub async fn reset_browser_session(
    app: tauri::AppHandle,
) -> Result<browser::BrowserSessionReset, String> {
    browser::reset_browser_session(&app)
}

/// Reader fetch: extract title, excerpt, and top links from a page.
#[tauri::command]
pub async fn browser_fetch_markdown(url: String) -> Result<browser::PageSnapshot, String> {
    guard_ipc_egress("browser_fetch_markdown", &url)?;
    browser::fetch_page_markdown(&url).await
}

// ---------------------------------------------------------------------------
// M5/M6: editable memories, MCP plugin hub, scheduled tasks, STT
// ---------------------------------------------------------------------------
use crate::mcp::{probe_mcp_command, McpHealth};

#[tauri::command]
pub async fn list_memories(state: State<'_, AppState>) -> Result<Vec<MemoryItem>, String> {
    state.db.list_memories().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_memory(
    state: State<'_, AppState>,
    content: String,
    category: Option<String>,
) -> Result<MemoryItem, String> {
    state
        .db
        .add_memory(&content, category.as_deref().unwrap_or("general"))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_memory(
    state: State<'_, AppState>,
    id: String,
    content: String,
    category: Option<String>,
) -> Result<MemoryItem, String> {
    state
        .db
        .update_memory(&id, &content, category.as_deref().unwrap_or("general"))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_memory(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_memory(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_mcp_servers(state: State<'_, AppState>) -> Result<Vec<McpServer>, String> {
    state.db.list_mcp_servers().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn upsert_mcp_server(
    state: State<'_, AppState>,
    input: UpsertMcpServerInput,
) -> Result<McpServer, String> {
    let server = state
        .db
        .upsert_mcp_server(input)
        .map_err(|e| e.to_string())?;
    crate::mcp::invalidate_mcp_tool_cache();
    Ok(server)
}

#[tauri::command]
pub async fn set_mcp_server_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<McpServer, String> {
    let server = state
        .db
        .set_mcp_server_enabled(&id, enabled)
        .map_err(|e| e.to_string())?;
    crate::mcp::invalidate_mcp_tool_cache();
    Ok(server)
}

#[tauri::command]
pub async fn delete_mcp_server(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_mcp_server(&id).map_err(|e| e.to_string())?;
    crate::mcp::invalidate_mcp_tool_cache();
    Ok(())
}

/// Probe a stored MCP server (by `server_id`) or a candidate command
/// string (by `command`). `command` wins when both are provided, which
/// lets the UI probe a form value before it is saved.
#[tauri::command]
pub async fn probe_mcp_server(
    state: State<'_, AppState>,
    server_id: Option<String>,
    command: Option<String>,
) -> Result<McpHealth, String> {
    if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
        return Ok(probe_mcp_command(&cmd));
    }
    if let Some(id) = server_id.filter(|s| !s.trim().is_empty()) {
        let servers = state.db.list_mcp_servers().map_err(|e| e.to_string())?;
        let found = servers
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("mcp server not found: {id}"))?;
        return Ok(probe_mcp_command(&found.command));
    }
    Ok(McpHealth {
        available: false,
        message: "No MCP server id or command provided to probe.".to_string(),
    })
}

#[tauri::command]
pub async fn list_scheduled_tasks(
    state: State<'_, AppState>,
) -> Result<Vec<ScheduledTask>, String> {
    state.db.list_scheduled_tasks().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_scheduled_task(
    state: State<'_, AppState>,
    input: CreateScheduledTaskInput,
) -> Result<ScheduledTask, String> {
    state
        .db
        .create_scheduled_task(input)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_scheduled_task_enabled(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<ScheduledTask, String> {
    state
        .db
        .set_scheduled_task_enabled(&id, enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_scheduled_task(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state
        .db
        .delete_scheduled_task(&id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn run_scheduled_task_now(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Conversation, String> {
    let (conversation, prompt) = crate::scheduler::run_task_now_with_prompt(&state.db, &id)?;
    // Run the real headless agent turn in the background (mirrors the
    // background ticker's behaviour for due tasks). The conversation
    // already contains the seeded prompt; `run_chat_turn_headless`
    // is idempotent and will not duplicate it.
    let state_clone = state.inner().clone();
    let conv_id = conversation.id.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = run_chat_turn_headless(app, state_clone, conv_id, prompt).await {
            tracing::warn!(target: "kotoba::scheduler", error = %err, "headless scheduled task run failed");
        }
    });
    Ok(conversation)
}

fn qa_mode_enabled() -> bool {
    std::env::var("APP_QA_MODE")
        .map(|v| v == "1")
        .unwrap_or(false)
}

fn transcription_base_url(provider: &crate::storage::Provider) -> Option<String> {
    match provider.kind.as_str() {
        providers::KIND_OPENROUTER => Some(
            provider
                .base_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://openrouter.ai/api/v1".to_string()),
        ),
        providers::KIND_OPENCODE_GO => Some(
            provider
                .base_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://opencode.ai/go/v1".to_string()),
        ),
        providers::KIND_MISTRAL => Some(
            provider
                .base_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.mistral.ai/v1".to_string()),
        ),
        providers::KIND_COMMAND_CODE => Some(
            provider
                .base_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.commandcode.ai/v1".to_string()),
        ),
        providers::KIND_OLLAMA => {
            let base = provider
                .base_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "http://127.0.0.1:11434/v1".to_string());
            Some(if base.trim_end_matches('/').ends_with("/v1") {
                base.trim_end_matches('/').to_string()
            } else {
                format!("{}/v1", base.trim_end_matches('/'))
            })
        }
        providers::KIND_STRATA => Some(
            provider
                .base_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "http://127.0.0.1:8000/v1".to_string()),
        ),
        providers::KIND_CUSTOM_OPENAI => Some(
            provider
                .base_url
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "https://api.openai.com/v1".to_string()),
        ),
        _ => None,
    }
}

fn mime_to_extension(mime_type: &str) -> &'static str {
    let m = mime_type.to_lowercase();
    if m.contains("webm") {
        "webm"
    } else if m.contains("mpeg") || m.contains("mp3") {
        "mp3"
    } else if m.contains("wav") {
        "wav"
    } else if m.contains("ogg") {
        "ogg"
    } else if m.contains("mp4") {
        "mp4"
    } else if m.contains("flac") {
        "flac"
    } else {
        "bin"
    }
}

/// Voice-dictation transcription.
///
/// QA mode (`APP_QA_MODE=1`) returns a deterministic transcript so
/// dictation can be tested end-to-end with no microphone or API key.
/// Outside QA, the first OpenAI-compatible provider with an API key
/// receives a multipart/`whisper-1` request; when none is configured
/// a friendly setup hint is returned instead of an error so the UI can
/// display it inline.
#[tauri::command]
pub async fn transcribe_audio(
    state: State<'_, AppState>,
    audio_base64: String,
    mime_type: String,
) -> Result<String, String> {
    use base64::Engine;
    if qa_mode_enabled() || state.secrets.is_qa_mode() {
        return Ok(
            "Draft a 3-slide summary comparing sleep duration and memory recall.".to_string(),
        );
    }
    let trimmed = audio_base64.trim();
    if trimmed.is_empty() {
        return Err("no audio provided to transcribe".to_string());
    }
    // Accept raw base64 or a data: URL prefix.
    let payload = trimmed
        .split_once(',')
        .map(|(_, rest)| rest)
        .filter(|_| trimmed.starts_with("data:"))
        .unwrap_or(trimmed);
    let audio_bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|e| format!("invalid audio data: {e}"))?;
    if audio_bytes.is_empty() {
        return Err("no audio provided to transcribe".to_string());
    }
    // Find the first enabled OpenAI-compatible provider with an API key.
    let providers_list = state.db.list_providers().map_err(|e| e.to_string())?;
    let mut chosen: Option<(String, String)> = None; // (base_url, api_key)
    for provider in providers_list.iter().filter(|p| p.enabled) {
        if let Some(base) = transcription_base_url(provider) {
            if let Some(key) = state.load_api_key(&provider.id) {
                if !key.trim().is_empty() {
                    chosen = Some((base.trim_end_matches('/').to_string(), key));
                    break;
                }
            }
        }
    }
    let Some((base_url, api_key)) = chosen else {
        return Ok("Cloud speech-to-text isn't configured yet. Add an OpenAI-compatible provider with an API key in Settings (OpenAI, OpenRouter, Groq, etc.) to enable cloud transcription, or use your browser's built-in speech recognition (mic in the composer) for quick dictation.".to_string());
    };
    let ext = mime_to_extension(&mime_type);
    let filename = format!("audio.{ext}");
    let boundary = format!("KotobaBoundary{}", uuid::Uuid::new_v4().as_simple());
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {mime_type}\r\n\r\n").as_bytes());
    body.extend_from_slice(&audio_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n--{boundary}--\r\n").as_bytes());
    let url = format!("{base_url}/audio/transcriptions");
    // Deployment egress policy: fail closed before any socket is opened so an
    // air-gapped install can never ship microphone audio to a remote endpoint.
    crate::providers::airgap::check_egress_allowed(&url).map_err(|error| {
        format!(
            "Transcription blocked by deployment egress policy: {error}. No audio was uploaded (fail-closed)."
        )
    })?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(&url)
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {api_key}"))
        .header(
            reqwest::header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await
        .map_err(|e| format!("transcription request failed: {e}"))?;
    let status = resp.status();
    let json = resp
        .json::<serde_json::Value>()
        .await
        .map_err(|e| format!("transcription response was not JSON: {e}"))?;
    if !status.is_success() {
        let detail = json
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| json.to_string());
        return Err(format!(
            "transcription failed (HTTP {}): {detail}",
            status.as_u16()
        ));
    }
    let text = json
        .get("text")
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return Ok("No speech was detected in the audio. Try speaking more clearly, or use your browser's speech recognition instead.".to_string());
    }
    Ok(text)
}

// ---------------------------------------------------------------------------
// #1 Files/Vision + #2 Project RAG/Folder Mount + #13 Vision Browser + #7 Usage
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserCaptureResult {
    pub capture_id: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
}

fn opt_string(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.trim().is_empty())
}

fn decode_upload_base64(payload: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let trimmed = payload.trim();
    let payload = trimmed
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(',').map(|(_, data)| data))
        .unwrap_or(trimmed);
    base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|e| format!("invalid file data: {e}"))
}

fn extension_from_filename(filename: &str) -> String {
    filename
        .rsplit('.')
        .next()
        .filter(|ext| ext.len() <= 10 && ext.chars().all(|c| c.is_ascii_alphanumeric()))
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn extension_from_mime(mime_type: &str) -> &'static str {
    let m = mime_type.to_lowercase();
    if m.contains("pdf") {
        "pdf"
    } else if m.contains("docx") || m.contains("word") {
        "docx"
    } else if m.contains("xlsx") || m.contains("spreadsheet") {
        "xlsx"
    } else if m.contains("pptx") || m.contains("presentation") {
        "pptx"
    } else if m.contains("csv") {
        "csv"
    } else if m.contains("markdown") {
        "md"
    } else if m.contains("png") {
        "png"
    } else if m.contains("jpeg") || m.contains("jpg") {
        "jpg"
    } else if m.contains("webp") {
        "webp"
    } else if m.contains("json") {
        "json"
    } else if m.contains("html") {
        "html"
    } else if m.contains("text/plain") || m.contains("text/") {
        "txt"
    } else {
        "bin"
    }
}

fn temp_upload_path(filename: &str, mime_type: &str) -> std::path::PathBuf {
    let mut ext = extension_from_filename(filename);
    if ext.is_empty() {
        ext = extension_from_mime(mime_type).to_string();
    }
    if ext.is_empty() {
        ext = "bin".to_string();
    }
    std::env::temp_dir().join(format!(
        "kotoba-upload-{}-file.{}",
        uuid::Uuid::new_v4(),
        ext
    ))
}

fn ensure_extracted_image_ready(
    extracted: &crate::knowledge::ExtractedFile,
    stored_mime: &str,
) -> Result<(), String> {
    let is_image = crate::knowledge::is_image_mime(&extracted.mime_type)
        || crate::knowledge::is_image_mime(stored_mime);
    if !is_image {
        return Ok(());
    }
    let has_payload = extracted
        .image_base64
        .as_ref()
        .is_some_and(|payload| !payload.trim().is_empty());
    if !has_payload {
        return Err(format!(
            "Image '{}' has no readable payload and cannot be attached. Try resizing, compressing, or re-saving it as PNG, JPEG, or WebP.",
            extracted.filename
        ));
    }
    Ok(())
}

fn extract_upload_bytes(
    bytes: Vec<u8>,
    filename: &str,
    mime_type: &str,
) -> Result<crate::knowledge::ExtractedFile, String> {
    let temp = temp_upload_path(filename, mime_type);
    let ext = temp
        .extension()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let expected_image_mime = if crate::knowledge::is_image_mime(mime_type) {
        Some(mime_type)
    } else {
        match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "webp" => Some("image/webp"),
            _ => None,
        }
    };
    if let Some(expected_mime) = expected_image_mime {
        crate::knowledge::validate_image_bytes(&bytes, expected_mime, filename)?;
    }
    std::fs::write(&temp, &bytes).map_err(|e| format!("failed to stage upload: {e}"))?;
    let result = crate::knowledge::extract_file_from_path(&temp);
    let _ = std::fs::remove_file(&temp);
    result
}

#[tauri::command]
pub async fn attach_file(
    state: State<'_, AppState>,
    conversation_id: Option<String>,
    project_id: Option<String>,
    path: String,
) -> Result<AttachmentRecord, String> {
    let path_str = path.trim().to_string();
    if path_str.is_empty() {
        return Err("path must not be empty".into());
    }
    let extracted = crate::knowledge::extract_file_from_path(std::path::Path::new(&path_str))?;
    ensure_extracted_image_ready(&extracted, &extracted.mime_type)?;
    state
        .db
        .add_attachment(
            opt_string(conversation_id),
            opt_string(project_id),
            &extracted.filename,
            &extracted.mime_type,
            Some(path_str),
            &extracted.extracted_text,
            extracted.image_base64.clone(),
            extracted.byte_size as i64,
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn attach_file_bytes(
    state: State<'_, AppState>,
    conversation_id: Option<String>,
    project_id: Option<String>,
    filename: Option<String>,
    mime_type: Option<String>,
    base64_data: Option<String>,
    path: Option<String>,
) -> Result<AttachmentRecord, String> {
    let filename = opt_string(filename).unwrap_or_else(|| "upload".to_string());
    let mime_type = opt_string(mime_type).unwrap_or_else(|| "application/octet-stream".to_string());
    let base64_payload = opt_string(base64_data);
    let local_path = opt_string(path);
    // Prefer the HTML file-input path when base64 bytes are present; fall
    // back to a local drag-drop path so both work seamlessly.
    if let Some(payload) = base64_payload {
        let bytes = decode_upload_base64(&payload)?;
        if bytes.is_empty() {
            return Err("no file data provided".into());
        }
        let extracted = extract_upload_bytes(bytes, &filename, &mime_type)?;
        ensure_extracted_image_ready(&extracted, &mime_type)?;
        return state
            .db
            .add_attachment(
                opt_string(conversation_id),
                opt_string(project_id),
                &extracted.filename,
                &extracted.mime_type,
                None,
                &extracted.extracted_text,
                extracted.image_base64.clone(),
                extracted.byte_size as i64,
            )
            .map_err(|e| e.to_string());
    }
    if let Some(local) = local_path {
        let extracted = crate::knowledge::extract_file_from_path(std::path::Path::new(&local))?;
        // Prefer caller-provided filename/mime when they are more specific.
        let stored_filename = if filename == "upload" {
            extracted.filename.clone()
        } else {
            filename
        };
        let stored_mime = if mime_type == "application/octet-stream" {
            extracted.mime_type.clone()
        } else {
            mime_type
        };
        ensure_extracted_image_ready(&extracted, &stored_mime)?;
        return state
            .db
            .add_attachment(
                opt_string(conversation_id),
                opt_string(project_id),
                &stored_filename,
                &stored_mime,
                Some(local),
                &extracted.extracted_text,
                extracted.image_base64.clone(),
                extracted.byte_size as i64,
            )
            .map_err(|e| e.to_string());
    }
    Err("provide path or base64_data to attach".into())
}

#[tauri::command]
pub async fn list_attachments(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<Vec<AttachmentRecord>, String> {
    state
        .db
        .list_attachments_for_conversation(&conversation_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_attachment(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_attachment(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn mount_project_folder(
    state: State<'_, AppState>,
    project_id: String,
    path: String,
) -> Result<Project, String> {
    let trimmed = path.trim().to_string();
    // Validate before persisting: storing a bad path left the project mounted
    // at nothing and silently indexed zero files.
    validate_mount_folder(&trimmed)?;
    let project = state
        .db
        .update_project_path(&project_id, Some(trimmed.clone()))
        .map_err(|e| e.to_string())?;
    let folder = std::path::Path::new(&trimmed);
    if let Ok(files) = crate::knowledge::scan_folder_files(folder, 200) {
        for file in files.iter().take(50) {
            if let Ok(extracted) = crate::knowledge::extract_file_from_path(file) {
                let fname = file
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| extracted.filename.clone());
                let chunks = crate::knowledge::chunk_text(
                    &extracted.extracted_text,
                    crate::knowledge::DEFAULT_CHUNK_CHARS,
                    crate::knowledge::DEFAULT_OVERLAP,
                );
                let _ = state.db.add_knowledge_file_with_chunks(
                    &project_id,
                    &fname,
                    Some(file.to_string_lossy().into_owned()),
                    &extracted.extracted_text,
                    &chunks,
                );
                // Hybrid Vector RAG: embed each inserted chunk.
                store_chunk_embeddings(&state.db, &project_id, &chunks);
            }
        }
    }
    Ok(project)
}

/// Reject mounts that point at a missing path or at a plain file.
fn validate_mount_folder(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty".into());
    }
    let folder = std::path::Path::new(trimmed);
    if !folder.exists() {
        return Err(format!("folder not found: {trimmed}"));
    }
    if !folder.is_dir() {
        return Err(format!("not a folder (it is a file): {trimmed}"));
    }
    Ok(())
}

/// One project-knowledge upload resolved to extracted text plus provenance.
struct KnowledgeUpload {
    filename: String,
    file_path: Option<String>,
    extracted: crate::knowledge::ExtractedFile,
}

/// Resolve the bytes behind a project-knowledge upload.
///
/// Base64 payloads (browser file inputs) are staged to a temp file with the
/// real extension and extracted through the normal file path; path uploads
/// must exist on disk. Either way a missing or empty upload is an error — the
/// old fallback inserted a knowledge file with zero chunks, so the UI showed a
/// successful import that retrieval could never match.
fn extract_knowledge_upload(
    file_name: Option<String>,
    file_size: Option<u64>,
    path: Option<String>,
    base64_data: Option<String>,
) -> Result<KnowledgeUpload, String> {
    if file_size == Some(0) {
        return Err("File not found or empty upload: the file has 0 bytes".into());
    }
    let requested_name = opt_string(file_name);
    let local_path = opt_string(path);
    let base64_payload = opt_string(base64_data);
    let fallback_name = requested_name.clone().or_else(|| {
        local_path.as_ref().and_then(|p| {
            std::path::Path::new(p)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
        })
    });
    if let Some(payload) = base64_payload {
        let bytes = decode_upload_base64(&payload)?;
        if bytes.is_empty() {
            return Err("File not found or empty upload: no file data provided".into());
        }
        let name = fallback_name.unwrap_or_else(|| "upload".to_string());
        let extracted = extract_upload_bytes(bytes, &name, "application/octet-stream")?;
        let filename = requested_name.unwrap_or_else(|| extracted.filename.clone());
        return Ok(KnowledgeUpload {
            filename,
            file_path: None,
            extracted,
        });
    }
    let Some(local) = local_path else {
        return Err("File not found or empty upload: provide a file path or file data".into());
    };
    let candidate = std::path::Path::new(&local);
    if !candidate.is_file() {
        return Err(format!(
            "File not found or empty upload: {local} is not an existing file"
        ));
    }
    let extracted = crate::knowledge::extract_file_from_path(candidate)?;
    let filename = requested_name.unwrap_or_else(|| extracted.filename.clone());
    Ok(KnowledgeUpload {
        filename,
        file_path: Some(local),
        extracted,
    })
}

#[tauri::command]
pub async fn add_project_knowledge_file(
    state: State<'_, AppState>,
    project_id: String,
    file_name: Option<String>,
    file_size: Option<u64>,
    path: Option<String>,
    base64_data: Option<String>,
) -> Result<KnowledgeFileRecord, String> {
    let upload = extract_knowledge_upload(file_name, file_size, path, base64_data)?;
    let chunks = crate::knowledge::chunk_text(
        &upload.extracted.extracted_text,
        crate::knowledge::DEFAULT_CHUNK_CHARS,
        crate::knowledge::DEFAULT_OVERLAP,
    );
    // Never index a file that yields no searchable chunks: it would look
    // imported in the UI while being unfindable by Project Knowledge RAG.
    if chunks.is_empty() {
        return Err(format!(
            "File not found or empty upload: '{}' has no extractable text to index (supported: txt, md, csv, tsv, json, xml, html, docx, xlsx, pptx, pdf)",
            upload.filename
        ));
    }
    let record = state
        .db
        .add_knowledge_file_with_chunks(
            &project_id,
            &upload.filename,
            upload.file_path,
            &upload.extracted.extracted_text,
            &chunks,
        )
        .map_err(|e| e.to_string())?;
    // Hybrid Vector RAG: compute embeddings for each inserted chunk.
    store_chunk_embeddings(&state.db, &project_id, &chunks);
    Ok(record)
}

#[tauri::command]
pub async fn list_project_knowledge_files(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Vec<KnowledgeFileRecord>, String> {
    state
        .db
        .list_knowledge_files(&project_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_project_knowledge_file(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    state
        .db
        .delete_knowledge_file(&id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn browser_capture_screenshot(
    app: tauri::AppHandle,
) -> Result<BrowserCaptureResult, String> {
    let (capture_id, path, width, height) = crate::browser::capture_screenshot(&app).await?;
    Ok(BrowserCaptureResult {
        capture_id,
        path,
        width,
        height,
    })
}

#[tauri::command]
pub async fn get_conversation_usage(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<UsageSummary, String> {
    state
        .db
        .get_conversation_usage(&conversation_id)
        .map_err(|e| e.to_string())
}

/// Result of an on-demand conversation compaction (see
/// [`compact_conversation`]).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactConversationResult {
    /// Prompt-token estimate after compaction (the next turn's starting size).
    pub tokens_used: u64,
    /// Effective context window the decision was made against.
    pub context_window: u64,
    /// Whether this call rewrote anything.
    pub compacted: bool,
    /// How many persisted messages were affected (trimmed tool records plus
    /// turns folded into the summary).
    pub messages_compacted: usize,
}

/// Compact one conversation's persisted history on demand.
///
/// Runs the same model-aware compaction the agent loop applies every round
/// (see [`compact_messages_if_needed`]) against the history that is replayed
/// into the prompt, and persists the mechanical half of it: bulky `output`
/// payloads of old tool rounds are rewritten inside `tool_calls_json`.
///
/// User and assistant text is never rewritten — replacing stored messages with
/// a digest would lose the user's history. Summarising older turns stays a
/// per-turn projection step, so this command reports exactly what the next
/// turn will send.
#[tauri::command]
pub async fn compact_conversation(
    state: State<'_, AppState>,
    conversation_id: String,
) -> Result<CompactConversationResult, String> {
    let db = state.db.clone();
    let context_window = conversation_context_window(&db, &conversation_id);
    // 1) Persisted trim of old tool outputs (idempotent, text untouched).
    let persisted = persist_tool_output_trim(&db, &conversation_id)?;
    // 2) The projection the next turn builds its prompt from.
    let history = db.list_messages(&conversation_id).map_err(|e| e.to_string())?;
    let mut messages = chat_history(history, "", true);
    let before_len = messages.len();
    let (tokens_used, compacted) = compact_messages_if_needed(&mut messages, 0, context_window, 0);
    let summarized = before_len.saturating_sub(messages.len());
    Ok(CompactConversationResult {
        tokens_used,
        context_window,
        compacted: compacted || persisted > 0,
        messages_compacted: persisted + summarized,
    })
}

/// Effective context window for one conversation: its selected model when set,
/// otherwise the default model, otherwise the cloud fallback.
fn conversation_context_window(db: &crate::storage::Database, conversation_id: &str) -> u64 {
    let selected = db
        .list_conversations()
        .ok()
        .and_then(|conversations| {
            conversations
                .into_iter()
                .find(|conversation| conversation.id == conversation_id)
        })
        .and_then(|conversation| conversation.model_id);
    let models = db.list_models().unwrap_or_default();
    let providers_list = db.list_providers().unwrap_or_default();
    match resolve_chat_model(&models, &providers_list, selected.as_deref()) {
        Ok((model, provider)) => effective_context_window(&model, &provider.kind),
        Err(_) => CLOUD_CONTEXT_WINDOW_FALLBACK,
    }
}

/// Rewrite bulky tool outputs stored in `tool_calls_json` for every assistant
/// row except the `keep_recent` most recent ones that carry tool records.
/// Returns how many rows were updated.
///
/// Idempotent: a trimmed payload is far below [`BULKY_TOOL_OUTPUT_CHARS`], so a
/// second call rewrites nothing. Tool records are replay material for the next
/// prompt; user/assistant text is never touched.
fn persist_tool_output_trim(
    db: &crate::storage::Database,
    conversation_id: &str,
) -> Result<usize, String> {
    let history = db.list_messages(conversation_id).map_err(|e| e.to_string())?;
    let tool_rows: Vec<&Message> = history
        .iter()
        .filter(|message| {
            message.role == "assistant"
                && message
                    .tool_calls_json
                    .as_deref()
                    .map(|json| !json.trim().is_empty())
                    .unwrap_or(false)
        })
        .collect();
    let keep_from = tool_rows.len().saturating_sub(KEEP_RECENT_TOOL_ROUNDS);
    let mut updated = 0usize;
    for row in tool_rows.iter().take(keep_from) {
        let Some(json) = row.tool_calls_json.as_deref() else {
            continue;
        };
        let Ok(mut records) = serde_json::from_str::<Vec<StoredToolCall>>(json) else {
            continue;
        };
        let mut changed = false;
        for record in records.iter_mut() {
            let Some(output) = record.output.as_ref() else {
                continue;
            };
            let rendered = output.to_string();
            if rendered.chars().count() <= BULKY_TOOL_OUTPUT_CHARS {
                continue;
            }
            let head: String = rendered.chars().take(TRIMMED_TOOL_HEAD_CHARS).collect();
            let dropped = rendered.chars().count().saturating_sub(head.chars().count());
            record.output = Some(serde_json::json!({
                "ok": true,
                "compacted": true,
                "note": format!("{TRIMMED_TOOL_OUTPUT_NOTE} ({dropped} more chars were dropped) — re-run the tool if the full result is still needed."),
                "truncated_output": head,
            }));
            changed = true;
        }
        if !changed {
            continue;
        }
        let encoded = serde_json::to_string(&records).map_err(|e| e.to_string())?;
        db.update_message_content(
            &row.id,
            &row.content,
            row.thinking.as_deref(),
            Some(&encoded),
        )
        .map_err(|e| e.to_string())?;
        updated += 1;
    }
    Ok(updated)
}

// ---------------------------------------------------------------------------
// Workspace mount / skills / usage (Wave 1 integration)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn pick_local_folder() -> Result<Option<String>, String> {
    crate::workspace_fs::pick_folder_native().await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MuseAuthStatus {
    pub available: bool,
    pub path: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfDocumentPayload {
    pub path: String,
    pub name: String,
    pub base64: String,
    pub text_preview: String,
    pub byte_len: usize,
}

#[tauri::command]
pub async fn check_muse_code_auth() -> Result<MuseAuthStatus, String> {
    let path = providers::muse_code::default_muse_auth_path();
    let path_string = path.as_ref().map(|p| p.to_string_lossy().into_owned());
    match providers::muse_code::read_local_muse_api_key() {
        Ok(_) => Ok(MuseAuthStatus {
            available: true,
            path: path_string,
            reason: None,
        }),
        Err(e) => Ok(MuseAuthStatus {
            available: false,
            path: path_string,
            reason: Some(e.to_string()),
        }),
    }
}

#[tauri::command]
pub async fn pick_local_pdf() -> Result<Option<String>, String> {
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut c = tokio::process::Command::new("powershell");
        c.args(["-NoProfile", "-STA", "-Command", "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = 'PDF Files (*.pdf)|*.pdf'; if ($d.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::Write($d.FileName) }"]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut c = tokio::process::Command::new("osascript");
        c.args([
            "-e",
            "POSIX path of (choose file of type {\"com.adobe.pdf\"})",
        ]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut c = tokio::process::Command::new("zenity");
        c.args(["--file-selection", "--file-filter=*.pdf"]);
        c
    };
    let output = command.output().await.map_err(|e| e.to_string())?;
    if !output.status.success() {
        #[cfg(target_os = "macos")]
        if String::from_utf8_lossy(&output.stderr).contains("-128") {
            return Ok(None);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if output.status.code() == Some(1) {
            return Ok(None);
        }
        return Err(format!(
            "PDF picker failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let selected = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
    let selected = selected.trim().to_string();
    Ok(if selected.is_empty() {
        None
    } else {
        Some(selected)
    })
}

#[tauri::command]
pub async fn read_local_pdf(path: String) -> Result<PdfDocumentPayload, String> {
    use base64::Engine as _;
    let path = path.trim().to_string();
    if path.is_empty() {
        return Err("path must not be empty".into());
    }
    let file_path = std::path::Path::new(&path);
    if !file_path.is_file() {
        return Err(format!("PDF file not found: {path}"));
    }
    const MAX_PDF_BYTES: u64 = 30 * 1024 * 1024;
    let metadata = std::fs::metadata(file_path).map_err(|e| e.to_string())?;
    if metadata.len() > MAX_PDF_BYTES {
        return Err("PDF exceeds the 30 MiB limit".into());
    }
    let bytes = std::fs::read(file_path).map_err(|e| format!("Failed to read PDF: {e}"))?;
    let byte_len = bytes.len();
    let name = file_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document.pdf".to_string());
    let text_preview = crate::knowledge::extract_file_from_path(file_path)
        .map(|e| e.extracted_text)
        .unwrap_or_default();
    Ok(PdfDocumentPayload {
        path,
        name,
        base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        text_preview,
        byte_len,
    })
}

#[tauri::command]
pub async fn set_project_mount_mode(
    state: State<'_, AppState>,
    project_id: String,
    mount_mode: String,
) -> Result<Project, String> {
    state
        .db
        .set_project_mount_mode(&project_id, &mount_mode)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_skills(state: State<'_, AppState>) -> Result<Vec<Skill>, String> {
    state.db.list_skills().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_skill(
    state: State<'_, AppState>,
    name: String,
    slug: String,
    description: String,
    instructions: String,
) -> Result<Skill, String> {
    state
        .db
        .create_skill(&name, &slug, &description, &instructions)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_skill(
    state: State<'_, AppState>,
    id: String,
    name: Option<String>,
    slug: Option<String>,
    description: Option<String>,
    instructions: Option<String>,
    enabled: Option<bool>,
) -> Result<Skill, String> {
    state
        .db
        .update_skill(&id, name, slug, description, instructions, enabled)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_skill(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_skill(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_usage_summary(
    state: State<'_, AppState>,
    conversation_id: Option<String>,
) -> Result<UsageSummary, String> {
    match conversation_id {
        Some(id) => state
            .db
            .get_conversation_usage_summary(&id)
            .map_err(|e| e.to_string()),
        None => state
            .db
            .get_global_usage_summary()
            .map_err(|e| e.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Web search settings (Built-in Free Search + BYOK providers)
//
// Mirrors `src/lib/ipc.ts`: `getWebSearchConfig`, `setWebSearchProvider`
// and `testWebSearch`. Provider selection lives in the `web_search_provider`
// setting (default `auto`); BYOK keys live in the OS keyring under
// `search:<provider>` (`search:tavily`, `search:brave`, `search:exa`,
// `search:serper`). The router in `crate::web::search::search` falls back
// to the keyless built-in tier whenever no configured BYOK key succeeds.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebSearchConfigured {
    pub tavily: bool,
    pub brave: bool,
    pub exa: bool,
    pub serper: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebSearchConfig {
    pub provider: String,
    pub configured: WebSearchConfigured,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebSearchTestResult {
    pub ok: bool,
    pub via: String,
    pub count: usize,
    pub sample: Option<String>,
    pub error: Option<String>,
}

fn has_search_secret(state: &AppState, provider: &str) -> bool {
    state
        .secrets
        .has_secret(&format!("search:{provider}"))
        .unwrap_or(false)
}

/// Shared web cache handle: `web_cache.db` sitting right next to
/// `kotoba.db` in the app data dir (`%LOCALAPPDATA%\kotoba\` on Windows,
/// `~/.local/share/kotoba/` elsewhere, temp dir in QA mode). Cache open
/// problems must never break search/fetch, so any failure degrades to a
/// throwaway in-memory cache.
pub(crate) fn open_web_cache() -> crate::web::WebCache {
    let path = web_cache_path();
    crate::web::WebCache::open(&path)
        .or_else(|_| crate::web::WebCache::open_in_memory())
        .expect("in-memory web cache")
}

fn web_cache_path() -> std::path::PathBuf {
    if std::env::var("APP_QA_MODE")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        if let Ok(p) = std::env::var("APP_QA_DB_PATH") {
            if !p.trim().is_empty() {
                if let Some(parent) = std::path::Path::new(&p).parent() {
                    if !parent.as_os_str().is_empty() {
                        return parent.join("web_cache.db");
                    }
                }
            }
        }
        return std::env::temp_dir().join("web-cache-qa.db");
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return std::path::PathBuf::from(local)
                .join("kotoba")
                .join("web_cache.db");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return std::path::PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("kotoba")
                .join("web_cache.db");
        }
    }
    std::env::temp_dir().join("web_cache.db")
}

/// Read the selected provider (`web_search_provider`, default `auto`) and
/// the BYOK keys from the OS keyring. An explicit BYOK choice offers only
/// that provider's key (the router still falls back to the keyless
/// built-in tier); `auto` offers every configured key; `builtin` offers
/// none. Keys are `search:tavily`, `search:brave`, `search:exa`,
/// `search:serper`.
pub(crate) fn load_search_keys(state: &AppState) -> (String, SearchKeys) {
    let settings = state.db.get_settings().unwrap_or_default();
    let provider = settings
        .get("web_search_provider")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "auto".to_string());
    let get = |p: &str| {
        state
            .secrets
            .get_secret(&format!("search:{p}"))
            .ok()
            .flatten()
            .filter(|k| !k.trim().is_empty())
    };
    let mut keys = SearchKeys {
        tavily: get("tavily"),
        brave: get("brave"),
        exa: get("exa"),
        serper: get("serper"),
    };
    let provider = match provider.as_str() {
        "built-in" | "builtin" | "built_in" | "free" | "none" => {
            keys = SearchKeys::default();
            "builtin".to_string()
        }
        "tavily" | "brave" | "exa" | "serper" => {
            let mut filtered = SearchKeys::default();
            match provider.as_str() {
                "tavily" => filtered.tavily = keys.tavily.clone(),
                "brave" => filtered.brave = keys.brave.clone(),
                "exa" => filtered.exa = keys.exa.clone(),
                _ => filtered.serper = keys.serper.clone(),
            }
            keys = filtered;
            provider.clone()
        }
        _ => "auto".to_string(),
    };
    (provider, keys)
}

fn web_search_config(state: &AppState) -> WebSearchConfig {
    let (provider, _) = load_search_keys(state);
    WebSearchConfig {
        provider,
        configured: WebSearchConfigured {
            tavily: has_search_secret(state, "tavily"),
            brave: has_search_secret(state, "brave"),
            exa: has_search_secret(state, "exa"),
            serper: has_search_secret(state, "serper"),
        },
    }
}

#[tauri::command]
pub async fn get_web_search_config(state: State<'_, AppState>) -> Result<WebSearchConfig, String> {
    Ok(web_search_config(&state))
}

#[tauri::command]
pub async fn set_web_search_provider(
    state: State<'_, AppState>,
    provider: String,
    api_key: Option<String>,
) -> Result<WebSearchConfig, String> {
    let provider = provider.trim().to_ascii_lowercase();
    if !matches!(
        provider.as_str(),
        "auto" | "builtin" | "built-in" | "tavily" | "brave" | "exa" | "serper"
    ) {
        return Err(format!(
            "unknown web search provider: {provider} (expected auto, builtin, tavily, brave, exa or serper)"
        ));
    }
    state
        .db
        .set_setting("web_search_provider", &provider)
        .map_err(|e| e.to_string())?;
    // A caller-supplied key updates the keyring for BYOK providers:
    // non-empty saves it, empty deletes it (mirrors `save_secret` /
    // `delete_secret` semantics in the frontend).
    if let Some(key) = api_key {
        if matches!(provider.as_str(), "tavily" | "brave" | "exa" | "serper") {
            let secret_key = format!("search:{provider}");
            let trimmed = key.trim();
            if trimmed.is_empty() {
                state.secrets.delete_secret(&secret_key)?;
            } else {
                state.secrets.save_secret(&secret_key, trimmed)?;
            }
        }
    }
    Ok(web_search_config(&state))
}

/// Fail-closed egress gate for the Settings → Web Search "Test" button.
///
/// The button runs the same remote backends as a real search, so every
/// endpoint the configured provider could contact is checked before a socket
/// is opened. `defense_airgap` always rejects; `enterprise`/`healthcare_hipaa`
/// reject unless the endpoint's host is on the egress allowlist.
fn guard_web_search_egress(provider: &str, keys: &SearchKeys) -> Result<(), String> {
    const BYOK: [(&str, &str); 4] = [
        ("tavily", "https://api.tavily.com/search"),
        ("brave", "https://api.search.brave.com/res/v1/web/search"),
        ("exa", "https://api.exa.ai/search"),
        ("serper", "https://google.serper.dev/search"),
    ];
    // Keyless tier used by `builtin` and as the `auto` fallback.
    const KEYLESS: [&str; 3] = [
        "https://html.duckduckgo.com/html/",
        "https://lite.duckduckgo.com/lite/",
        "https://www.bing.com/search",
    ];
    // Only the endpoints this configuration can actually reach are checked, so
    // an `auto` install with no BYOK keys is not blocked by an allowlist that
    // does not mention Tavily/Exa/Brave.
    let configured = |id: &str| match id {
        "tavily" => keys.tavily.is_some(),
        "brave" => keys.brave.is_some(),
        "exa" => keys.exa.is_some(),
        "serper" => keys.serper.is_some(),
        _ => false,
    };
    let mut endpoints: Vec<&str> = Vec::new();
    match provider {
        "tavily" | "brave" | "exa" | "serper" => {
            if let Some((_, url)) = BYOK.iter().find(|(id, _)| *id == provider) {
                endpoints.push(url);
            }
        }
        "builtin" => endpoints.extend(KEYLESS),
        _ => {
            endpoints.extend(KEYLESS);
            endpoints.extend(
                BYOK.iter()
                    .filter(|(id, _)| configured(id))
                    .map(|(_, url)| *url),
            );
        }
    }
    for endpoint in endpoints {
        crate::providers::airgap::check_egress_allowed(endpoint).map_err(|error| {
            format!(
                "Web search test blocked by deployment egress policy: {error}. No request was sent (fail-closed)."
            )
        })?;
    }
    Ok(())
}

#[tauri::command]
pub async fn test_web_search(
    state: State<'_, AppState>,
    query: String,
) -> Result<WebSearchTestResult, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Err("query must not be empty".into());
    }
    let (provider, keys) = load_search_keys(&state);
    // Deployment egress policy: the test button exercises the same remote
    // backends as a real search, so it must pass the same gate before any
    // socket is opened (air-gapped installs must not leak the query).
    guard_web_search_egress(&provider, &keys)?;
    let cache = open_web_cache();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let options = SearchOptions {
        query,
        max_results: 0,
        fresh: None,
        site: None,
    };
    let output = crate::web::search::search(&client, &cache, &options, &keys)
        .await
        .map_err(|e| e.to_string())?;
    let count = output.results.len();
    let via = output.via.clone();
    if count == 0 {
        return Ok(WebSearchTestResult {
            ok: false,
            via,
            count: 0,
            sample: None,
            error: Some(output.note.unwrap_or_else(|| "no results".to_string())),
        });
    }
    let sample = output.results.first().map(|hit| {
        if !hit.title.trim().is_empty() {
            hit.title.clone()
        } else {
            hit.snippet.clone()
        }
    });
    Ok(WebSearchTestResult {
        ok: true,
        via,
        count,
        sample,
        error: output.note,
    })
}

// ---------------------------------------------------------------------------
// Built-in Local AI (one-click private GPU model lifecycle)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_local_ai_status(
    state: State<'_, AppState>,
) -> Result<crate::local_ai::LocalAiStatus, String> {
    Ok(state.local_ai.status(&state.db))
}

#[tauri::command]
pub async fn setup_local_ai(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::local_ai::LocalAiStatus, String> {
    state
        .local_ai
        .setup_and_register(Some(&app), &state.db, &state.secrets)
        .await
}

#[tauri::command]
pub async fn cancel_local_ai_setup(state: State<'_, AppState>) -> Result<(), String> {
    state.local_ai.cancel_setup();
    Ok(())
}

#[tauri::command]
pub async fn rollback_local_ai(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::local_ai::LocalAiStatus, String> {
    state
        .local_ai
        .rollback_runtime(Some(&app), &state.db, &state.secrets)
}

#[tauri::command]
pub async fn start_local_ai(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::local_ai::LocalAiStatus, String> {
    let status = state.local_ai.status(&state.db);
    let api_key = status
        .provider_id
        .as_deref()
        .and_then(|id| state.load_api_key(id))
        .unwrap_or_default();
    state
        .local_ai
        .ensure_running(Some(&app), &state.db, &api_key)
        .await?;
    Ok(state.local_ai.status(&state.db))
}

#[tauri::command]
pub async fn stop_local_ai(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::local_ai::LocalAiStatus, String> {
    Ok(state.local_ai.stop(Some(&app), &state.db))
}

#[tauri::command]
pub async fn uninstall_local_ai(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::local_ai::LocalAiStatus, String> {
    state
        .local_ai
        .uninstall(Some(&app), &state.db, &state.secrets)
}

// ---------------------------------------------------------------------------
// Refactor regression guards: stream/approval RAII, artifact HTML hardening,
// deployment-profile persistence and atomic artifact versions.
// ---------------------------------------------------------------------------
#[cfg(test)]
mod ref_hardening_tests {
    use super::*;
    use crate::providers::airgap::{AirGapGuard, DeploymentProfile};
    use crate::{ActiveStreamGuard, ActiveStreams, PendingApprovalGuard, PendingApprovals};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    fn empty_streams() -> ActiveStreams {
        Arc::new(Mutex::new(HashMap::new()))
    }

    #[test]
    fn stream_guard_cleans_up_on_release_and_on_drop() {
        let streams = empty_streams();
        let mut guard = ActiveStreamGuard::try_register(streams.clone(), "conv-1")
            .expect("first turn claims the conversation");
        assert!(
            ActiveStreamGuard::try_register(streams.clone(), "conv-1").is_err(),
            "a concurrent turn must be rejected while the guard is alive"
        );
        // Explicit release frees the conversation before the terminal event.
        guard.release();
        assert!(streams.lock().unwrap().is_empty());
        drop(guard);

        // An early return / panic / aborted task drops the guard instead.
        let abandoned = ActiveStreamGuard::try_register(streams.clone(), "conv-1").unwrap();
        drop(abandoned);
        assert!(
            streams.lock().unwrap().is_empty(),
            "dropping the guard must never leak a permanent busy entry"
        );
        assert!(ActiveStreamGuard::try_register(streams, "conv-1").is_ok());
    }

    #[test]
    fn stale_stream_guard_never_evicts_a_newer_registration() {
        let streams = empty_streams();
        let stale = ActiveStreamGuard::try_register(streams.clone(), "conv-1").unwrap();
        // Simulates `unregister_stream` / a cancellation path freeing the key.
        streams.lock().unwrap().remove("conv-1");
        let _newer = ActiveStreamGuard::try_register(streams.clone(), "conv-1")
            .expect("a newer turn may claim the freed conversation");
        drop(stale);
        assert!(
            streams.lock().unwrap().contains_key("conv-1"),
            "a late drop from an older generation must not evict the newer turn"
        );
    }

    #[test]
    fn pending_approval_guard_removes_the_sender_on_drop() {
        let pending: PendingApprovals = Arc::new(Mutex::new(HashMap::new()));
        let (tx, _rx) = tokio::sync::oneshot::channel::<bool>();
        let guard = PendingApprovalGuard::register(pending.clone(), "req-1", tx);
        assert_eq!(guard.request_id(), "req-1");
        assert!(pending.lock().unwrap().contains_key("req-1"));
        drop(guard);
        assert!(
            pending.lock().unwrap().is_empty(),
            "a dropped approval await must not leave a permanent map entry"
        );
    }

    #[test]
    fn artifact_html_hardening_strips_active_content() {
        let slides = r#"{"slides":[{"title":"T","html":"<div style=\"color:red\"><h1>Hi</h1><script>alert(1)</script><img src=\"shot.png\" onerror=\"alert(2)\"><a href=\"javascript:alert(3)\">x</a></div>"}]}"#;
        let cleaned =
            scrub_artifact_content(slides, "slides").expect("active content must be scrubbed");
        for banned in ["<script", "alert(1)", "onerror", "javascript:"] {
            assert!(!cleaned.contains(banned), "{banned} survived: {cleaned}");
        }
        // Non-dangerous markup, styles and text are preserved verbatim.
        assert!(cleaned.contains("<h1>Hi</h1>"));
        assert!(cleaned.contains("color:red"));
        assert!(cleaned.contains("shot.png"));
        assert!(cleaned.contains("\"title\":\"T\""));
    }

    #[test]
    fn artifact_html_hardening_covers_obfuscated_schemes_and_clean_content() {
        // Character references are decoded before the scheme is judged.
        let obfuscated = r#"{"html":"<a href=\"java&#115;cript:alert(1)\">x</a>"}"#;
        let cleaned = scrub_artifact_content(obfuscated, "doc").expect("must be scrubbed");
        assert!(!cleaned.contains("href"), "{cleaned}");
        // Tab/newline splicing is the other classic bypass.
        let spliced = "{\"html\":\"<a href=\\\"java\\tscript:alert(1)\\\">x</a>\"}";
        assert!(!scrub_artifact_content(spliced, "doc")
            .unwrap()
            .contains("href"));
        // Inline documents go with their whole body.
        let srcdoc = r#"{"html":"<iframe srcdoc=\"<script>alert(1)</script>\"></iframe>"}"#;
        assert_eq!(
            scrub_artifact_content(srcdoc, "design").unwrap(),
            r#"{"html":""}"#
        );
        // Remote resource loads are dropped without touching the rest.
        let link =
            r#"{"html":"<link rel=stylesheet href=\"https://evil.example/x.css\"><p>ok</p>"}"#;
        assert_eq!(
            scrub_artifact_content(link, "design").unwrap(),
            r#"{"html":"<p>ok</p>"}"#
        );

        // Untouched content stays byte-identical (no needless version churn)…
        let clean = r#"{"html":"<h1>Fine &amp; clear</h1><p>3 &lt; 5</p>"}"#;
        assert!(scrub_artifact_content(clean, "doc").is_none());
        // …and kinds that never render HTML are never rewritten.
        assert!(scrub_artifact_content(
            r#"{"slides":[{"html":"<script>alert(1)</script>"}]}"#,
            "sheet"
        )
        .is_none());
        // Unparseable JSON is left to the existing error handling.
        assert!(scrub_artifact_content("{not json <script>", "slides").is_none());
    }

    #[test]
    fn artifact_update_and_restore_keep_content_and_versions_in_one_step() {
        let db = crate::storage::Database::open_in_memory().unwrap();
        let artifact = db
            .create_artifact(None, None, "doc", "Title", r#"{"html":"<p>v1</p>"}"#)
            .unwrap();
        let updated = db
            .update_artifact(
                &artifact.id,
                None,
                Some(r#"{"html":"<p>v2</p>"}"#.to_string()),
                true,
            )
            .unwrap();
        let versions = db.list_artifact_versions(&artifact.id).unwrap();
        assert_eq!(
            versions.len(),
            2,
            "update must snapshot exactly one version"
        );
        assert_eq!(versions[0].content_json, updated.content_json);

        let restored = db
            .restore_artifact_version(&artifact.id, versions[1].id.as_str())
            .unwrap();
        assert_eq!(restored.content_json, r#"{"html":"<p>v1</p>"}"#);
        assert_eq!(
            db.get_artifact(&artifact.id).unwrap().unwrap().content_json,
            r#"{"html":"<p>v1</p>"}"#
        );
        let after = db.list_artifact_versions(&artifact.id).unwrap();
        assert_eq!(after.len(), 3, "restore is itself snapshotted");
        assert_eq!(after[0].content_json, r#"{"html":"<p>v1</p>"}"#);
    }

    #[test]
    fn web_search_test_gate_blocks_air_gap_and_checks_only_reachable_endpoints() {
        let _lock = crate::providers::airgap::test_state_guard();
        AirGapGuard::reset();
        let no_keys = SearchKeys::default();
        // Standard profile: nothing is blocked.
        assert!(guard_web_search_egress("auto", &no_keys).is_ok());

        AirGapGuard::set_profile(DeploymentProfile::DefenseAirgap);
        assert!(
            guard_web_search_egress("builtin", &no_keys).is_err(),
            "air-gapped installs must not run a keyless remote search test"
        );
        assert!(guard_web_search_egress("tavily", &no_keys).is_err());

        // Allowlist profile: keyless endpoints stay blocked, and a BYOK
        // endpoint is only checked when a key is actually configured.
        AirGapGuard::configure(DeploymentProfile::Enterprise, ["api.tavily.com"]);
        assert!(guard_web_search_egress("builtin", &no_keys).is_err());
        let tavily_only = SearchKeys {
            tavily: Some("k".to_string()),
            ..SearchKeys::default()
        };
        assert!(guard_web_search_egress("tavily", &tavily_only).is_ok());
        assert!(
            guard_web_search_egress("auto", &no_keys).is_err(),
            "auto still reaches the keyless tier"
        );
        assert_eq!(
            AirGapGuard::check_egress_allowed("https://auth.openai.com/oauth/token").is_ok(),
            false,
            "the ChatGPT OAuth token endpoint is not allowlisted"
        );
        AirGapGuard::reset();
    }

    #[test]
    fn deployment_profile_round_trips_and_persists_from_the_guard() {
        let _lock = crate::providers::airgap::test_state_guard();
        AirGapGuard::reset();
        AirGapGuard::clear_profile_observer();
        let db = crate::storage::Database::open_in_memory().unwrap();
        assert_eq!(db.load_deployment_profile(), None);

        let observer_db = db.clone();
        AirGapGuard::set_profile_observer(Arc::new(move |profile| {
            let _ = observer_db.persist_deployment_profile(profile);
        }));
        AirGapGuard::set_profile(DeploymentProfile::HealthcareHipaa);
        assert_eq!(
            db.load_deployment_profile(),
            Some(DeploymentProfile::HealthcareHipaa),
            "every guard change must reach the settings table"
        );

        AirGapGuard::configure(DeploymentProfile::DefenseAirgap, Vec::<String>::new());
        assert_eq!(
            db.load_deployment_profile(),
            Some(DeploymentProfile::DefenseAirgap)
        );
        assert!(
            crate::local_ai::is_air_gap_mode(),
            "Local AI must consult the guard, not just the environment"
        );

        db.set_setting(
            crate::storage::DEPLOYMENT_ALLOWLIST_SETTING,
            "api.acme.com, .internal.acme.com;\nthird.example",
        )
        .unwrap();
        assert_eq!(
            db.load_deployment_allowlist(),
            vec![
                "api.acme.com".to_string(),
                ".internal.acme.com".to_string(),
                "third.example".to_string()
            ]
        );

        AirGapGuard::clear_profile_observer();
        AirGapGuard::reset();
    }
}
