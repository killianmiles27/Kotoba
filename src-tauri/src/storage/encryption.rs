//! Matter-scoped workspace encryption, retention policies and legal holds.
//!
//! The cipher uses AES-256-GCM with a fresh 96-bit nonce for every payload.
//! Keys are derived from a process master key with an HKDF-SHA256-style
//! extract/expand step bound to the matter id, so a ciphertext produced for
//! one matter can never be opened with another matter's key.
//!
//! This module is deliberately self-contained: it does not depend on the
//! SQLite schema and can be used by workspace snapshots, attachment stores
//! and export pipelines before any database row exists.

use std::fs;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use chrono::{DateTime, Duration, Utc};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Errors produced by the encryption and legal-hold primitives.
#[derive(Debug, thiserror::Error)]
pub enum EncryptionError {
    #[error("invalid master key: expected {expected} bytes, got {actual}")]
    InvalidMasterKey { expected: usize, actual: usize },
    #[error("invalid encrypted envelope: {0}")]
    InvalidCiphertext(String),
    #[error("authentication failed: payload is not encrypted for this matter")]
    AuthenticationFailed,
    #[error("encryption failed: {0}")]
    Encrypt(String),
    #[error("file operation failed for '{path}': {message}")]
    Io { path: String, message: String },
    #[error("legal hold blocks deletion of {kind} '{id}': {reason}")]
    LegalHold {
        kind: &'static str,
        id: String,
        reason: String,
    },
}

/// AES-256-GCM cipher with per-matter derived data-encryption keys.
///
/// The sealed envelope is `nonce || ciphertext || GCM tag`, with a 12-byte
/// nonce and a 16-byte tag. The nonce is random for every call, which makes
/// encrypting the same plaintext twice produce different bytes.
#[derive(Clone)]
pub struct MatterCipher {
    master_key: [u8; Self::KEY_LEN],
}

impl MatterCipher {
    pub const KEY_LEN: usize = 32;
    pub const NONCE_LEN: usize = 12;
    const TAG_LEN: usize = 16;
    const HKDF_SALT: &'static [u8] = b"kotoba/matter-cipher/v1/hkdf-salt";
    const HKDF_INFO_PREFIX: &'static [u8] = b"kotoba/matter-cipher/v1/matter-key:";

    /// Build a cipher from a 32-byte master key (for example, one unwrapped
    /// from the OS keychain by `secrets/`).
    pub fn new(master_key: [u8; Self::KEY_LEN]) -> Self {
        Self { master_key }
    }

    /// Fallible constructor for master keys loaded from bytes.
    pub fn from_slice(master_key: &[u8]) -> Result<Self, EncryptionError> {
        if master_key.len() != Self::KEY_LEN {
            return Err(EncryptionError::InvalidMasterKey {
                expected: Self::KEY_LEN,
                actual: master_key.len(),
            });
        }
        let mut key = [0u8; Self::KEY_LEN];
        key.copy_from_slice(master_key);
        Ok(Self::new(key))
    }

    /// Generate an ephemeral master key. Production callers should persist
    /// the returned bytes in the OS keychain rather than keeping them here.
    pub fn generate() -> Self {
        let mut key = [0u8; Self::KEY_LEN];
        OsRng.fill_bytes(&mut key);
        Self::new(key)
    }

    /// Derive the 256-bit data-encryption key for one matter.
    ///
    /// HKDF-SHA256 extract uses a fixed, versioned salt; expand binds the
    /// output to `matter_id` with a domain-separated info string.
    pub fn derive_matter_key(&self, matter_id: &str) -> [u8; Self::KEY_LEN] {
        let mut info = Vec::with_capacity(Self::HKDF_INFO_PREFIX.len() + matter_id.len());
        info.extend_from_slice(Self::HKDF_INFO_PREFIX);
        info.extend_from_slice(matter_id.as_bytes());
        hkdf_sha256(&self.master_key, Self::HKDF_SALT, &info)
    }

    fn matter_aead(&self, matter_id: &str) -> Aes256Gcm {
        let key = self.derive_matter_key(matter_id);
        Aes256Gcm::new_from_slice(&key).expect("derived key is always 32 bytes")
    }

