//! Signed, versioned skill package schema.
//!
//! A skill is **data**, never authority: [`SkillManifest::declared_capabilities`]
//! are requests that must be intersected with the policy engine's grants before
//! any tool may be used. [`SkillManifest::sha256_tree`] pins the canonical
//! manifest and instruction bytes so a signature cannot be silently replayed
//! against modified content.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Domain-separated prefix for the content tree digest.
pub const SKILL_TREE_DOMAIN: &str = "kotoba-skill-tree-v1";
/// Domain-separated prefix for the Ed25519 signing payload.
pub const SKILL_SIGNATURE_DOMAIN: &str = "kotoba-skill-signature-v1";

/// Errors shared by the skill manifest, signer, verifier and trust store.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SkillError {
    #[error("invalid skill manifest: {0}")]
    InvalidManifest(String),
    #[error("unsupported skill manifest version: {0}")]
    UnsupportedVersion(String),
    #[error("sha256_tree mismatch: pinned {expected}, computed {actual}")]
    DigestMismatch { expected: String, actual: String },
    #[error("invalid hex encoding: {0}")]
    InvalidHex(String),
    #[error("signature is missing or empty")]
    MissingSignature,
    #[error("invalid Ed25519 signature")]
    InvalidSignature,
    #[error("skill signer is not in the offline trust root store: {0}")]
    UntrustedSigner(String),
    #[error("trust root store is empty; failing closed")]
    EmptyTrustRootStore,
    #[error("capability escalation denied: '{capability}' was not granted by policy")]
    CapabilityEscalation { capability: String },
    #[error("invalid declared capability: {0}")]
    InvalidCapability(String),
    #[error("manifest serialization failed: {0}")]
    Serialization(String),
}

/// Advisory risk tier of a skill. Higher tiers require stricter policy grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    Low,
    Medium,
    High,
}

impl RiskTier {
    pub fn as_str(self) -> &'static str {
        match self {
            RiskTier::Low => "low",
            RiskTier::Medium => "medium",
            RiskTier::High => "high",
        }
    }
}

impl std::fmt::Display for RiskTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Metadata for one signed skill package. Field order is deliberately stable:
/// serde serializes struct fields in declaration order, giving canonical JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillManifest {
    /// Stable reverse-DNS-ish or kebab-case identifier, e.g. `legal.redline.irac`.
    pub id: String,
    /// Semantic version, e.g. `1.0.0`.
    pub version: String,
    /// Business domain (mapped to the 16 domain / 20 NAICS taxonomy).
    pub domain: String,
    /// BCP-47-like locale, e.g. `en-US`, `en-GB`, `de-DE`, `eu-EN`.
    pub locale: String,
    pub risk_tier: RiskTier,
    /// Capabilities the skill *requests*; never a grant of authority.
    #[serde(default)]
    pub declared_capabilities: Vec<String>,
    /// Lowercase 64-hex SHA-256 digest pinning manifest + instruction bytes.
    #[serde(default)]
    pub sha256_tree: String,
}

impl SkillManifest {
    /// Validate shape and reject obviously malformed or wildcard capabilities.
    pub fn validate(&self) -> Result<(), SkillError> {
        if self.id.is_empty()
            || self.id.len() > 128
            || !self
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            || !self.id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        {
            return Err(SkillError::InvalidManifest("invalid skill id".into()));
        }
        if self.version.is_empty()
            || self.version.len() > 32
            || !self
                .version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
            || !self.version.bytes().any(|b| b.is_ascii_digit())
        {
            return Err(SkillError::InvalidManifest(format!(
                "invalid version for skill {}",
                self.id
            )));
        }
        if self.domain.is_empty() || self.domain.len() > 128 {
            return Err(SkillError::InvalidManifest("invalid domain".into()));
        }
        if self.locale.is_empty()
            || self.locale.len() > 20
            || !self
                .locale
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(SkillError::InvalidManifest(format!(
                "invalid locale for skill {}",
                self.id
            )));
        }
        for cap in &self.declared_capabilities {
            validate_capability(cap)?;
        }
        if !is_sha256_hex(&self.sha256_tree) {
            return Err(SkillError::InvalidManifest(format!(
                "sha256_tree must be 64 lowercase hex characters for skill {}",
                self.id
            )));
        }
        Ok(())
    }

    /// Canonical bytes covered by `sha256_tree`. The self-referential digest
    /// field is blanked before serialization so the digest is computable.
    pub fn tree_input_bytes(&self, instructions_md: &str) -> Vec<u8> {
        let mut without_tree = self.clone();
        without_tree.sha256_tree.clear();
        let canonical = serde_json::to_vec(&without_tree).unwrap_or_default();
        let mut out = Vec::with_capacity(canonical.len() + instructions_md.len() + 64);
        out.extend_from_slice(SKILL_TREE_DOMAIN.as_bytes());
        out.push(b'\n');
        out.extend_from_slice(&canonical);
        out.push(b'\n');
        out.extend_from_slice(instructions_md.as_bytes());
        out
    }

    /// Recompute the digest pin for the supplied instruction text.
    pub fn compute_sha256_tree(&self, instructions_md: &str) -> String {
        hex::encode(Sha256::digest(self.tree_input_bytes(instructions_md)))
    }

    /// True when the manifest's pin matches the actual instruction bytes.
    pub fn tree_matches(&self, instructions_md: &str) -> bool {
        self.sha256_tree == self.compute_sha256_tree(instructions_md)
    }
}

