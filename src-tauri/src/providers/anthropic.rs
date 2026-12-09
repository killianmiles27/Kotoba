//! Anthropic native Messages API adapter.

use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    DiscoveredModel, LlmProvider, ProviderError, StreamEvent, UnifiedChatRequest, KIND_ANTHROPIC,
};
use crate::storage::Provider;

const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Human-readable message shown in the chat UI when authentication fails.
const AUTH_FAILED_MSG: &str =
    "Authentication failed — check your API key or sign in again in Settings";
/// Human-readable message shown in the chat UI when the provider rate-limits us.
const RATE_LIMIT_MSG: &str = "Rate limit reached — wait a moment or switch models";

/// Longest idle wait for the first streamed chunk before the provider is
/// treated as stalled (mirrors `openai_compat.rs`; a loopback vision
/// endpoint may cold-load before its first token).
const STREAM_FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(180);
/// Longest idle wait between streamed chunks once the turn is flowing.
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Message returned (as a retryable [`ProviderError::Network`]) when the
/// stream goes idle past the budgets above, so a stalled provider can
/// never hang the conversation lock forever.
const STREAM_TIMEOUT_MSG: &str = "The AI stream timed out waiting for the next token.";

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
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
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
        Some(Value::String(detail)) => return Some(detail.clone()),
        Some(Value::Array(items)) => {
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
        Some(Value::Object(_)) => {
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
        _ => ProviderError::Message(format!("Request failed ({status}")),
    }
}

