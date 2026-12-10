//! Provider layer: unified LLM provider trait + adapters.
//!
//! All provider adapters implement [`LlmProvider`] and stream
//! [`StreamEvent`] values (serialized as tagged JSON for the
//! `chat://stream` Tauri event) into a channel while respecting
//! a [`tokio_util::sync::CancellationToken`].

pub mod airgap;
pub mod anthropic;
pub mod chatgpt_oauth;
pub mod mistral_vibe;
pub mod mock_studio;
pub mod muse_code;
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
pub const KIND_MUSE_CODE: &str = "muse_code";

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
    KIND_MUSE_CODE,
];

/// Canonical provider kind, mirroring the `KIND_*` constants / [`ALL_KINDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    OpenRouter,
    Anthropic,
    ChatGptOauth,
    OpenCodeGo,
    Mistral,
    MistralVibe,
    CommandCode,
    Ollama,
    Strata,
    CustomOpenAi,
    MockStudio,
    MuseCode,
}

impl Kind {
    /// Parse a kind string (`muse_code`, `openrouter`, ...) into a [`Kind`].
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            KIND_OPENROUTER => Some(Kind::OpenRouter),
            KIND_ANTHROPIC => Some(Kind::Anthropic),
            KIND_CHATGPT_OAUTH => Some(Kind::ChatGptOauth),
            KIND_OPENCODE_GO => Some(Kind::OpenCodeGo),
            KIND_MISTRAL => Some(Kind::Mistral),
            KIND_MISTRAL_VIBE => Some(Kind::MistralVibe),
            KIND_COMMAND_CODE => Some(Kind::CommandCode),
            KIND_OLLAMA => Some(Kind::Ollama),
            KIND_STRATA => Some(Kind::Strata),
            KIND_CUSTOM_OPENAI => Some(Kind::CustomOpenAi),
            KIND_MOCK_STUDIO => Some(Kind::MockStudio),
            KIND_MUSE_CODE => Some(Kind::MuseCode),
            _ => None,
        }
    }

    /// Canonical wire string for this kind (e.g. `muse_code`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::OpenRouter => KIND_OPENROUTER,
            Kind::Anthropic => KIND_ANTHROPIC,
            Kind::ChatGptOauth => KIND_CHATGPT_OAUTH,
            Kind::OpenCodeGo => KIND_OPENCODE_GO,
            Kind::Mistral => KIND_MISTRAL,
            Kind::MistralVibe => KIND_MISTRAL_VIBE,
            Kind::CommandCode => KIND_COMMAND_CODE,
            Kind::Ollama => KIND_OLLAMA,
            Kind::Strata => KIND_STRATA,
            Kind::CustomOpenAi => KIND_CUSTOM_OPENAI,
            Kind::MockStudio => KIND_MOCK_STUDIO,
            Kind::MuseCode => KIND_MUSE_CODE,
        }
    }

    /// Human-readable label for this kind (e.g. `Muse Code`).
    pub fn label(&self) -> &'static str {
        match self {
            Kind::OpenRouter => "OpenRouter",
            Kind::Anthropic => "Anthropic",
            Kind::ChatGptOauth => "ChatGPT Subscription",
            Kind::OpenCodeGo => "OpenCode Go",
            Kind::Mistral => "Mistral",
            Kind::MistralVibe => "Mistral Vibe",
            Kind::CommandCode => "Command Code",
            Kind::Ollama => "Ollama",
            Kind::Strata => "Strata",
            Kind::CustomOpenAi => "OpenAI-Compatible",
            Kind::MockStudio => "Mock Studio",
            Kind::MuseCode => "Muse Code",
        }
    }

    pub fn display_name(&self) -> &'static str { self.label() }

    pub fn default_base_url(&self) -> Option<&'static str> {
        match self {
            Kind::OpenRouter => Some("https://openrouter.ai/api/v1"),
            Kind::Anthropic => Some("https://api.anthropic.com/v1"),
            Kind::OpenCodeGo => Some("https://opencode.ai/zen/go/v1"),
            Kind::Mistral | Kind::MistralVibe => Some("https://api.mistral.ai/v1"),
            Kind::CommandCode => Some("https://api.commandcode.ai/v1"),
            Kind::Ollama => Some("http://127.0.0.1:11434"),
            Kind::Strata => Some("http://127.0.0.1:8000/v1"),
            Kind::CustomOpenAi => Some("https://api.openai.com/v1"),
            Kind::MuseCode => Some("https://api.meta.ai/v1"),
            Kind::ChatGptOauth | Kind::MockStudio => None,
        }
    }

    /// `MuseCode` is false: it reads ~/.config/muse/auth.json automatically.
    pub fn requires_api_key(&self) -> bool {
        matches!(self, Kind::OpenRouter | Kind::Anthropic | Kind::OpenCodeGo | Kind::Mistral | Kind::MistralVibe | Kind::CommandCode)
    }
}

