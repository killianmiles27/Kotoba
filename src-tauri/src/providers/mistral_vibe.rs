//! Mistral Vibe (Student credit / Pro) native provider support.
//!
//! Implements the exact PKCE S256 browser sign-in flow used by
//! `pi-mistral-vibe`: the desktop app opens the Mistral Console sign-in
//! page in the system browser, polls for completion, exchanges the
//! resulting token + PKCE verifier for an API key, stores the key in
//! the keyring/secrets store (via the Tauri command, just like
//! `chatgpt_oauth`), and returns a newly created/updated [`Provider`].
//!
//! Flow (mirrors pi-mistral-vibe):
//! 1. Generate PKCE `code_verifier` / S256 `code_challenge`.
//! 2. `POST https://console.mistral.ai/api/vibe/sign-in` with
//!    `{code_challenge, code_challenge_method: 'S256'}` and
//!    `User-Agent: 'Apsis-Mistral-Vibe/1.0'`.
//! 3. Validate `sign_in_url` & `poll_url` origin is
//!    `https://console.mistral.ai`, then open `sign_in_url` in the
//!    system browser.
//! 4. Poll `poll_url` every 2s until `status === 'completed'`.
//! 5. Exchange `exchange_token` + `code_verifier` at
//!    `POST https://console.mistral.ai/api/vibe/sign-in/{process_id}/exchange`
//!    to obtain `api_key`.

use std::time::Duration;

use serde_json::Value;

use super::{chatgpt_oauth, ProviderError};

/// User-Agent advertised so the Mistral Console recognizes Apsis as a
/// first-party Vibe client (mirrors pi-mistral-vibe).
pub const MISTRAL_VIBE_USER_AGENT: &str = "Apsis-Mistral-Vibe/1.0";

/// Base URL for the Vibe sign-in API.
pub const MISTRAL_VIBE_SIGN_IN_URL: &str = "https://console.mistral.ai/api/vibe/sign-in";

/// Allowed origin for `sign_in_url` / `poll_url`.
pub const MISTRAL_VIBE_ALLOWED_ORIGIN: &str = "https://console.mistral.ai";

/// Poll interval for `poll_url`.
pub const MISTRAL_VIBE_POLL_INTERVAL_SECS: u64 = 2;

/// Maximum number of poll attempts (2s spacing => ~5 minutes).
const MAX_POLLS: usize = 150;

/// Validate that `url_str` parses and its origin is exactly
/// `https://console.mistral.ai`.
pub fn validate_mistral_console_url(url_str: &str) -> Result<(), ProviderError> {
    let parsed =
        url::Url::parse(url_str).map_err(|e| ProviderError::Protocol(format!("invalid url: {e}")))?;
    let origin = parsed.origin().ascii_serialization();
    if origin != MISTRAL_VIBE_ALLOWED_ORIGIN {
        return Err(ProviderError::Protocol(format!(
            "mistral vibe url origin '{origin}' is not '{MISTRAL_VIBE_ALLOWED_ORIGIN}'"
        )));
    }
    if parsed.scheme() != "https" || parsed.host_str() != Some("console.mistral.ai") {
        return Err(ProviderError::Protocol(
            "mistral vibe url must be https://console.mistral.ai".to_string(),
        ));
    }
    Ok(())
}

