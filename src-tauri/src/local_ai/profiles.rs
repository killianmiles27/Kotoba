//! Hardened local-AI profile, offline-bundle, and startup-health primitives.
//!
//! Everything in this module is deterministic and local-only: bundle verification
//! reads files from disk and computes SHA-256 digests, and never opens a socket.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::local_ai::TuningProfile;

/// Preferred manifest filename for a portable offline model/runtime bundle.
pub const DEFAULT_BUNDLE_MANIFEST_FILE: &str = "kotoba-offline-bundle.json";
/// Alternative manifest names accepted when importing USB/folder bundles.
pub const BUNDLE_MANIFEST_FILE_NAMES: &[&str] = &[
    DEFAULT_BUNDLE_MANIFEST_FILE,
    "offline-bundle.json",
    "manifest.json",
];
/// Current offline bundle manifest schema.
pub const OFFLINE_BUNDLE_SCHEMA_VERSION: u32 = 1;
/// Minimum VRAM for any DFlash2 drafter workload (matches the local-AI floor).
pub const MIN_DFLASH2_VRAM_GB: f64 = 10.0;

// ---------------------------------------------------------------------------
// VRAM / runtime / thinking profiles
// ---------------------------------------------------------------------------

/// Provisional VRAM tiers for Qwen4 Compact.
///
/// The snake_case ids are stable wire values (`compact_10gb`, `balanced_64k`,
/// `fast_112k`); the legacy `TuningProfile` ids remain unchanged for existing
/// callers and Tauri helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VramProfile {
    #[serde(rename = "compact_8gb")]
    Compact8Gb,
    #[serde(rename = "compact_10gb", alias = "compact_32k")]
    Compact10Gb,
    #[serde(rename = "balanced_64k")]
    Balanced64k,
    #[serde(rename = "fast_112k")]
    Fast112k,
}

impl Default for VramProfile {
    fn default() -> Self {
        Self::Compact10Gb
    }
}

impl VramProfile {
    /// Stable snake_case identifier used by policies and manifests.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Compact8Gb => "compact_8gb",
            Self::Compact10Gb => "compact_10gb",
            Self::Balanced64k => "balanced_64k",
            Self::Fast112k => "fast_112k",
        }
    }

    /// Legacy id exposed by the pre-existing `TuningProfile` API.
    pub const fn legacy_tuning_id(self) -> &'static str {
        match self {
            Self::Compact8Gb => "compact_8gb",
            Self::Compact10Gb => "compact_32k",
            Self::Balanced64k => "balanced_64k",
            Self::Fast112k => "fast_112k",
        }
    }

    /// Minimum VRAM (MiB) that safely supports this tier.
    pub const fn min_vram_mib(self) -> u64 {
        match self {
            Self::Compact8Gb => 7_800,
            Self::Compact10Gb => 10_000,
            Self::Balanced64k => 11_800,
            Self::Fast112k => 14_500,
        }
    }

    /// Requested context window in tokens (PolyStrata `nvfp4` KV: 576 B/row,
    /// 45.5% smaller than `q8_0`).
    pub const fn max_context(self) -> i64 {
        match self {
            Self::Compact8Gb => 32_768,
            Self::Compact10Gb => 65_536,
            Self::Balanced64k => 131_072,
            Self::Fast112k => 262_144,
        }
    }

    /// PolyStrata's `nvfp4` KV cache: the proven format on SM 8.0+ cards.
    /// [`kv_format_for_compute`] downgrades to `q8_0` below Ampere.
    pub const fn kv_format(self) -> &'static str {
        "nvfp4"
    }

    /// KV offload is disabled in every supported tier: experts never spill to host.
    pub const fn kv_offload(self) -> &'static str {
        "off"
    }

    /// On-GPU expert VRAM cap in GiB.
    pub const fn vram_experts_gb(self) -> &'static str {
        match self {
            Self::Compact8Gb => "4.5",
            Self::Compact10Gb => "4.5",
            Self::Balanced64k => "6.0",
            Self::Fast112k => "8.6",
        }
    }

    /// Single conversation slot (`--parallel 1`) for deterministic latency.
    pub const fn parallel(self) -> u32 {
        1
    }

    /// Pick the highest tier that fits the detected VRAM.
    pub const fn from_vram_mib(vram_mib: u64) -> Self {
        if vram_mib >= Self::Fast112k.min_vram_mib() {
            Self::Fast112k
        } else if vram_mib >= Self::Balanced64k.min_vram_mib() {
            Self::Balanced64k
        } else if vram_mib >= Self::Compact10Gb.min_vram_mib() {
            Self::Compact10Gb
        } else {
            Self::Compact8Gb
        }
    }

    /// GiB convenience wrapper for `from_vram_mib`.
    pub fn from_vram_gb(vram_gb: f64) -> Self {
        if !vram_gb.is_finite() || vram_gb <= 0.0 {
            return Self::Compact8Gb;
        }
        Self::from_vram_mib((vram_gb * 1024.0).floor() as u64)
    }

    /// Convert to the pre-existing public tuning profile without changing its ids.
    pub const fn to_tuning_profile(self) -> TuningProfile {
        TuningProfile {
            id: self.legacy_tuning_id(),
            max_context: self.max_context(),
            kv_format: self.kv_format(),
            kv_offload: self.kv_offload(),
            vram_experts_gb: self.vram_experts_gb(),
            parallel: self.parallel(),
        }
    }

    /// Map a legacy tuning profile id back to a VRAM tier.
    pub fn from_tuning_profile(profile: &TuningProfile) -> Option<Self> {
        match profile.id {
            "compact_8gb" => Some(Self::Compact8Gb),
            "compact_32k" | "compact_10gb" => Some(Self::Compact10Gb),
            "balanced_64k" => Some(Self::Balanced64k),
            "fast_112k" => Some(Self::Fast112k),
            _ => None,
        }
    }
}

/// Weight container format supported by the local runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RuntimeFormat {
    #[serde(rename = "strata")]
    Strata,
    #[serde(rename = "llama_cpp_gguf")]
    LlamaCppGguf,
}

impl Default for RuntimeFormat {
    fn default() -> Self {
        Self::Strata
    }
}

impl RuntimeFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strata => "strata",
            Self::LlamaCppGguf => "llama_cpp_gguf",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Strata => ".strata",
            Self::LlamaCppGguf => ".gguf",
        }
    }

    /// Detect the format from a filename extension (case-insensitive).
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_string_lossy();
        match ext.to_ascii_lowercase().as_str() {
            "strata" => Some(Self::Strata),
            "gguf" => Some(Self::LlamaCppGguf),
            _ => None,
        }
    }
}

/// Native thinking-budget setting (train/serve parity with `kotoba-cli`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingEffort {
    Low,
    Medium,
    High,
}

impl Default for ThinkingEffort {
    fn default() -> Self {
        Self::Medium
    }
}

impl ThinkingEffort {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Approximate native thinking token ceiling for this effort setting.
    pub const fn thinking_token_budget(self) -> u32 {
        match self {
            Self::Low => 512,
            Self::Medium => 2_048,
            Self::High => 8_192,
        }
    }

    /// Case-insensitive parser for CLI flags and stored settings.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "low" | "minimal" | "none" => Some(Self::Low),
            "medium" | "med" | "default" => Some(Self::Medium),
            "high" | "max" => Some(Self::High),
            _ => None,
        }
    }
}

