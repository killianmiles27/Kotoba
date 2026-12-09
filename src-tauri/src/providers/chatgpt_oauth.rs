//! ChatGPT OAuth (Codex) provider: PKCE helpers + Responses SSE streaming.
//!
//! The loopback callback server and token exchange are implemented here.
//! Opening the system browser is handled by the caller layer (the Tauri
//! command returns the auth URL); see `build_auth_url`.

use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use futures_util::StreamExt;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{
    DiscoveredModel, LlmProvider, ProviderError, StreamEvent, UnifiedChatRequest,
    KIND_CHATGPT_OAUTH,
};
use crate::storage::Provider;

pub struct ChatGptOAuthProvider {
    access_token: Option<String>,
    client: reqwest::Client,
}

impl ChatGptOAuthProvider {
    pub fn new(_provider: &Provider, secret: Option<String>) -> Self {
        // Accept both a JSON token bundle (`encode_token_secret`) and a
        // legacy raw access-token secret: decode to the bare access token.
        let access_token = secret
            .map(|s| OAuthTokenBundle::decode_token_secret(&s).access_token)
            .filter(|t| !t.trim().is_empty());
        Self {
            access_token,
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }
}

// ---------------------------------------------------------------------------
// PKCE helpers
// ---------------------------------------------------------------------------

pub fn pkce_code_verifier() -> String {
    let mut buf = vec![0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    base64_url_encode(&buf)
}

pub fn pkce_code_challenge(verifier: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    base64_url_encode(&hasher.finalize())
}

fn base64_url_encode(bytes: &[u8]) -> String {
    B64.encode(bytes)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

/// Value advertised as the `originator` so the ChatGPT backend treats this
/// client like the official Codex CLI.
const ORIGINATOR: &str = "codex_cli_rs";

/// Human-readable message shown in the chat UI when authentication fails.
const AUTH_FAILED_MSG: &str =
    "Authentication failed — check your API key or sign in again in Settings";
/// Human-readable message shown in the chat UI when the provider rate-limits us.
const RATE_LIMIT_MSG: &str = "Rate limit reached — wait a moment or switch models";

/// Longest idle wait for the first streamed chunk before the provider is
/// treated as stalled (mirrors `openai_compat.rs`).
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
        _ => ProviderError::Message(format!("Request failed ({status})")),
    }
}

pub fn build_auth_url(
    client_id: &str,
    redirect_uri: &str,
    code_challenge: &str,
    state: &str,
) -> String {
    let mut url = url::Url::parse("https://auth.openai.com/oauth/authorize").expect("static url");
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", "openid profile email offline_access")
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("id_token_add_organizations", "true")
        .append_pair("codex_cli_simplified_flow", "true")
        .append_pair("originator", ORIGINATOR)
        .append_pair("state", state);
    url.to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
}

/// JSON-serializable token bundle stored as the provider secret.
///
/// `encode_token_secret` produces the stored JSON string; existing
/// deployments may still hold a legacy raw access token, which
/// `decode_token_secret` handles transparently.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OAuthTokenBundle {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<i64>,
}

impl OAuthTokenBundle {
    /// Serialize this bundle as the JSON string stored as the secret.
    pub fn encode_token_secret(&self) -> String {
        serde_json::to_string(self)
            .unwrap_or_else(|_| json!({"access_token": self.access_token}).to_string())
    }