/// Reject malformed and wildcard capabilities. Dotted segments must be
/// non-empty, e.g. `office.docx.redline`, `evidence.cite`.
pub fn validate_capability(capability: &str) -> Result<(), SkillError> {
    if capability.is_empty()
        || capability.len() > 128
        || capability.contains('*')
        || capability.contains(char::is_whitespace)
    {
        return Err(SkillError::InvalidCapability(capability.to_owned()));
    }
    if capability
        .split('.')
        .any(|segment| segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'/')))
    {
        return Err(SkillError::InvalidCapability(capability.to_owned()));
    }
    Ok(())
}

/// Lowercase 64-character hex SHA-256 check.
pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// A complete portable skill: manifest, `SKILL.md` text and Ed25519 proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPackage {
    pub manifest: SkillManifest,
    pub instructions_md: String,
    /// Lowercase hex Ed25519 signature over [`SkillPackage::signing_payload`].
    pub signature_hex: String,
    /// Lowercase hex Ed25519 public key; must be present in the trust store.
    pub public_key_hex: String,
}

impl SkillPackage {
    /// Deterministic domain-separated bytes signed by the skill publisher.
    /// Covers the full manifest (including its digest pin) and instructions.
    pub fn signing_payload(&self) -> Vec<u8> {
        let canonical = serde_json::to_vec(&self.manifest).unwrap_or_default();
        let mut out = Vec::with_capacity(canonical.len() + self.instructions_md.len() + 64);
        out.extend_from_slice(SKILL_SIGNATURE_DOMAIN.as_bytes());
        out.push(b'\n');
        out.extend_from_slice(&canonical);
        out.push(b'\n');
        out.extend_from_slice(self.instructions_md.as_bytes());
        out
    }

    /// Content digest of the exact signed bytes, useful for audit tracing.
    pub fn content_digest_hex(&self) -> String {
        hex::encode(Sha256::digest(self.signing_payload()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> SkillManifest {
        SkillManifest {
            id: "test.skill".into(),
            version: "1.0.0".into(),
            domain: "legal".into(),
            locale: "en-US".into(),
            risk_tier: RiskTier::Low,
            declared_capabilities: vec!["office.docx.read".into()],
            sha256_tree: "0".repeat(64),
        }
    }

    #[test]
    fn skills_canonical_manifest_serialization_is_stable() {
        let m = manifest();
        let a = serde_json::to_string(&m).unwrap();
        let b = serde_json::to_string(&m.clone()).unwrap();
        assert_eq!(a, b);
        assert!(a.contains("\"id\":\"test.skill\""));
    }

    #[test]
    fn skills_digest_pin_changes_with_instructions_and_manifest() {
        let m = manifest();
        let d1 = m.compute_sha256_tree("instructions one");
        let d2 = m.compute_sha256_tree("instructions two");
        assert_ne!(d1, d2);
        assert!(is_sha256_hex(&d1));
        let mut changed = m.clone();
        changed.version = "2.0.0".into();
        assert_ne!(changed.compute_sha256_tree("instructions one"), d1);
    }

    #[test]
    fn skills_manifest_validation_rejects_wildcards_and_bad_digests() {
        let mut m = manifest();
        assert!(m.validate().is_ok());
        m.declared_capabilities.push("policy.*".into());
        assert_eq!(m.validate(), Err(SkillError::InvalidCapability("policy.*".into())));
        m.declared_capabilities.pop();
        m.sha256_tree = "ABC".into();
        assert!(matches!(m.validate(), Err(SkillError::InvalidManifest(_))));
        m.sha256_tree = "0".repeat(64);
        m.id = "bad id".into();
        assert!(matches!(m.validate(), Err(SkillError::InvalidManifest(_))));
    }

    #[test]
    fn skills_signing_payload_is_domain_sealed_and_deterministic() {
        let m = manifest();
        let p = SkillPackage {
            manifest: m,
            instructions_md: "do the task".into(),
            signature_hex: String::new(),
            public_key_hex: String::new(),
        };
        let a = p.signing_payload();
        assert_eq!(a, p.signing_payload());
        assert!(a.starts_with(SKILL_SIGNATURE_DOMAIN.as_bytes()));
        let mut tampered = p.clone();
        tampered.instructions_md.push('!');
        assert_ne!(a, tampered.signing_payload());
        assert_ne!(p.content_digest_hex(), tampered.content_digest_hex());
    }
}