/// DFlash2 speculative-drafting policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DFlash2Mode {
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "force_on")]
    ForceOn,
    #[serde(rename = "force_off")]
    ForceOff,
}

impl Default for DFlash2Mode {
    fn default() -> Self {
        Self::Auto
    }
}

impl DFlash2Mode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::ForceOn => "force_on",
            Self::ForceOff => "force_off",
        }
    }

    /// Case-insensitive parser accepting both snake_case and hyphenated values.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "auto" => Some(Self::Auto),
            "force_on" | "on" | "true" => Some(Self::ForceOn),
            "force_off" | "off" | "false" => Some(Self::ForceOff),
            _ => None,
        }
    }
}

/// Kind of work in a turn; determines whether speculative drafting helps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TaskKind {
    #[serde(rename = "long_form_prose")]
    LongFormProse,
    #[serde(rename = "structured_json")]
    StructuredJson,
    #[serde(rename = "tool_burst")]
    ToolBurst,
    #[serde(rename = "code")]
    Code,
    #[serde(rename = "general")]
    General,
}

impl Default for TaskKind {
    fn default() -> Self {
        Self::General
    }
}

impl TaskKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LongFormProse => "long_form_prose",
            Self::StructuredJson => "structured_json",
            Self::ToolBurst => "tool_burst",
            Self::Code => "code",
            Self::General => "general",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value
            .trim()
            .to_ascii_lowercase()
            .replace(['-', ' '], "_")
            .as_str()
        {
            "long_form_prose" | "prose" | "essay" | "writing" => Some(Self::LongFormProse),
            "structured_json" | "json" | "schema" => Some(Self::StructuredJson),
            "tool_burst" | "tools" | "tool" => Some(Self::ToolBurst),
            "code" | "coding" | "programming" => Some(Self::Code),
            "general" | "chat" | "unknown" => Some(Self::General),
            _ => None,
        }
    }

    /// True when DFlash2's draft-and-verify loop typically accelerates this task.
    pub const fn benefits_from_drafting(self) -> bool {
        matches!(self, Self::StructuredJson | Self::ToolBurst | Self::Code)
    }
}

/// Decide whether DFlash2 should be enabled for a turn.
///
/// * `ForceOff` always disables it (long-form prose evicts on-GPU experts).
/// * `Auto` disables it for long-form prose/general chat, and enables it for
///   structured JSON, tool bursts, and code only when VRAM permits.
/// * `ForceOn` overrides the task heuristic but still refuses an unsafe card.
pub fn select_dflash2_enabled(mode: DFlash2Mode, task_kind: TaskKind, vram_gb: f64) -> bool {
    if mode == DFlash2Mode::ForceOff {
        return false;
    }
    let vram_permits = vram_gb.is_finite() && vram_gb >= MIN_DFLASH2_VRAM_GB;
    if !vram_permits {
        return false;
    }
    match mode {
        DFlash2Mode::ForceOn => true,
        DFlash2Mode::Auto => task_kind.benefits_from_drafting(),
        DFlash2Mode::ForceOff => false,
    }
}

// ---------------------------------------------------------------------------
// Offline bundle manifest + SHA-256 verification (zero network access)
// ---------------------------------------------------------------------------

/// Role of a file in an offline bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BundleFileRole {
    #[serde(rename = "weight")]
    Weight,
    #[serde(rename = "drafter")]
    Drafter,
    #[serde(rename = "runtime")]
    Runtime,
    #[serde(rename = "tokenizer")]
    Tokenizer,
    #[serde(rename = "config")]
    Config,
}

impl Default for BundleFileRole {
    fn default() -> Self {
        Self::Config
    }
}

impl BundleFileRole {
    /// Weight/drafter/runtime artifacts must always be checksum-pinned.
    pub const fn must_be_verified(self) -> bool {
        matches!(self, Self::Weight | Self::Drafter | Self::Runtime)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Weight => "weight",
            Self::Drafter => "drafter",
            Self::Runtime => "runtime",
            Self::Tokenizer => "tokenizer",
            Self::Config => "config",
        }
    }
}

fn default_required() -> bool {
    true
}

fn default_schema_version() -> u32 {
    OFFLINE_BUNDLE_SCHEMA_VERSION
}

/// One checksum-pinned file in an offline bundle. `path` is relative to the
/// bundle root and normalized with `/` separators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineBundleFile {
    pub path: String,
    /// Lowercase hex SHA-256 of the full file contents.
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub role: BundleFileRole,
    #[serde(default = "default_required")]
    pub required: bool,
}

impl OfflineBundleFile {
    pub fn new(
        path: impl Into<String>,
        sha256: impl Into<String>,
        size_bytes: u64,
        role: BundleFileRole,
    ) -> Self {
        Self {
            path: path.into(),
            sha256: sha256.into(),
            size_bytes,
            role,
            required: true,
        }
    }

    /// Normalized relative path after safety validation.
    pub fn safe_path(&self) -> Result<String, OfflineBundleError> {
        safe_relative_path(&self.path)
    }
}

/// Portable, fully verified offline model/runtime manifest (USB or local folder).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineModelBundle {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub bundle_id: String,
    pub model_id: String,
    #[serde(default)]
    pub runtime_format: RuntimeFormat,
    #[serde(default)]
    pub vram_profile: Option<VramProfile>,
    #[serde(default)]
    pub thinking_effort: Option<ThinkingEffort>,
    #[serde(default)]
    pub dflash2_mode: Option<DFlash2Mode>,
    pub files: Vec<OfflineBundleFile>,
    #[serde(default)]
    pub notes: Option<String>,
}

impl OfflineModelBundle {
    /// Construct a minimal bundle manifest.
    pub fn new(
        bundle_id: impl Into<String>,
        model_id: impl Into<String>,
        runtime_format: RuntimeFormat,
        files: Vec<OfflineBundleFile>,
    ) -> Self {
        Self {
            schema_version: OFFLINE_BUNDLE_SCHEMA_VERSION,
            bundle_id: bundle_id.into(),
            model_id: model_id.into(),
            runtime_format,
            vram_profile: None,
            thinking_effort: None,
            dflash2_mode: None,
            files,
            notes: None,
        }
    }