    /// Decode a stored secret into a bundle.
    ///
    /// Backward-compatible: if `raw` is not JSON, or is JSON without a
    /// (non-empty string) `access_token`, the trimmed `raw` string is
    /// treated as a legacy bare access token with no refresh token and
    /// no expiry.
    pub fn decode_token_secret(raw: &str) -> OAuthTokenBundle {
        let trimmed = raw.trim();
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            if let Some(access_token) = value
                .get("access_token")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
            {
                // Prefer strict deserialization, but tolerate non-string /
                // missing optional fields by extracting them individually.
                if let Ok(bundle) = serde_json::from_value::<OAuthTokenBundle>(value.clone()) {
                    if !bundle.access_token.trim().is_empty() {
                        return bundle;
                    }
                }
                let refresh_token = value
                    .get("refresh_token")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let expires_at = value
                    .get("expires_at")
                    .and_then(|v| v.as_i64())
                    .or_else(|| {
                        value
                            .get("expires_at")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as i64)
                    });
                return OAuthTokenBundle {
                    access_token: access_token.to_string(),
                    refresh_token,
                    expires_at,
                };
            }
        }
        OAuthTokenBundle {
            access_token: trimmed.to_string(),
            refresh_token: None,
            expires_at: None,
        }
    }

    /// Whether the access token is expired at `now_unix`, allowing a
    /// `leeway_secs` early-expiry buffer. Tokens without a known expiry
    /// (`expires_at == None`) are treated as not expired.
    pub fn is_expired(&self, now_unix: i64, leeway_secs: i64) -> bool {
        match self.expires_at {
            Some(expires_at) => now_unix.saturating_add(leeway_secs) >= expires_at,
            None => false,
        }
    }
}

/// Free-function wrapper around [`OAuthTokenBundle::decode_token_secret`]
/// for callers that prefer a plain function.
pub fn decode_token_secret(raw: &str) -> OAuthTokenBundle {
    OAuthTokenBundle::decode_token_secret(raw)
}

/// Free-function wrapper around [`OAuthTokenBundle::encode_token_secret`].
pub fn encode_token_secret(bundle: &OAuthTokenBundle) -> String {
    bundle.encode_token_secret()
}

/// Parsed query parameters from the OAuth loopback callback.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OAuthCallbackParams {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// Parse the query string (or full request target such as
/// `/auth/callback?code=...&state=...`) from the loopback callback.
/// Values are percent-decoded (`+` decodes to a space).
pub fn parse_oauth_callback_query(target: &str) -> OAuthCallbackParams {
    let query = match target.find('?') {
        Some(pos) => &target[pos + 1..],
        None => target,
    };
    let query = query.split('#').next().unwrap_or("");
    let mut params = OAuthCallbackParams::default();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        let key = urlencoding_decode(raw_key);
        let value = urlencoding_decode(raw_value);
        match key.as_str() {
            "code" => params.code = Some(value),
            "state" => params.state = Some(value),
            "error" => params.error = Some(value),
            "error_description" => params.error_description = Some(value),
            _ => {}
        }
    }
    params
}

/// Alias for [`parse_oauth_callback_query`].
pub fn parse_callback_query(target: &str) -> OAuthCallbackParams {
    parse_oauth_callback_query(target)
}

/// OpenAI's OAuth token endpoint (the only egress of the PKCE flow).
const OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";

/// Gate the OAuth token endpoint through the deployment egress guard.
///
/// The token exchange/refresh happens outside `build_provider`, so without this
/// a `defense_airgap` (or allowlisted `enterprise`) install would still post
/// the authorization code / refresh token to a remote endpoint.
fn guard_token_endpoint() -> Result<(), crate::providers::airgap::AirGapError> {
    crate::providers::airgap::check_egress_allowed(OAUTH_TOKEN_URL)
}

/// Exchange an authorization code for tokens (PKCE verification).
pub async fn exchange_code(
    client_id: &str,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
) -> Result<TokenResponse, ProviderError> {
    guard_token_endpoint().map_err(|error| {
        ProviderError::Config(format!(
            "ChatGPT sign-in blocked by deployment egress policy: {error}. No token request was sent (fail-closed)."
        ))
    })?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| ProviderError::Network(e.to_string()))?;
    let resp = client
        .post(OAUTH_TOKEN_URL)
        .timeout(Duration::from_secs(30))
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", client_id),
            ("code", code),
            ("code_verifier", code_verifier),
            ("redirect_uri", redirect_uri),
        ])
        .send()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        return Err(clean_http_error(status, &body));
    }
    resp.json::<TokenResponse>()
        .await
        .map_err(|e| ProviderError::Protocol(e.to_string()))
}

