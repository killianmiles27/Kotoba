//! Provider layer: unified LLM provider trait + adapters.
//!
//! All provider adapters implement [`LlmProvider`] and stream
//! [`StreamEvent`] values (serialized as tagged JSON for the
//! `chat://stream` Tauri event) into a channel while respecting
//! a [`tokio_util::sync::CancellationToken`].

pub mod anthropic;
pub mod chatgpt_oauth;
pub mod mistral_vibe;
pub mod mock_studio;
pub mod openai_compat;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::storage::Provider;

// ---------------------------------------------------------------------------
// Provider kind constants
// ---------------------------------------------------------------------------

pub const KIND_OPENROUTER: &str = "openrouter";
pub const KIND_ANTHROPIC: &str = "anthropic";
pub const KIND_CHATGPT_OAUTH: &str = "chatgpt_oauth";
pub const KIND_OPENCODE_GO: &str = "opencode_go";
pub const KIND_MISTRAL: &str = "mistral";
pub const KIND_MISTRAL_VIBE: &str = "mistral_vibe";
pub const KIND_COMMAND_CODE: &str = "command_code";
pub const KIND_OLLAMA: &str = "ollama";
pub const KIND_STRATA: &str = "strata";
pub const KIND_CUSTOM_OPENAI: &str = "custom_openai";
pub const KIND_MOCK_STUDIO: &str = "mock_studio";

/// All known provider kinds (for settings UI / validation).
pub const ALL_KINDS: &[&str] = &[
    KIND_OPENROUTER,
    KIND_ANTHROPIC,
    KIND_CHATGPT_OAUTH,
    KIND_OPENCODE_GO,
    KIND_MISTRAL,
    KIND_MISTRAL_VIBE,
    KIND_COMMAND_CODE,
    KIND_OLLAMA,
    KIND_STRATA,
    KIND_CUSTOM_OPENAI,
    KIND_MOCK_STUDIO,
];

// ---------------------------------------------------------------------------
// Unified chat request / response types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImagePart {
    pub mime_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedMessage {
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImagePart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<AssistantToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub response_items: Vec<serde_json::Value>,
}

impl UnifiedMessage {
    pub fn text(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
            images: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            reasoning_content: None,
            response_items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnifiedChatRequest {
    pub messages: Vec<UnifiedMessage>,
    pub model_id: String,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
}

// ---------------------------------------------------------------------------
// Stream events (tagged JSON for `chat://stream`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    TextDelta {
        conversation_id: String,
        message_id: String,
        delta: String,
    },
    ThinkingDelta {
        conversation_id: String,
        message_id: String,
        delta: String,
    },
    /// Opaque Responses API items needed to continue a reasoning/tool turn.
    ResponseItem { item: serde_json::Value },
    ToolCallStart {
        conversation_id: String,
        message_id: String,
        tool_call_id: String,
        name: String,
        args_json: String,
    },
    ToolCallEnd {
        conversation_id: String,
        message_id: String,
        tool_call_id: String,
        result_summary: String,
    },
    Usage {
        conversation_id: String,
        message_id: String,
        tokens_in: u64,
        tokens_out: u64,
    },
    Done {
        conversation_id: String,
        message_id: String,
    },
    Error {
        conversation_id: String,
        message_id: String,
        error: String,
    },
}

// ---------------------------------------------------------------------------
// Discovered model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredModel {
    pub model_id: String,
    pub display_name: String,
    pub context_window: Option<i64>,
    pub capabilities: Vec<String>,
    pub is_recommended: bool,
}

impl DiscoveredModel {
    pub fn new(model_id: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            display_name: display_name.into(),
            context_window: None,
            capabilities: Vec::new(),
            is_recommended: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("provider misconfigured: {0}")]
    Config(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("http {status}: {body}")]
    Http { status: u16, body: String },
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("cancelled")]
    Cancelled,
    #[error("invalid api key or credentials")]
    Auth,
    #[error("{0}")]
    Message(String),
}

impl ProviderError {
    pub fn unimplemented(kind: &str) -> Self {
        ProviderError::Message(format!("provider kind '{kind}' is not implemented"))
    }
}