    /// Encrypt bytes for a matter. Returns `nonce || ciphertext || tag`.
    pub fn encrypt_bytes(
        &self,
        matter_id: &str,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, EncryptionError> {
        let cipher = self.matter_aead(matter_id);
        let mut nonce_bytes = [0u8; Self::NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
            .map_err(|e| EncryptionError::Encrypt(e.to_string()))?;
        let mut envelope = Vec::with_capacity(Self::NONCE_LEN + ciphertext.len());
        envelope.extend_from_slice(&nonce_bytes);
        envelope.extend_from_slice(&ciphertext);
        Ok(envelope)
    }

    /// Decrypt a `nonce || ciphertext || tag` envelope for a matter.
    pub fn decrypt_bytes(
        &self,
        matter_id: &str,
        envelope: &[u8],
    ) -> Result<Vec<u8>, EncryptionError> {
        if envelope.len() < Self::NONCE_LEN + Self::TAG_LEN {
            return Err(EncryptionError::InvalidCiphertext(format!(
                "envelope is {} bytes; minimum is {}",
                envelope.len(),
                Self::NONCE_LEN + Self::TAG_LEN
            )));
        }
        let (nonce, sealed) = envelope.split_at(Self::NONCE_LEN);
        let cipher = self.matter_aead(matter_id);
        cipher
            .decrypt(Nonce::from_slice(nonce), sealed)
            .map_err(|_| EncryptionError::AuthenticationFailed)
    }

    /// Encrypt a file on disk into `destination`.
    pub fn encrypt_file(
        &self,
        matter_id: &str,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
    ) -> Result<(), EncryptionError> {
        let source = source.as_ref();
        let destination = destination.as_ref();
        let plaintext = fs::read(source).map_err(|e| io_error(source, &e))?;
        let envelope = self.encrypt_bytes(matter_id, &plaintext)?;
        write_file_atomically(destination, &envelope)
    }

    /// Decrypt a file written by [`MatterCipher::encrypt_file`].
    pub fn decrypt_file(
        &self,
        matter_id: &str,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
    ) -> Result<(), EncryptionError> {
        let source = source.as_ref();
        let destination = destination.as_ref();
        let envelope = fs::read(source).map_err(|e| io_error(source, &e))?;
        let plaintext = self.decrypt_bytes(matter_id, &envelope)?;
        write_file_atomically(destination, &plaintext)
    }
}

impl From<[u8; MatterCipher::KEY_LEN]> for MatterCipher {
    fn from(key: [u8; MatterCipher::KEY_LEN]) -> Self {
        Self::new(key)
    }
}

/// Retention rule for one matter. A policy never overrides a legal hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionPolicy {
    pub matter_id: String,
    /// When the matter was created. Required for `delete_after_days`.
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    /// Absolute earliest deletion time.
    #[serde(default)]
    pub retain_until: Option<DateTime<Utc>>,
    /// Relative minimum age, in days, measured from `created_at`.
    #[serde(default)]
    pub delete_after_days: Option<u32>,
    /// Policy-level hold; mirrors an active registry hold but is not a
    /// substitute for [`LegalHoldRegistry`] (which is independently auditable).
    #[serde(default)]
    pub legal_hold: bool,
}

impl RetentionPolicy {
    pub fn new(matter_id: impl Into<String>) -> Self {
        Self {
            matter_id: matter_id.into(),
            created_at: None,
            retain_until: None,
            delete_after_days: None,
            legal_hold: false,
        }
    }

    pub fn with_created_at(mut self, created_at: DateTime<Utc>) -> Self {
        self.created_at = Some(created_at);
        self
    }

    pub fn with_retain_until(mut self, retain_until: DateTime<Utc>) -> Self {
        self.retain_until = Some(retain_until);
        self
    }

    pub fn with_delete_after_days(mut self, days: u32) -> Self {
        self.delete_after_days = Some(days);
        self
    }

    pub fn under_legal_hold(mut self) -> Self {
        self.legal_hold = true;
        self
    }