/// Refresh an access token using a stored refresh token.
///
/// POSTs `grant_type=refresh_token` to `https://auth.openai.com/oauth/token`.
/// On failure returns a human-readable error string (status + server
/// message when available, never a raw JSON dump alone).
pub async fn refresh_access_token(
    refresh_token: &str,
    client_id: &str,
) -> Result<TokenResponse, String> {
    guard_token_endpoint().map_err(|error| {
        format!(
            "Token refresh blocked by deployment egress policy: {error}. No request was sent (fail-closed)."
        )
    })?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post(OAUTH_TOKEN_URL)
        .timeout(Duration::from_secs(30))
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", refresh_token),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let body = resp.text().await.unwrap_or_default();
        if let Some(msg) = parse_error_body(&body) {
            return Err(format!("token refresh failed ({status}): {msg}"));
        }
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            let snippet: String = trimmed.chars().take(300).collect();
            return Err(format!("token refresh failed ({status}): {snippet}"));
        }
        return Err(format!("token refresh failed ({status})"));
    }
    resp.json::<TokenResponse>()
        .await
        .map_err(|e| e.to_string())
}

/// Run the PKCE loopback flow: binds an ephemeral loopback listener and
/// waits for the browser callback, then exchanges the code for tokens.
/// The caller must open `auth_url` in the system browser.
pub async fn run_pkce_loopback(
    client_id: &str,
) -> Result<(String, Option<String>, String), ProviderError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", 1455)).await {
        Ok(l) => l,
        Err(_) => tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| ProviderError::Config(format!("bind loopback: {e}")))?,
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(1455);
    let redirect_uri = format!("http://localhost:{port}/auth/callback");

    let verifier = pkce_code_verifier();
    let challenge = pkce_code_challenge(&verifier);
    let mut state_bytes = vec![0u8; 16];
    rand::thread_rng().fill_bytes(&mut state_bytes);
    let state = base64_url_encode(&state_bytes);
    let auth_url = build_auth_url(client_id, &redirect_uri, &challenge, &state);
    open_system_browser(&auth_url);

    let token_result = tokio::time::timeout(std::time::Duration::from_secs(120), async {
        let (mut socket, _) = listener.accept().await.ok()?;
        let mut buf = vec![0u8; 8192];
        let n = socket.read(&mut buf).await.ok()?;
        let request = String::from_utf8_lossy(&buf[..n]).to_string();
        let first_line = request.lines().next().unwrap_or("").to_string();
        let target = first_line.split_whitespace().nth(1).unwrap_or("").to_string();
        let params = parse_oauth_callback_query(&target);
        let body = "<html><body><h2>Signed in! You can close this tab and return to Kotoba.</h2></body></html>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = socket.write_all(response.as_bytes()).await;
        Some(params)
    })
    .await
    .map_err(|_| ProviderError::Protocol("oauth timed out waiting for browser callback".to_string()))?
    .ok_or_else(|| ProviderError::Protocol("oauth callback connection failed".to_string()))?;

    let params: OAuthCallbackParams = token_result;
    // Surface OAuth `error=` / `error_description=` clearly (e.g. the user
    // denied consent) instead of falling through to a generic missing-code
    // error. This takes precedence so an error callback that omits `state`
    // still reports the real reason.
    if let Some(error) = params.error.clone().filter(|e| !e.trim().is_empty()) {
        let message = match params
            .error_description
            .clone()
            .filter(|d| !d.trim().is_empty())
        {
            Some(description) => format!("oauth error: {error}: {description}"),
            None => format!("oauth error: {error}"),
        };
        return Err(ProviderError::Protocol(message));
    }
    // Require `state` to be present and to match the value we sent.
    match &params.state {
        Some(actual) if actual == &state => {}
        Some(actual) => {
            return Err(ProviderError::Protocol(format!(
                "oauth state mismatch: expected {state}, got {actual}"
            )));
        }
        None => {
            return Err(ProviderError::Protocol(
                "oauth state mismatch: missing state parameter in callback".to_string(),
            ));
        }
    }
    let code = params
        .code
        .clone()
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| ProviderError::Protocol("oauth callback missing code".to_string()))?;
    let tokens = exchange_code(client_id, &code, &verifier, &redirect_uri).await?;
    Ok((tokens.access_token, tokens.refresh_token, auth_url))
}

