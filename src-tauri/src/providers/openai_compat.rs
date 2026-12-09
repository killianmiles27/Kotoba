//! Shared OpenAI-compatible SSE streaming client.
//!
//! Handles `openrouter`, `opencode_go`, `mistral`, `command_code`,
//! `ollama`, `strata`, and `custom_openai` through a single
//! request/streaming implementation, parameterized by base URL,
//! auth style, extra headers, and discovery quirks.

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    AssistantToolCall, DiscoveredModel, LlmProvider, ProviderError, StreamEvent, ToolDefinition,
    UnifiedChatRequest, UnifiedMessage, KIND_COMMAND_CODE, KIND_CUSTOM_OPENAI, KIND_MISTRAL,
    KIND_MISTRAL_VIBE, KIND_OLLAMA, KIND_OPENCODE_GO, KIND_OPENROUTER, KIND_STRATA,
};
use crate::storage::Provider;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    OpenRouter,
    OpenCodeGo,
    Mistral,
    MistralVibe,
    CommandCode,
    Ollama,
    Strata,
    CustomOpenAi,
}

/// Human-readable message shown in the chat UI when authentication fails.
const AUTH_FAILED_MSG: &str =
    "Authentication failed — check your API key or sign in again in Settings";
/// Human-readable message shown in the chat UI when the provider rate-limits us.
const RATE_LIMIT_MSG: &str = "Rate limit reached — wait a moment or switch models";

/// Extract a human-readable message from a provider JSON error body.
///
/// Handles the shapes seen across providers: OpenAI/Anthropic
/// `{"error": {"message": "..."}}`, FastAPI-style `{"detail": "..."}` (or a
/// list of `{"msg": "..."}` entries), plain `{"message": "..."}`, and
/// non-JSON plain text. Returns `None` when no usable message can be found
/// so callers never surface a raw JSON dump in the chat UI.
fn parse_error_body(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        // Plain-text error (e.g. a proxy page): only surface it when it does
        // not look like markup/JSON, and keep it short.
        if trimmed.starts_with('<') || trimmed.starts_with('{') || trimmed.starts_with('[') {
            return None;
        }
        return Some(trimmed.chars().take(300).collect());
    };
    // {"error": {"message": "..."}} / {"error": "..."} / {"error": {"detail": "..."}}
    if let Some(err) = value.get("error") {
        if let Some(msg) = err.get("message").and_then(|m| m.as_str()) {
            return Some(msg.to_string());
        }
        if let Some(msg) = err.as_str() {
            return Some(msg.to_string());
        }
        if let Some(msg) = err.get("detail").and_then(|d| d.as_str()) {
            return Some(msg.to_string());
        }
    }
    // FastAPI-style {"detail": "..."} or {"detail": [{"msg": "..."}, ...]}
    match value.get("detail") {
        Some(serde_json::Value::String(detail)) => return Some(detail.clone()),
        Some(serde_json::Value::Array(items)) => {
            let msgs: Vec<String> = items
                .iter()
                .filter_map(|item| {
                    item.get("msg")
                        .or_else(|| item.get("message"))
                        .and_then(|m| m.as_str())
                        .map(str::to_string)
                })
                .collect();
            if !msgs.is_empty() {
                return Some(msgs.join("; "));
            }
        }
        Some(serde_json::Value::Object(_)) => {
            if let Some(msg) = value["detail"].get("message").and_then(|m| m.as_str()) {
                return Some(msg.to_string());
            }
        }
        _ => {}
    }
    // {"message": "..."}
    if let Some(msg) = value.get("message").and_then(|m| m.as_str()) {
        return Some(msg.to_string());
    }
    None
}

/// Map an HTTP status + raw response body to a clean, human-readable error
/// for the chat UI instead of dumping the provider's raw JSON.
fn clean_http_error(status: u16, body: &str) -> ProviderError {
    match status {
        401 | 403 => return ProviderError::Message(AUTH_FAILED_MSG.to_string()),
        429 => return ProviderError::Message(RATE_LIMIT_MSG.to_string()),
        _ => {}
    }
    if let Some(msg) = parse_error_body(body) {
        let lower = msg.to_ascii_lowercase();
        let is_model_error = lower.contains("model")
            && (lower.contains("not found")
                || lower.contains("does not exist")
                || lower.contains("no such")
                || lower.contains("unavailable")
                || lower.contains("not supported")
                || lower.contains("unknown")
                || lower.contains("invalid"));
        // 400/404 with a model error (or any provider-supplied message):
        // surface the readable message, never the raw JSON envelope.
        if status == 404 && !is_model_error {
            return ProviderError::Message(
                "Model not found — check the model name or pick another model.".to_string(),
            );
        }
        if status == 400 || status == 404 || is_model_error {
            return ProviderError::Message(msg);
        }
        return ProviderError::Message(format!("Request failed ({status}) — {msg}"));
    }
    match status {
        404 => ProviderError::Message(
            "Model not found — check the model name or pick another model.".to_string(),
        ),
        400 => ProviderError::Message(
            "Invalid request — check the model name and try again.".to_string(),
        ),
        500..=599 => ProviderError::Message(format!(
            "The provider hit an internal error ({status}) — please try again."
        )),
        _ => ProviderError::Message(format!("Request failed ({status})")),
    }
}

/// Whether `base_url` points at a loopback host (`127.0.0.1` or
/// `localhost`). Scheme-less values (`127.0.0.1:8000/v1`) are handled
/// too, and lookalikes such as `127.0.0.1.evil.example` do not match
/// because the parsed host must equal the loopback name exactly.
fn is_loopback_base_url(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    let host = url::Url::parse(trimmed)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_else(|| {
            let without_scheme = trimmed
                .split_once("://")
                .map(|(_, rest)| rest)
                .unwrap_or(trimmed);
            let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or("");
            let host_port = authority.rsplit('@').next().unwrap_or(authority);
            if let Some(stripped) = host_port.strip_prefix('[') {
                stripped.split(']').next().unwrap_or(stripped).to_string()
            } else {
                host_port.split(':').next().unwrap_or(host_port).to_string()
            }
        });
    host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost")
}

