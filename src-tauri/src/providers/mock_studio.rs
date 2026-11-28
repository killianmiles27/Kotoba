//! Built-in Mock Studio Provider for QA mode (APP_QA_MODE=1).
//!
//! Deterministic, zero-cost provider that streams realistic Markdown
//! (headings, bullets, fenced code, KaTeX math) so the frontend
//! Markdown/Code/KaTeX renderer can be fully tested without API keys.

use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{DiscoveredModel, LlmProvider, ProviderError, StreamEvent, UnifiedChatRequest, KIND_MOCK_STUDIO};

pub struct MockStudioProvider;

impl MockStudioProvider {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MockStudioProvider {
    fn default() -> Self {
        Self::new()
    }
}

pub fn mock_models() -> Vec<DiscoveredModel> {
    vec![
        DiscoveredModel {
            model_id: "mock/kotoba-studio-pro".to_string(),
            display_name: "Kotoba Studio Pro (Mock)".to_string(),
            context_window: Some(128_000),
            capabilities: vec!["tools".to_string(), "reasoning".to_string()],
            is_recommended: true,
        },
        DiscoveredModel {
            model_id: "mock/kotoba-fast".to_string(),
            display_name: "Kotoba Fast (Mock)".to_string(),
            context_window: Some(128_000),
            capabilities: vec![],
            is_recommended: true,
        },
        DiscoveredModel {
            model_id: "mock/kotoba-reasoning".to_string(),
            display_name: "Kotoba Reasoning (Mock)".to_string(),
            context_window: Some(128_000),
            capabilities: vec!["reasoning".to_string()],
            is_recommended: true,
        },
    ]
}

/// JSON payload for the inline Generative UI widget fixture. Rendered via
/// `serde_json` so the emitted `kotoba-widget` block is always valid JSON.
fn mock_widget_json() -> serde_json::Value {
    serde_json::json!({
        "type": "chart",
        "chartType": "bar",
        "title": "Next-Day Recall by Sleep Duration",
        "xKey": "hours",
        "series": [{ "key": "recall", "label": "Recall (%)", "color": "#E06C4A" }],
        "data": [
            { "hours": "5h", "recall": 64 },
            { "hours": "6h", "recall": 74 },
            { "hours": "7h", "recall": 88 },
            { "hours": "8h", "recall": 94 }
        ]
    })
}

fn needs_widget(lower: &str) -> bool {
    ["sleep", "chart", "graph", "table", "compare", "research"]
        .iter()
        .any(|k| lower.contains(k))
}

pub fn mock_response_text(last_user_content: &str) -> String {
    let lower = last_user_content.to_lowercase();
    let tool_step = if lower.contains("search") || lower.contains("research") || lower.contains("sleep") {
        "I ran a quick search step before answering.\n\n"
    } else {
        ""
    };
    let widget_block = if needs_widget(&lower) {
        let json = serde_json::to_string_pretty(&mock_widget_json()).expect("widget fixture must serialize");
        format!("\n\n### Interactive chart\n\nHere is the data as an inline widget:\n\n```kotoba-widget\n{json}\n```\n")
    } else {
        String::new()
    };
    format!(
        "{tool_step}# Mock Studio Response\n\nHere is a deterministic response from the **Mock Studio Provider** — no API key needed.\n\n## Highlights\n\n- Streams chunked text deltas with a short thinking block.\n- Simulated a tool-call step for prompts mentioning search / research / sleep.\n- Includes Markdown, a code fence, and KaTeX math so the renderer can be tested.\n\n### Code sample\n\n```rust\nfn main() {{\n    println!(\"Hello from Kotoba Mock!\");\n}}\n```\n\n### Math\n\nThe energy-mass equivalence is $E = mc^2$.\n\nYou asked: \"{}\" — this mock always replies with the same rich Markdown fixture.\n{widget_block}",
        last_user_content
    )
}

#[async_trait]
impl LlmProvider for MockStudioProvider {
    fn kind(&self) -> &str {
        KIND_MOCK_STUDIO
    }

    async fn validate_and_list_models(&self) -> Result<Vec<DiscoveredModel>, ProviderError> {
        Ok(mock_models())
    }