impl std::str::FromStr for Kind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> { Kind::parse(s).ok_or_else(|| format!("unknown provider kind: {s}")) }
}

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
    /// Live context-window telemetry, emitted after every agent round and
    /// whenever auto-compaction rewrites the prompt.
    ///
    /// `tokens_used` is the current prompt size estimate (provider-reported
    /// prompt tokens when available, otherwise chars/4); `context_window` is
    /// the effective window used for the compaction decision (the model row's
    /// value or the local/cloud fallback); `compacted` is `true` when this
    /// event reports a compaction pass rather than a plain round update.
    ContextUsage {
        conversation_id: String,
        message_id: String,
        tokens_used: u64,
        context_window: u64,
        compacted: bool,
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
// Transport-level egress guard helpers
// ---------------------------------------------------------------------------

/// Check an outbound URL against the active [`airgap::AirGapGuard`] profile.
/// Web tools, the updater and model providers should call this before any
/// socket/DNS operation.
pub fn check_egress_allowed(url: &str) -> Result<(), ProviderError> {
    airgap::AirGapGuard::check_egress_allowed(url)
        .map_err(|e| ProviderError::Config(format!("air-gap guard: {e}")))
}

/// Build an HTTP client only when `url` passes the active air-gap policy.
pub fn guarded_http_client(url: &str) -> Result<reqwest::Client, ProviderError> {
    airgap::guarded_http_client(url)
        .map_err(|e| ProviderError::Config(format!("air-gap guard: {e}")))
}

/// Effective endpoint stored on a provider row, falling back to the kind's
/// default URL. `None` means the adapter uses a local/config-file endpoint.
fn provider_egress_url(provider: &Provider) -> Option<String> {
    if let Some(url) = provider.base_url.as_deref().filter(|u| !u.trim().is_empty()) {
        return Some(url.to_string());
    }
    Kind::parse(&provider.kind)
        .and_then(|kind| kind.default_base_url().map(str::to_string))
}

/// Provider kinds that always need an external endpoint even when no
/// `base_url` is stored on the row (e.g. the ChatGPT OAuth token exchange).
fn kind_requires_remote_endpoint(kind: &str) -> bool {
    matches!(
        kind,
        KIND_OPENROUTER
            | KIND_ANTHROPIC
            | KIND_CHATGPT_OAUTH
            | KIND_OPENCODE_GO
            | KIND_MISTRAL
            | KIND_MISTRAL_VIBE
            | KIND_COMMAND_CODE
            | KIND_CUSTOM_OPENAI
            | KIND_MUSE_CODE
    )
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
    // Fail before constructing (or later using) a cloud adapter when the
    // active deployment profile forbids its endpoint.
    let endpoint = provider_egress_url(provider);
    if let Some(url) = endpoint.as_deref() {
        check_egress_allowed(url)?;
    } else if airgap::AirGapGuard::profile().is_airgapped()
        && kind_requires_remote_endpoint(&provider.kind)
    {
        return Err(ProviderError::Config(format!(
            "air-gap guard: provider kind '{}' requires a non-loopback endpoint",
            provider.kind
        )));
    }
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
        KIND_STRATA | "local_ai" => Ok(Box::new(openai_compat::OpenAiCompatProvider::strata(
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
        KIND_MUSE_CODE => Ok(Box::new(muse_code::MuseCodeProvider::new(provider, secret))),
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
    fn provider_factory_respects_air_gap_profile() {
        let _guard = airgap::test_state_guard();
        airgap::AirGapGuard::reset();
        airgap::AirGapGuard::set_profile(airgap::DeploymentProfile::DefenseAirgap);

        let cloud = Provider {
            id: "cloud".to_string(),
            name: "Cloud".to_string(),
            kind: KIND_OPENROUTER.to_string(),
            base_url: Some("https://openrouter.ai/api/v1".to_string()),
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let error = match build_provider(&cloud, None) {
            Ok(_) => panic!("cloud provider must be blocked in defense_airgap"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("air-gap guard"), "{error}");

        let local = Provider {
            id: "local".to_string(),
            name: "Local".to_string(),
            kind: KIND_OLLAMA.to_string(),
            base_url: Some("http://127.0.0.1:11434".to_string()),
            enabled: true,
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert!(build_provider(&local, None).is_ok());

        let oauth = Provider {
            kind: KIND_CHATGPT_OAUTH.to_string(),
            ..cloud
        };
        assert!(build_provider(&oauth, None).is_err());
        airgap::AirGapGuard::reset();
    }

    #[test]
    fn guarded_http_client_helper_checks_allowlist() {
        let _guard = airgap::test_state_guard();
        airgap::AirGapGuard::configure(
            airgap::DeploymentProfile::Enterprise,
            ["gateway.example.com"],
        );
        assert!(guarded_http_client("https://gateway.example.com/v1").is_ok());
        assert!(guarded_http_client("https://api.openai.com/v1").is_err());
        assert!(check_egress_allowed("https://api.openai.com/v1").is_err());
        airgap::AirGapGuard::reset();
    }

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