/// Is `url_str` on the allowed Mistral Console origin?
pub fn is_allowed_mistral_console_url(url_str: &str) -> bool {
    validate_mistral_console_url(url_str).is_ok()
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

fn extract_str(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = value.get(*key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Run the Mistral Vibe PKCE S256 browser sign-in flow and return the
/// resulting `api_key`.
///
/// The caller (Tauri command `start_mistral_vibe_login`) is responsible
/// for storing `api_key` in the keyring/secrets store (key
/// `provider:{id}`, just like `chatgpt_oauth`) and creating/updating
/// the [`crate::storage::Provider`] row of kind `mistral_vibe`.
pub async fn run_mistral_vibe_sign_in() -> Result<String, ProviderError> {
    // 1. PKCE S256: code_verifier + code_challenge.
    let code_verifier = chatgpt_oauth::pkce_code_verifier();
    let code_challenge = chatgpt_oauth::pkce_code_challenge(&code_verifier);

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| ProviderError::Network(e.to_string()))?;

    // 2. POST https://console.mistral.ai/api/vibe/sign-in
    //    with {code_challenge, code_challenge_method: 'S256'}.
    let sign_in_resp = client
        .post(MISTRAL_VIBE_SIGN_IN_URL)
        .header(reqwest::header::USER_AGENT, MISTRAL_VIBE_USER_AGENT)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&serde_json::json!({
            "code_challenge": code_challenge,
            "code_challenge_method": "S256",
        }))
        .send()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?;

    let status = sign_in_resp.status();
    if !status.is_success() {
        let body = sign_in_resp.text().await.unwrap_or_default();
        return Err(ProviderError::Message(format!(
            "mistral vibe sign-in failed (HTTP {}): {}",
            status.as_u16(),
            body.chars().take(500).collect::<String>()
        )));
    }
    let sign_in_json: Value = sign_in_resp
        .json()
        .await
        .map_err(|e| ProviderError::Protocol(e.to_string()))?;

    let process_id = extract_str(&sign_in_json, &["process_id", "processId", "id"]).ok_or_else(|| {
        ProviderError::Protocol("mistral vibe sign-in missing process_id".to_string())
    })?;
    let sign_in_url = extract_str(&sign_in_json, &["sign_in_url", "signInUrl", "url", "sign_in"]).ok_or_else(|| {
        ProviderError::Protocol("mistral vibe sign-in missing sign_in_url".to_string())
    })?;
    let poll_url = extract_str(&sign_in_json, &["poll_url", "pollUrl", "poll"]).ok_or_else(|| {
        ProviderError::Protocol("mistral vibe sign-in missing poll_url".to_string())
    })?;
    // An exchange_token may already be present on the initial response
    // (some flows issue it up front); otherwise it arrives on the poll.
    let mut exchange_token =
        extract_str(&sign_in_json, &["exchange_token", "exchangeToken", "token"]);

    // 3. Validate sign_in_url & poll_url origin === 'https://console.mistral.ai'.
    validate_mistral_console_url(&sign_in_url)?;
    validate_mistral_console_url(&poll_url)?;

    // Open sign_in_url in the system browser.
    open_system_browser(&sign_in_url);

    // 4. Poll poll_url every 2s until status === 'completed'.
    let mut completed = false;
    let mut last_status = String::new();
    for _ in 0..MAX_POLLS {
        tokio::time::sleep(Duration::from_secs(MISTRAL_VIBE_POLL_INTERVAL_SECS)).await;
        let poll_resp = client
            .get(&poll_url)
            .header(reqwest::header::USER_AGENT, MISTRAL_VIBE_USER_AGENT)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await;
        let poll_resp = match poll_resp {
            Ok(r) => r,
            Err(_) => continue,
        };
        if !poll_resp.status().is_success() {
            continue;
        }
        let poll_json: Value = match poll_resp.json().await {
            Ok(v) => v,
            Err(_) => continue,
        };
        let poll_status = extract_str(&poll_json, &["status", "state"]).unwrap_or_default();
        last_status = poll_status.clone();
        if exchange_token.is_none() {
            exchange_token = extract_str(
                &poll_json,
                &["exchange_token", "exchangeToken", "token"],
            );
        }
        match poll_status.as_str() {
            "completed" => {
                completed = true;
                break;
            }
            "failed" | "expired" | "cancelled" | "canceled" | "error" => {
                return Err(ProviderError::Protocol(format!(
                    "mistral vibe sign-in {poll_status}"
                )));
            }
            _ => continue,
        }
    }
    if !completed {
        return Err(ProviderError::Protocol(format!(
            "mistral vibe sign-in timed out waiting for browser completion (last status: '{last_status}')"
        )));
    }

    let exchange_token = exchange_token.ok_or_else(|| {
        ProviderError::Protocol("mistral vibe sign-in missing exchange_token".to_string())
    })?;

    // 5. Exchange exchange_token + code_verifier at
    //    POST https://console.mistral.ai/api/vibe/sign-in/{process_id}/exchange
    //    to obtain api_key.
    let exchange_url = format!(
        "https://console.mistral.ai/api/vibe/sign-in/{process_id}/exchange"
    );
    validate_mistral_console_url(&exchange_url)?;
    let exchange_resp = client
        .post(&exchange_url)
        .header(reqwest::header::USER_AGENT, MISTRAL_VIBE_USER_AGENT)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .json(&serde_json::json!({
            "exchange_token": exchange_token,
            "code_verifier": code_verifier,
        }))
        .send()
        .await
        .map_err(|e| ProviderError::Network(e.to_string()))?;

    let status = exchange_resp.status();
    if !status.is_success() {
        let body = exchange_resp.text().await.unwrap_or_default();
        return Err(ProviderError::Message(format!(
            "mistral vibe exchange failed (HTTP {}): {}",
            status.as_u16(),
            body.chars().take(500).collect::<String>()
        )));
    }
    let exchange_json: Value = exchange_resp
        .json()
        .await
        .map_err(|e| ProviderError::Protocol(e.to_string()))?;
    let api_key = extract_str(
        &exchange_json,
        &["api_key", "apiKey", "key", "access_token", "token"],
    )
    .ok_or_else(|| ProviderError::Protocol("mistral vibe exchange missing api_key".to_string()))?;
    Ok(api_key)
}

/// Alias used by the Tauri command layer (reads like `run_pkce_loopback`).
pub async fn run_mistral_vibe_login() -> Result<String, ProviderError> {
    run_mistral_vibe_sign_in().await
}

#[cfg(test)]
mod tests {
    use super::{
        is_allowed_mistral_console_url, validate_mistral_console_url,
        MISTRAL_VIBE_USER_AGENT, MISTRAL_VIBE_POLL_INTERVAL_SECS, MISTRAL_VIBE_ALLOWED_ORIGIN,
    };

    #[test]
    fn validates_console_origin() {
        assert!(is_allowed_mistral_console_url(
            "https://console.mistral.ai/sign-in/abc?x=1"
        ));
        assert!(!is_allowed_mistral_console_url("https://evil.test/sign-in"));
        assert!(!is_allowed_mistral_console_url(
            "http://console.mistral.ai/sign-in"
        ));
        assert!(validate_mistral_console_url("https://console.mistral.ai/poll/1").is_ok());
        assert!(validate_mistral_console_url("https://example.com/poll").is_err());
    }

    #[test]
    fn constants_match_pi_mistral_vibe() {
        assert_eq!(MISTRAL_VIBE_USER_AGENT, "Apsis-Mistral-Vibe/1.0");
        assert_eq!(MISTRAL_VIBE_POLL_INTERVAL_SECS, 2);
        assert_eq!(MISTRAL_VIBE_ALLOWED_ORIGIN, "https://console.mistral.ai");
    }
}