    /// Locate a manifest in a bundle directory.
    pub fn find_manifest_path(dir: &Path) -> Result<PathBuf, OfflineBundleError> {
        for name in BUNDLE_MANIFEST_FILE_NAMES {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        Err(OfflineBundleError::ManifestNotFound(
            dir.join(DEFAULT_BUNDLE_MANIFEST_FILE),
        ))
    }

    /// Load and structurally validate a manifest from `dir`.
    pub fn load(dir: &Path) -> Result<Self, OfflineBundleError> {
        let path = Self::find_manifest_path(dir)?;
        let bytes = fs::read(&path).map_err(|source| OfflineBundleError::ManifestRead {
            path: path.clone(),
            source,
        })?;
        let bundle: Self = serde_json::from_slice(&bytes)
            .map_err(|e| OfflineBundleError::InvalidManifest(e.to_string()))?;
        bundle.validate()?;
        Ok(bundle)
    }

    /// Alias for [`OfflineModelBundle::load`].
    pub fn from_dir(dir: &Path) -> Result<Self, OfflineBundleError> {
        Self::load(dir)
    }

    /// Write this manifest into `dir` using the canonical filename.
    pub fn write_manifest(&self, dir: &Path) -> Result<PathBuf, OfflineBundleError> {
        fs::create_dir_all(dir).map_err(|source| OfflineBundleError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = dir.join(DEFAULT_BUNDLE_MANIFEST_FILE);
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| OfflineBundleError::InvalidManifest(e.to_string()))?;
        fs::write(&path, json).map_err(|source| OfflineBundleError::Io {
            path: path.clone(),
            source,
        })?;
        Ok(path)
    }

    /// Structural validation; no filesystem access and no network access.
    pub fn validate(&self) -> Result<(), OfflineBundleError> {
        if self.schema_version != OFFLINE_BUNDLE_SCHEMA_VERSION {
            return Err(OfflineBundleError::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: OFFLINE_BUNDLE_SCHEMA_VERSION,
            });
        }
        if self.bundle_id.trim().is_empty() {
            return Err(OfflineBundleError::InvalidManifest(
                "bundle_id must not be empty".to_string(),
            ));
        }
        if self.model_id.trim().is_empty() {
            return Err(OfflineBundleError::InvalidManifest(
                "model_id must not be empty".to_string(),
            ));
        }
        if self.files.is_empty() {
            return Err(OfflineBundleError::InvalidManifest(
                "bundle must declare files".to_string(),
            ));
        }

        let mut seen = BTreeSet::new();
        let mut has_weight = false;
        let mut has_runtime = false;
        for entry in &self.files {
            let rel = entry.safe_path()?;
            if !seen.insert(rel.clone()) {
                return Err(OfflineBundleError::InvalidManifest(format!(
                    "duplicate bundle path: {rel}"
                )));
            }
            parse_expected_sha256(&entry.sha256, &rel)?;
            if entry.role == BundleFileRole::Weight {
                has_weight = true;
            }
            if entry.role == BundleFileRole::Runtime {
                has_runtime = true;
            }
        }
        if !has_weight || !has_runtime {
            return Err(OfflineBundleError::MissingCriticalArtifacts);
        }
        Ok(())
    }

    /// Verify every declared file (and reject unlisted weight/runtime artifacts).
    pub fn verify(&self, dir: &Path) -> Result<OfflineBundleVerification, OfflineBundleError> {
        self.validate()?;
        let manifest_sha256 = match Self::find_manifest_path(dir) {
            Ok(path) => {
                let bytes = fs::read(&path).map_err(|source| OfflineBundleError::Io {
                    path: path.clone(),
                    source,
                })?;
                hex::encode(Sha256::digest(&bytes))
            }
            Err(_) => hex::encode(Sha256::digest(
                serde_json::to_vec(self)
                    .map_err(|e| OfflineBundleError::InvalidManifest(e.to_string()))?,
            )),
        };
        self.verify_with_manifest_hash(dir, manifest_sha256)
    }

    fn verify_with_manifest_hash(
        &self,
        dir: &Path,
        manifest_sha256: String,
    ) -> Result<OfflineBundleVerification, OfflineBundleError> {
        self.validate()?;
        let mut listed = BTreeSet::new();
        let mut verified_files = 0usize;
        let mut total_bytes = 0u64;
        let mut weight_files = 0usize;
        let mut runtime_files = 0usize;
        let mut verified_digests = std::collections::BTreeMap::new();

        for entry in &self.files {
            let rel = entry.safe_path()?;
            listed.insert(rel.clone());
            let full = dir.join(Path::new(&rel));
            let metadata = match fs::symlink_metadata(&full) {
                Ok(md) => md,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if entry.required || entry.role.must_be_verified() {
                        return Err(OfflineBundleError::MissingFile(rel));
                    }
                    continue;
                }
                Err(source) => return Err(OfflineBundleError::Io { path: full, source }),
            };
            if metadata.file_type().is_symlink() {
                return Err(OfflineBundleError::UnsafePath(format!(
                    "symlink in offline bundle: {rel}"
                )));
            }
            if !metadata.is_file() {
                return Err(OfflineBundleError::InvalidManifest(format!(
                    "expected a regular file at {rel}"
                )));
            }

            let (actual_sha256, actual_size) = sha256_file(&full)?;
            if actual_size != entry.size_bytes {
                return Err(OfflineBundleError::SizeMismatch {
                    path: rel,
                    expected: entry.size_bytes,
                    actual: actual_size,
                });
            }
            let expected_sha256 = entry.sha256.trim().to_ascii_lowercase();
            if actual_sha256 != expected_sha256 {
                return Err(OfflineBundleError::ChecksumMismatch {
                    path: rel,
                    expected: expected_sha256,
                    actual: actual_sha256,
                });
            }

            verified_files += 1;
            total_bytes = total_bytes.saturating_add(actual_size);
            if entry.role == BundleFileRole::Weight || entry.role == BundleFileRole::Drafter {
                weight_files += 1;
            }
            if entry.role == BundleFileRole::Runtime {
                runtime_files += 1;
            }
            verified_digests.insert(rel, actual_sha256);
        }

        reject_unlisted_artifacts(dir, &listed)?;

        Ok(OfflineBundleVerification {
            bundle_id: self.bundle_id.clone(),
            model_id: self.model_id.clone(),
            runtime_format: self.runtime_format,
            verified_files,
            total_bytes,
            weight_files,
            runtime_files,
            manifest_sha256,
            verified_digests,
            network_used: false,
        })
    }

    /// Verify, then copy every pinned file into `target_dir` (USB -> local disk).
    /// No HTTP/DNS call is made at any point.
    pub fn import_into(
        &self,
        source_dir: &Path,
        target_dir: &Path,
    ) -> Result<OfflineBundleVerification, OfflineBundleError> {
        let _verification = verify_offline_bundle(source_dir)?;
        fs::create_dir_all(target_dir).map_err(|source| OfflineBundleError::Io {
            path: target_dir.to_path_buf(),
            source,
        })?;
        for entry in &self.files {
            let rel = entry.safe_path()?;
            let src = source_dir.join(Path::new(&rel));
            let dst = target_dir.join(Path::new(&rel));
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|source| OfflineBundleError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            fs::copy(&src, &dst).map_err(|source| OfflineBundleError::Io {
                path: dst.clone(),
                source,
            })?;
        }
        let manifest_src = Self::find_manifest_path(source_dir)?;
        fs::copy(manifest_src, target_dir.join(DEFAULT_BUNDLE_MANIFEST_FILE)).map_err(
            |source| OfflineBundleError::Io {
                path: target_dir.join(DEFAULT_BUNDLE_MANIFEST_FILE),
                source,
            },
        )?;
        // Re-verify at the destination so a partial/truncated copy is fatal.
        verify_offline_bundle(target_dir)
    }
}