fn open_system_browser(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

fn urlencoding_decode(s: &str) -> String {
    let mut bytes: Vec<u8> = Vec::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '+' {
            bytes.push(b' ');
        } else if c == '%' {
            let h1 = chars.next().unwrap_or('0');
            let h2 = chars.next().unwrap_or('0');
            match u8::from_str_radix(&format!("{h1}{h2}"), 16) {
                Ok(byte) => bytes.push(byte),
                Err(_) => {
                    bytes.push(b'%');
                    let mut buf = [0u8; 4];
                    bytes.extend_from_slice(h1.encode_utf8(&mut buf).as_bytes());
                    bytes.extend_from_slice(h2.encode_utf8(&mut buf).as_bytes());
                }
            }
        } else {
            let mut buf = [0u8; 4];
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

// ---------------------------------------------------------------------------
// Responses SSE
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct ResponsesBody {
    model: String,
    instructions: String,
    input: Vec<Value>,
    stream: bool,
    store: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    include: Vec<&'static str>,
}

#[derive(Debug, Deserialize)]
struct ResponsesEvent {
    #[serde(rename = "type")]
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    delta: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    item: Option<Value>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    response: Option<Value>,
    #[serde(default)]
    usage: Option<Value>,
}

/// Extract `(tokens_in, tokens_out)` from an OpenAI/Anthropic-style usage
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

fn curated_gpt_catalog() -> Vec<DiscoveredModel> {
    let models = [
        ("gpt-6.2-sol", "GPT-6.2 Sol", 500_000, true),
        ("gpt-6.2-astra", "GPT-6.2 Astra", 272_000, true),
        ("gpt-6.1-terra", "GPT-6.1 Terra", 500_000, true),
        ("gpt-6.1-sol", "GPT-6.1 Sol", 500_000, true),
        ("gpt-6-astra", "GPT-6 Astra", 272_000, false),
        ("gpt-6-sol", "GPT-6 Sol", 272_000, false),
        ("gpt-6-luna", "GPT-6 Luna", 272_000, true),
        ("gpt-5.6-sol", "GPT-5.6 Sol", 272_000, false),
        ("gpt-5.6-terra", "GPT-5.6 Terra", 272_000, false),
        ("gpt-5.6-luna", "GPT-5.6 Luna", 272_000, false),
    ];
    models
        .into_iter()
        .map(|(id, name, ctx, rec)| DiscoveredModel {
            model_id: id.to_string(),
            display_name: name.to_string(),
            context_window: Some(ctx),
            capabilities: vec!["tools".to_string(), "reasoning".to_string()],
            is_recommended: rec,
        })
        .collect()
}

fn read_local_codex_models_cache() -> Vec<DiscoveredModel> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    let Some(home_dir) = home else {
        return Vec::new();
    };
    let cache_path = std::path::PathBuf::from(home_dir)
        .join(".codex")
        .join("models_cache.json");
    let Ok(raw) = std::fs::read_to_string(cache_path) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    parse_live_codex_models(&json)
}

fn parse_live_codex_models(payload: &Value) -> Vec<DiscoveredModel> {
    let arr = payload
        .get("models")
        .and_then(|v| v.as_array())
        .or_else(|| payload.get("data").and_then(|v| v.as_array()));
    let Some(items) = arr else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in items {
        let visibility = item
            .get("visibility")
            .and_then(|v| v.as_str())
            .unwrap_or("list");
        if visibility == "hide" || visibility == "none" {
            continue;
        }
        let id = item
            .get("slug")
            .or_else(|| item.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(model_id) = id else { continue };

        let display_name = item
            .get("display_name")
            .or_else(|| item.get("title"))
            .or_else(|| item.get("name"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(model_id)
            .to_string();

        let context_window = item
            .get("context_window")
            .or_else(|| item.get("max_context_length"))
            .and_then(|v| v.as_i64());

        let is_rec = model_id.contains("6.2")
            || model_id.contains("6.1")
            || model_id.contains("6.0")
            || model_id.contains("sol")
            || model_id.contains("terra")
            || model_id.contains("luna")
            || item
                .get("default")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

        out.push(DiscoveredModel {
            model_id: model_id.to_string(),
            display_name,
            context_window: context_window.or(Some(400_000)),
            capabilities: vec!["tools".to_string(), "reasoning".to_string()],
            is_recommended: is_rec,
        });
    }
    out
}

#[async_trait]
impl LlmProvider for ChatGptOAuthProvider {
    fn kind(&self) -> &str {
        KIND_CHATGPT_OAUTH
    }

    async fn validate_and_list_models(&self) -> Result<Vec<DiscoveredModel>, ProviderError> {
        let token = self
            .access_token
            .clone()
            .map(|s| OAuthTokenBundle::decode_token_secret(&s).access_token)
            .filter(|t| !t.trim().is_empty())
            .ok_or(ProviderError::Auth)?;

        // Try live Codex models discovery first so newly released models (Sol 6.2, Luna 6.0, etc.) appear automatically.
        let live_resp = self
            .client
            .get("https://chatgpt.com/backend-api/codex/models?client_version=0.101.0")
            .header("Authorization", format!("Bearer {token}"))
            .header("Accept", "application/json")
            .header("originator", ORIGINATOR)
            .timeout(Duration::from_secs(12))
            .send()
            .await;

        if let Ok(resp) = live_resp {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    let live_models = parse_live_codex_models(&json);
                    if !live_models.is_empty() {
                        return Ok(live_models);
                    }
                }
            }
        }

        let local_cached = read_local_codex_models_cache();
        if !local_cached.is_empty() {
            return Ok(local_cached);
        }

        Ok(curated_gpt_catalog())
    }

    async fn stream_chat(
        &self,
        req: UnifiedChatRequest,
        tx: mpsc::Sender<StreamEvent>,
        cancel: CancellationToken,
    ) -> Result<(), ProviderError> {
        // `decode_token_secret` is idempotent for a bare token and unwraps
        // a JSON bundle, so both stored secret formats work here.
        let token = self
            .access_token
            .clone()
            .map(|s| OAuthTokenBundle::decode_token_secret(&s).access_token)
            .filter(|t| !t.trim().is_empty())
            .ok_or(ProviderError::Auth)?;
        let conv_id = String::new();
        let msg_id = String::new();

        let mut input = Vec::new();
        for message in req.messages {
            if let Some(call_id) = message.tool_call_id {
                input.push(json!({"type": "function_call_output", "call_id": call_id, "output": message.content}));
                continue;
            }
            input.extend(message.response_items);
            if !message.content.is_empty() || !message.images.is_empty() {
                if message.images.is_empty() {
                    input.push(json!({"role": message.role, "content": message.content}));
                } else {
                    let mut content_parts = Vec::new();
                    if !message.content.is_empty() {
                        content_parts.push(json!({"type": "input_text", "text": message.content}));
                    }
                    for image in &message.images {
                        content_parts.push(json!({"type": "input_image", "image_url": format!("data:{};base64,{}", image.mime_type, image.data_base64)}));
                    }
                    input.push(json!({"role": message.role, "content": content_parts}));
                }
            }
            input.extend(message.tool_calls.into_iter().map(|call| json!({
                "type": "function_call", "call_id": call.id, "name": call.name, "arguments": call.arguments,
            })));
        }
        let include = if req.tools.is_empty() {
            Vec::new()
        } else {
            vec!["reasoning.encrypted_content"]
        };
        let normalized_model = match req.model_id.as_str() {
            "gpt-6.0-luna" => "gpt-6-luna".to_string(),
            "gpt-6.0-sol" => "gpt-6-sol".to_string(),
            "gpt-6.0-astra" => "gpt-6-astra".to_string(),
            _ => req.model_id.clone(),
        };
        let body = ResponsesBody {
            model: normalized_model,
            instructions: req.system_prompt.unwrap_or_default(),
            input,
            stream: true,
            store: false,
            include,
            tools: req
                .tools
                .into_iter()
                .map(|tool| {
                    json!({
                        "type": "function", "name": tool.name, "description": tool.description,
                        "parameters": tool.parameters, "strict": false,
                    })
                })
                .collect(),
        };

        let resp = self
            .client
            .post("https://chatgpt.com/backend-api/codex/responses")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .header("Accept", "text/event-stream")
            .header("originator", ORIGINATOR)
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
        let mut buffer = Vec::new();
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
            buffer.extend_from_slice(&bytes);
            let Some(last_newline) = buffer.iter().rposition(|&byte| byte == b'\n') else {
                continue;
            };
            let consumed = last_newline + 1;
            for line in String::from_utf8_lossy(&buffer[..consumed]).lines() {
                let trimmed = line.trim();
                if let Some(payload) = trimmed.strip_prefix("data:").map(|s| s.trim()) {
                    if payload == "[DONE]" {
                        return Ok(());
                    }
                    if let Ok(event) = serde_json::from_str::<ResponsesEvent>(payload) {
                        let usage_tokens = event
                            .usage
                            .as_ref()
                            .and_then(extract_usage_tokens)
                            .or_else(|| {
                                event
                                    .response
                                    .as_ref()
                                    .and_then(|response| response.get("usage"))
                                    .and_then(extract_usage_tokens)
                            });
                        if let Some((tokens_in, tokens_out)) = usage_tokens {
                            let _ = tx
                                .send(StreamEvent::Usage {
                                    conversation_id: conv_id.clone(),
                                    message_id: msg_id.clone(),
                                    tokens_in,
                                    tokens_out,
                                })
                                .await;
                        }
                        match event.kind.as_deref() {
                            Some("response.output_text.delta") | None => {
                                if let Some(delta) =
                                    event.delta.or(event.text).filter(|delta| !delta.is_empty())
                                {
                                    let _ = tx
                                        .send(StreamEvent::TextDelta {
                                            conversation_id: conv_id.clone(),
                                            message_id: msg_id.clone(),
                                            delta,
                                        })
                                        .await;
                                }
                            }
                            Some("response.output_item.done") => {
                                if let Some(item) = event.item {
                                    if item["type"] == "reasoning"
                                        && item["encrypted_content"].is_string()
                                    {
                                        let _ = tx.send(StreamEvent::ResponseItem { item }).await;
                                    } else if item["type"] == "function_call"
                                        && item["status"] != "incomplete"
                                    {
                                        if let (Some(id), Some(name), Some(arguments)) = (
                                            item["call_id"].as_str(),
                                            item["name"].as_str(),
                                            item["arguments"].as_str(),
                                        ) {
                                            let _ = tx
                                                .send(StreamEvent::ToolCallStart {
                                                    conversation_id: conv_id.clone(),
                                                    message_id: msg_id.clone(),
                                                    tool_call_id: id.into(),
                                                    name: name.into(),
                                                    args_json: arguments.into(),
                                                })
                                                .await;
                                        }
                                    }
                                }
                            }
                            Some("error" | "response.failed" | "response.incomplete") => {
                                let error = event.error.or_else(|| {
                                    event
                                        .response
                                        .and_then(|response| response.get("error").cloned())
                                });
                                let message = error
                                    .as_ref()
                                    .and_then(|error| {
                                        parse_error_body(&json!({"error": error}).to_string())
                                    })
                                    .unwrap_or_else(|| {
                                        "Responses stream failed or ended early".to_string()
                                    });
                                return Err(ProviderError::Protocol(message.into()));
                            }
                            _ => {}
                        }
                    }
                }
            }
            buffer.drain(..consumed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_auth_url, clean_http_error, parse_callback_query, parse_error_body,
        parse_oauth_callback_query, pkce_code_challenge, pkce_code_verifier, OAuthTokenBundle,
        ProviderError, STREAM_FIRST_TOKEN_TIMEOUT, STREAM_IDLE_TIMEOUT, STREAM_TIMEOUT_MSG,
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
    fn auth_url_contains_all_oauth_parameters() {
        let redirect_uri = "http://localhost:1455/auth/callback";
        let auth_url = build_auth_url("test-client", redirect_uri, "test-challenge", "state&value");
        let url = url::Url::parse(&auth_url).unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        for (key, expected) in [
            ("response_type", "code"),
            ("client_id", "test-client"),
            ("redirect_uri", redirect_uri),
            ("code_challenge", "test-challenge"),
            ("code_challenge_method", "S256"),
            ("id_token_add_organizations", "true"),
            ("codex_cli_simplified_flow", "true"),
            ("originator", "codex_cli_rs"),
            ("state", "state&value"),
        ] {
            assert_eq!(
                params.get(key).map(|value| value.as_ref()),
                Some(expected),
                "{key}"
            );
        }
    }

    #[test]
    fn parse_error_body_extracts_common_shapes() {
        assert_eq!(
            parse_error_body(r#"{"error":{"message":"bad key"}}"#).as_deref(),
            Some("bad key")
        );
        assert_eq!(
            parse_error_body(r#"{"error":"boom"}"#).as_deref(),
            Some("boom")
        );
        assert_eq!(
            parse_error_body(r#"{"detail":"nope"}"#).as_deref(),
            Some("nope")
        );
        assert_eq!(
            parse_error_body(r#"{"detail":[{"msg":"first"},{"msg":"second"}]}"#).as_deref(),
            Some("first; second")
        );
        assert_eq!(
            parse_error_body(r#"{"message":"plain"}"#).as_deref(),
            Some("plain")
        );
        assert_eq!(parse_error_body("").as_deref(), None);
        assert_eq!(parse_error_body(r#"{"unknown":123}"#).as_deref(), None);
    }

    #[test]
    fn clean_http_error_maps_status_codes_without_raw_json() {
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
        let bare404 = msg_of(clean_http_error(404, ""));
        assert!(bare404.contains("Model not found"));
        let bad400 = msg_of(clean_http_error(
            400,
            r#"{"error":{"message":"Invalid model id"}}"#,
        ));
        assert_eq!(bad400, "Invalid model id");
        assert!(!bad400.contains('{'));
    }

    #[test]
    fn pkce_verifier_and_challenge_roundtrip() {
        let v = pkce_code_verifier();
        assert!((43..=128).contains(&v.len()));
        let c = pkce_code_challenge(&v);
        assert!(!c.is_empty());
        assert_ne!(c, v);
    }

    // -- OAuthTokenBundle encode/decode ----------------------------------

    #[test]
    fn bundle_encode_decode_roundtrip() {
        let bundle = OAuthTokenBundle {
            access_token: "access-123".to_string(),
            refresh_token: Some("refresh-456".to_string()),
            expires_at: Some(1_700_000_000),
        };
        let encoded = bundle.encode_token_secret();
        // Encoded form is JSON carrying the access token.
        let parsed: serde_json::Value =
            serde_json::from_str(&encoded).expect("encoded bundle is JSON");
        assert_eq!(parsed["access_token"], "access-123");
        let decoded = OAuthTokenBundle::decode_token_secret(&encoded);
        assert_eq!(decoded, bundle);
    }

    #[test]
    fn bundle_encode_decode_without_optional_fields() {
        let bundle = OAuthTokenBundle {
            access_token: "only-access".to_string(),
            refresh_token: None,
            expires_at: None,
        };
        let decoded = OAuthTokenBundle::decode_token_secret(&bundle.encode_token_secret());
        assert_eq!(decoded, bundle);
    }

    #[test]
    fn decode_bundle_json_with_extra_fields() {
        let raw = r#"{"access_token":"a1","refresh_token":"r1","expires_at":1893456000,"extra":"ignored"}"#;
        let bundle = OAuthTokenBundle::decode_token_secret(raw);
        assert_eq!(bundle.access_token, "a1");
        assert_eq!(bundle.refresh_token.as_deref(), Some("r1"));
        assert_eq!(bundle.expires_at, Some(1_893_456_000));
    }

    #[test]
    fn decode_legacy_raw_token_fallback() {
        // Plain bare token.
        let bundle = OAuthTokenBundle::decode_token_secret("bare-access-token");
        assert_eq!(bundle.access_token, "bare-access-token");
        assert_eq!(bundle.refresh_token, None);
        assert_eq!(bundle.expires_at, None);
        // Surrounding whitespace is trimmed.
        let bundle = OAuthTokenBundle::decode_token_secret("  bare-token  \n");
        assert_eq!(bundle.access_token, "bare-token");
        assert_eq!(bundle.refresh_token, None);
        assert_eq!(bundle.expires_at, None);
    }

    #[test]
    fn decode_json_without_access_token_falls_back_to_legacy() {
        // Valid JSON but no `access_token` -> whole trimmed string is the token.
        let raw = r#"{"refresh_token":"r1"}"#;
        let bundle = OAuthTokenBundle::decode_token_secret(raw);
        assert_eq!(bundle.access_token, raw);
        assert_eq!(bundle.refresh_token, None);
        assert_eq!(bundle.expires_at, None);
        // Non-string access_token also counts as lacking a usable one.
        let raw = r#"{"access_token":123}"#;
        let bundle = OAuthTokenBundle::decode_token_secret(raw);
        assert_eq!(bundle.access_token, raw);
        // Not JSON at all.
        let bundle = OAuthTokenBundle::decode_token_secret("{not-json");
        assert_eq!(bundle.access_token, "{not-json");
        assert_eq!(bundle.refresh_token, None);
    }

    #[test]
    fn bundle_expiry_logic() {
        let now = 1_700_000_000i64;
        // No expiry known -> never expired.
        let no_expiry = OAuthTokenBundle {
            access_token: "a".to_string(),
            refresh_token: None,
            expires_at: None,
        };
        assert!(!no_expiry.is_expired(now, 0));
        assert!(!no_expiry.is_expired(now, 3600));
        // Expires in the future -> not expired without leeway.
        let future = OAuthTokenBundle {
            access_token: "a".to_string(),
            refresh_token: None,
            expires_at: Some(now + 3600),
        };
        assert!(!future.is_expired(now, 0));
        // Already expired.
        let past = OAuthTokenBundle {
            access_token: "a".to_string(),
            refresh_token: None,
            expires_at: Some(now - 1),
        };
        assert!(past.is_expired(now, 0));
        // Expires exactly now -> expired.
        let exact = OAuthTokenBundle {
            access_token: "a".to_string(),
            refresh_token: None,
            expires_at: Some(now),
        };
        assert!(exact.is_expired(now, 0));
        // Leeway pulls the effective expiry earlier.
        let soon = OAuthTokenBundle {
            access_token: "a".to_string(),
            refresh_token: None,
            expires_at: Some(now + 10),
        };
        assert!(!soon.is_expired(now, 0));
        assert!(soon.is_expired(now, 30));
        // Boundary: expires_at == now + leeway -> expired (now+leeway >= exp).
        assert!(soon.is_expired(now, 10));
        assert!(!soon.is_expired(now, 9));
    }

    // -- Callback query parsing ------------------------------------------

    #[test]
    fn callback_query_parsing_code_and_state() {
        let params = parse_oauth_callback_query("/auth/callback?code=abc123&state=xyz");
        assert_eq!(params.code.as_deref(), Some("abc123"));
        assert_eq!(params.state.as_deref(), Some("xyz"));
        assert_eq!(params.error, None);
        assert_eq!(params.error_description, None);
        // Alias gives the same result and a bare query string works too.
        let alias = parse_callback_query("code=abc123&state=xyz");
        assert_eq!(alias, params);
    }

    #[test]
    fn callback_query_parsing_error_and_description() {
        let params = parse_oauth_callback_query(
            "/auth/callback?error=access_denied&error_description=User+denied%20access&state=xyz",
        );
        assert_eq!(params.error.as_deref(), Some("access_denied"));
        assert_eq!(
            params.error_description.as_deref(),
            Some("User denied access")
        );
        assert_eq!(params.state.as_deref(), Some("xyz"));
        assert_eq!(params.code, None);
    }

    #[test]
    fn callback_query_parsing_missing_and_empty_params() {
        let params = parse_oauth_callback_query("/auth/callback");
        assert_eq!(params, Default::default());
        let params = parse_oauth_callback_query("/auth/callback?code=only-code");
        assert_eq!(params.code.as_deref(), Some("only-code"));
        assert_eq!(params.state, None);
        assert_eq!(params.error, None);
        // Percent-decoded values.
        let params = parse_oauth_callback_query("?code=a%2Fb%3Dc&state=s%20t");
        assert_eq!(params.code.as_deref(), Some("a/b=c"));
        assert_eq!(params.state.as_deref(), Some("s t"));
    }
}