    /// Whether deletion is permitted at `now`. Legal holds always win.
    pub fn deletion_allowed_at(&self, now: DateTime<Utc>) -> bool {
        if self.legal_hold {
            return false;
        }
        if let Some(until) = self.retain_until {
            if now < until {
                return false;
            }
        }
        if let (Some(created_at), Some(days)) = (self.created_at, self.delete_after_days) {
            let earliest = created_at + Duration::days(i64::from(days));
            if now < earliest {
                return false;
            }
        }
        true
    }

    pub fn deletion_allowed_now(&self) -> bool {
        self.deletion_allowed_at(Utc::now())
    }
}

/// An auditable hold record. Holds are append-only until explicitly released.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegalHold {
    pub id: String,
    pub matter_id: String,
    /// `None` holds the whole matter; `Some(id)` holds one artifact.
    pub artifact_id: Option<String>,
    pub reason: String,
    pub created_at: DateTime<Utc>,
    pub released_at: Option<DateTime<Utc>>,
}

impl LegalHold {
    pub fn is_active(&self) -> bool {
        self.released_at.is_none()
    }
}

/// In-memory registry consulted by every deletion path before it mutates
/// storage. A matter hold blocks the matter itself and every artifact in it;
/// an artifact hold blocks that artifact and deletion of its parent matter
/// (because deleting the matter would cascade-delete the held artifact).
#[derive(Debug, Clone, Default)]
pub struct LegalHoldRegistry {
    holds: Vec<LegalHold>,
}

impl LegalHoldRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hold_matter(
        &mut self,
        matter_id: impl Into<String>,
        reason: impl Into<String>,
    ) -> LegalHold {
        self.insert_hold(matter_id.into(), None, reason)
    }

    pub fn hold_artifact(
        &mut self,
        matter_id: impl Into<String>,
        artifact_id: impl Into<String>,
        reason: impl Into<String>,
    ) -> LegalHold {
        self.insert_hold(matter_id.into(), Some(artifact_id.into()), reason)
    }

    fn insert_hold(
        &mut self,
        matter_id: String,
        artifact_id: Option<String>,
        reason: impl Into<String>,
    ) -> LegalHold {
        let hold = LegalHold {
            id: Uuid::new_v4().to_string(),
            matter_id,
            artifact_id,
            reason: {
                let reason = reason.into();
                if reason.trim().is_empty() {
                    "legal hold".to_string()
                } else {
                    reason
                }
            },
            created_at: Utc::now(),
            released_at: None,
        };
        self.holds.push(hold.clone());
        hold
    }

    /// Release a hold by id. Returns false when the id is unknown or already
    /// released, so double-release cannot accidentally clear an audit trail.
    pub fn release(&mut self, hold_id: &str) -> bool {
        if let Some(hold) = self.holds.iter_mut().find(|h| h.id == hold_id && h.is_active()) {
            hold.released_at = Some(Utc::now());
            true
        } else {
            false
        }
    }

    /// All holds, active and released, in insertion order.
    pub fn all_holds(&self) -> Vec<LegalHold> {
        self.holds.clone()
    }

    /// Active holds only.
    pub fn active_holds(&self) -> Vec<LegalHold> {
        self.holds.iter().filter(|h| h.is_active()).cloned().collect()
    }

    pub fn has_active_holds(&self) -> bool {
        self.holds.iter().any(|h| h.is_active())
    }

    pub fn is_matter_held(&self, matter_id: &str) -> bool {
        self.holds
            .iter()
            .any(|h| h.is_active() && h.matter_id == matter_id)
    }

    pub fn is_artifact_held(&self, artifact_id: &str) -> bool {
        self.holds
            .iter()
            .any(|h| h.is_active() && h.artifact_id.as_deref() == Some(artifact_id))
    }

    pub fn deletion_allowed(
        &self,
        matter_id: Option<&str>,
        artifact_id: Option<&str>,
    ) -> bool {
        self.ensure_deletion_allowed(matter_id, artifact_id).is_ok()
    }

    /// The single blocking gate used by `Database` deletion methods.
    pub fn ensure_deletion_allowed(
        &self,
        matter_id: Option<&str>,
        artifact_id: Option<&str>,
    ) -> Result<(), EncryptionError> {
        if let Some(matter_id) = matter_id {
            if let Some(hold) = self
                .holds
                .iter()
                .find(|h| h.is_active() && h.matter_id == matter_id)
            {
                return Err(EncryptionError::LegalHold {
                    kind: "matter",
                    id: matter_id.to_string(),
                    reason: hold.reason.clone(),
                });
            }
        }
        if let Some(artifact_id) = artifact_id {
            if let Some(hold) = self
                .holds
                .iter()
                .find(|h| h.is_active() && h.artifact_id.as_deref() == Some(artifact_id))
            {
                return Err(EncryptionError::LegalHold {
                    kind: "artifact",
                    id: artifact_id.to_string(),
                    reason: hold.reason.clone(),
                });
            }
        }
        Ok(())
    }
}