/// Result of a successful offline bundle verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OfflineBundleVerification {
    pub bundle_id: String,
    pub model_id: String,
    pub runtime_format: RuntimeFormat,
    pub verified_files: usize,
    pub total_bytes: u64,
    pub weight_files: usize,
    pub runtime_files: usize,
    /// SHA-256 of the manifest bytes that pinned these digests.
    pub manifest_sha256: String,
    /// Relative path -> verified SHA-256 (all weight/runtime files included).
    pub verified_digests: std::collections::BTreeMap<String, String>,
    /// Always `false`; verification is a local filesystem operation.
    pub network_used: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum OfflineBundleError {
    #[error("offline bundle manifest not found (looked for {0})")]
    ManifestNotFound(PathBuf),
    #[error("failed to read offline bundle manifest {}: {source}", .path.display())]
    ManifestRead {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("invalid offline bundle manifest: {0}")]
    InvalidManifest(String),
    #[error("unsupported offline bundle schema version {found} (expected {expected})")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },
    #[error("unsafe offline bundle path: {0}")]
    UnsafePath(String),
    #[error("missing required offline bundle file: {0}")]
    MissingFile(String),
    #[error("offline bundle checksum mismatch for {path}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    #[error("offline bundle size mismatch for {path}: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        path: String,
        expected: u64,
        actual: u64,
    },
    #[error("unlisted weight/runtime artifact in offline bundle: {0}")]
    UnlistedRuntimeArtifact(String),
    #[error("offline bundle must declare at least one weight file and one runtime file")]
    MissingCriticalArtifacts,
    #[error("offline bundle I/O error at {}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Load a manifest from `dir` and verify every pinned file with SHA-256.
/// Net effect: zero network access; the bundle is importable from a USB folder.
pub fn verify_offline_bundle(
    dir: impl AsRef<Path>,
) -> Result<OfflineBundleVerification, OfflineBundleError> {
    let dir = dir.as_ref();
    let manifest_path = OfflineModelBundle::find_manifest_path(dir)?;
    let manifest_bytes =
        fs::read(&manifest_path).map_err(|source| OfflineBundleError::ManifestRead {
            path: manifest_path.clone(),
            source,
        })?;
    let manifest_sha256 = hex::encode(Sha256::digest(&manifest_bytes));
    let bundle: OfflineModelBundle = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| OfflineBundleError::InvalidManifest(e.to_string()))?;
    bundle.verify_with_manifest_hash(dir, manifest_sha256)
}

fn parse_expected_sha256(raw: &str, path: &str) -> Result<String, OfflineBundleError> {
    let digest = raw.trim().to_ascii_lowercase();
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OfflineBundleError::InvalidManifest(format!(
            "{path} must pin a 64-char hex SHA-256 (got {raw:?})"
        )));
    }
    Ok(digest)
}

fn safe_relative_path(raw: &str) -> Result<String, OfflineBundleError> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains('\0')
        || Path::new(&normalized)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(OfflineBundleError::UnsafePath(raw.to_string()));
    }
    Ok(normalized)
}

fn sha256_file(path: &Path) -> Result<(String, u64), OfflineBundleError> {
    let mut file = File::open(path).map_err(|source| OfflineBundleError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = file
            .read(&mut buf)
            .map_err(|source| OfflineBundleError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        size += read as u64;
    }
    Ok((hex::encode(hasher.finalize()), size))
}

fn is_critical_artifact_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "strata" | "gguf" | "safetensors" | "bin" | "exe" | "dll" | "so" | "dylib"
            )
        })
        .unwrap_or(false)
}