/// Idle wait for the next chunk before any `finish_reason` arrives.
///
/// A loopback endpoint serving an image request is a local (CPU)
/// vision model that may cold-load a large projector before emitting
/// its first token, so it gets 180s instead of the usual 90s.
fn first_chunk_timeout(base_url: &str, has_image: bool) -> std::time::Duration {
    if has_image && is_loopback_base_url(base_url) {
        std::time::Duration::from_secs(180)
    } else {
        std::time::Duration::from_secs(90)
    }
}

pub struct OpenAiCompatProvider {
    kind: Kind,
    kind_str: &'static str,
    base_url: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl OpenAiCompatProvider {
    fn new(kind: Kind, kind_str: &'static str, base_url: String, api_key: Option<String>) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            kind,
            kind_str,
            base_url,
            api_key,
            client,
        }
    }

    pub fn openrouter(provider: &Provider, secret: Option<String>) -> Self {
        Self::new(
            Kind::OpenRouter,
            KIND_OPENROUTER,
            provider
                .base_url
                .clone()
                .unwrap_or_else(|| "https://openrouter.ai/api/v1".to_string()),
            secret,
        )
    }

    pub fn opencode_go(provider: &Provider, secret: Option<String>) -> Self {
        Self::new(
            Kind::OpenCodeGo,
            KIND_OPENCODE_GO,
            provider
                .base_url
                .clone()
                .unwrap_or_else(|| "https://opencode.ai/zen/go/v1".to_string()),
            secret,
        )
    }

    pub fn mistral(provider: &Provider, secret: Option<String>) -> Self {
        Self::new(
            Kind::Mistral,
            KIND_MISTRAL,
            provider
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.mistral.ai/v1".to_string()),
            secret,
        )
    }

    pub fn mistral_vibe(provider: &Provider, secret: Option<String>) -> Self {
        Self::new(
            Kind::MistralVibe,
            KIND_MISTRAL_VIBE,
            provider
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.mistral.ai/v1".to_string()),
            secret,
        )
    }

    pub fn command_code(provider: &Provider, secret: Option<String>) -> Self {
        Self::new(
            Kind::CommandCode,
            KIND_COMMAND_CODE,
            provider
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.commandcode.ai/v1".to_string()),
            secret,
        )
    }

    pub fn ollama(provider: &Provider, secret: Option<String>) -> Self {
        let base = provider
            .base_url
            .clone()
            .unwrap_or_else(|| "http://127.0.0.1:11434/v1".to_string());
        // Normalize: ensure it ends with /v1 for chat completions.
        let base = if base.ends_with("/v1") {
            base
        } else {
            format!("{base}/v1")
        };
        Self::new(Kind::Ollama, KIND_OLLAMA, base, secret)
    }

    pub fn strata(provider: &Provider, secret: Option<String>) -> Self {
        Self::new(
            Kind::Strata,
            KIND_STRATA,
            provider
                .base_url
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:8000/v1".to_string()),
            secret,
        )
    }

    pub fn custom_openai(provider: &Provider, secret: Option<String>) -> Self {
        let base = provider
            .base_url
            .clone()
            .unwrap_or_else(|| "https://api.openai.com/v1".to_string());
        Self::new(Kind::CustomOpenAi, KIND_CUSTOM_OPENAI, base, secret)
    }

    fn headers(&self) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("Content-Type", HeaderValue::from_static("application/json"));
        if self.kind == Kind::OpenRouter {
            h.insert(
                "HTTP-Referer",
                HeaderValue::from_static("https://kotoba.app"),
            );
            h.insert("X-Title", HeaderValue::from_static("Kotoba"));
        }
        if self.kind == Kind::CommandCode {
            h.insert("X-Command-Code-Client", HeaderValue::from_static("kotoba"));
        }
        if let Some(key) = &self.api_key {
            if !key.is_empty() {
                if let Ok(v) = HeaderValue::from_str(&format!("Bearer {key}")) {
                    h.insert(AUTHORIZATION, v);
                }
            }
        }
        h
    }

    /// Mistral requires 9-char alphanumeric tool call IDs — normalize.
    pub fn normalize_tool_call_id(id: &str) -> String {
        let cleaned: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        if cleaned.len() == 9 {
            return cleaned;
        }
        // Truncate or pad with deterministic filler.
        let mut s: String = cleaned.chars().take(9).collect();
        while s.len() < 9 {
            s.push('x');
        }
        s
    }
}

// -- wire types -------------------------------------------------------------

#[derive(Debug, Serialize)]
struct ChatCompletionBody {
    model: String,
    messages: Vec<ChatMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Function<ToolDefinition>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'static str>,
}

#[derive(Debug, Serialize)]
struct ChatMessage {
    role: String,
    content: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<ChatToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_content: Option<String>,
}

#[derive(Debug, Serialize)]
struct Function<T> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: T,
}

#[derive(Debug, Serialize)]
struct ChatToolCall {
    id: String,
    #[serde(flatten)]
    function: Function<ChatArguments>,
}

#[derive(Debug, Serialize)]
struct ChatArguments {
    name: String,
    arguments: String,
}

