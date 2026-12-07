//! Signed, versioned Skill packages with capability declarations.
//!
//! Skill text is untrusted advisory input. Admission requires a matching digest
//! pin, an Ed25519 signature from an offline trust root, and capability
//! intersection with the current policy grants.

pub mod builtins;
pub mod manifest;
pub mod verify;

pub use builtins::{
    builtin_granted_capabilities, builtin_public_key_hex, builtin_skill_by_id, builtin_skill_ids,
    builtin_skills, builtin_trust_roots, cached_builtin_skills, starter_skill_pack, BuiltinSkillSpec,
    BUILTIN_ROOT_ID, BUILTIN_ROOT_SEED, BUILTIN_SKILL_VERSION,
};
pub use manifest::{
    is_sha256_hex, validate_capability, RiskTier, SkillError, SkillManifest, SkillPackage,
    SKILL_SIGNATURE_DOMAIN, SKILL_TREE_DOMAIN,
};
pub use verify::{
    check_capability_intersection, format_untrusted_skill_context, sign_skill_package,
    verify_skill, verify_skill_digest, verify_skill_package, verify_skill_signature,
    TrustRootStore, VerificationReport,
};
