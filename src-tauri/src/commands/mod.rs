//! Tauri IPC command handlers.
//!
//! Each handler is a thin translation layer from the frontend to the
//! storage / secrets layers. All errors are flattened to `String` for Tauri.

mod agent_tools;

use std::collections::HashMap;

use tauri::State;

use crate::AppState;
use crate::web::{SearchKeys, SearchOptions};
use crate::providers::{self, AssistantToolCall, LlmProvider, StreamEvent, UnifiedChatRequest, UnifiedMessage};
use crate::storage::{
    Artifact, AttachmentRecord, Bootstrap, Conversation, CreateConversationInput,
    CreateProjectInput, CreateScheduledTaskInput, KnowledgeFileRecord, McpServer,
    MemoryItem, Message, Model, Project, Provider, ScheduledTask, SearchHit,
    UpdateConversationPatch, UpsertMcpServerInput, UpsertProviderInput, UsageSummary,
};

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
    state.db.create_conversation(input).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_conversation(
    state: State<'_, AppState>,
    id: String,
    patch: UpdateConversationPatch,
) -> Result<Conversation, String> {
    state.db.update_conversation(&id, patch).map_err(|e| e.to_string())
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
pub async fn set_setting(state: State<'_, AppState>, key: String, value: String) -> Result<(), String> {
    state.db.set_setting(&key, &value).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn save_secret(state: State<'_, AppState>, key: String, value: String) -> Result<(), String> {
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

const SECRET_KEY_PREFIX: &str = "provider:";

fn secret_key(provider_id: &str) -> String { format!("{SECRET_KEY_PREFIX}{provider_id}") }

#[tauri::command]
pub async fn detect_local_providers() -> Result<LocalProviderProbe, String> {
    let ollama_url = "http://127.0.0.1:11434".to_string();
    let strata_url = "http://127.0.0.1:8000".to_string();
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_millis(700)).build().map_err(|e| e.to_string())?;
    let ollama_fut = async {
        let resp = client.get(format!("{ollama_url}/api/tags")).send().await;
        match resp {
            Ok(r) if r.status().is_success() => {
                let count = r.json::<serde_json::Value>().await.ok().and_then(|v| v.get("models").and_then(|m| m.as_array()).map(|a| a.len())).unwrap_or(0);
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
    Ok(LocalProviderProbe { ollama_detected, ollama_url, ollama_models, strata_detected, strata_url })
}

#[tauri::command]
pub async fn list_providers(state: State<'_, AppState>) -> Result<Vec<Provider>, String> {
    state.db.list_providers().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_provider(state: State<'_, AppState>, input: AddProviderInput) -> Result<Provider, String> {
    let provider = state.db.upsert_provider(UpsertProviderInput { id: None, name: input.name, kind: input.kind, base_url: input.base_url, enabled: Some(true) }).map_err(|e| e.to_string())?;
    if let Some(key) = input.api_key.filter(|k| !k.trim().is_empty()) {
        state.secrets.save_secret(&secret_key(&provider.id), &key)?;
    }
    Ok(provider)
}

#[tauri::command]
pub async fn update_provider(state: State<'_, AppState>, input: UpdateProviderInput) -> Result<Provider, String> {
    let current = state.db.list_providers().map_err(|e| e.to_string())?.into_iter().find(|p| p.id == input.id).ok_or_else(|| format!("provider not found: {}", input.id))?;
    let updated = state.db.upsert_provider(UpsertProviderInput { id: Some(input.id.clone()), name: input.name, kind: current.kind, base_url: input.base_url.or(current.base_url), enabled: None }).map_err(|e| e.to_string())?;
    if let Some(key) = input.api_key.filter(|k| !k.trim().is_empty()) {
        state.secrets.save_secret(&secret_key(&input.id), &key)?;
    }
    Ok(updated)
}

/// Resolve the oneshot for a pending tool approval. Used by the frontend
/// approval modal (`respond_tool_approval`).
#[tauri::command]
pub async fn respond_tool_approval(state: State<'_, AppState>, request_id: String, approved: bool) -> Result<(), String> {
    let sender = state.pending_approvals.lock().expect("pending approvals mutex poisoned").remove(&request_id).ok_or_else(|| format!("approval not found: {request_id}"))?;
    sender.send(approved).map_err(|_| "approval channel closed".to_string())?;
    Ok(())
}

/// Delete `message_id` and every later message in the conversation.
#[tauri::command]
pub async fn truncate_messages_from(state: State<'_, AppState>, conversation_id: String, message_id: String) -> Result<usize, String> {
    state.db.truncate_messages_from(&conversation_id, &message_id).map_err(|e| e.to_string())
}

/// Copy real message rows up to (and including) `up_to_message_id` into a
/// new conversation and return it.
#[tauri::command]
pub async fn fork_conversation_from(state: State<'_, AppState>, conversation_id: String, up_to_message_id: String) -> Result<Conversation, String> {
    state.db.fork_conversation_from(&conversation_id, &up_to_message_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_provider(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_provider(&id).map_err(|e| e.to_string())?;
    let _ = state.secrets.delete_secret(&secret_key(&id));
    Ok(())
}

#[tauri::command]
pub async fn validate_and_sync_models(state: State<'_, AppState>, provider_id: String) -> Result<Vec<Model>, String> {
    let provider = state.db.list_providers().map_err(|e| e.to_string())?.into_iter().find(|p| p.id == provider_id).ok_or_else(|| format!("provider not found: {provider_id}"))?;
    let api_key = state.load_api_key(&provider_id);
    let llm = providers::build_provider(&provider, api_key).map_err(|e| e.to_string())?;
    let discovered = llm.validate_and_list_models().await.map_err(|e| e.to_string())?;
    state.db.replace_provider_models(&provider_id, &discovered).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_model_enabled(state: State<'_, AppState>, model_id: String, enabled: bool) -> Result<Model, String> {
    state.db.set_model_enabled(&model_id, enabled).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn bulk_set_models_enabled(state: State<'_, AppState>, provider_id: String, mode: String) -> Result<Vec<Model>, String> {
    state.db.bulk_set_models_enabled(&provider_id, &mode).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_manual_model(state: State<'_, AppState>, provider_id: String, model_id: String, display_name: String) -> Result<Model, String> {
    state.db.add_manual_model(&provider_id, &model_id, &display_name).map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn start_chatgpt_oauth(state: State<'_, AppState>, provider_name: String) -> Result<Provider, String> {
    let client_id = "app_EMoamEEZ73f0CkXaXp7hrann".to_string();
    let (access_token, _refresh, _auth_url) = providers::chatgpt_oauth::run_pkce_loopback(&client_id).await.map_err(|e| e.to_string())?;
    let provider = state.db.upsert_provider(UpsertProviderInput { id: None, name: provider_name, kind: "chatgpt_oauth".to_string(), base_url: None, enabled: Some(true) }).map_err(|e| e.to_string())?;
    state.secrets.save_secret(&secret_key(&provider.id), &access_token)?;
    let discovered = providers::chatgpt_oauth::ChatGptOAuthProvider::new(&provider, Some(access_token.clone())).validate_and_list_models().await.map_err(|e| e.to_string())?;
    state.db.replace_provider_models(&provider.id, &discovered).map_err(|e| e.to_string())?;
    Ok(provider)
}

#[tauri::command]
pub async fn start_mistral_vibe_login(state: State<'_, AppState>, provider_name: String) -> Result<Provider, String> {
    // Native Mistral Vibe (Student credit / Pro) PKCE S256 browser sign-in:
    // obtains an api_key via the Mistral Console vibe flow, stores it in
    // the keyring/secrets store just like chatgpt_oauth, and returns a
    // newly created/updated Provider of kind `mistral_vibe`.
    let api_key = providers::mistral_vibe::run_mistral_vibe_sign_in().await.map_err(|e| e.to_string())?;
    // Re-login updates the existing Mistral Vibe provider instead of
    // creating a duplicate row.
    let existing_id = state
        .db
        .list_providers()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.kind == providers::KIND_MISTRAL_VIBE)
        .map(|p| p.id);
    let provider = state.db.upsert_provider(UpsertProviderInput { id: existing_id, name: provider_name, kind: providers::KIND_MISTRAL_VIBE.to_string(), base_url: Some("https://api.mistral.ai/v1".to_string()), enabled: Some(true) }).map_err(|e| e.to_string())?;
    state.secrets.save_secret(&secret_key(&provider.id), &api_key)?;
    let llm = providers::build_provider(&provider, Some(api_key.clone())).map_err(|e| e.to_string())?;
    let discovered = llm.validate_and_list_models().await.map_err(|e| e.to_string())?;
    state.db.replace_provider_models(&provider.id, &discovered).map_err(|e| e.to_string())?;
    Ok(provider)
}

#[tauri::command]
pub async fn list_messages(state: State<'_, AppState>, conversation_id: String) -> Result<Vec<Message>, String> {
    state.db.list_messages(&conversation_id).map_err(|e| e.to_string())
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

/// Read the autonomy setting controlling tool-call approvals.
/// The frontend persists `autonomyMode`; `autonomy` is accepted as a
/// back-compat alias (spec key). Empty/unknown means `autonomous`.
fn autonomy_mode_from_db(db: &crate::storage::Database) -> String {
    let Ok(settings) = db.get_settings() else { return String::new(); };
    for key in ["autonomy", "autonomyMode", "autonomy_mode"] {
        if let Some(mode) = settings.get(key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            return mode;
        }
    }
    String::new()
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
    let summary = format!("Tool '{tool_name}' requires approval under autonomy mode '{mode}'. Allow this tool call?");
    let args_preview: String = args_json.chars().take(240).collect();
    let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
    pending.lock().expect("pending approvals mutex poisoned").insert(request_id.clone(), tx);
    let _ = app.emit("agent://approval_needed", serde_json::json!({
        "request_id": request_id,
        "tool_name": tool_name,
        "summary": summary,
        "args_preview": args_preview,
    }));
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(120), rx).await;
    let _ = pending.lock().expect("pending approvals mutex poisoned").remove(&request_id);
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
async fn execute_tool_gated(
    app: &tauri::AppHandle,
    db: &crate::storage::Database,
    pending: &crate::PendingApprovals,
    conversation_id: &str,
    tool_name: &str,
    args_json: &str,
) -> agent_tools::ToolResult {
    if let Some(denial) = check_tool_approval(app, db, pending, tool_name, args_json).await {
        return denial;
    }
    agent_tools::execute_tool(app, db, conversation_id, tool_name, args_json).await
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
    let conv_id = input.conversation_id;
    let db = state.db.clone();
    let models = db.list_models().map_err(|e| e.to_string())?;
    let providers = db.list_providers().map_err(|e| e.to_string())?;
    let chosen = input
        .model_id
        .as_deref()
        .and_then(|id| models.iter().find(|m| m.id == id || m.model_id == id))
        .or_else(|| models.iter().find(|m| m.enabled))
        .or_else(|| models.first());
    let (model, provider) = chosen
        .and_then(|model| {
            providers
                .iter()
                .find(|provider| provider.id == model.provider_id)
                .map(|provider| (model, provider))
        })
        .ok_or_else(|| "no provider configured - add a provider first".to_string())?;
    let llm = providers::build_provider(provider, state.load_api_key(&provider.id))
        .map_err(|e| e.to_string())?;
    let is_mock = llm.kind() == providers::KIND_MOCK_STUDIO;
    let streams = state.streams.clone();
    let pending_approvals = state.pending_approvals.clone();
    let cancel = tokio_util::sync::CancellationToken::new();
    // MCP tools -> model: built-in definitions plus every enabled MCP
    // server's tools (discovered with cache). Rebuilt every turn so
    // newly enabled servers / edits take effect immediately.
    let tool_definitions = if is_mock { Vec::new() } else { agent_tools::definitions_with_mcp(&db).await };
    let (user_message, assistant_message, mut request) = {
        let mut active = streams.lock().expect("streams mutex poisoned");
        if active.contains_key(&conv_id) {
            return Err("This conversation already has an active response".into());
        }
        let user_message = db
            .insert_message(&conv_id, "user", &input.content)
            .map_err(|e| e.to_string())?;
        let assistant_message = db
            .insert_message(&conv_id, "assistant", "")
            .map_err(|e| e.to_string())?;
        let history = db.list_messages(&conv_id).map_err(|e| e.to_string())?;
        let mut messages = chat_history(history, &assistant_message.id, !is_mock);
        let mut system_prompt: String = input
            .system_prompt
            .filter(|prompt| !prompt.trim().is_empty())
            .or_else(|| Some(agent_tools::SYSTEM_PROMPT.to_string()))
            .unwrap_or_default();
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
            if let Ok(hits) = db.search_project_knowledge(&pid, &input.content, 5) {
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
        // #1: Conversation attachments — extracted text snippets (16k budget)
        // plus image payloads on the latest user message for vision models.
        if let Ok(attachments) = db.list_attachments_for_conversation(&conv_id) {
            let mut text_budget: usize = 16_000;
            let mut text_parts: Vec<String> = Vec::new();
            let mut image_parts: Vec<providers::ImagePart> = Vec::new();
            for att in &attachments {
                let text = att.extracted_text.trim();
                if !text.is_empty() && text_budget > 0 {
                    let mut take = text.len().min(text_budget);
                    while take > 0 && !text.is_char_boundary(take) {
                        take -= 1;
                    }
                    text_parts.push(format!("- {}: {}", att.filename, &text[..take]));
                    text_budget = text_budget.saturating_sub(take);
                }
                if let Some(img) = att.image_base64.as_ref().filter(|s| !s.is_empty()) {
                    image_parts.push(providers::ImagePart {
                        mime_type: att.mime_type.clone(),
                        data_base64: img.clone(),
                    });
                }
            }
            if !text_parts.is_empty() {
                system_prompt.push_str("\n\n## Conversation Attachments\n");
                system_prompt.push_str(&text_parts.join("\n"));
            }
            if !image_parts.is_empty() {
                if let Some(latest_user) = messages.iter_mut().rev().find(|m| m.role == "user") {
                    latest_user.images = image_parts;
                }
            }
        }
        // #7: Context compaction — keep long sessions under model limits.
        let total_chars: usize = messages
            .iter()
            .map(|message| {
                message.content.len()
                    + message.reasoning_content.as_ref().map_or(0, |s| s.len())
            })
            .sum();
        if total_chars > 180_000 && messages.len() > 10 {
            let split = messages.len() / 2;
            let oldest = &messages[..split];
            let mut summary_parts: Vec<String> = Vec::new();
            let mut joined_len = 0usize;
            for message in oldest.iter() {
                let content = message.content.trim();
                if content.is_empty() {
                    continue;
                }
                let line = format!("{}: {}", message.role, content);
                joined_len += line.len();
                summary_parts.push(line);
                if joined_len > 4_000 {
                    break;
                }
            }
            let mut summary = summary_parts.join("\n");
            if summary.chars().count() > 4_000 {
                summary = summary.chars().take(4_000).collect();
            }
            let summary_message = UnifiedMessage::text(
                "user",
                format!("[Earlier conversation summary: {}]", summary),
            );
            let tail = messages.split_off(split);
            messages = Vec::new();
            messages.push(summary_message);
            messages.extend(tail);
        }
        let request = UnifiedChatRequest {
            messages,
            model_id: model.model_id.clone(),
            effort: input.effort,
            system_prompt: Some(system_prompt),
            session_id: Some(conv_id.clone()),
            tools: tool_definitions,
        };
        active.insert(conv_id.clone(), cancel.clone());
        (user_message, assistant_message, request)
    };

    let assistant_id = assistant_message.id.clone();
    let model = model.clone();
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
                // Soft deadline: warn the model to wrap up while it still
                // has 3 tool rounds left, instead of losing its work at
                // the hard limit below.
                if round == MAX_ROUNDS - 3 {
                    request.messages.push(UnifiedMessage::text(
                        "user",
                        "3 tool rounds remaining — finish gathering and create any requested artifacts/final response now.",
                    ));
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
                                    let (conversation_id, message_id) = ids();
                                    match event {
                                        StreamEvent::TextDelta { delta, .. } => {
                                            let delta = if assistant.content.is_empty() && !full_content.is_empty()
                                                && !full_content.ends_with('\n') && !delta.starts_with('\n')
                                            {
                                                format!("\n\n{delta}")
                                            } else { delta };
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
                                            let _ = db.record_usage(&conv_id, &model.model_id, tokens_in as i64, tokens_out as i64);
                                        }
                                        _ => {}
                                    }
                                }
                            },
                        )
                    } => result,
                };
                if let Some(error) = stream_error {
                    return Err(error);
                }
                provider_result.map_err(|e| e.to_string())?;
                if is_mock || calls.is_empty() {
                    records.extend(calls);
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
                        let result = tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return Err("cancelled".into()),
                            result = execute_tool_gated(&app, &db, &pending_approvals, &conv_id, &call.name, &call.args_json) => result,
                        };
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
                        let conv_c = conv_id.clone();
                        let name_c = call.name.clone();
                        let args_c = call.args_json.clone();
                        set.spawn(async move {
                            let result = execute_tool_gated(&app_c, &db_c, &pending_c, &conv_c, &name_c, &args_c).await;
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
                request.messages.extend(tool_exchange(assistant, &records[start..]));
                // Vision-guided self-verification: when browser_screenshot succeeds, feed the
                // captured PNG back to multimodal models so they can inspect the live page visually.
                let mut screenshot_images = Vec::new();
                let mut screenshot_ids = Vec::new();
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
                                screenshot_ids.push(cap_id.to_string());
                            }
                        }
                    }
                }
                if !screenshot_images.is_empty() {
                    let mut vision_msg = UnifiedMessage::text(
                        "user",
                        format!(
                            "Visual inspection of your live browser screenshot ({}). Verify that the page shows the desired state cleanly (no obstructing dialogs/popups, animations finished). If anything is incomplete, continue interacting and capture a fresh screenshot before embedding it.",
                            screenshot_ids.join(", ")
                        ),
                    );
                    vision_msg.images = screenshot_images;
                    request.messages.push(vision_msg);
                }
            }
            // Graceful wrap-up: one final tools-free call so the user
            // ALWAYS gets their researched answer instead of losing
            // every prior round of work.
            {
                let mut wrapup_request = request.clone();
                wrapup_request.tools = Vec::new();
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
                                            full_content.push_str(&delta);
                                            emit(StreamEvent::TextDelta { conversation_id, message_id, delta });
                                        }
                                        StreamEvent::ThinkingDelta { delta, .. } => {
                                            full_thinking.push_str(&delta);
                                            emit(StreamEvent::ThinkingDelta { conversation_id, message_id, delta });
                                        }
                                        StreamEvent::Error { error, .. } => wrapup_stream_error = Some(error),
                                        StreamEvent::Usage { tokens_in, tokens_out, .. } => {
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
        streams
            .lock()
            .expect("streams mutex poisoned")
            .remove(&conv_id);
        let (conversation_id, message_id) = ids();
        emit(match result {
            Ok(()) => StreamEvent::Done {
                conversation_id,
                message_id,
            },
            Err(error) => StreamEvent::Error {
                conversation_id,
                message_id,
                error,
            },
        });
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
    let chosen = if !default_model_id.trim().is_empty() {
        models.iter().find(|m| m.id == default_model_id || m.model_id == default_model_id)
    } else { None }
    .or_else(|| models.iter().find(|m| m.enabled))
    .or_else(|| models.first());
    let (model, provider) = chosen
        .and_then(|m| provider_list.iter().find(|p| p.id == m.provider_id).map(|p| (m, p)))
        .ok_or_else(|| "no provider configured - add a provider first".to_string())?;
    let llm = providers::build_provider(provider, state.load_api_key(&provider.id)).map_err(|e| e.to_string())?;
    let is_mock = llm.kind() == providers::KIND_MOCK_STUDIO;
    // Tool definitions (built-in + enabled MCP) fetched before taking
    // the streams lock so the lock is never held across an await.
    let tool_definitions = if is_mock { Vec::new() } else { agent_tools::definitions_with_mcp(&db).await };
    // Register in `streams` so a UI turn on the same conversation is
    // rejected while this headless turn runs. Checked before any
    // inserts so a rejected run leaves no placeholder behind.
    {
        let mut active = state.streams.lock().expect("streams mutex poisoned");
        if active.contains_key(&conv_id) {
            return Err("This conversation already has an active response".into());
        }
        active.insert(conv_id.clone(), tokio_util::sync::CancellationToken::new());
    }
    // --- ensure the prompt is present as the latest user message -----
    {
        let existing = db.list_messages(&conv_id).map_err(|e| e.to_string())?;
        let last_content = existing.last().map(|m| m.content.clone());
        if last_content.as_deref() != Some(prompt.as_str()) && !prompt.trim().is_empty() {
            let _ = db.insert_message(&conv_id, "user", &prompt).map_err(|e| e.to_string())?;
        }
    }
    // --- assistant placeholder + history/system prompt ---------------
    let assistant_message = db.insert_message(&conv_id, "assistant", "").map_err(|e| e.to_string())?;
    let assistant_id = assistant_message.id.clone();
    let history = db.list_messages(&conv_id).map_err(|e| e.to_string())?;
    let messages = chat_history(history, &assistant_id, !is_mock);
    let mut system_prompt = agent_tools::SYSTEM_PROMPT.to_string();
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
    let mut request = UnifiedChatRequest {
        messages,
        model_id: model.model_id.clone(),
        effort: None,
        system_prompt: Some(system_prompt),
        session_id: Some(conv_id.clone()),
        tools: tool_definitions,
    };
    let cancel = state.streams.lock().expect("streams mutex poisoned").get(&conv_id).cloned().unwrap_or_else(tokio_util::sync::CancellationToken::new);
    let pending_approvals = state.pending_approvals.clone();
    let model = model.clone();
    const MAX_ROUNDS: usize = 28;
    let mut full_content = String::new();
    let mut full_thinking = String::new();
    let mut records: Vec<StoredToolCall> = Vec::new();
    let persist = |content: &str, thinking: &str, records: &[StoredToolCall]| -> Result<(), String> {
        let json = (!records.is_empty()).then(|| serde_json::to_string(records)).transpose().map_err(|e| e.to_string())?;
        db.update_message_content(&assistant_id, content, (!thinking.is_empty()).then_some(thinking), json.as_deref()).map_err(|e| e.to_string())
    };
    let emit = |event: StreamEvent| { let _ = app.emit("chat://stream", event); };
    let run_result: Result<(), String> = async {
        for round in 0..MAX_ROUNDS {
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
            // Browser tools stay sequential (single live WebView2 window);
            // contiguous non-browser batches run concurrently, each behind
            // the autonomy approval gate.
            let mut pending = calls;
            while !pending.is_empty() {
                let batch_end = pending.iter().take_while(|c| !c.name.starts_with("browser_")).count();
                if batch_end <= 1 {
                    let mut call = pending.remove(0);
                    let result = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return Err("cancelled".into()),
                        result = execute_tool_gated(&app, &db, &pending_approvals, &conv_id, &call.name, &call.args_json) => result,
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
                    let pending_c = pending_approvals.clone();
                    let conv_c = conv_id.clone();
                    let name_c = call.name.clone();
                    let args_c = call.args_json.clone();
                    set.spawn(async move { let result = execute_tool_gated(&app_c, &db_c, &pending_c, &conv_c, &name_c, &args_c).await; (idx, result) });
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
            request.messages.extend(tool_exchange(assistant, &records[start..]));
        }
        Ok(())
    }.await;
    let final_result = run_result.and(persist(&full_content, &full_thinking, &records));
    state.streams.lock().expect("streams mutex poisoned").remove(&conv_id);
    match &final_result {
        Ok(()) => emit(StreamEvent::Done { conversation_id: conv_id.clone(), message_id: assistant_id.clone() }),
        Err(error) => emit(StreamEvent::Error { conversation_id: conv_id.clone(), message_id: assistant_id.clone(), error: error.clone() }),
    }
    let _ = app.emit("conversations_updated", serde_json::json!({ "conversation_id": conv_id }));
    let _ = app.emit("scheduler://task_completed", serde_json::json!({ "conversation_id": conv_id, "prompt": prompt, "ok": final_result.is_ok() }));
    final_result?;
    db.list_messages(&conv_id).map_err(|e| e.to_string())?.into_iter().find(|m| m.id == assistant_id).ok_or_else(|| "assistant message not found".to_string())
}

#[cfg(test)]
#[test]
fn project_lookup_for_prompt_degrades_to_none_and_resolves_project() {
    let db = crate::storage::Database::open_in_memory().unwrap();

    // Missing conversation: the old `list_conversations().find(...)` scan
    // yielded `None` here, and so must the point lookup.
    assert_eq!(conversation_project_id_or_none(&db, "missing-conversation"), None);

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

#[tauri::command]
pub async fn cancel_chat_stream(state: State<'_, AppState>, conversation_id: String) -> Result<(), String> {
    state.cancel_stream(&conversation_id);
    Ok(())
}

#[tauri::command]
pub async fn search_workspace(state: State<'_, AppState>, query: String) -> Result<Vec<SearchHit>, String> {
    state.db.search_messages(&query).map_err(|e| e.to_string())
}
// ---------------------------------------------------------------------------
// M2: Artifacts CRUD + versions + comments + export + doc://stream
// ---------------------------------------------------------------------------
use crate::office::{ExportResult, export_artifact_to_file};
use crate::storage::{ArtifactComment, ArtifactVersion};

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
    OutlineReady { artifact_id: String, sections: Vec<DocOutlineSection> },
    SectionStart { artifact_id: String, section_id: String, heading: String },
    SectionDelta { artifact_id: String, section_id: String, delta: String },
    Done { artifact_id: String },
    Error { artifact_id: String, error: String },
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
pub async fn create_artifact(state: State<'_, AppState>, input: CreateArtifactInput) -> Result<Artifact, String> {
    state.db.create_artifact(input.conversation_id, input.project_id, &input.kind, &input.title, input.content_json.as_deref().unwrap_or("{}")).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_artifact(state: State<'_, AppState>, id: String) -> Result<Artifact, String> {
    state.db.get_artifact(&id).map_err(|e| e.to_string())?.ok_or_else(|| format!("artifact not found: {id}"))
}

#[tauri::command]
pub async fn update_artifact(state: State<'_, AppState>, id: String, title: Option<String>, content_json: Option<String>, save_version: bool) -> Result<Artifact, String> {
    state.db.update_artifact(&id, title, content_json, save_version).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn duplicate_artifact(state: State<'_, AppState>, id: String) -> Result<Artifact, String> {
    state.db.duplicate_artifact(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_artifact(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_artifact(&id).map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn list_artifact_versions(state: State<'_, AppState>, artifact_id: String) -> Result<Vec<ArtifactVersion>, String> {
    state.db.list_artifact_versions(&artifact_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn restore_artifact_version(state: State<'_, AppState>, artifact_id: String, version_id: String) -> Result<Artifact, String> {
    state.db.restore_artifact_version(&artifact_id, &version_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_artifact_comments(state: State<'_, AppState>, artifact_id: String) -> Result<Vec<ArtifactComment>, String> {
    state.db.list_artifact_comments(&artifact_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn add_artifact_comment(state: State<'_, AppState>, artifact_id: String, anchor_text: String, body: String, author: Option<String>) -> Result<ArtifactComment, String> {
    state.db.add_artifact_comment(&artifact_id, &anchor_text, &body, author.as_deref().unwrap_or("You")).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn resolve_artifact_comment(state: State<'_, AppState>, comment_id: String, resolved: bool) -> Result<ArtifactComment, String> {
    state.db.resolve_artifact_comment(&comment_id, resolved).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_artifact_comment(state: State<'_, AppState>, comment_id: String) -> Result<(), String> {
    state.db.delete_artifact_comment(&comment_id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn export_artifact(state: State<'_, AppState>, artifact_id: String, format: String, output_path: Option<String>) -> Result<ExportResult, String> {
    let artifact = state.db.get_artifact(&artifact_id).map_err(|e| e.to_string())?.ok_or_else(|| format!("artifact not found: {artifact_id}"))?;
    let fmt = format.trim().to_lowercase();
    match fmt.as_str() {
        "docx" | "md" | "pptx" | "xlsx" | "csv" | "svg" | "html" => {}
        other => return Err(format!("unsupported export format: {other} (expected 'docx' | 'md' | 'pptx' | 'xlsx' | 'csv' | 'svg' | 'html')")),
    }
    // M3: format dispatch selects the native engine (pptx/xlsx/csv/svg/html in office).
    export_artifact_to_file(&artifact.title, &artifact.content_json, &format, output_path)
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

async fn stream_provider_doc_draft(
    llm: Box<dyn LlmProvider>,
    model_id: String,
    artifact_id: &str,
    prompt: &str,
    mut emit: impl FnMut(usize, bool, &str),
) -> Result<[String; DOC_OUTLINE.len()], String> {
    let headings = DOC_OUTLINE
        .map(|(_, heading)| format!("## {heading}"))
        .join("\n");
    let req = UnifiedChatRequest {
        messages: vec![UnifiedMessage::text("user", prompt)],
        model_id,
        effort: None,
        system_prompt: Some(format!(
            "Write a concise APA-style research report in plain text. Use these exact headings, in order, each on a separate line. Put the report text directly under each heading and omit any preamble.\n{headings}"
        )),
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
pub async fn browser_open(app: tauri::AppHandle, url: String, x: f64, y: f64, width: f64, height: f64) -> Result<String, String> {
    browser::open_or_navigate(&app, &url, x, y, width, height)
}

/// Sync the child WebView bounds to the React right-pane viewport.
#[tauri::command]
pub async fn browser_set_bounds(app: tauri::AppHandle, x: f64, y: f64, width: f64, height: f64) -> Result<(), String> {
    browser::set_bounds(&app, x, y, width, height)
}

/// Navigate the existing browser WebView without touching its bounds.
/// Creates the WebView (with default geometry, corrected by the next
/// `browser_set_bounds` from the pane `ResizeObserver`) when not yet open.
#[tauri::command]
pub async fn browser_navigate(app: tauri::AppHandle, url: String) -> Result<String, String> {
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

/// Reader fetch: extract title, excerpt, and top links from a page.
#[tauri::command]
pub async fn browser_fetch_markdown(url: String) -> Result<browser::PageSnapshot, String> {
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
pub async fn add_memory(state: State<'_, AppState>, content: String, category: Option<String>) -> Result<MemoryItem, String> {
    state.db.add_memory(&content, category.as_deref().unwrap_or("general")).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_memory(state: State<'_, AppState>, id: String, content: String, category: Option<String>) -> Result<MemoryItem, String> {
    state.db.update_memory(&id, &content, category.as_deref().unwrap_or("general")).map_err(|e| e.to_string())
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
pub async fn upsert_mcp_server(state: State<'_, AppState>, input: UpsertMcpServerInput) -> Result<McpServer, String> {
    let server = state.db.upsert_mcp_server(input).map_err(|e| e.to_string())?;
    crate::mcp::invalidate_mcp_tool_cache();
    Ok(server)
}

#[tauri::command]
pub async fn set_mcp_server_enabled(state: State<'_, AppState>, id: String, enabled: bool) -> Result<McpServer, String> {
    let server = state.db.set_mcp_server_enabled(&id, enabled).map_err(|e| e.to_string())?;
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
pub async fn probe_mcp_server(state: State<'_, AppState>, server_id: Option<String>, command: Option<String>) -> Result<McpHealth, String> {
    if let Some(cmd) = command.filter(|c| !c.trim().is_empty()) {
        return Ok(probe_mcp_command(&cmd));
    }
    if let Some(id) = server_id.filter(|s| !s.trim().is_empty()) {
        let servers = state.db.list_mcp_servers().map_err(|e| e.to_string())?;
        let found = servers.iter().find(|s| s.id == id).ok_or_else(|| format!("mcp server not found: {id}"))?;
        return Ok(probe_mcp_command(&found.command));
    }
    Ok(McpHealth { available: false, message: "No MCP server id or command provided to probe.".to_string() })
}

#[tauri::command]
pub async fn list_scheduled_tasks(state: State<'_, AppState>) -> Result<Vec<ScheduledTask>, String> {
    state.db.list_scheduled_tasks().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_scheduled_task(state: State<'_, AppState>, input: CreateScheduledTaskInput) -> Result<ScheduledTask, String> {
    state.db.create_scheduled_task(input).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_scheduled_task_enabled(state: State<'_, AppState>, id: String, enabled: bool) -> Result<ScheduledTask, String> {
    state.db.set_scheduled_task_enabled(&id, enabled).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_scheduled_task(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.db.delete_scheduled_task(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn run_scheduled_task_now(app: tauri::AppHandle, state: State<'_, AppState>, id: String) -> Result<Conversation, String> {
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
    std::env::var("APP_QA_MODE").map(|v| v == "1").unwrap_or(false)
}

fn transcription_base_url(provider: &crate::storage::Provider) -> Option<String> {
    match provider.kind.as_str() {
        providers::KIND_OPENROUTER => Some(provider.base_url.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "https://openrouter.ai/api/v1".to_string())),
        providers::KIND_OPENCODE_GO => Some(provider.base_url.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "https://opencode.ai/go/v1".to_string())),
        providers::KIND_MISTRAL => Some(provider.base_url.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "https://api.mistral.ai/v1".to_string())),
        providers::KIND_COMMAND_CODE => Some(provider.base_url.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "https://api.commandcode.ai/v1".to_string())),
        providers::KIND_OLLAMA => {
            let base = provider.base_url.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "http://127.0.0.1:11434/v1".to_string());
            Some(if base.trim_end_matches('/').ends_with("/v1") { base.trim_end_matches('/').to_string() } else { format!("{}/v1", base.trim_end_matches('/')) })
        }
        providers::KIND_STRATA => Some(provider.base_url.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "http://127.0.0.1:8000/v1".to_string())),
        providers::KIND_CUSTOM_OPENAI => Some(provider.base_url.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "https://api.openai.com/v1".to_string())),
        _ => None,
    }
}

fn mime_to_extension(mime_type: &str) -> &'static str {
    let m = mime_type.to_lowercase();
    if m.contains("webm") { "webm" }
    else if m.contains("mpeg") || m.contains("mp3") { "mp3" }
    else if m.contains("wav") { "wav" }
    else if m.contains("ogg") { "ogg" }
    else if m.contains("mp4") { "mp4" }
    else if m.contains("flac") { "flac" }
    else { "bin" }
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
pub async fn transcribe_audio(state: State<'_, AppState>, audio_base64: String, mime_type: String) -> Result<String, String> {
    use base64::Engine;
    if qa_mode_enabled() || state.secrets.is_qa_mode() {
        return Ok("Draft a 3-slide summary comparing sleep duration and memory recall.".to_string());
    }
    let trimmed = audio_base64.trim();
    if trimmed.is_empty() {
        return Err("no audio provided to transcribe".to_string());
    }
    // Accept raw base64 or a data: URL prefix.
    let payload = trimmed.split_once(',').map(|(_, rest)| rest).filter(|_| trimmed.starts_with("data:")).unwrap_or(trimmed);
    let audio_bytes = base64::engine::general_purpose::STANDARD.decode(payload).map_err(|e| format!("invalid audio data: {e}"))?;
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
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let resp = client.post(&url).header(reqwest::header::AUTHORIZATION, format!("Bearer {api_key}")).header(reqwest::header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}")).body(body).send().await.map_err(|e| format!("transcription request failed: {e}"))?;
    let status = resp.status();
    let json = resp.json::<serde_json::Value>().await.map_err(|e| format!("transcription response was not JSON: {e}"))?;
    if !status.is_success() {
        let detail = json.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).map(|s| s.to_string()).unwrap_or_else(|| json.to_string());
        return Err(format!("transcription failed (HTTP {}): {detail}", status.as_u16()));
    }
    let text = json.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string();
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
    std::env::temp_dir().join(format!("kotoba-upload-{}-file.{}", uuid::Uuid::new_v4(), ext))
}

fn extract_upload_bytes(
    bytes: Vec<u8>,
    filename: &str,
    mime_type: &str,
) -> Result<crate::knowledge::ExtractedFile, String> {
    let temp = temp_upload_path(filename, mime_type);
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
    if trimmed.is_empty() {
        return Err("path must not be empty".into());
    }
    let project = state
        .db
        .update_project_path(&project_id, Some(trimmed.clone()))
        .map_err(|e| e.to_string())?;
    let folder = std::path::Path::new(&trimmed);
    if folder.is_dir() {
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
                }
            }
        }
    }
    Ok(project)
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
    let extracted: crate::knowledge::ExtractedFile = if let Some(payload) = base64_payload {
        let bytes = decode_upload_base64(&payload)?;
        if bytes.is_empty() {
            return Err("no file data provided".into());
        }
        let name = fallback_name.clone().unwrap_or_else(|| "upload".to_string());
        extract_upload_bytes(bytes, &name, "application/octet-stream")?
    } else if let Some(local) = local_path.clone() {
        let candidate = std::path::Path::new(&local);
        if candidate.is_file() {
            crate::knowledge::extract_file_from_path(candidate)?
        } else {
            crate::knowledge::ExtractedFile {
                filename: fallback_name.clone().unwrap_or_else(|| "upload".to_string()),
                mime_type: "text/plain".to_string(),
                extracted_text: String::new(),
                image_base64: None,
                byte_size: file_size.unwrap_or(0) as usize,
            }
        }
    } else {
        return Err("provide path or base64_data to index".into());
    };
    let filename = requested_name.unwrap_or_else(|| extracted.filename.clone());
    let chunks = crate::knowledge::chunk_text(
        &extracted.extracted_text,
        crate::knowledge::DEFAULT_CHUNK_CHARS,
        crate::knowledge::DEFAULT_OVERLAP,
    );
    let file_path = local_path.filter(|p| std::path::Path::new(p).is_file());
    state
        .db
        .add_knowledge_file_with_chunks(
            &project_id,
            &filename,
            file_path,
            &extracted.extracted_text,
            &chunks,
        )
        .map_err(|e| e.to_string())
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
    state.db.delete_knowledge_file(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn browser_capture_screenshot(
    app: tauri::AppHandle,
) -> Result<BrowserCaptureResult, String> {
    let (capture_id, path, width, height) = crate::browser::capture_screenshot(&app).await?;
    Ok(BrowserCaptureResult { capture_id, path, width, height })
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
    if std::env::var("APP_QA_MODE").map(|v| v == "1").unwrap_or(false) {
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
pub async fn get_web_search_config(
    state: State<'_, AppState>,
) -> Result<WebSearchConfig, String> {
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

#[tauri::command]
pub async fn test_web_search(
    state: State<'_, AppState>,
    query: String,
) -> Result<WebSearchTestResult, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Err("query must not be empty".into());
    }
    let (_provider, keys) = load_search_keys(&state);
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