impl ChatMessage {
    fn new(message: UnifiedMessage, replay_reasoning: bool) -> Self {
        let UnifiedMessage {
            role,
            content,
            images,
            tool_calls,
            tool_call_id,
            reasoning_content,
            ..
        } = message;
        let content = if !images.is_empty() {
            let mut parts = Vec::new();
            if !content.is_empty() {
                parts.push(serde_json::json!({"type": "text", "text": content}));
            }
            for image in images {
                parts.push(serde_json::json!({
                    "type": "image_url",
                    "image_url": {"url": format!("data:{};base64,{}", image.mime_type, image.data_base64)}
                }));
            }
            Some(serde_json::json!(parts))
        } else if !content.is_empty() || tool_calls.is_empty() {
            Some(serde_json::json!(content))
        } else {
            None
        };
        let reasoning_content = (replay_reasoning && role == "assistant")
            .then(|| reasoning_content.unwrap_or_default());
        let tool_calls = tool_calls
            .into_iter()
            .map(
                |AssistantToolCall {
                     id,
                     name,
                     arguments,
                 }| ChatToolCall {
                    id,
                    function: Function {
                        kind: "function",
                        function: ChatArguments { name, arguments },
                    },
                },
            )
            .collect();
        Self {
            role,
            content,
            tool_calls,
            tool_call_id,
            reasoning_content,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context_length: Option<i64>,
    #[serde(default)]
    context_window: Option<i64>,
    #[serde(default)]
    max_context_length: Option<i64>,
    #[serde(default)]
    capabilities: Option<serde_json::Value>,
}

/// Mistral `GET /v1/models` entries carry
/// `capabilities.completion_chat`. When capabilities are present we
/// keep only entries with `completion_chat == true`; entries without
/// capabilities are kept (spec: filter to `capabilities.completion_chat
/// == true` (if capabilities present)).
fn completion_chat_allowed(capabilities: &Option<serde_json::Value>) -> bool {
    let Some(caps) = capabilities else {
        return true;
    };
    if caps.is_null() {
        return true;
    }
    match caps.get("completion_chat") {
        Some(serde_json::Value::Bool(v)) => *v,
        None => true,
        _ => true,
    }
}

/// Fallback seed models only used if Mistral Vibe `/v1/models` returns empty.
fn curated_mistral_vibe_models() -> Vec<DiscoveredModel> {
    let models = [
        ("deepseek-v4-1-flash-1017", "DeepSeek V4.1 Flash 1017", 1_048_576),
        ("zai-glm-5-3", "ZAI GLM 5.3", 1_048_576),
    ];
    models
        .into_iter()
        .map(|(id, name, ctx)| DiscoveredModel {
            model_id: id.to_string(),
            display_name: name.to_string(),
            context_window: Some(ctx),
            capabilities: vec!["tools".to_string(), "reasoning".to_string()],
            is_recommended: true,
        })
        .collect()
}

/// Highlight key Vibe models as recommended without injecting non-existent IDs.
fn ensure_mistral_vibe_seeds(mut out: Vec<DiscoveredModel>) -> Vec<DiscoveredModel> {
    if out.is_empty() {
        return curated_mistral_vibe_models();
    }
    let recommended_ids = [
        "deepseek-v4-1-flash-1017",
        "zai-glm-5-3",
        "zai-glm-latest",
        "codestral-latest",
        "mistral-large-latest",
        "mistral-medium-latest",
        "mistral-small-latest",
        "devstral-latest",
    ];
    for model in &mut out {
        if recommended_ids.iter().any(|id| model.model_id == *id) {
            model.is_recommended = true;
        }
    }
    out
}

#[derive(Debug, Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaTag>,
}

#[derive(Debug, Deserialize)]
struct OllamaTag {
    name: String,
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    error: Option<serde_json::Value>,
    #[serde(default)]
    usage: Option<StreamUsage>,
}

#[derive(Debug, Deserialize)]
struct StreamUsage {
    #[serde(default)]
    prompt_tokens: Option<u64>,
    #[serde(default)]
    completion_tokens: Option<u64>,
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: Option<StreamDelta>,
    #[serde(default)]
    message: Option<StreamMessage>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StreamDelta {
    #[serde(default)]
    content: Option<StreamContent>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<StreamToolCall>>,
}

#[derive(Debug, Deserialize)]
struct StreamMessage {
    #[serde(default)]
    content: Option<StreamContent>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<StreamToolCall>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum StreamContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentPart {
    Text {
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: Option<serde_json::Value>,
        #[serde(default)]
        text: Option<String>,
    },
    #[serde(other)]
    Other,
}

/// Extract thinking text from a `{type:'thinking', thinking:...}` payload.
/// `thinking` may be a plain string, an array of typed parts
/// (`[{type:'text', text:...}]`), or an object with a `text` field.
/// Falls back to a sibling `text` field (`{type:'thinking', text:...}`).
fn thinking_text_from_value(value: &serde_json::Value) -> String {
    let mut out = String::new();
    match value {
        serde_json::Value::String(s) => out.push_str(s),
        serde_json::Value::Array(items) => {
            for item in items {
                if let Some(t) = item.get("text").and_then(|v| v.as_str()) {
                    out.push_str(t);
                } else if let Some(t) = item.as_str() {
                    out.push_str(t);
                } else if let Some(inner) = item.get("thinking") {
                    out.push_str(&thinking_text_from_value(inner));
                } else if let Some(inner) = item.get("content").and_then(|v| v.as_str()) {
                    out.push_str(inner);
                }
            }
        }
        serde_json::Value::Object(_) => {
            if let Some(t) = value.get("text").and_then(|v| v.as_str()) {
                out.push_str(t);
            } else if let Some(inner) = value.get("thinking") {
                out.push_str(&thinking_text_from_value(inner));
            }
        }
        _ => {}
    }
    out
}

impl StreamContent {
    /// Normalize typed array `delta.content`
    /// ([{type:'thinking', thinking:...}, {type:'text', text:...}])
    /// into (text, thinking) so the caller can emit `ThinkingDelta`
    /// + `TextDelta`. Mistral Vibe (and DeepSeek via Mistral) returns
    /// thinking as a typed part rather than a plain string.
    fn into_text_and_thinking(self) -> (String, String) {
        match self {
            Self::Text(text) => (text, String::new()),
            Self::Parts(parts) => {
                let mut text = String::new();
                let mut reasoning = String::new();
                for part in parts {
                    match part {
                        ContentPart::Text { text: body } => text.push_str(&body),
                        ContentPart::Thinking { thinking, text: fallback } => {
                            if let Some(value) = thinking {
                                reasoning.push_str(&thinking_text_from_value(&value));
                            }
                            if let Some(body) = fallback {
                                reasoning.push_str(&body);
                            }
                        }
                        ContentPart::Other => {}
                    }
                }
                (text, reasoning)
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct StreamToolCall {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    index: Option<usize>,
    #[serde(default, rename = "function")]
    function: Option<StreamFunction>,
}

#[derive(Debug, Deserialize)]
struct StreamFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

// -- provider impl ----------------------------------------------------------

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    fn kind(&self) -> &str {
        self.kind_str
    }

    async fn validate_and_list_models(&self) -> Result<Vec<DiscoveredModel>, ProviderError> {
        let url = match self.kind {
            Kind::Ollama => {
                // Ollama: /api/tags on the root (strip /v1), fallback /v1/models
                let root = self.base_url.trim_end_matches("/v1").to_string();
                let tags_url = format!("{root}/api/tags");
                let resp = self
                    .client
                    .get(&tags_url)
                    .headers(self.headers())
                    .send()
                    .await
                    .map_err(|e| ProviderError::Network(e.to_string()))?;
                if resp.status().is_success() {
                    let parsed: OllamaTagsResponse = resp
                        .json()
                        .await
                        .map_err(|e| ProviderError::Protocol(e.to_string()))?;
                    let mut out = Vec::new();
                    let mut seen: HashSet<String> = HashSet::new();
                    for m in parsed.models {
                        if !seen.insert(m.name.to_ascii_lowercase()) {
                            continue;
                        }
                        let rec = super::mark_recommended(&m.name);
                        out.push(DiscoveredModel {
                            model_id: m.name.clone(),
                            display_name: m.name,
                            context_window: None,
                            capabilities: vec!["tools".to_string()],
                            is_recommended: rec,
                        });
                    }
                    return Ok(out);
                }
                // fall through to /v1/models
                format!("{}/models", self.base_url.trim_end_matches('/'))
            }
            Kind::MistralVibe => {
                // Mistral Vibe: GET https://api.mistral.ai/v1/models
                // (respects a custom base_url when one is configured).
                let base = self.base_url.trim_end_matches('/');
                if base == "https://api.mistral.ai/v1" {
                    "https://api.mistral.ai/v1/models".to_string()
                } else {
                    format!("{base}/models")
                }
            }
            _ => format!("{}/models", self.base_url.trim_end_matches('/')),
        };

        let resp = self
            .client
            .get(&url)
            .headers(self.headers())
            .timeout(std::time::Duration::from_secs(12))
            .send()
            .await;

        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                if self.kind == Kind::OpenCodeGo
                    && self
                        .api_key
                        .as_ref()
                        .map(|k| !k.trim().is_empty())
                        .unwrap_or(false)
                {
                    return Ok(curated_opencode_go_models());
                }
                return Err(ProviderError::Network(e.to_string()));
            }
        };

        let status = resp.status();
        if !status.is_success() {
            if self.kind == Kind::OpenCodeGo
                && self
                    .api_key
                    .as_ref()
                    .map(|k| !k.trim().is_empty())
                    .unwrap_or(false)
            {
                return Ok(curated_opencode_go_models());
            }
            let body = resp.text().await.unwrap_or_default();
            return Err(clean_http_error(status.as_u16(), &body));
        }

        let parsed: ModelsResponse = match resp.json().await {
            Ok(p) => p,
            Err(e) => {
                if self.kind == Kind::OpenCodeGo {
                    return Ok(curated_opencode_go_models());
                }
                return Err(ProviderError::Protocol(e.to_string()));
            }
        };

        let mut out = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for entry in parsed.data {
            // Mistral Vibe: filter to capabilities.completion_chat == true
            // (if capabilities present).
            if self.kind == Kind::MistralVibe && !completion_chat_allowed(&entry.capabilities) {
                continue;
            }
            // Deduplicate by model id (case-insensitive) so Mistral
            // `/v1/models` never returns duplicate rows.
            if !seen.insert(entry.id.to_ascii_lowercase()) {
                continue;
            }
            let display = entry.name.clone().unwrap_or_else(|| entry.id.clone());
            let ctx = entry
                .context_window
                .or(entry.context_length)
                .or(entry.max_context_length);
            let rec = super::mark_recommended(&entry.id) || super::mark_recommended(&display);
            out.push(DiscoveredModel {
                model_id: entry.id,
                display_name: display,
                context_window: ctx,
                capabilities: Vec::new(),
                is_recommended: rec,
            });
        }
        if self.kind == Kind::MistralVibe {
            // Ensure seed models are included and marked recommended!:
            // deepseek-v4-1-flash-1017 (1_048_576), mistral-vibe-cli-latest
            // (128_000), zai-glm-5-3 (1_048_576).
            out = ensure_mistral_vibe_seeds(out);
            // Final safety net: seeds / upstream duplicates never leak.
            let mut final_seen: HashSet<String> = HashSet::new();
            out.retain(|m| final_seen.insert(m.model_id.to_ascii_lowercase()));
        }
        Ok(out)
    }

    async fn stream_chat(
        &self,
        req: UnifiedChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        // The command layer fills in the stream event IDs.
        let conv_id = String::new();
        let msg_id = String::new();
        // CPU vision cold start: a loopback endpoint plus at least one
        // image may spend >90s loading the vision projector before the
        // first token, so widen the pre-finish chunk wait to 180s.
        let has_image = req.messages.iter().any(|m| !m.images.is_empty());
        let pre_finish_chunk_timeout = first_chunk_timeout(&self.base_url, has_image);
        let is_mistral_vibe = self.kind == Kind::MistralVibe;
        let is_vibe_deepseek = is_mistral_vibe && req.model_id == "deepseek-v4-1-flash-1017";
        // Mistral Vibe: strip reasoning_content from assistant history
        // messages so Mistral never returns HTTP 422. Never replay
        // reasoning for Kind::MistralVibe.
        let replay_reasoning = !is_mistral_vibe
            && !req.tools.is_empty()
            && req.model_id.to_ascii_lowercase().contains("deepseek");
        let wire_messages = req
            .system_prompt
            .filter(|prompt| !prompt.trim().is_empty())
            .map(|prompt| ChatMessage::new(UnifiedMessage::text("system", prompt), false))
            .into_iter()
            .chain(
                req.messages
                    .into_iter()
                    .map(|m| ChatMessage::new(m, replay_reasoning)),
            )
            .collect();
        let tool_choice = (!req.tools.is_empty()).then_some("auto");

        // Mistral Vibe + deepseek-v4-1-flash-1017: map reasoning_effort
        // (medium -> low, low -> low, high -> high, auto/none -> omit)
        // so Mistral never rejects code 3051.
        // Local AI uses explicit reasoning effort and bounded output.
        // Auto follows Qwen's High default. Strata applies Qwen's distinct
        // thinking and non-thinking sampling profiles when fields are absent.
        let is_strata = self.kind == Kind::Strata;
        let mapped_reasoning_effort: Option<String> = if is_vibe_deepseek {
            match req.effort.as_deref() {
                Some("medium") | Some("low") => Some("low".to_string()),
                Some("high") => Some("high".to_string()),
                // auto/none (and anything unknown) -> omit
                _ => None,
            }
        } else if is_strata {
            match req.effort.as_deref() {
                Some("none") => Some("none".to_string()),
                Some("low") => Some("low".to_string()),
                Some("medium") => Some("medium".to_string()),
                Some("high") => Some("high".to_string()),
                _ => Some("high".to_string()),
            }
        } else {
            req.effort.clone().filter(|effort| {
                matches!(
                    self.kind,
                    Kind::OpenCodeGo
                        | Kind::OpenRouter
                        | Kind::CustomOpenAi
                        | Kind::Mistral
                        | Kind::MistralVibe
                        | Kind::Ollama
                ) && matches!(effort.as_str(), "low" | "medium" | "high")
            })
        };
        let resolved_max_tokens: Option<u32> = if is_vibe_deepseek {
            Some(65_536)
        } else if is_strata {
            match mapped_reasoning_effort.as_deref() {
                Some("high") => Some(8_192),
                _ => Some(4_096),
            }
        } else {
            None
        };
        let is_qwen4 = is_strata && req.model_id == crate::local_ai::LOCAL_AI_MODEL_ID;
        let (temperature, top_p) = if is_qwen4 {
            // Strata recommends a lower temperature for reliable tool calls.
            ((!req.tools.is_empty()).then_some(0.3_f32), None)
        } else if is_strata {
            (Some(0.6_f32), Some(0.95_f32))
        } else {
            (None, None)
        };
        let body = ChatCompletionBody {
            model: req.model_id.clone(),
            messages: wire_messages,
            stream: true,
            max_tokens: resolved_max_tokens,
            temperature,
            top_p,
            reasoning_effort: mapped_reasoning_effort,
            tools: req
                .tools
                .into_iter()
                .map(|function| Function {
                    kind: "function",
                    function,
                })
                .collect(),
            tool_choice,
        };

        let url = format!("{}/chat/completions", self.base_url.trim_end_matches('/'));
        let mut request = self.client.post(&url).headers(self.headers()).json(&body);
        if self.kind == Kind::OpenCodeGo {
            let session_id = req
                .session_id
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            request = request.header("x-opencode-session", session_id);
        }
        let resp = match request.send().await {
            Ok(r) => r,
            Err(_) if cancel.is_cancelled() => return Err(ProviderError::Cancelled),
            Err(e) => return Err(ProviderError::Network(e.to_string())),
        };

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(clean_http_error(status.as_u16(), &body));
        }

        let mut stream = Box::pin(resp.bytes_stream().chain(futures_util::stream::once(async {
            Ok(Vec::from(b"\n").into())
        })));
        let mut buffer = Vec::new();
        let mut tool_calls: BTreeMap<usize, (String, String, String)> = BTreeMap::new();
        let mut saw_finish_reason = false;
        let mut saw_done = false;
        let mut reached_clean_eof = false;

        'stream: loop {
            // Once a server emits finish_reason ("stop" / "tool_calls" / "length"),
            // wait at most 1.5s for trailing usage/[DONE] frames so HTTP/1.1
            // keep-alive connections never hang the end of a turn. Before
            // that, use the (possibly widened for loopback vision) idle
            // timeout for the next chunk / first token.
            let chunk_wait = if saw_finish_reason {
                std::time::Duration::from_millis(1500)
            } else {
                pre_finish_chunk_timeout
            };
            let next_chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                res = tokio::time::timeout(chunk_wait, stream.next()) => res,
            };
            let chunk = match next_chunk {
                Ok(Some(c)) => c,
                Ok(None) => {
                    reached_clean_eof = true;
                    break 'stream;
                }
                Err(_) if saw_finish_reason => break 'stream,
                Err(_) => {
                    return Err(ProviderError::Network(
                        "The AI stream timed out waiting for the next token.".to_string(),
                    ));
                }
            };
            let bytes = chunk.map_err(|e| ProviderError::Network(e.to_string()))?;
            buffer.extend_from_slice(&bytes);
            let Some(last_newline) = buffer.iter().rposition(|&byte| byte == b'\n') else {
                continue;
            };
            let consumed = last_newline + 1;
            for line in String::from_utf8_lossy(&buffer[..consumed]).lines() {
                let trimmed = line.trim();
                let data = trimmed.strip_prefix("data:").map(|s| s.trim());
                if let Some(payload) = data {
                    if payload == "[DONE]" {
                        saw_done = true;
                        break 'stream;
                    }
                    if payload.is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<StreamChunk>(payload) {
                        Ok(parsed) => {
                            if let Some(error) = parsed.error {
                                let message = parse_error_body(
                                    &serde_json::json!({"error": error}).to_string(),
                                )
                                .unwrap_or_else(|| {
                                    "Chat completion stream failed".to_string()
                                });
                                return Err(ProviderError::Protocol(message));
                            }
                            if let Some(usage) = &parsed.usage {
                                let tokens_in =
                                    usage.prompt_tokens.or(usage.input_tokens).unwrap_or(0);
                                let tokens_out =
                                    usage.completion_tokens.or(usage.output_tokens).unwrap_or(0);
                                if usage.prompt_tokens.is_some()
                                    || usage.completion_tokens.is_some()
                                    || usage.input_tokens.is_some()
                                    || usage.output_tokens.is_some()
                                {
                                    let _ = tx
                                        .send(StreamEvent::Usage {
                                            conversation_id: conv_id.clone(),
                                            message_id: msg_id.clone(),
                                            tokens_in,
                                            tokens_out,
                                        })
                                        .await;
                                }
                            }
                            // Any non-null finish_reason on any choice is a
                            // terminal signal, even if no [DONE] ever follows.
                            if parsed
                                .choices
                                .iter()
                                .any(|choice| choice.finish_reason.is_some())
                            {
                                saw_finish_reason = true;
                            }
                            for choice in parsed.choices.into_iter().take(1) {
                                if matches!(choice.finish_reason.as_deref(), Some("content_filter")) {
                                    return Err(ProviderError::Protocol(
                                        "Chat completion stopped: content_filter".to_string(),
                                    ));
                                }
                                if matches!(
                                    choice.finish_reason.as_deref(),
                                    Some("stop" | "tool_calls" | "length")
                                ) {
                                    saw_finish_reason = true;
                                }
                                let delta = choice.delta.or_else(|| {
                                    choice.message.map(|m| StreamDelta {
                                        content: m.content,
                                        reasoning: m.reasoning,
                                        reasoning_content: m.reasoning_content,
                                        tool_calls: m.tool_calls,
                                    })
                                });
                                if let Some(d) = delta {
                                    let (content, thinking) = d
                                        .content
                                        .map(StreamContent::into_text_and_thinking)
                                        .unwrap_or_default();
                                    let reasoning =
                                        d.reasoning.or(d.reasoning_content).unwrap_or(thinking);
                                    if !reasoning.is_empty() {
                                        let _ = tx
                                            .send(StreamEvent::ThinkingDelta {
                                                conversation_id: conv_id.clone(),
                                                message_id: msg_id.clone(),
                                                delta: reasoning,
                                            })
                                            .await;
                                    }
                                    if !content.is_empty() {
                                        let _ = tx
                                            .send(StreamEvent::TextDelta {
                                                conversation_id: conv_id.clone(),
                                                message_id: msg_id.clone(),
                                                delta: content,
                                            })
                                            .await;
                                    }
                                    for (position, call) in
                                        d.tool_calls.into_iter().flatten().enumerate()
                                    {
                                        let (id, name, arguments) = tool_calls
                                            .entry(call.index.unwrap_or(position))
                                            .or_default();
                                        if let Some(fragment) =
                                            call.id.filter(|fragment| fragment != id)
                                        {
                                            id.push_str(&fragment);
                                        }
                                        if let Some(function) = call.function {
                                            if let Some(fragment) = function.name {
                                                name.push_str(&fragment);
                                            }
                                            if let Some(fragment) = function.arguments {
                                                arguments.push_str(&fragment);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            // Skip unparseable frames (keep-alive comments etc.)
                        }
                    }
                }
            }
            buffer.drain(..consumed);
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
        }

        if cancel.is_cancelled() {
            return Err(ProviderError::Cancelled);
        }
        // Clean EOF with neither a finish_reason nor [DONE] means the
        // stream was truncated -- whether or not any complete delta
        // was parsed before EOF (empty stream, an unterminated first
        // SSE frame, or partial deltas / buffered tool-call
        // fragments): fail loudly instead of silently saving an
        // empty/partial response or emitting the buffered tool calls
        // and reporting success.
        if reached_clean_eof && !saw_finish_reason && !saw_done {
            return Err(ProviderError::Protocol(
                "Incomplete stream: the provider ended the response before sending a finish reason or [DONE] (truncated stream).".to_string(),
            ));
        }
        for (_, (mut id, name, arguments)) in tool_calls {
            if name.is_empty() {
                continue;
            }
            if id.is_empty() {
                id = uuid::Uuid::new_v4().simple().to_string();
            }
            if matches!(self.kind, Kind::Mistral | Kind::MistralVibe) {
                // (a) normalize 9-char alphanumeric tool call IDs just
                // like Kind::Mistral (also covers Kind::MistralVibe).
                id = Self::normalize_tool_call_id(&id);
            }
            let _ = tx
                .send(StreamEvent::ToolCallStart {
                    conversation_id: conv_id.clone(),
                    message_id: msg_id.clone(),
                    tool_call_id: id,
                    name,
                    args_json: if arguments.is_empty() {
                        "{}".to_string()
                    } else {
                        arguments
                    },
                })
                .await;
        }
        Ok(())
    }
}

fn curated_opencode_go_models() -> Vec<DiscoveredModel> {
    let models = [
        ("deepseek-v4.1-flash", "DeepSeek V4.1 Flash 1017", 128_000),
        ("glm-5", "GLM-5", 128_000),
        ("kimi-k2.5", "Kimi K2.5", 256_000),
        ("qwen3-coder", "Qwen3 Coder", 256_000),
        ("minimax-m2.5", "MiniMax M2.5", 200_000),
    ];
    models
        .into_iter()
        .map(|(id, name, ctx)| DiscoveredModel {
            model_id: id.to_string(),
            display_name: name.to_string(),
            context_window: Some(ctx),
            capabilities: vec!["tools".to_string()],
            is_recommended: true,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        clean_http_error, first_chunk_timeout, is_loopback_base_url, parse_error_body,
        AssistantToolCall, Kind, LlmProvider, OpenAiCompatProvider, ProviderError,
        StreamEvent, ToolDefinition, UnifiedChatRequest, UnifiedMessage, KIND_CUSTOM_OPENAI,
        KIND_OPENCODE_GO,
    };
    use crate::providers::ImagePart;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn parse_error_body_and_clean_http_error_are_human_readable() {
        assert_eq!(
            parse_error_body(r#"{"error":{"message":"bad key"}}"#).as_deref(),
            Some("bad key")
        );
        assert_eq!(
            parse_error_body(r#"{"detail":[{"msg":"first"},{"msg":"second"}]}"#).as_deref(),
            Some("first; second")
        );
        let msg_of = |e: ProviderError| match e {
            ProviderError::Message(m) => m,
            other => panic!("expected Message, got {other:?}"),
        };
        assert_eq!(
            msg_of(clean_http_error(401, r#"{"error":{"message":"raw"}}"#)),
            "Authentication failed — check your API key or sign in again in Settings"
        );
        assert_eq!(
            msg_of(clean_http_error(429, "{}")),
            "Rate limit reached — wait a moment or switch models"
        );
        let model404 = msg_of(clean_http_error(
            404,
            r#"{"error":{"message":"The model `foo` does not exist"}}"#,
        ));
        assert_eq!(model404, "The model `foo` does not exist");
        assert!(!model404.contains('{'));
        assert!(msg_of(clean_http_error(404, "")).contains("Model not found"));
        let bad400 = msg_of(clean_http_error(
            400,
            r#"{"error":{"message":"Invalid model id"}}"#,
        ));
        assert_eq!(bad400, "Invalid model id");
        assert!(!bad400.contains('{'));
    }

    #[test]
    fn mistral_id_normalization_is_9_chars_alphanumeric() {
        let id = OpenAiCompatProvider::normalize_tool_call_id("call_abc123def456");
        assert_eq!(id.len(), 9);
        assert!(id.chars().all(|c| c.is_ascii_alphanumeric()));
        let id2 = OpenAiCompatProvider::normalize_tool_call_id("Ab1");
        assert_eq!(id2.len(), 9);
    }

    #[tokio::test]
    async fn opencode_go_sends_session_and_reassembles_streamed_tool_calls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
            }
            assert!(headers.contains("x-opencode-session: conversation-42\r\n"));
            let content_length: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut body = vec![0; content_length];
            reader.read_exact(&mut body).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["reasoning_effort"], "high");
            assert_eq!(body["tool_choice"], "auto");
            assert_eq!(body["tools"][0]["type"], "function");
            assert_eq!(body["tools"][0]["function"]["name"], "web_search");
            assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
            assert_eq!(body["messages"][0]["role"], "system");
            assert_eq!(body["messages"][1]["content"], "Look up the study");
            assert_eq!(
                body["messages"][2]["reasoning_content"],
                "Previous reasoning"
            );
            assert!(body["messages"][2]["content"].is_null());
            assert_eq!(
                body["messages"][2]["tool_calls"][0]["function"]["name"],
                "web_search"
            );
            assert_eq!(body["messages"][3]["role"], "tool");
            assert_eq!(body["messages"][3]["tool_call_id"], "call_previous");
            assert_eq!(body["messages"][3]["content"], "{\"ok\":true}");

            let socket = reader.get_mut();
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").await.unwrap();
            for chunk in [
                b"data: {\"choices\":[{\"delta\":{\"content\":\"first \"}}]}\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"caf\xc3".as_slice(),
                b"\xa9\"}}]}".as_slice(),
                b"\r\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_lookup\",\"function\":{\"name\":\"web_\",\"arguments\":\"{\\\"que\"}},{\"index\":1,\"id\":\"call_other\",\"function\":{\"name\":\"web_search\",\"arguments\":\"{\\\"query\\\":\\\"other\\\"}\"}}]}}]}".as_slice(),
                b"\r\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"search\",\"arguments\":\"ry\\\":\\\"sleep\\\"}\"}}]}}]}".as_slice(),
                b"\r\ndata: [DONE]\r\n\r\n".as_slice(),
            ] {
                socket.write_all(format!("{:x}\r\n", chunk.len()).as_bytes()).await.unwrap();
                socket.write_all(chunk).await.unwrap();
                socket.write_all(b"\r\n").await.unwrap();
            }
            socket.write_all(b"0\r\n\r\n").await.unwrap();
        });

        let provider = OpenAiCompatProvider::new(
            Kind::OpenCodeGo,
            KIND_OPENCODE_GO,
            format!("http://{address}"),
            None,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        provider
            .stream_chat(
                UnifiedChatRequest {
                    messages: vec![
                        UnifiedMessage::text("user", "Look up the study"),
                        UnifiedMessage {
                            reasoning_content: Some("Previous reasoning".into()),
                            tool_calls: vec![AssistantToolCall {
                                id: "call_previous".into(),
                                name: "web_search".into(),
                                arguments: r#"{"query":"prior"}"#.into(),
                            }],
                            ..UnifiedMessage::text("assistant", "")
                        },
                        UnifiedMessage {
                            tool_call_id: Some("call_previous".into()),
                            ..UnifiedMessage::text("tool", r#"{"ok":true}"#)
                        },
                    ],
                    model_id: "deepseek-v4.1-flash".to_string(),
                    effort: Some("high".to_string()),
                    system_prompt: Some("You are Kotoba".into()),
                    session_id: Some("conversation-42".to_string()),
                    tools: vec![ToolDefinition {
                        name: "web_search".into(),
                        description: "Find sources".into(),
                        parameters: serde_json::json!({"type": "object"}),
                    }],
                },
                tx,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        server.await.unwrap();
        let mut text = String::new();
        let mut calls = Vec::new();
        while let Some(event) = rx.recv().await {
            match event {
                StreamEvent::TextDelta { delta, .. } => text.push_str(&delta),
                StreamEvent::ToolCallStart {
                    tool_call_id,
                    name,
                    args_json,
                    ..
                } => {
                    calls.push((tool_call_id, name, args_json));
                }
                _ => {}
            }
        }
        assert_eq!(text, "first café");
        assert_eq!(
            calls,
            vec![
                (
                    "call_lookup".into(),
                    "web_search".into(),
                    r#"{"query":"sleep"}"#.into()
                ),
                (
                    "call_other".into(),
                    "web_search".into(),
                    r#"{"query":"other"}"#.into()
                ),
            ]
        );
    }

    /// Serve `chunks` as a chunked SSE body, close cleanly (no [DONE]
    /// unless a chunk contains one), and collect the stream outcome
    /// plus every emitted event.
    async fn run_sse_chunks(chunks: Vec<Vec<u8>>) -> (Result<(), ProviderError>, Vec<StreamEvent>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut headers = String::new();
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                headers.push_str(&line.to_ascii_lowercase());
            }
            let content_length: usize = headers
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(0);
            let mut body = vec![0; content_length];
            if content_length > 0 {
                reader.read_exact(&mut body).await.unwrap();
            }
            let socket = reader.get_mut();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await
                .unwrap();
            for chunk in &chunks {
                socket
                    .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                    .await
                    .unwrap();
                socket.write_all(chunk).await.unwrap();
                socket.write_all(b"\r\n").await.unwrap();
            }
            socket.write_all(b"0\r\n\r\n").await.unwrap();
        });

        let provider = OpenAiCompatProvider::new(
            Kind::CustomOpenAi,
            KIND_CUSTOM_OPENAI,
            format!("http://{address}"),
            None,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let result = provider
            .stream_chat(
                UnifiedChatRequest {
                    messages: vec![UnifiedMessage::text("user", "hi")],
                    model_id: "test-model".to_string(),
                    effort: None,
                    system_prompt: None,
                    session_id: None,
                    tools: Vec::new(),
                },
                tx,
                tokio_util::sync::CancellationToken::new(),
            )
            .await;
        server.await.unwrap();
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        (result, events)
    }

    fn sse_data_chunk(payload: serde_json::Value) -> Vec<u8> {
        format!("data: {payload}\r\n").into_bytes()
    }

    #[tokio::test]
    async fn incomplete_sse_clean_eof_errors_without_emitting_buffered_tool_calls() {
        // Partial text plus a buffered tool-call fragment, then the
        // server closes the body cleanly with neither a finish_reason
        // nor [DONE]: that is a truncated stream, not a success.
        let (result, events) = run_sse_chunks(vec![
            sse_data_chunk(serde_json::json!(
                {"choices": [{"delta": {"content": "partial "}}]}
            )),
            sse_data_chunk(serde_json::json!(
                {"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "call_1", "function": {"name": "web_search", "arguments": "{\"query\": "}}]}}]}
            )),
        ])
        .await;