fn io_error(path: &Path, error: &std::io::Error) -> EncryptionError {
    EncryptionError::Io {
        path: path.display().to_string(),
        message: error.to_string(),
    }
}

fn write_file_atomically(path: &Path, bytes: &[u8]) -> Result<(), EncryptionError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| io_error(parent, &e))?;
        }
    }
    let temp_path = path.with_extension(format!("kotoba-tmp-{}", Uuid::new_v4()));
    fs::write(&temp_path, bytes).map_err(|e| io_error(&temp_path, &e))?;
    match fs::rename(&temp_path, path) {
        Ok(()) => Ok(()),
        // Windows rename does not replace an existing destination.
        Err(_) if path.exists() => {
            fs::remove_file(path).map_err(|e| io_error(path, &e))?;
            fs::rename(&temp_path, path).map_err(|e| io_error(path, &e))
        }
        Err(e) => Err(io_error(path, &e)),
    }
}

/// Minimal HMAC-SHA256 (RFC 2104) used for HKDF. Implemented locally so the
/// crypto surface stays limited to the already-declared `sha2` crate.
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > key_block.len() {
        let digest = Sha256::digest(key);
        key_block.copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut inner = Vec::with_capacity(key_block.len() + data.len());
    inner.extend(key_block.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(data);
    let inner_hash = Sha256::digest(&inner);

    let mut outer = Vec::with_capacity(key_block.len() + 32);
    outer.extend(key_block.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    let digest = Sha256::digest(&outer);

    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// HKDF-SHA256 with one output block, sufficient for a 256-bit AES key.
fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let prk = hmac_sha256(salt, ikm);
    let mut expand = Vec::with_capacity(info.len() + 1);
    expand.extend_from_slice(info);
    expand.push(0x01);
    hmac_sha256(&prk, &expand)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kotoba-encryption-{label}-{}",
            Uuid::new_v4().as_simple()
        ));
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn aes256_gcm_round_trip_uses_random_nonce_and_authenticates() {
        let cipher = MatterCipher::new([0x42; MatterCipher::KEY_LEN]);
        let plaintext = b"client-notes: Alice prefers concise APA summaries";
        let first = cipher.encrypt_bytes("matter-a", plaintext).expect("encrypt");
        let second = cipher.encrypt_bytes("matter-a", plaintext).expect("encrypt");

        assert_eq!(first.len(), MatterCipher::NONCE_LEN + plaintext.len() + MatterCipher::TAG_LEN);
        assert_ne!(first, second, "each encryption must use a fresh 96-bit nonce");
        assert!(
            first.windows(plaintext.len()).all(|window| window != plaintext),
            "sealed envelope must not contain the raw plaintext"
        );
        assert_eq!(cipher.decrypt_bytes("matter-a", &first).unwrap(), plaintext);
        assert_eq!(cipher.decrypt_bytes("matter-a", &second).unwrap(), plaintext);

        // Truncation and tampering are both rejected.
        assert!(cipher.decrypt_bytes("matter-a", &first[..MatterCipher::NONCE_LEN]).is_err());
        let mut tampered = first.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(matches!(
            cipher.decrypt_bytes("matter-a", &tampered),
            Err(EncryptionError::AuthenticationFailed)
        ));
    }

    #[test]
    fn per_matter_keys_are_isolated() {
        let cipher = MatterCipher::from_slice(&[0x11; MatterCipher::KEY_LEN]).unwrap();
        let key_a = cipher.derive_matter_key("matter-a");
        let key_b = cipher.derive_matter_key("matter-b");
        assert_ne!(key_a, key_b, "matter ids must derive distinct 256-bit keys");

        let sealed = cipher.encrypt_bytes("matter-a", b"privileged legal memo").unwrap();
        assert_eq!(
            cipher.decrypt_bytes("matter-a", &sealed).unwrap(),
            b"privileged legal memo"
        );
        assert!(
            matches!(
                cipher.decrypt_bytes("matter-b", &sealed),
                Err(EncryptionError::AuthenticationFailed)
            ),
            "ciphertext from another matter must not decrypt"
        );

        let other_master = MatterCipher::from_slice(&[0x22; MatterCipher::KEY_LEN]).unwrap();
        assert_ne!(other_master.derive_matter_key("matter-a"), key_a);
        assert!(other_master.decrypt_bytes("matter-a", &sealed).is_err());
        assert!(MatterCipher::from_slice(&[1u8; 16]).is_err());
    }

    #[test]
    fn file_encryption_round_trip_is_matter_scoped() {
        let dir = test_dir("file");
        let source = dir.join("clear.txt");
        let encrypted = dir.join("nested/sealed.bin");
        let decrypted = dir.join("restored.txt");
        fs::write(&source, b"PHI-style content that must be sealed").unwrap();

        let cipher = MatterCipher::generate();
        cipher.encrypt_file("matter-a", &source, &encrypted).unwrap();
        let sealed_bytes = fs::read(&encrypted).unwrap();
        assert_ne!(sealed_bytes, fs::read(&source).unwrap());
        assert!(cipher.decrypt_file("matter-b", &encrypted, &dir.join("wrong.txt")).is_err());

        cipher.decrypt_file("matter-a", &encrypted, &decrypted).unwrap();
        assert_eq!(fs::read(&decrypted).unwrap(), fs::read(&source).unwrap());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legal_hold_registry_blocks_matter_and_artifact_deletion() {
        let mut registry = LegalHoldRegistry::new();
        assert!(registry.deletion_allowed(Some("matter-a"), Some("artifact-1")));

        let hold = registry.hold_matter("matter-a", "Litigation hold: Doe v. Kotoba");
        assert!(hold.is_active());
        assert!(registry.is_matter_held("matter-a"));
        assert!(!registry.deletion_allowed(Some("matter-a"), None));
        assert!(!registry.deletion_allowed(Some("matter-a"), Some("artifact-1")));
        let err = registry
            .ensure_deletion_allowed(Some("matter-a"), Some("artifact-1"))
            .unwrap_err();
        assert!(err.to_string().contains("Litigation hold"));

        // An unrelated matter is unaffected.
        assert!(registry.deletion_allowed(Some("matter-b"), Some("artifact-2")));
        assert!(registry.release(&hold.id));
        assert!(!registry.release(&hold.id), "double release must fail");
        assert!(registry.deletion_allowed(Some("matter-a"), Some("artifact-1")));

        // An artifact-only hold also cascades up to its parent matter.
        let artifact_hold = registry.hold_artifact("matter-b", "artifact-2", "Audit sample");
        assert!(registry.is_artifact_held("artifact-2"));
        assert!(!registry.deletion_allowed(None, Some("artifact-2")));
        assert!(!registry.deletion_allowed(Some("matter-b"), None));
        assert!(registry.deletion_allowed(Some("matter-c"), Some("artifact-3")));
        assert!(registry.release(&artifact_hold.id));
        assert!(!registry.has_active_holds());
    }

    #[test]
    fn retention_policy_honours_absolute_relative_and_legal_holds() {
        let now = Utc::now();
        let policy = RetentionPolicy::new("matter-a")
            .with_created_at(now - Duration::days(10))
            .with_delete_after_days(30);
        assert!(!policy.deletion_allowed_at(now));
        assert!(policy.deletion_allowed_at(now + Duration::days(21)));

        let absolute = RetentionPolicy::new("matter-b").with_retain_until(now + Duration::days(1));
        assert!(!absolute.deletion_allowed_at(now));
        assert!(absolute.deletion_allowed_at(now + Duration::days(2)));

        let held = RetentionPolicy::new("matter-c").under_legal_hold();
        assert!(!held.deletion_allowed_at(now + Duration::days(3650)));
    }
}
