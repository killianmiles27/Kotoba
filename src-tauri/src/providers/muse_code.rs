//! Muse Code subscription provider using the Responses API.
use super::{DiscoveredModel, LlmProvider, ProviderError, StreamEvent, UnifiedChatRequest};
use crate::storage::Provider;
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const AUTH_ERROR: &str = "Muse subscription login unavailable; sign in with Muse Code first";
const USER_AGENT: &str =
    "muse-build/1.4.15 (serve; windows-x86_64; build c7a95b745e7eb209c8446981803d89c497d7cae0)";

/// Longest idle wait for the first streamed chunk before the provider is
/// treated as stalled (mirrors `openai_compat.rs`).
const STREAM_FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(180);
/// Longest idle wait between streamed chunks once the turn is flowing.
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Message returned (as a retryable [`ProviderError::Network`]) when the
/// stream goes idle past the budgets above, so a stalled provider can
/// never hang the conversation lock forever.
const STREAM_TIMEOUT_MSG: &str = "The AI stream timed out waiting for the next token.";

pub fn default_muse_auth_path() -> Option<PathBuf> {
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(config).join("muse").join("auth.json"));
    }
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");
    home.filter(|v| !v.is_empty()).map(|h| {
        PathBuf::from(h)
            .join(".config")
            .join("muse")
            .join("auth.json")
    })
}

fn parse_auth(raw: &str) -> Result<String, ProviderError> {
    let value: Value =
        serde_json::from_str(raw).map_err(|_| ProviderError::Config(AUTH_ERROR.into()))?;
    let meta = &value["providers"]["meta"];
    if meta["subs_active"].as_bool() != Some(true) {
        return Err(ProviderError::Config(AUTH_ERROR.into()));
    }
    meta["api_key"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| ProviderError::Config(AUTH_ERROR.into()))
}

pub fn read_local_muse_api_key() -> Result<String, ProviderError> {
    let path = default_muse_auth_path().ok_or_else(|| ProviderError::Config(AUTH_ERROR.into()))?;
    let raw =
        std::fs::read_to_string(path).map_err(|_| ProviderError::Config(AUTH_ERROR.into()))?;
    parse_auth(&raw)
}

pub fn curated_muse_models() -> Vec<DiscoveredModel> {
    [
        ("muse-ember-1.0", "Muse Ember 1.0", true),
        ("muse-wonder-1.0", "Muse Wonder 1.0", true),
        ("muse-spark-1.3", "Muse Spark 1.3", true),
        ("muse-spark-1.2", "Muse Spark 1.2", false),
    ]
    .into_iter()
    .map(|(id, name, recommended)| DiscoveredModel {
        model_id: id.into(),
        display_name: name.into(),
        context_window: Some(1_000_000),
        capabilities: vec!["tools".into(), "vision".into(), "reasoning".into()],
        is_recommended: recommended,
    })
    .collect()
}

fn check_model(model: &str) -> Result<(), ProviderError> {
    if model.to_ascii_lowercase().contains("contributor") {
        return Err(ProviderError::Config(
            "Muse contributor models are disabled".into(),
        ));
    }
    Ok(())
}
fn effort(value: Option<&str>) -> &str {
    match value {
        Some(v @ ("minimal" | "low" | "medium" | "high" | "xhigh" | "max")) => v,
        _ => "max",
    }
}