        let ProviderError::Protocol(message) = result.unwrap_err() else {
            panic!("expected a Protocol error for a truncated stream");
        };
        let lowered = message.to_ascii_lowercase();
        assert!(lowered.contains("incomplete"), "unexpected error: {message}");
        assert!(lowered.contains("truncated"), "unexpected error: {message}");
        // The already-streamed text may stand, but no buffered tool
        // call may be emitted for a stream that never terminated.
        assert!(
            events
                .iter()
                .any(|event| matches!(event, StreamEvent::TextDelta { delta, .. } if delta == "partial ")),
            "expected the partial text delta to have streamed"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, StreamEvent::ToolCallStart { .. })),
            "buffered tool calls must not be emitted on truncated EOF"
        );
    }

    #[tokio::test]
    async fn empty_sse_clean_eof_errors_as_incomplete_stream() {
        // No SSE frames at all, then a clean EOF: no terminal event
        // (finish_reason or [DONE]) was ever received, so this is a
        // truncated stream, not a successful empty response.
        let (result, events) = run_sse_chunks(vec![]).await;

        let ProviderError::Protocol(message) = result.unwrap_err() else {
            panic!("expected a Protocol error for an empty stream at EOF");
        };
        let lowered = message.to_ascii_lowercase();
        assert!(lowered.contains("incomplete"), "unexpected error: {message}");
        assert!(lowered.contains("truncated"), "unexpected error: {message}");
        assert!(
            events.is_empty(),
            "an empty truncated stream must not emit any events, got {events:?}"
        );
    }