fn reject_unlisted_artifacts(
    root: &Path,
    listed: &BTreeSet<String>,
) -> Result<(), OfflineBundleError> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|source| OfflineBundleError::Io {
            path: dir.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| OfflineBundleError::Io {
                path: dir.clone(),
                source,
            })?;
            let file_type = entry.file_type().map_err(|source| OfflineBundleError::Io {
                path: entry.path(),
                source,
            })?;
            if file_type.is_symlink() {
                return Err(OfflineBundleError::UnsafePath(format!(
                    "symlink in offline bundle: {}",
                    entry.path().display()
                )));
            }
            if file_type.is_dir() {
                stack.push(entry.path());
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(root)
                .unwrap_or(&entry.path())
                .to_string_lossy()
                .replace('\\', "/");
            if listed.contains(&rel) {
                continue;
            }
            if is_critical_artifact_extension(&entry.path()) {
                return Err(OfflineBundleError::UnlistedRuntimeArtifact(rel));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Startup health: zero host experts + verified context window
// ---------------------------------------------------------------------------

/// Result of a local-runtime startup health check.
///
/// Aliased as `StartupHealthCheck` for callers that prefer the imperative name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupHealthReport {
    pub healthy: bool,
    pub reported_context_window: i64,
    pub requested_context_window: i64,
    pub host_offloaded_experts: u32,
    pub violations: Vec<String>,
}

/// Alias kept for the `StartupHealthCheck` interface name in the work contract.
pub type StartupHealthCheck = StartupHealthReport;

impl StartupHealthReport {
    /// Compute a report without failing (useful for UI diagnostics).
    pub fn evaluate(reported_ctx: i64, requested_ctx: i64, host_offloaded_experts: u32) -> Self {
        let mut violations = Vec::new();
        if requested_ctx <= 0 {
            violations.push(format!(
                "requested_context_window must be positive (got {requested_ctx})"
            ));
        }
        if reported_ctx < 1 {
            violations.push(format!(
                "reported_context_window must be positive (got {reported_ctx})"
            ));
        } else if reported_ctx < requested_ctx {
            violations.push(format!(
                "reported context window {reported_ctx} is smaller than requested {requested_ctx} (silent truncation)"
            ));
        }
        if host_offloaded_experts != 0 {
            violations.push(format!(
                "host_offloaded_experts must be 0 (got {host_offloaded_experts}; experts on host RAM)"
            ));
        }
        let healthy = violations.is_empty();
        Self {
            healthy,
            reported_context_window: reported_ctx,
            requested_context_window: requested_ctx,
            host_offloaded_experts,
            violations,
        }
    }

    /// Assert health, returning a detailed error listing every violation.
    pub fn verify(
        reported_ctx: i64,
        requested_ctx: i64,
        host_offloaded_experts: u32,
    ) -> Result<Self, StartupHealthError> {
        let report = Self::evaluate(reported_ctx, requested_ctx, host_offloaded_experts);
        if report.healthy {
            Ok(report)
        } else {
            Err(StartupHealthError {
                violations: report.violations,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("local AI startup health check failed: {}", .violations.join("; "))]
pub struct StartupHealthError {
    pub violations: Vec<String>,
}

/// Fail-closed startup assertion: no host-offloaded experts and no context truncation.
pub fn verify_startup_health(
    reported_ctx: i64,
    requested_ctx: i64,
    host_offloaded_experts: u32,
) -> Result<StartupHealthReport, StartupHealthError> {
    StartupHealthReport::verify(reported_ctx, requested_ctx, host_offloaded_experts)
}

// ---------------------------------------------------------------------------
// Conservative serving settings + performance validation
// ---------------------------------------------------------------------------

/// Context used below 10 GB of VRAM.
pub const CONSERVATIVE_CONTEXT_SMALL: i64 = 32_768;
/// Context used by 10-12 GB cards.
pub const CONSERVATIVE_CONTEXT_MEDIUM: i64 = 65_536;
/// Context used by 12-14.5 GB cards.
pub const CONSERVATIVE_CONTEXT_LARGE: i64 = 131_072;
/// Context used by 14.5 GB+ cards (an RTX 4060 Ti 16 GB holds 256K
/// `nvfp4` at 140.7 tok/s with the Dec 7/8 MTP head).
pub const CONSERVATIVE_CONTEXT_MAX: i64 = 262_144;

/// Hard floor/ceiling for any measured recommendation.
pub const SERVING_CONTEXT_FLOOR: i64 = 8_192;
pub const SERVING_CONTEXT_CEILING: i64 = 262_144;

/// Lowest compute capability that has native FP4 tensor throughput: Ampere
/// (SM 8.0) and newer run PolyStrata's `nvfp4` KV cache.
pub const NVFP4_MIN_COMPUTE: (u32, u32) = (8, 0);

/// Effective floor for `q8_0` fallback contexts: halving in
/// [`ServeSettings::with_compute`] never drops below 16,384 tokens (which is
/// itself `>= SERVING_CONTEXT_FLOOR`).
pub const Q8_0_CONTEXT_FLOOR: i64 = 16_384;

/// Legacy-engine context tiers: 16K below 10 GB, 32K from 10 GB, and 64K
/// from the balanced tier up. The legacy engines cap at 64K, so the large
/// PolyStrata tiers (128K/256K) never apply here.
pub const LEGACY_CONTEXT_SMALL: i64 = 16_384;
/// Legacy-engine context for 10-11.8 GB cards.
pub const LEGACY_CONTEXT_MEDIUM: i64 = 32_768;
/// Legacy-engine context ceiling for 11.8 GB+ cards (never above this).
pub const LEGACY_CONTEXT_LARGE: i64 = 65_536;
/// Hard cap for any legacy-engine context.
pub const LEGACY_CONTEXT_MAX: i64 = LEGACY_CONTEXT_LARGE;

/// KV cache format for this GPU's compute capability.
///
/// `nvfp4` on SM 8.0+ (Ampere / Ada / Blackwell); `q8_0` on Turing and older,
/// and whenever the capability is unknown (an unreadable `nvidia-smi` must
/// never risk an engine that cannot start).
///
/// `strata-poly.exe --help` explicitly specifies `nvfp4` for CUDA SM80+:
/// FP4 kernels exist only from Ampere (SM 8.0) upward, so below that —
/// and whenever the compute capability cannot be read — the engine must
/// be started on `q8_0` instead.
pub fn kv_format_for_compute(compute_cap: Option<&str>) -> &'static str {
    let compute = compute_cap.and_then(crate::local_ai::managed::parse_compute_cap);
    match compute {
        Some(compute) if compute >= NVFP4_MIN_COMPUTE => "nvfp4",
        _ => "q8_0",
    }
}

/// A benchmark below this is not a usable Local AI answer speed.
pub const PERFORMANCE_MIN_TOKENS_PER_SECOND: f64 = 1.0;
/// A first token slower than this is not a usable interactive experience.
pub const PERFORMANCE_MAX_FIRST_TOKEN_MS: f64 = 30_000.0;

/// Runtime settings for one engine start. The conservative default is plain
/// decoding (no MTP) at a context the card holds; a cached real measurement may
/// raise the context or turn MTP on (never both without evidence).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServeSettings {
    pub max_context: i64,
    pub kv_format: &'static str,
    pub parallel: u32,
    pub mtp_enabled: bool,
}

impl ServeSettings {
    /// The PolyStrata preset: the card's tier context, `nvfp4` KV, and the
    /// baked-in MTP head on by default (44.5 MiB, +2x decode, 0 VRAM pressure).
    pub fn conservative(vram_mib: u64, mtp_available: bool) -> Self {
        let max_context = if vram_mib < 10_000 {
            CONSERVATIVE_CONTEXT_SMALL
        } else if vram_mib < 11_800 {
            CONSERVATIVE_CONTEXT_MEDIUM
        } else if vram_mib < 14_500 {
            CONSERVATIVE_CONTEXT_LARGE
        } else {
            CONSERVATIVE_CONTEXT_MAX
        };
        Self {
            max_context,
            kv_format: "nvfp4",
            parallel: 1,
            mtp_enabled: mtp_available,
        }
    }

    /// Legacy-engine context for a VRAM size: the conservative tiers halved
    /// (16K / 32K / 64K), capped at [`LEGACY_CONTEXT_MAX`]. The first two
    /// breakpoints match [`ServeSettings::conservative`]; 11.8 GB+ stays at
    /// the 64K legacy ceiling instead of growing to 128K/256K.
    fn legacy_context(vram_mib: u64) -> i64 {
        if vram_mib < 10_000 {
            LEGACY_CONTEXT_SMALL
        } else if vram_mib < 11_800 {
            LEGACY_CONTEXT_MEDIUM
        } else {
            LEGACY_CONTEXT_LARGE
        }
    }

    /// Legacy Inkling preset (`strata-inkling.exe`, v0.1.4 layout): `int8`
    /// KV and a conservative 16K/32K/64K tier by VRAM (never `nvfp4`, never
    /// 128K/256K). Inkling has no MTP head, so MTP is always off.
    pub fn legacy_inkling(vram_mib: u64) -> Self {
        Self {
            max_context: Self::legacy_context(vram_mib),
            kv_format: "int8",
            parallel: 1,
            mtp_enabled: false,
        }
    }

    /// Legacy Qwen4 preset (`strata-q4-lite.exe`): `int8` KV and a
    /// conservative 16K/32K/64K tier by VRAM (never `nvfp4`, never
    /// 128K/256K). MTP follows `mtp_available`.
    pub fn legacy_qwen4(vram_mib: u64, mtp_available: bool) -> Self {
        Self {
            max_context: Self::legacy_context(vram_mib),
            kv_format: "int8",
            parallel: 1,
            mtp_enabled: mtp_available,
        }
    }

    /// Downgrade `nvfp4` to `q8_0` when this GPU cannot run FP4 kernels.
    ///
    /// `q8_0` KV rows are substantially larger than `nvfp4`, so a fallback
    /// also halves the context (clamped at `>= SERVING_CONTEXT_FLOOR`,
    /// effectively 16,384): an 8 GB Turing card runs 16K `q8_0` instead of
    /// OOMing at 32K, a 10 GB card 32K, 12 GB 64K, and 16 GB 128K. SM 8.0+
    /// keeps the full `nvfp4` tiers unchanged.
    pub fn with_compute(mut self, compute_cap: Option<&str>) -> Self {
        self.kv_format = kv_format_for_compute(compute_cap);
        if self.kv_format == "q8_0" {
            self.max_context = (self.max_context / 2)
                .max(SERVING_CONTEXT_FLOOR)
                .max(Q8_0_CONTEXT_FLOOR);
        }
        self
    }

    /// Clamp an arbitrary (e.g. measured) setting into the supported envelope.
    pub fn clamped(mut self, mtp_available: bool) -> Self {
        self.max_context = self
            .max_context
            .clamp(SERVING_CONTEXT_FLOOR, SERVING_CONTEXT_CEILING);
        self.parallel = 1;
        self.mtp_enabled = self.mtp_enabled && mtp_available;
        self
    }
}

/// Result of a real generation measurement (readiness or benchmark).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerformanceReport {
    pub tokens: u32,
    pub seconds: f64,
    pub tokens_per_second: f64,
    pub first_token_ms: f64,
    pub sampled_at: String,
}

impl PerformanceReport {
    pub fn from_measurement(tokens: u32, seconds: f64, first_token_ms: f64) -> Self {
        let seconds = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.001
        };
        let first_token_ms = if first_token_ms.is_finite() && first_token_ms >= 0.0 {
            first_token_ms
        } else {
            seconds * 1000.0
        };
        Self {
            tokens,
            seconds,
            tokens_per_second: f64::from(tokens) / seconds,
            first_token_ms,
            sampled_at: chrono::Utc::now().to_rfc3339(),
        }
    }

    /// Safe performance gate for a validation hook: never fatal, never
    /// reconfigures anything by itself.
    pub fn meets_floor(&self) -> bool {
        self.tokens >= 1
            && self.tokens_per_second.is_finite()
            && self.tokens_per_second >= PERFORMANCE_MIN_TOKENS_PER_SECOND
            && self.first_token_ms.is_finite()
            && self.first_token_ms <= PERFORMANCE_MAX_FIRST_TOKEN_MS
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempBundleDir {
        path: PathBuf,
    }

    impl TempBundleDir {
        fn new(tag: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "kotoba-offline-bundle-{tag}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp bundle dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn write(&self, rel: &str, bytes: &[u8]) -> OfflineBundleFile {
            let dest = self.path().join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).expect("parent dir");
            }
            fs::write(&dest, bytes).expect("write bundle file");
            OfflineBundleFile::new(
                rel,
                hex::encode(Sha256::digest(bytes)),
                bytes.len() as u64,
                role_for(rel),
            )
        }
    }

    impl Drop for TempBundleDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn role_for(rel: &str) -> BundleFileRole {
        let lower = rel.to_ascii_lowercase();
        if lower.ends_with(".gguf") || lower.ends_with(".strata") {
            BundleFileRole::Weight
        } else if lower.ends_with(".safetensors") {
            BundleFileRole::Drafter
        } else if lower.ends_with(".exe") || lower.ends_with(".dll") {
            BundleFileRole::Runtime
        } else {
            BundleFileRole::Config
        }
    }

    fn sample_bundle(dir: &TempBundleDir) -> OfflineModelBundle {
        let weight = dir.write(
            "weights/Inkling-2-Mini-SQ-10.strata",
            b"fake-but-checksum-pinned-weight-bytes",
        );
        let drafter = dir.write("weights/dflash2.safetensors", b"draft-weights");
        let engine = dir.write("runtime/strata-inkling.exe", b"engine-binary");
        let tokenizer = dir.write("tokenizer/tokenizer.json", b"{}");
        let mut bundle = OfflineModelBundle::new(
            "inkling2-offline-v1",
            "inkling-2-mini-sq-10",
            RuntimeFormat::Strata,
            vec![weight, drafter, engine, tokenizer],
        );
        bundle.vram_profile = Some(VramProfile::Balanced64k);
        bundle.thinking_effort = Some(ThinkingEffort::High);
        bundle.dflash2_mode = Some(DFlash2Mode::Auto);
        bundle
    }

    #[test]
    fn vram_profiles_match_benchmarked_tiers_and_legacy_ids() {
        let small = VramProfile::from_vram_mib(7_800);
        assert_eq!(small, VramProfile::Compact8Gb);
        assert_eq!(small.max_context(), 32_768);
        assert_eq!(VramProfile::from_vram_mib(9_999), small);
        let compact = VramProfile::from_vram_mib(10_240);
        assert_eq!(compact, VramProfile::Compact10Gb);
        assert_eq!(compact.id(), "compact_10gb");
        assert_eq!(compact.max_context(), 65_536);
        assert_eq!(compact.kv_format(), "nvfp4");
        assert_eq!(compact.kv_offload(), "off");
        assert_eq!(compact.vram_experts_gb(), "4.5");

        let balanced = VramProfile::from_vram_mib(12_288);
        assert_eq!(balanced, VramProfile::Balanced64k);
        assert_eq!(balanced.max_context(), 131_072);
        assert_eq!(balanced.kv_format(), "nvfp4");
        assert_eq!(balanced.vram_experts_gb(), "6.0");

        let fast = VramProfile::from_vram_mib(16_380);
        assert_eq!(fast, VramProfile::Fast112k);
        assert_eq!(fast.kv_format(), "nvfp4");
        assert_eq!(fast.max_context(), 262_144);
        assert_eq!(fast.vram_experts_gb(), "8.6");

        // Existing public TuningProfile ids are untouched.
        assert_eq!(compact.to_tuning_profile().id, "compact_32k");
        assert_eq!(balanced.to_tuning_profile().id, "balanced_64k");
        assert_eq!(fast.to_tuning_profile().id, "fast_112k");
        assert_eq!(
            VramProfile::from_tuning_profile(&compact.to_tuning_profile()),
            Some(compact)
        );
        assert_eq!(VramProfile::from_vram_gb(12.0), VramProfile::Balanced64k);
        assert_eq!(VramProfile::from_vram_gb(f64::NAN), VramProfile::Compact8Gb);
    }

    #[test]
    fn vram_profile_wire_formats_are_stable() {
        for (profile, wire) in [
            (VramProfile::Compact8Gb, "compact_8gb"),
            (VramProfile::Compact10Gb, "compact_10gb"),
            (VramProfile::Balanced64k, "balanced_64k"),
            (VramProfile::Fast112k, "fast_112k"),
        ] {
            assert_eq!(
                serde_json::to_string(&profile).unwrap(),
                format!("\"{wire}\"")
            );
            assert_eq!(
                serde_json::from_str::<VramProfile>(&format!("\"{wire}\"")).unwrap(),
                profile
            );
        }
        assert_eq!(RuntimeFormat::Strata.extension(), ".strata");
        assert_eq!(
            RuntimeFormat::from_path(Path::new("model.GGUF")),
            Some(RuntimeFormat::LlamaCppGguf)
        );
        assert_eq!(RuntimeFormat::from_path(Path::new("model.txt")), None);
    }

    #[test]
    fn thinking_effort_parses_and_maps_to_budgets() {
        assert_eq!(ThinkingEffort::parse(" LOW "), Some(ThinkingEffort::Low));
        assert_eq!(ThinkingEffort::parse("max"), Some(ThinkingEffort::High));
        assert_eq!(ThinkingEffort::parse("nonsense"), None);
        assert!(
            ThinkingEffort::Low.thinking_token_budget()
                < ThinkingEffort::Medium.thinking_token_budget()
        );
        assert!(
            ThinkingEffort::Medium.thinking_token_budget()
                < ThinkingEffort::High.thinking_token_budget()
        );
        assert_eq!(
            serde_json::to_string(&ThinkingEffort::Medium).unwrap(),
            "\"medium\""
        );
    }

    #[test]
    fn dflash2_auto_off_for_prose_on_for_bursts_and_vram_gated() {
        // Auto: prose off, structured/tool/code on when VRAM permits.
        assert!(!select_dflash2_enabled(
            DFlash2Mode::Auto,
            TaskKind::LongFormProse,
            16.0
        ));
        assert!(!select_dflash2_enabled(
            DFlash2Mode::Auto,
            TaskKind::General,
            16.0
        ));
        for kind in [
            TaskKind::StructuredJson,
            TaskKind::ToolBurst,
            TaskKind::Code,
        ] {
            assert!(select_dflash2_enabled(DFlash2Mode::Auto, kind, 12.0));
            // Small or invalid VRAM never enables auto drafting.
            assert!(!select_dflash2_enabled(DFlash2Mode::Auto, kind, 8.0));
            assert!(!select_dflash2_enabled(DFlash2Mode::Auto, kind, f64::NAN));
        }
        // Explicit modes.
        assert!(!select_dflash2_enabled(
            DFlash2Mode::ForceOff,
            TaskKind::ToolBurst,
            24.0
        ));
        assert!(select_dflash2_enabled(
            DFlash2Mode::ForceOn,
            TaskKind::LongFormProse,
            10.0
        ));
        assert!(!select_dflash2_enabled(
            DFlash2Mode::ForceOn,
            TaskKind::ToolBurst,
            9.9
        ));
        assert_eq!(DFlash2Mode::parse("force-off"), Some(DFlash2Mode::ForceOff));
        assert_eq!(TaskKind::parse("tool burst"), Some(TaskKind::ToolBurst));
        assert_eq!(
            serde_json::to_string(&DFlash2Mode::ForceOn).unwrap(),
            "\"force_on\""
        );
    }

    #[test]
    fn offline_bundle_verifies_all_pinned_files_without_network() {
        let dir = TempBundleDir::new("happy");
        let bundle = sample_bundle(&dir);
        bundle.write_manifest(dir.path()).expect("manifest written");

        let report = verify_offline_bundle(dir.path()).expect("bundle verifies");
        assert!(!report.network_used);
        assert_eq!(report.verified_files, 4);
        assert_eq!(report.weight_files, 2);
        assert_eq!(report.runtime_files, 1);
        assert_eq!(report.bundle_id, "inkling2-offline-v1");
        assert_eq!(report.runtime_format, RuntimeFormat::Strata);
        assert_eq!(report.manifest_sha256.len(), 64);
        assert_eq!(
            report
                .verified_digests
                .get("weights/Inkling-2-Mini-SQ-10.strata")
                .map(String::as_str),
            Some(bundle.files[0].sha256.as_str())
        );
        assert!(report.total_bytes > 0);
    }

    #[test]
    fn offline_bundle_detects_tampered_weights_and_sizes() {
        let dir = TempBundleDir::new("tamper");
        let bundle = sample_bundle(&dir);
        bundle.write_manifest(dir.path()).expect("manifest written");

        let weight_path = dir.path().join("weights/Inkling-2-Mini-SQ-10.strata");
        let mut tampered = fs::read(&weight_path).expect("read original weight");
        tampered[0] ^= 0xff; // same byte length, different SHA-256
        fs::write(&weight_path, &tampered).expect("tamper file");
        let err = verify_offline_bundle(dir.path()).expect_err("hash mismatch must fail");
        assert!(
            matches!(err, OfflineBundleError::ChecksumMismatch { ref path, .. } if path == "weights/Inkling-2-Mini-SQ-10.strata"),
            "unexpected error: {err}"
        );

        // Repair hash, then break the pinned size.
        let weight_bytes = fs::read(&weight_path).unwrap();
        let mut fixed = bundle.clone();
        fixed.files[0].sha256 = hex::encode(Sha256::digest(&weight_bytes));
        fixed.files[0].size_bytes = weight_bytes.len() as u64 + 1;
        fixed.write_manifest(dir.path()).unwrap();
        let err = verify_offline_bundle(dir.path()).expect_err("size mismatch must fail");
        assert!(matches!(err, OfflineBundleError::SizeMismatch { .. }));
    }

    #[test]
    fn offline_bundle_rejects_missing_unlisted_and_unsafe_files() {
        let dir = TempBundleDir::new("missing");
        let bundle = sample_bundle(&dir);
        bundle.write_manifest(dir.path()).unwrap();
        fs::remove_file(dir.path().join("weights/dflash2.safetensors")).unwrap();
        assert!(matches!(
            verify_offline_bundle(dir.path()),
            Err(OfflineBundleError::MissingFile(_))
        ));

        let dir2 = TempBundleDir::new("unlisted");
        let bundle2 = sample_bundle(&dir2);
        bundle2.write_manifest(dir2.path()).unwrap();
        fs::write(
            dir2.path().join("weights/extra-unverified.gguf"),
            b"smuggled",
        )
        .unwrap();
        assert!(matches!(
            verify_offline_bundle(dir2.path()),
            Err(OfflineBundleError::UnlistedRuntimeArtifact(_))
        ));

        let dir3 = TempBundleDir::new("unsafe");
        let mut bundle3 = sample_bundle(&dir3);
        bundle3.files[0].path = "../escape.strata".to_string();
        bundle3.write_manifest(dir3.path()).unwrap();
        assert!(matches!(
            verify_offline_bundle(dir3.path()),
            Err(OfflineBundleError::UnsafePath(_))
        ));
    }

    #[test]
    fn offline_bundle_manifest_checks_schema_roles_and_duplicates() {
        let dir = TempBundleDir::new("schema");
        let weight = dir.write("model.gguf", b"gguf-weight");
        let mut bundle = OfflineModelBundle::new(
            "b",
            "m",
            RuntimeFormat::LlamaCppGguf,
            vec![weight.clone(), weight.clone()],
        );
        bundle.files[1].role = BundleFileRole::Runtime;
        assert!(matches!(
            bundle.validate(),
            Err(OfflineBundleError::InvalidManifest(ref msg)) if msg.contains("duplicate")
        ));

        bundle.files.truncate(1);
        bundle.files.push(OfflineBundleFile::new(
            "runtime/engine.exe",
            hex::encode(Sha256::digest(b"engine")),
            6,
            BundleFileRole::Runtime,
        ));
        assert!(bundle.validate().is_ok());

        bundle.schema_version = 99;
        assert!(matches!(
            bundle.validate(),
            Err(OfflineBundleError::UnsupportedSchemaVersion { .. })
        ));
        bundle.schema_version = OFFLINE_BUNDLE_SCHEMA_VERSION;
        bundle.files[0].sha256 = "deadbeef".to_string();
        assert!(matches!(
            bundle.validate(),
            Err(OfflineBundleError::InvalidManifest(_))
        ));
    }

    #[test]
    fn offline_bundle_import_copies_and_reverifies_locally() {
        let usb = TempBundleDir::new("usb");
        let bundle = sample_bundle(&usb);
        bundle.write_manifest(usb.path()).unwrap();
        let target = TempBundleDir::new("imported");
        fs::remove_dir_all(target.path()).unwrap(); // import_into creates it

        let report = bundle
            .import_into(usb.path(), target.path())
            .expect("offline import succeeds");
        assert_eq!(report.verified_files, 4);
        assert!(!report.network_used);
        assert!(target
            .path()
            .join("weights/Inkling-2-Mini-SQ-10.strata")
            .is_file());
        assert!(target.path().join(DEFAULT_BUNDLE_MANIFEST_FILE).is_file());
        assert_eq!(verify_offline_bundle(target.path()).unwrap(), report);

        // Truncating a copied weight is caught by the destination re-verification.
        fs::write(
            target.path().join("weights/Inkling-2-Mini-SQ-10.strata"),
            b"short",
        )
        .unwrap();
        assert!(matches!(
            verify_offline_bundle(target.path()),
            Err(OfflineBundleError::SizeMismatch { .. })
                | Err(OfflineBundleError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn startup_health_requires_zero_host_experts_and_full_context() {
        let ok = verify_startup_health(65_536, 65_536, 0).expect("healthy startup");
        assert!(ok.healthy);
        assert!(ok.violations.is_empty());
        assert_eq!(ok.host_offloaded_experts, 0);

        // Reported context may exceed the request, but never fall short.
        assert!(verify_startup_health(114_688, 65_536, 0).is_ok());

        let truncated = verify_startup_health(32_768, 65_536, 0).expect_err("truncation");
        assert!(truncated.violations.iter().any(|v| v.contains("context")));

        let host_experts = verify_startup_health(65_536, 65_536, 3).expect_err("host experts");
        assert!(host_experts
            .violations
            .iter()
            .any(|v| v.contains("host_offloaded_experts")));

        let both = verify_startup_health(32_768, 65_536, 7).expect_err("both violations");
        assert_eq!(both.violations.len(), 2);

        // Invalid values fail closed rather than being silently accepted.
        assert!(verify_startup_health(0, 65_536, 0).is_err());
        assert!(verify_startup_health(65_536, 0, 0).is_err());

        let checked: StartupHealthCheck = StartupHealthReport::evaluate(65_536, 65_536, 0);
        assert!(checked.healthy);
    }

    #[test]
    fn conservative_serving_is_plain_and_scales_with_vram() {
        let small = ServeSettings::conservative(8_192, true);
        assert_eq!(small.max_context, 32_768);
        assert!(
            small.mtp_enabled,
            "PolyStrata defaults MTP on when available (44.5 MiB Q4 head)"
        );
        assert_eq!(small.kv_format, "nvfp4");
        assert_eq!(small.parallel, 1);

        let small_no_mtp = ServeSettings::conservative(8_192, false);
        assert!(!small_no_mtp.mtp_enabled);

        let medium = ServeSettings::conservative(10_240, true);
        assert_eq!(medium.max_context, 65_536);
        let balanced = ServeSettings::conservative(12_288, true);
        assert_eq!(balanced.max_context, 131_072);
        let large = ServeSettings::conservative(16_380, true);
        assert_eq!(
            large.max_context, 262_144,
            "validated RTX 4060 Ti 16 GB: PolyStrata 256K nvfp4 + Dec 7 MTP"
        );

        // A measured setting is clamped; MTP requires the sidecar to exist.
        let measured = ServeSettings {
            max_context: 4_096,
            kv_format: "int8",
            parallel: 8,
            mtp_enabled: true,
        }
        .clamped(false);
        assert_eq!(measured.max_context, SERVING_CONTEXT_FLOOR);
        assert_eq!(measured.parallel, 1);
        assert!(!measured.mtp_enabled);
        assert!(
            ServeSettings {
                max_context: 1_048_576,
                kv_format: "int8",
                parallel: 1,
                mtp_enabled: false,
            }
            .clamped(true)
            .max_context
                == SERVING_CONTEXT_CEILING
        );
    }

    #[test]
    fn with_compute_halves_context_on_turing_and_unknown_cap() {
        // Turing (SM 7.5) must fall back to `q8_0` at half the `nvfp4` tier:
        // 8 GB -> 16K (not OOM at 32K), 10 GB -> 32K, 12 GB -> 64K, 16 GB -> 128K.
        for (vram_mib, expected) in [
            (8_192u64, 16_384i64),
            (10_240, 32_768),
            (12_288, 65_536),
            (16_380, 131_072),
        ] {
            let turing = ServeSettings::conservative(vram_mib, true).with_compute(Some("7.5"));
            assert_eq!(turing.kv_format, "q8_0", "vram={vram_mib}");
            assert_eq!(turing.max_context, expected, "vram={vram_mib}");
        }

        // Unknown / unreadable compute capability takes the same safe path.
        for unknown in [None, Some("not-a-number"), Some("7.0"), Some("6.1")] {
            let fallback = ServeSettings::conservative(8_192, true).with_compute(unknown);
            assert_eq!(fallback.kv_format, "q8_0", "compute={unknown:?}");
            assert_eq!(fallback.max_context, 16_384, "compute={unknown:?}");
        }

        // Halving never drops below the 16,384 floor (>= SERVING_CONTEXT_FLOOR).
        let floored = ServeSettings {
            max_context: 16_384,
            kv_format: "nvfp4",
            parallel: 1,
            mtp_enabled: true,
        }
        .with_compute(Some("7.5"));
        assert_eq!(floored.kv_format, "q8_0");
        assert_eq!(floored.max_context, Q8_0_CONTEXT_FLOOR);
        assert!(floored.max_context >= SERVING_CONTEXT_FLOOR);
    }

    #[test]
    fn with_compute_keeps_full_nvfp4_tiers_on_sm80_plus() {
        for cap in ["8.0", "8.6", "8.9", "12.0"] {
            let small = ServeSettings::conservative(8_192, true).with_compute(Some(cap));
            assert_eq!(small.kv_format, "nvfp4", "cap={cap}");
            assert_eq!(small.max_context, 32_768, "cap={cap}");

            let large = ServeSettings::conservative(16_380, true).with_compute(Some(cap));
            assert_eq!(large.kv_format, "nvfp4", "cap={cap}");
            assert_eq!(large.max_context, 262_144, "cap={cap}");
        }
    }

    #[test]
    fn legacy_presets_use_int8_and_capped_context_tiers() {
        // 16K / 32K / 64K tiers by VRAM, `int8` KV, single slot.
        for (vram_mib, expected) in [
            (0u64, 16_384i64),
            (8_192, 16_384),
            (10_240, 32_768),
            (12_288, 65_536),
            (16_380, 65_536),
            (32_768, 65_536),
        ] {
            let inkling = ServeSettings::legacy_inkling(vram_mib);
            assert_eq!(inkling.kv_format, "int8", "vram={vram_mib}");
            assert_eq!(inkling.max_context, expected, "vram={vram_mib}");
            assert_eq!(inkling.parallel, 1);
            assert!(!inkling.mtp_enabled, "Inkling has no MTP head");

            let qwen4 = ServeSettings::legacy_qwen4(vram_mib, true);
            assert_eq!(qwen4.kv_format, "int8", "vram={vram_mib}");
            assert_eq!(qwen4.max_context, expected, "vram={vram_mib}");
            assert_eq!(qwen4.parallel, 1);
            assert!(qwen4.mtp_enabled);
        }

        // Legacy Qwen4 MTP follows availability; Inkling never enables it.
        assert!(!ServeSettings::legacy_qwen4(16_380, false).mtp_enabled);
        assert!(!ServeSettings::legacy_inkling(16_380).mtp_enabled);

        // At no VRAM size may a legacy preset reach `nvfp4` or 128K+.
        for vram_mib in [
            0u64, 4_096, 8_192, 10_000, 11_800, 14_500, 16_380, 24_576, 65_536,
        ] {
            for settings in [
                ServeSettings::legacy_inkling(vram_mib),
                ServeSettings::legacy_qwen4(vram_mib, true),
            ] {
                assert_eq!(settings.kv_format, "int8", "vram={vram_mib}");
                assert_ne!(settings.kv_format, "nvfp4");
                assert!(
                    settings.max_context >= 16_384 && settings.max_context <= LEGACY_CONTEXT_MAX,
                    "vram={vram_mib} ctx={}",
                    settings.max_context
                );
                assert_ne!(settings.max_context, 262_144);
            }
        }
    }

    #[test]
    fn performance_reports_are_bounded_and_have_a_safe_floor() {
        let report = PerformanceReport::from_measurement(700, 10.0, 169.0);
        assert!((report.tokens_per_second - 70.0).abs() < 1e-9);
        assert_eq!(report.first_token_ms, 169.0);
        assert!(report.meets_floor());

        // Degenerate measurements never divide by zero or declare success.
        let empty = PerformanceReport::from_measurement(0, 0.0, -1.0);
        assert!(!empty.meets_floor());
        assert!(empty.seconds > 0.0);
        assert!(empty.first_token_ms >= 0.0);

        let slow = PerformanceReport::from_measurement(5, 10.0, 60_000.0);
        assert!(!slow.meets_floor());
    }
}