pub struct AnthropicProvider {
    base_url: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl AnthropicProvider {
    pub fn new(provider: &Provider, secret: Option<String>) -> Self {
        Self {
            base_url: provider
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.anthropic.com/v1".to_string()),
            api_key: secret,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    fn headers(&self) -> Result<HeaderMap, ProviderError> {
        let mut h = HeaderMap::new();
        h.insert("Content-Type", HeaderValue::from_static("application/json"));
        h.insert(
            "anthropic-version",
            HeaderValue::from_static(ANTHROPIC_VERSION),
        );
        if let Some(key) = &self.api_key {
            h.insert(
                "x-api-key",
                HeaderValue::from_str(key)
                    .map_err(|_| ProviderError::Config("invalid anthropic key".to_string()))?,
            );
        } else {
            return Err(ProviderError::Auth);
        }
        Ok(h)
    }
}

#[derive(Debug, Serialize)]
struct MessagesBody {
    model: String,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    messages: Vec<WireMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct WireMessage {
    role: String,
    content: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct ModelsList {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Delta {
    #[serde(rename = "type")]
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    partial_json: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ContentBlock {
    #[serde(rename = "type")]
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    input: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct StreamEventInner {
    #[serde(rename = "type")]
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    delta: Option<Delta>,
    #[serde(default)]
    content_block: Option<ContentBlock>,
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    message: Option<Value>,
    #[serde(default)]
    usage: Option<Value>,
}

/// Extract `(tokens_in, tokens_out)` from an Anthropic/OpenAI-style usage
/// object (`prompt_tokens`/`input_tokens` + `completion_tokens`/`output_tokens`).
fn extract_usage_tokens(usage: &Value) -> Option<(u64, u64)> {
    let tokens_in = usage
        .get("prompt_tokens")
        .or_else(|| usage.get("input_tokens"))
        .and_then(Value::as_u64);
    let tokens_out = usage
        .get("completion_tokens")
        .or_else(|| usage.get("output_tokens"))
        .and_then(Value::as_u64);
    match (tokens_in, tokens_out) {
        (Some(in_t), Some(out_t)) => Some((in_t, out_t)),
        (Some(in_t), None) => Some((in_t, 0)),
        (None, Some(out_t)) => Some((0, out_t)),
        (None, None) => None,
    }
}

fn curated_claude_catalog() -> Vec<DiscoveredModel> {
    let ids = [
        ("claude-sonnet-4-20250514", "Claude Sonnet 4", 200_000),
        ("claude-opus-4-20250514", "Claude Opus 4", 200_000),
        ("claude-3-7-sonnet-20250219", "Claude 3.7 Sonnet", 200_000),
        ("claude-3-5-sonnet-20241022", "Claude 3.5 Sonnet", 200_000),
        ("claude-3-5-haiku-20241022", "Claude 3.5 Haiku", 200_000),
    ];
    ids.into_iter()
        .map(|(id, name, ctx)| DiscoveredModel {
            model_id: id.to_string(),
            display_name: name.to_string(),
            context_window: Some(ctx),
            capabilities: vec!["tools".to_string(), "vision".to_string()],
            is_recommended: true,
        })
        .collect()
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn kind(&self) -> &str {
        KIND_ANTHROPIC
    }

    async fn validate_and_list_models(&self) -> Result<Vec<DiscoveredModel>, ProviderError> {
        let url = format!("{}/models", self.base_url.trim_end_matches('/'));
        let headers = self.headers()?;
        let resp = self
            .client
            .get(&url)
            .headers(headers)
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            // Fall back to curated catalog if the models endpoint fails.
            let body = resp.text().await.unwrap_or_default();
            let detail = parse_error_body(&body).unwrap_or_else(|| body.clone());
            tracing::warn!(%detail, status = status.as_u16(), "anthropic /models failed, using curated catalog");
            // Surface auth failures instead of masking them behind the catalog.
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return Err(ProviderError::Message(AUTH_FAILED_MSG.to_string()));
            }
            return Ok(curated_claude_catalog());
        }

        let parsed: Result<ModelsList, _> = resp.json().await;
        match parsed {
            Ok(list) if !list.data.is_empty() => Ok(list
                .data
                .into_iter()
                .map(|m| DiscoveredModel {
                    model_id: m.id.clone(),
                    display_name: m.display_name.unwrap_or(m.id),
                    context_window: None,
                    capabilities: Vec::new(),
                    is_recommended: true,
                })
                .collect()),
            _ => Ok(curated_claude_catalog()),
        }
    }

    async fn stream_chat(
        &self,
        req: UnifiedChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        let conv_id = String::new();
        let msg_id = String::new();

        let mut messages: Vec<WireMessage> = Vec::new();
        for message in req.messages {
            if message.role == "tool" {
                if let (Some(id), Some(previous)) = (message.tool_call_id, messages.last_mut()) {
                    let result = json!({"type": "tool_result", "tool_use_id": id, "content": message.content});
                    if previous.role == "user" {
                        previous.content.push(result);
                    } else {
                        messages.push(WireMessage {
                            role: "user".into(),
                            content: vec![result],
                        });
                    }
                }
                continue;
            }
            let mut content = Vec::new();
            for image in &message.images {
                content.push(json!({"type": "image", "source": {"type": "base64", "media_type": image.mime_type, "data": image.data_base64}}));
            }
            if !message.content.is_empty() {
                content.push(json!({"type": "text", "text": message.content}));
            }
            content.extend(message.tool_calls.into_iter().map(|call| {
                let input = serde_json::from_str::<Value>(&call.arguments)
                    .ok()
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                json!({"type": "tool_use", "id": call.id, "name": call.name, "input": input})
            }));
            if !content.is_empty() {
                let role = if message.role == "assistant" {
                    "assistant"
                } else {
                    "user"
                };
                messages.push(WireMessage {
                    role: role.into(),
                    content,
                });
            }
        }

        // system_prompt takes precedence over a system message.
        let system = req.system_prompt.clone().filter(|s| !s.trim().is_empty());

        let body = MessagesBody {
            model: req.model_id.clone(),
            max_tokens: if req.tools.is_empty() { 4096 } else { 8192 },
            system,
            messages,
            stream: true,
            tools: req.tools.into_iter().map(|tool| json!({
                "name": tool.name, "description": tool.description, "input_schema": tool.parameters,
            })).collect(),
        };

        let url = format!("{}/messages", self.base_url.trim_end_matches('/'));
        let headers = self.headers()?;
        let resp = self
            .client
            .post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await
            .map_err(|e| ProviderError::Network(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(clean_http_error(status.as_u16(), &body));
        }

        let mut stream = resp.bytes_stream();
        let mut buffer = String::new();
        let mut current_event: Vec<String> = Vec::new();
        let mut pending_tools = HashMap::new();
        let mut saw_chunk = false;

        'stream: loop {
            // Idle timeout per chunk (180s before the first chunk, 90s
            // between later chunks) so a provider that holds the
            // connection open but sends nothing fails the turn instead
            // of hanging forever. Mirrors `openai_compat.rs`.
            let chunk_wait = if saw_chunk {
                STREAM_IDLE_TIMEOUT
            } else {
                STREAM_FIRST_TOKEN_TIMEOUT
            };
            let next_chunk = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
                res = tokio::time::timeout(chunk_wait, stream.next()) => res,
            };
            let chunk = match next_chunk {
                Ok(Some(c)) => c,
                Ok(None) => break 'stream,
                Err(_) if cancel.is_cancelled() => return Err(ProviderError::Cancelled),
                Err(_) => {
                    return Err(ProviderError::Network(STREAM_TIMEOUT_MSG.to_string()));
                }
            };
            saw_chunk = true;
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let bytes = chunk.map_err(|e| ProviderError::Network(e.to_string()))?;
            buffer.push_str(&String::from_utf8_lossy(&bytes));

            let mut lines: Vec<String> = buffer.split('\n').map(|s| s.to_string()).collect();
            // Keep the trailing partial line for the next chunk.
            let tail = lines.pop().unwrap_or_default();
            for line in lines {
                let trimmed = line.trim();
                if let Some(data) = trimmed.strip_prefix("data:") {
                    let data = data.trim();
                    if data.is_empty() || data == "[DONE]" {
                        continue;
                    }
                    current_event.push(data.to_string());
                } else if let Some(_evt) = trimmed.strip_prefix("event:") {
                    // event names are carried inside the JSON `type`, ignore.
                } else {
                    // blank line = event boundary; flush buffered data
                    if !current_event.is_empty() {
                        let payload = current_event.join("\n");
                        current_event.clear();
                        handle_event(&payload, &conv_id, &msg_id, &tx, &mut pending_tools).await;
                    }
                }
            }
            // Flush remaining complete events (Anthropic doesn't always send
            // blank lines promptly; flush if we hold data + a full JSON).
            if !current_event.is_empty() {
                let payload = current_event.join("\n");
                if payload.trim_start().starts_with('{') && payload.trim_end().ends_with('}') {
                    current_event.clear();
                    handle_event(&payload, &conv_id, &msg_id, &tx, &mut pending_tools).await;
                }
            }
            buffer = tail;
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
        }
        // Flush any trailing event.
        if !current_event.is_empty() {
            let payload = current_event.join("\n");
            handle_event(&payload, &conv_id, &msg_id, &tx, &mut pending_tools).await;
        }

        Ok(())
    }
}

async fn handle_event(
    payload: &str,
    conv_id: &str,
    msg_id: &str,
    tx: &mpsc::Sender<StreamEvent>,
    pending_tools: &mut HashMap<usize, (String, String, String, Value)>,
) {
    let parsed: Result<StreamEventInner, _> = serde_json::from_str(payload);
    let event = match parsed {
        Ok(e) => e,
        Err(_) => return,
    };
    let usage_tokens = event
        .usage
        .as_ref()
        .and_then(extract_usage_tokens)
        .or_else(|| {
            event
                .message
                .as_ref()
                .and_then(|message| message.get("usage"))
                .and_then(extract_usage_tokens)
        });
    if let Some((tokens_in, tokens_out)) = usage_tokens {
        let _ = tx
            .send(StreamEvent::Usage {
                conversation_id: conv_id.to_string(),
                message_id: msg_id.to_string(),
                tokens_in,
                tokens_out,
            })
            .await;
    }
    match event.kind.as_deref() {
        Some("content_block_delta") => {
            if let Some(delta) = event.delta {
                match delta.kind.as_deref() {
                    Some("text_delta") => {
                        if let Some(text) = delta.text {
                            if !text.is_empty() {
                                let _ = tx
                                    .send(StreamEvent::TextDelta {
                                        conversation_id: conv_id.to_string(),
                                        message_id: msg_id.to_string(),
                                        delta: text,
                                    })
                                    .await;
                            }
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(thinking) = delta.thinking {
                            if !thinking.is_empty() {
                                let _ = tx
                                    .send(StreamEvent::ThinkingDelta {
                                        conversation_id: conv_id.to_string(),
                                        message_id: msg_id.to_string(),
                                        delta: thinking,
                                    })
                                    .await;
                            }
                        }
                    }
                    Some("input_json_delta") => {
                        if let (Some(index), Some(fragment)) = (event.index, delta.partial_json) {
                            if let Some((_, _, arguments, _)) = pending_tools.get_mut(&index) {
                                arguments.push_str(&fragment);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Some("content_block_start") => {
            if let (Some(index), Some(block)) = (event.index, event.content_block) {
                if block.kind.as_deref() == Some("tool_use") {
                    if let (Some(id), Some(name)) = (block.id, block.name) {
                        pending_tools.insert(
                            index,
                            (
                                id,
                                name,
                                String::new(),
                                block.input.unwrap_or_else(|| json!({})),
                            ),
                        );
                    }
                }
            }
        }
        Some("content_block_stop") => {
            if let Some((id, name, arguments, input)) =
                event.index.and_then(|index| pending_tools.remove(&index))
            {
                let _ = tx
                    .send(StreamEvent::ToolCallStart {
                        conversation_id: conv_id.to_string(),
                        message_id: msg_id.to_string(),
                        tool_call_id: id,
                        name,
                        args_json: if arguments.is_empty() {
                            input.to_string()
                        } else {
                            arguments
                        },
                    })
                    .await;
            }
        }
        Some("error") => {
            let error =
                parse_error_body(payload).unwrap_or_else(|| "Anthropic stream failed".into());
            let _ = tx
                .send(StreamEvent::Error {
                    conversation_id: conv_id.into(),
                    message_id: msg_id.into(),
                    error,
                })
                .await;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{
        clean_http_error, parse_error_body, ProviderError, STREAM_FIRST_TOKEN_TIMEOUT,
        STREAM_IDLE_TIMEOUT, STREAM_TIMEOUT_MSG,
    };
    use std::time::Duration;

    #[test]
    fn stream_timeout_budgets_match_openai_compat() {
        // 180s before the first chunk, 90s between later chunks.
        assert_eq!(STREAM_FIRST_TOKEN_TIMEOUT, Duration::from_secs(180));
        assert_eq!(STREAM_IDLE_TIMEOUT, Duration::from_secs(90));
        assert_eq!(
            STREAM_TIMEOUT_MSG,
            "The AI stream timed out waiting for the next token."
        );
    }

    #[test]
    fn parse_error_body_and_clean_http_error_are_human_readable() {
        assert_eq!(
            parse_error_body(r#"{"error":{"type":"invalid_request_error","message":"model: x"}}"#)
                .as_deref(),
            Some("model: x")
        );
        assert_eq!(
            parse_error_body(r#"{"detail":"nope"}"#).as_deref(),
            Some("nope")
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
}