    #[tokio::test]
    async fn unterminated_first_sse_frame_clean_eof_errors_as_incomplete_stream() {
        // A single SSE frame cut off mid-payload (no newline, no
        // closing JSON) followed by a clean EOF: no complete delta
        // was ever parsed and no terminal event arrived, so this is
        // a truncated stream, not a successful empty response.
        let (result, events) = run_sse_chunks(vec![
            br#"data: {"choices":[{"delta":{"content":"unterminated"#.to_vec(),
        ])
        .await;

        let ProviderError::Protocol(message) = result.unwrap_err() else {
            panic!(
                "expected a Protocol error for an unterminated first frame at EOF"
            );
        };
        let lowered = message.to_ascii_lowercase();
        assert!(lowered.contains("incomplete"), "unexpected error: {message}");
        assert!(lowered.contains("truncated"), "unexpected error: {message}");
        assert!(
            !events.iter().any(|event| matches!(
                event,
                StreamEvent::TextDelta { .. } | StreamEvent::ToolCallStart { .. }
            )),
            "an unterminated first frame must not emit text or tool calls, got {events:?}"
        );
    }

    #[tokio::test]
    async fn sse_clean_eof_after_finish_reason_without_done_succeeds() {
        // A non-null finish_reason is itself terminal: clean EOF with
        // no [DONE] afterwards is still a successful turn.
        let (result, events) = run_sse_chunks(vec![
            sse_data_chunk(serde_json::json!(
                {"choices": [{"delta": {"content": "done text"}}]}
            )),
            sse_data_chunk(serde_json::json!(
                {"choices": [{"delta": {}, "finish_reason": "stop"}]}
            )),
        ])
        .await;

        result.unwrap();
        let mut text = String::new();
        for event in &events {
            if let StreamEvent::TextDelta { delta, .. } = event {
                text.push_str(delta);
            }
        }
        assert_eq!(text, "done text");
    }