// ---------------------------------------------------------------------------
// Trait
// ---------------------------------------------------------------------------

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn kind(&self) -> &str;

    async fn validate_and_list_models(&self) -> Result<Vec<DiscoveredModel>, ProviderError>;

    async fn stream_chat(
        &self,
        req: UnifiedChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError>;
}

// ---------------------------------------------------------------------------
// Factory
// ---------------------------------------------------------------------------

/// Build a provider implementation for a stored [`Provider`] row.
/// `secret` is the decrypted API key / token when available.
pub fn build_provider(
    provider: &Provider,
    secret: Option<String>,
) -> Result<Box<dyn LlmProvider>, ProviderError> {
    match provider.kind.as_str() {
        KIND_OPENROUTER => Ok(Box::new(openai_compat::OpenAiCompatProvider::openrouter(
            provider, secret,
        ))),
        KIND_OPENCODE_GO => Ok(Box::new(openai_compat::OpenAiCompatProvider::opencode_go(
            provider, secret,
        ))),
        KIND_MISTRAL => Ok(Box::new(openai_compat::OpenAiCompatProvider::mistral(
            provider, secret,
        ))),
        KIND_MISTRAL_VIBE => Ok(Box::new(openai_compat::OpenAiCompatProvider::mistral_vibe(
            provider, secret,
        ))),
        KIND_COMMAND_CODE => Ok(Box::new(openai_compat::OpenAiCompatProvider::command_code(
            provider, secret,
        ))),
        KIND_OLLAMA => Ok(Box::new(openai_compat::OpenAiCompatProvider::ollama(
            provider, secret,
        ))),
        KIND_STRATA => Ok(Box::new(openai_compat::OpenAiCompatProvider::strata(
            provider, secret,
        ))),
        KIND_CUSTOM_OPENAI => Ok(Box::new(
            openai_compat::OpenAiCompatProvider::custom_openai(provider, secret),
        )),
        KIND_ANTHROPIC => Ok(Box::new(anthropic::AnthropicProvider::new(
            provider, secret,
        ))),
        KIND_CHATGPT_OAUTH => Ok(Box::new(chatgpt_oauth::ChatGptOAuthProvider::new(
            provider, secret,
        ))),
        KIND_MOCK_STUDIO => Ok(Box::new(mock_studio::MockStudioProvider::new())),
        other => Err(ProviderError::unimplemented(other)),
    }
}

// ---------------------------------------------------------------------------
// Curated `is_recommended` heuristic (shared by adapters)
// ---------------------------------------------------------------------------

/// Mark flagship / popular models as `is_recommended` so users of OpenRouter
/// (300+ models) aren't overwhelmed. Matches on lowercase substrings.
pub fn mark_recommended(model_id: &str) -> bool {
    let m = model_id.to_lowercase();
    if m == "deepseek-v4-1-flash-1017" || m == "mistral-vibe-cli-latest" || m == "zai-glm-5-3" {
        return true;
    }
    const FLAGSHIPS: &[&str] = &[
        "claude",
        "gpt-5",
        "gpt-6",
        "gpt-4o",
        "gpt-4.1",
        "o3",
        "o4-mini",
        "gemini-2.5",
        "gemini-2.0",
        "gemini-1.5",
        "deepseek",
        "glm-5",
        "kimi-k3",
        "mistral-large",
        "mistral-small",
        "codestral",
        "qwen2.5",
        "qwen3",
        "qwen-max",
        "llama-3.3",
        "llama-4",
        "grok-3",
        "grok-4",
        "command-r+",
        "command-r",
        "phi-4",
    ];
    FLAGSHIPS.iter().any(|f| m.contains(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommended_heuristic_flags_flagships() {
        assert!(mark_recommended("anthropic/claude-sonnet-4"));
        assert!(mark_recommended("openai/gpt-5"));
        assert!(mark_recommended("openai/gpt-6"));
        assert!(mark_recommended("google/gemini-2.5-pro"));
        assert!(mark_recommended("deepseek/deepseek-v3"));
        assert!(mark_recommended("deepseek-v4.1-flash"));
        assert!(mark_recommended("glm-5"));
        assert!(mark_recommended("kimi-k3"));
        assert!(mark_recommended("mistralai/mistral-large"));
        assert!(!mark_recommended("acme/tiny-model-0000"));
    }
}
