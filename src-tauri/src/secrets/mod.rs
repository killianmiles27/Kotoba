//! OS keyring secrets layer.
//!
//! Normal mode stores secrets in the OS credential manager under the
//! `kotoba-desktop` service (Windows Credential Manager / macOS Keychain /
//! Secret Service) with an in-memory write-through cache. Secrets longer than
//! 900 bytes (e.g., OpenAI OAuth JWTs > 2560 UTF-16 bytes on Windows) are
//! transparently chunked across `<key>#0`, `<key>#1`, ... inside the OS
//! credential manager so they stay 100% OS-encrypted without hitting
//! Windows `CRED_MAX_CREDENTIAL_BLOB_SIZE`.
//!
//! QA mode (`APP_QA_MODE=1`) uses only the in-memory map so QA runs never
//! touch the real credential manager.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const SERVICE: &str = "kotoba-desktop";
const CHUNK_PREFIX: &str = "__kotoba_chunked__:";
const CHUNK_SIZE_CHARS: usize = 900;

#[derive(Clone)]
pub struct SecretStore {
    qa_mode: bool,
    memory: Arc<Mutex<HashMap<String, String>>>,
}

impl SecretStore {
    pub fn new(qa_mode: bool) -> Self {
        Self {
            qa_mode,
            memory: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn is_qa_mode(&self) -> bool {
        self.qa_mode
    }

    fn delete_chunks(key: &str, count: usize) {
        for idx in 0..count {
            if let Ok(entry) = keyring::Entry::new(SERVICE, &format!("{key}#{idx}")) {
                let _ = entry.delete_credential();
            }
        }
    }

    pub fn save_secret(&self, key: &str, value: &str) -> Result<(), String> {
        self.memory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string(), value.to_string());
        if self.qa_mode {
            return Ok(());
        }

        // Clean up any previous chunk manifest before writing.
        if let Ok(existing_entry) = keyring::Entry::new(SERVICE, key) {
            if let Ok(existing) = existing_entry.get_password() {
                if let Some(n_str) = existing.strip_prefix(CHUNK_PREFIX) {
                    if let Ok(n) = n_str.parse::<usize>() {
                        Self::delete_chunks(key, n);
                    }
                }
            }
        }

        let chars: Vec<char> = value.chars().collect();
        if chars.len() <= CHUNK_SIZE_CHARS {
            let entry = keyring::Entry::new(SERVICE, key).map_err(|e| e.to_string())?;
            return entry.set_password(value).map_err(|e| {
                tracing::warn!(key = key, error = %e, "failed to save secret to OS keyring");
                e.to_string()
            });
        }

        let chunks: Vec<String> = chars
            .chunks(CHUNK_SIZE_CHARS)
            .map(|c| c.iter().collect::<String>())
            .collect();
        for (idx, chunk) in chunks.iter().enumerate() {
            let chunk_key = format!("{key}#{idx}");
            let entry = keyring::Entry::new(SERVICE, &chunk_key).map_err(|e| e.to_string())?;
            entry.set_password(chunk).map_err(|e| {
                tracing::warn!(key = %chunk_key, error = %e, "failed to save secret chunk to OS keyring");
                e.to_string()
            })?;
        }

        let manifest = format!("{CHUNK_PREFIX}{}", chunks.len());
        let entry = keyring::Entry::new(SERVICE, key).map_err(|e| e.to_string())?;
        entry.set_password(&manifest).map_err(|e| {
            tracing::warn!(key = key, error = %e, "failed to save chunk manifest to OS keyring");
            e.to_string()
        })
    }

    pub fn has_secret(&self, key: &str) -> Result<bool, String> {
        Ok(self
            .get_secret(key)?
            .map(|v| !v.is_empty())
            .unwrap_or(false))
    }

    /// Read a secret value, or `None` when absent. Used by provider
    /// validation/streaming to recover API keys saved via `save_secret`.
    pub fn get_secret(&self, key: &str) -> Result<Option<String>, String> {
        if let Some(cached) = self
            .memory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
        {
            return Ok(Some(cached));
        }
        if self.qa_mode {
            return Ok(None);
        }
        let entry = keyring::Entry::new(SERVICE, key).map_err(|e| e.to_string())?;
        let raw = match entry.get_password() {
            Ok(v) => v,
            Err(keyring::Error::NoEntry) => return Ok(None),
            Err(e) => {
                tracing::warn!(key = key, error = %e, "failed to read secret from OS keyring");
                return Ok(None);
            }
        };

        let resolved = if let Some(n_str) = raw.strip_prefix(CHUNK_PREFIX) {
            let count = n_str.parse::<usize>().unwrap_or(0);
            let mut full = String::new();
            for idx in 0..count {
                let chunk_key = format!("{key}#{idx}");
                let chunk_entry =
                    keyring::Entry::new(SERVICE, &chunk_key).map_err(|e| e.to_string())?;
                match chunk_entry.get_password() {
                    Ok(part) => full.push_str(&part),
                    Err(e) => {
                        tracing::warn!(key = %chunk_key, error = %e, "missing secret chunk in OS keyring");
                        return Ok(None);
                    }
                }
            }
            full
        } else {
            raw
        };

        self.memory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.to_string(), resolved.clone());
        Ok(Some(resolved))
    }

    pub fn delete_secret(&self, key: &str) -> Result<(), String> {
        self.memory
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        if self.qa_mode {
            return Ok(());
        }
        let entry = keyring::Entry::new(SERVICE, key).map_err(|e| e.to_string())?;
        if let Ok(existing) = entry.get_password() {
            if let Some(n_str) = existing.strip_prefix(CHUNK_PREFIX) {
                if let Ok(n) = n_str.parse::<usize>() {
                    Self::delete_chunks(key, n);
                }
            }
        }
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => {
                tracing::warn!(key = key, error = %e, "failed to delete secret from OS keyring");
                Err(e.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::SecretStore;

    #[test]
    fn os_keyring_persists_across_store_instances() {
        let key = format!("kotoba-test-{}", uuid::Uuid::new_v4());
        let writer = SecretStore::new(false);
        writer
            .save_secret(&key, "kotoba-keyring-roundtrip-value")
            .expect("save_secret must succeed against OS keyring");

        let reader = SecretStore::new(false);
        let loaded = reader.get_secret(&key).expect("get_secret must not error");
        assert_eq!(loaded.as_deref(), Some("kotoba-keyring-roundtrip-value"));

        reader
            .delete_secret(&key)
            .expect("delete_secret cleanup must succeed");
    }

    #[test]
    fn os_keyring_persists_large_oauth_jwt_over_3000_chars() {
        let key = format!("kotoba-jwt-test-{}", uuid::Uuid::new_v4());
        let big_token = "eyJhbGciOiJSUzI1NiJ9.".to_string() + &"A".repeat(3600);
        let writer = SecretStore::new(false);
        writer
            .save_secret(&key, &big_token)
            .expect("chunked save_secret must succeed for >2560 char OAuth tokens");

        let reader = SecretStore::new(false);
        let loaded = reader
            .get_secret(&key)
            .expect("chunked get_secret must succeed");
        assert_eq!(loaded.as_deref(), Some(big_token.as_str()));

        reader
            .delete_secret(&key)
            .expect("chunked delete_secret cleanup must succeed");
    }
}