    #[test]
    fn loopback_image_first_chunk_timeout_is_180s_and_90s_otherwise() {
        use std::time::Duration;

        // Mirror the production has-image probe over a real request.
        let mut image_message = UnifiedMessage::text("user", "what is on screen?");
        image_message.images.push(ImagePart {
            mime_type: "image/png".to_string(),
            data_base64: "iVBORw0KGgo=".to_string(),
        });
        let request = UnifiedChatRequest {
            messages: vec![UnifiedMessage::text("user", "hi"), image_message],
            model_id: "strata-vision".to_string(),
            effort: None,
            system_prompt: None,
            session_id: None,
            tools: Vec::new(),
        };
        let has_image = request.messages.iter().any(|m| !m.images.is_empty());
        assert!(has_image);

        assert!(is_loopback_base_url("http://127.0.0.1:8000/v1"));
        assert!(is_loopback_base_url("http://localhost:8000/v1"));
        assert!(is_loopback_base_url("127.0.0.1:8000/v1"));
        assert!(!is_loopback_base_url("https://openrouter.ai/api/v1"));
        assert!(!is_loopback_base_url("http://127.0.0.1.evil.example/v1"));

        // Loopback + image: CPU vision cold load gets 180s.
        assert_eq!(
            first_chunk_timeout("http://127.0.0.1:8000/v1", has_image),
            Duration::from_secs(180)
        );
        assert_eq!(
            first_chunk_timeout("http://localhost:8000/v1", has_image),
            Duration::from_secs(180)
        );
        // Loopback without an image, and remote endpoints even with
        // one, keep the standard 90s wait.
        assert_eq!(
            first_chunk_timeout("http://127.0.0.1:8000/v1", false),
            Duration::from_secs(90)
        );
        assert_eq!(
            first_chunk_timeout("https://api.openai.com/v1", has_image),
            Duration::from_secs(90)
        );
    }
}