pub struct MuseCodeProvider {
    secret: Option<String>,
    base_url: String,
    client: reqwest::Client,
}
impl MuseCodeProvider {
    pub fn new(provider: &Provider, secret: Option<String>) -> Self {
        let base = provider
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("https://api.meta.ai/v1/responses")
            .trim_end_matches('/');
        let base_url = if base.ends_with("/responses") {
            base.to_string()
        } else {
            format!("{base}/responses")
        };
        Self {
            secret: secret
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            base_url,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }
    fn key(&self) -> Result<String, ProviderError> {
        self.secret
            .clone()
            .map(Ok)
            .unwrap_or_else(read_local_muse_api_key)
    }
}

#[async_trait]
impl LlmProvider for MuseCodeProvider {
    fn kind(&self) -> &str {
        "muse_code"
    }
    async fn validate_and_list_models(&self) -> Result<Vec<DiscoveredModel>, ProviderError> {
        self.key()?;
        Ok(curated_muse_models())
    }
    async fn stream_chat(
        &self,
        req: UnifiedChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        check_model(&req.model_id)?;
        let key = self.key()?;
        let session = req
            .session_id
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut input = Vec::new();
        for message in req.messages {
            if let Some(call_id) = message.tool_call_id {
                input.push(json!({"type":"function_call_output", "call_id":call_id, "output":message.content}));
                continue;
            }
            input.extend(message.response_items);
            if !message.content.is_empty() || !message.images.is_empty() {
                if message.images.is_empty() {
                    input.push(json!({"role":message.role,"content":message.content}));
                } else {
                    let mut parts = Vec::new();
                    if !message.content.is_empty() {
                        parts.push(json!({"type":"input_text","text":message.content}));
                    }
                    for image in message.images {
                        parts.push(json!({"type":"input_image","image_url":format!("data:{};base64,{}",image.mime_type,image.data_base64)}));
                    }
                    input.push(json!({"role":message.role,"content":parts}));
                }
            }
            input.extend(message.tool_calls.into_iter().map(|c| json!({"type":"function_call","call_id":c.id,"name":c.name,"arguments":c.arguments})));
        }
        let tools: Vec<Value> = req.tools.into_iter().map(|t| json!({"type":"function","name":t.name,"description":t.description,"parameters":t.parameters,"strict":false})).collect();
        let mut body = json!({"model":req.model_id,"instructions":req.system_prompt.unwrap_or_default(),"input":input,"stream":true,"store":false,"reasoning":{"effort":effort(req.effort.as_deref()),"summary":"auto"}});
        if !tools.is_empty() {
            body["tools"] = json!(tools);
            body["include"] = json!(["reasoning.encrypted_content"]);
        }
        let request = self
            .client
            .post(&self.base_url)
            .bearer_auth(key)
            .header("user-agent", USER_AGENT)
            .header("x-tbh-contributor-mode", "0")
            .header("x-client-id", "tbh:exec")
            .header("x-tbh-session-id", &session)
            .header("x-meta-ai-gateway-session-id", &session)
            .header("x-tbh-thread-id", &session)
            .header("x-tbh-root-session-id", &session)
            .header("x-tbh-agent-role", "main")
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .json(&body)
            .send();
        let response = tokio::select! { _ = cancel.cancelled() => return Err(ProviderError::Cancelled), r = request => r.map_err(|e| ProviderError::Network(e.to_string()))? };
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = tokio::select! { _ = cancel.cancelled() => return Err(ProviderError::Cancelled), r = response.text() => r.unwrap_or_default() };
            return Err(ProviderError::Http { status, body });
        }
        let mut stream = response.bytes_stream();
        let mut buffer = Vec::new();
        let mut saw_chunk = false;
        loop {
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
                Ok(None) => break,
                Err(_) if cancel.is_cancelled() => return Err(ProviderError::Cancelled),
                Err(_) => {
                    return Err(ProviderError::Network(STREAM_TIMEOUT_MSG.to_string()));
                }
            };
            saw_chunk = true;
            buffer.extend_from_slice(&chunk.map_err(|e| ProviderError::Network(e.to_string()))?);
            while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buffer.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(payload) = line.trim().strip_prefix("data:").map(str::trim) else {
                    continue;
                };
                if payload == "[DONE]" {
                    return Ok(());
                }
                let Ok(event) = serde_json::from_str::<Value>(payload) else {
                    continue;
                };
                let kind = event["type"].as_str().unwrap_or("");
                let usage = event
                    .get("usage")
                    .or_else(|| event.pointer("/response/usage"));
                if let Some(usage) = usage {
                    let tokens_in = usage
                        .get("input_tokens")
                        .or_else(|| usage.get("prompt_tokens"))
                        .and_then(Value::as_u64);
                    let tokens_out = usage
                        .get("output_tokens")
                        .or_else(|| usage.get("completion_tokens"))
                        .and_then(Value::as_u64);
                    if tokens_in.is_some() || tokens_out.is_some() {
                        let _ = tx
                            .send(StreamEvent::Usage {
                                conversation_id: String::new(),
                                message_id: String::new(),
                                tokens_in: tokens_in.unwrap_or(0),
                                tokens_out: tokens_out.unwrap_or(0),
                            })
                            .await;
                    }
                }
                let delta = event
                    .get("delta")
                    .or_else(|| event.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let emitted = match kind {
                    "response.output_text.delta" if !delta.is_empty() => {
                        Some(StreamEvent::TextDelta {
                            conversation_id: String::new(),
                            message_id: String::new(),
                            delta: delta.into(),
                        })
                    }
                    "response.reasoning_summary_text.delta" | "response.reasoning_text.delta"
                        if !delta.is_empty() =>
                    {
                        Some(StreamEvent::ThinkingDelta {
                            conversation_id: String::new(),
                            message_id: String::new(),
                            delta: delta.into(),
                        })
                    }
                    "response.output_item.done" => {
                        let item = &event["item"];
                        if item["type"] == "reasoning" && item["encrypted_content"].is_string() {
                            Some(StreamEvent::ResponseItem { item: item.clone() })
                        } else if item["type"] == "function_call" && item["status"] != "incomplete"
                        {
                            match (
                                item["call_id"].as_str(),
                                item["name"].as_str(),
                                item["arguments"].as_str(),
                            ) {
                                (Some(id), Some(name), Some(args)) => {
                                    Some(StreamEvent::ToolCallStart {
                                        conversation_id: String::new(),
                                        message_id: String::new(),
                                        tool_call_id: id.into(),
                                        name: name.into(),
                                        args_json: args.into(),
                                    })
                                }
                                _ => None,
                            }
                        } else {
                            None
                        }
                    }
                    "response.completed" => Some(StreamEvent::Done {
                        conversation_id: String::new(),
                        message_id: String::new(),
                    }),
                    "error" | "response.failed" | "response.incomplete" => {
                        let error = event
                            .pointer("/error/message")
                            .or_else(|| event.pointer("/response/error/message"))
                            .and_then(Value::as_str)
                            .unwrap_or("Responses stream failed or ended early")
                            .to_string();
                        let _ = tx
                            .send(StreamEvent::Error {
                                conversation_id: String::new(),
                                message_id: String::new(),
                                error: error.clone(),
                            })
                            .await;
                        return Err(ProviderError::Protocol(error));
                    }
                    _ => None,
                };
                if let Some(event) = emitted {
                    tokio::select! { _ = cancel.cancelled() => return Err(ProviderError::Cancelled), _ = tx.send(event) => {} }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn contributor_guard() {
        for id in ["contributor", "Muse-CONTRIBUTOR-1", "Contributor"] {
            assert!(matches!(check_model(id), Err(ProviderError::Config(_))));
        }
        assert!(check_model("muse-ember-1.0").is_ok());
    }
    #[test]
    fn effort_defaults_to_max() {
        for v in ["minimal", "low", "medium", "high", "xhigh", "max"] {
            assert_eq!(effort(Some(v)), v);
        }
        assert_eq!(effort(None), "max");
        assert_eq!(effort(Some("unknown")), "max");
    }
    #[test]
    fn models_are_curated() {
        let models = curated_muse_models();
        assert_eq!(models.len(), 4);
        assert_eq!(
            models
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "muse-ember-1.0",
                "muse-wonder-1.0",
                "muse-spark-1.3",
                "muse-spark-1.2"
            ]
        );
        for (i, m) in models.iter().enumerate() {
            assert_eq!(m.context_window, Some(1_000_000));
            assert_eq!(m.capabilities, vec!["tools", "vision", "reasoning"]);
            assert_eq!(m.is_recommended, i < 3);
        }
    }
    #[test]
    fn auth_requires_active_subscription_and_key() {
        assert_eq!(
            parse_auth(r#"{"providers":{"meta":{"subs_active":true,"api_key":"key"}}}"#).unwrap(),
            "key"
        );
        for raw in [
            r#"{"providers":{"meta":{"subs_active":false,"api_key":"key"}}}"#,
            r#"{"providers":{"meta":{"api_key":"key"}}}"#,
            r#"{"providers":{"meta":{"subs_active":true,"api_key":" "}}}"#,
            "{}",
            "invalid",
        ] {
            assert!(matches!(parse_auth(raw), Err(ProviderError::Config(_))));
        }
    }
}