    async fn stream_chat(
        &self,
        req: UnifiedChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        let conv_id = String::new();
        let msg_id = String::new();

        let last_user = req
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .map(|m| m.content.as_str())
            .unwrap_or("");
        let lower = last_user.to_lowercase();
        let needs_tool = lower.contains("search") || lower.contains("research") || lower.contains("sleep") || needs_widget(&lower);

        // Short thinking block.
        for chunk in ["Thinking about ", "your request", "…"] {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let _ = tx
                .send(StreamEvent::ThinkingDelta {
                    conversation_id: conv_id.clone(),
                    message_id: msg_id.clone(),
                    delta: chunk.to_string(),
                })
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }

        // Simulated tool call step.
        if needs_tool {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let _ = tx
                .send(StreamEvent::ToolCallStart {
                    conversation_id: conv_id.clone(),
                    message_id: msg_id.clone(),
                    tool_call_id: "mock_tool_1".to_string(),
                    name: "web_search".to_string(),
                    args_json: format!("{{\"query\":{:?}}}", last_user),
                })
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let _ = tx
                .send(StreamEvent::ToolCallEnd {
                    conversation_id: conv_id.clone(),
                    message_id: msg_id.clone(),
                    tool_call_id: "mock_tool_1".to_string(),
                    result_summary: "Found 3 mock results".to_string(),
                })
                .await;
        }

        // Stream the Markdown fixture in word-sized chunks.
        let full = mock_response_text(last_user);
        for word in full.split_inclusive(' ') {
            if cancel.is_cancelled() {
                return Err(ProviderError::Cancelled);
            }
            let _ = tx
                .send(StreamEvent::TextDelta {
                    conversation_id: conv_id.clone(),
                    message_id: msg_id.clone(),
                    delta: word.to_string(),
                })
                .await;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::mock_response_text;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use crate::providers::{LlmProvider, StreamEvent, UnifiedChatRequest, UnifiedMessage};

    #[tokio::test]
    async fn emits_thinking_tool_and_text_events() {
        let provider = super::MockStudioProvider::new();
        let req = UnifiedChatRequest {
            messages: vec![UnifiedMessage::text("user", "please search for sleep facts")],
            model_id: "mock/kotoba-studio-pro".to_string(),
            effort: None,
            system_prompt: None,
            session_id: None,
            tools: Vec::new(),
        };
        let (tx, mut rx) = mpsc::channel::<StreamEvent>(1024);
        provider
            .stream_chat(req, tx, CancellationToken::new())
            .await
            .expect("mock stream should succeed");
        let mut saw_thinking = false;
        let mut saw_tool_start = false;
        let mut saw_tool_end = false;
        let mut text = String::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::ThinkingDelta { .. } => saw_thinking = true,
                StreamEvent::ToolCallStart { .. } => saw_tool_start = true,
                StreamEvent::ToolCallEnd { .. } => saw_tool_end = true,
                StreamEvent::TextDelta { delta, .. } => text.push_str(&delta),
                _ => {}
            }
        }
        assert!(saw_thinking, "expected a thinking delta");
        assert!(saw_tool_start, "expected ToolCallStart for 'search'");
        assert!(saw_tool_end, "expected ToolCallEnd");
        assert!(text.contains("Mock Studio Response"));
        assert!(text.contains("$E = mc^2$"));
        assert!(text.contains("```"));
    }

    #[tokio::test]
    async fn respects_cancellation() {
        let provider = super::MockStudioProvider::new();
        let req = UnifiedChatRequest {
            messages: vec![UnifiedMessage::text("user", "hello")],
            model_id: "mock/kotoba-fast".to_string(),
            effort: None,
            system_prompt: None,
            session_id: None,
            tools: Vec::new(),
        };
        let (tx, _rx) = mpsc::channel::<StreamEvent>(64);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = provider.stream_chat(req, tx, cancel).await;
        assert!(result.is_err());
    }

    #[test]
    fn mock_response_has_markdown_fixture() {
        let text = mock_response_text("hi");
        assert!(text.contains("# Mock Studio Response"));
        assert!(text.contains("- "));
        assert!(text.contains("$E = mc^2$"));
    }

    #[test]
    fn mock_response_has_no_widget_for_plain_prompt() {
        let text = mock_response_text("hello there");
        assert!(!text.contains("kotoba-widget"), "plain prompts must not get a widget block");
    }

    #[test]
    fn mock_response_emits_widget_block_for_mention_keywords() {
        for prompt in ["tell me about sleep", "show a chart", "make a graph", "compare this table", "sleep research"] {
            let text = mock_response_text(prompt);
            assert!(text.contains("```kotoba-widget"), "expected kotoba-widget block for prompt: {prompt}");
            // The fixture keeps the M1 Markdown so existing tests keep passing.
            assert!(text.contains("# Mock Studio Response"));
            assert!(text.contains("```rust"));
            assert!(text.contains("$E = mc^2$"));
        }
    }

    #[test]
    fn widget_block_contains_valid_chart_json() {
        let text = mock_response_text("sleep chart please");
        let start = text.find("```kotoba-widget").expect("widget fence should exist");
        let json_start = text[start..].find('\n').expect("widget fence should end with a newline") + start + 1;
        let json_end = text[json_start..].find("\n```").expect("widget fence should close") + json_start;
        let json: serde_json::Value = serde_json::from_str(&text[json_start..json_end]).expect("widget block must be valid JSON");
        assert_eq!(json["type"], "chart");
        assert_eq!(json["chartType"], "bar");
        assert_eq!(json["title"], "Next-Day Recall by Sleep Duration");
        assert_eq!(json["xKey"], "hours");
        assert_eq!(json["series"][0]["key"], "recall");
        assert_eq!(json["series"][0]["color"], "#E06C4A");
        let data = json["data"].as_array().expect("data should be an array");
        assert_eq!(data.len(), 4);
    }

    #[tokio::test]
    async fn stream_emits_widget_block_for_sleep_prompt() {
        let provider = super::MockStudioProvider::new();
        let req = UnifiedChatRequest {
            messages: vec![UnifiedMessage::text("user", "how does sleep affect recall? show a chart")],
            model_id: "mock/kotoba-studio-pro".to_string(),
            effort: None,
            system_prompt: None,
            session_id: None,
            tools: Vec::new(),
        };
        let (tx, mut rx) = mpsc::channel::<StreamEvent>(1024);
        provider
            .stream_chat(req, tx, CancellationToken::new())
            .await
            .expect("mock stream should succeed");
        let mut text = String::new();
        while let Some(ev) = rx.recv().await {
            if let StreamEvent::TextDelta { delta, .. } = ev {
                text.push_str(&delta);
            }
        }
        assert!(text.contains("kotoba-widget"));
        assert!(text.contains("Next-Day Recall by Sleep Duration"));
    }
}
