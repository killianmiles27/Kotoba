//! Versioned managed runtime store, pinned artifact table, upgrade planning,
//! and resumable SHA-256-verified download helpers for Built-in Local AI.
//!
//! Everything here is local-only: the helpers read and write files on disk and
//! never open a socket. The streaming HTTP loop lives in `local_ai::mod` and
//! uses the pure helpers in this module for resume decisions, size/SHA checks,
//! free-space checks, and atomic complete-pair adoption.
//!
//! Layout (under `%LOCALAPPDATA%\kotoba\local-ai\`):
//!
//! ```text
//! runtime\
//!   state.json                 <- atomic active/previous pointers
//!   0.2.20-poly.12-cuda13\     <- complete pair (control\ + engine\ + runtime-pair.json)
//!   0.2.20-poly.12-cuda12\
//! qwen4-model\                 <- shared weights; preserved across runtime updates
//! qwen4-tokenizer\
//! .staging\<id>\               <- downloads and extraction scratch
//! ```
//!
//! A pair directory only becomes active after every file is present: the pair
//! manifest is written last inside the staging directory and the whole
//! directory is renamed into `runtime\` in one step. `state.json` is then
//! replaced atomically, so a crash at any point leaves the previous complete
//! pair active.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// ---------------------------------------------------------------------------
// Versions and layout
// ---------------------------------------------------------------------------

/// Upstream Strata Control version this build pins (`strata-control`).
pub const UPSTREAM_RUNTIME_VERSION: &str = "0.1.77";
/// Kotoba's managed runtime revision: PolyStrata `0.2.20-poly.12` (CUDA 13,
/// SM 75..120, driver floor 580.65) beside Strata Control `0.1.77`, the GGUF
/// `Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS` weights with the Dec 7/8 `blk.40` MTP head
/// baked in, and the `mmproj-BF16` vision projector.
pub const MANAGED_RUNTIME_VERSION: &str = "0.2.20-poly.12";
/// Schema of `runtime/state.json` and `runtime/<pair>/runtime-pair.json`.
pub const RUNTIME_STATE_SCHEMA: u32 = 1;

pub const RUNTIME_DIR: &str = "runtime";
pub const STAGING_DIR: &str = ".staging";
pub const STATE_FILE: &str = "state.json";
pub const PAIR_MANIFEST_FILE: &str = "runtime-pair.json";
pub const CONTROL_SUBDIR: &str = "control";
pub const ENGINE_SUBDIR: &str = "engine";
/// Primary engine binary: PolyStrata's GGUF engine (CUDA 13).
pub const ENGINE_EXE_NAME: &str = "strata-poly.exe";
/// The `strata-q4-lite` engine: the CUDA 12 package's engine and the
/// `.strata`-weights fallback PolyStrata ships beside its own binaries.
pub const LEGACY_QWEN4_ENGINE_EXE: &str = "strata-q4-lite.exe";
/// Every engine binary a complete pair may carry, in preference order.
pub const ENGINE_EXE_CANDIDATES: &[&str] = &[ENGINE_EXE_NAME, LEGACY_QWEN4_ENGINE_EXE];
/// The on-demand picture reader PolyStrata ships beside `strata-poly.exe`.
pub const VISION_EXE_NAME: &str = "strata-vision.exe";
/// Control's English draft vocabulary, passed with `--draft-vocab-file`.
pub const DRAFT_VOCAB_FILE: &str = "draft_vocab_en.bin";
pub const LEGACY_ENGINE_SUBDIR: &str = "qwen4-engine";
pub const LEGACY_INKLING_ENGINE_SUBDIR: &str = "inkling-engine";
pub const LEGACY_INKLING_ENGINE_EXE: &str = "strata-inkling.exe";
pub const MODEL_SUBDIR: &str = "qwen4-model";
pub const TOKENIZER_SUBDIR: &str = "qwen4-tokenizer";
pub const LEGACY_INKLING_MODEL_SUBDIR: &str = "inkling-model";
/// Shard 1 of the pinned GGUF build: the trunk, with the Dec 7/8 `blk.40` MTP
/// head baked in.
pub const WEIGHTS_FILE_NAME: &str = "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf";
/// Shard 2 of the pinned GGUF build. PolyStrata loads it from the same folder
/// as shard 1, so the file name has to keep the `00002-of-00002` suffix.
pub const PLE_SHARD_FILE_NAME: &str = "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00002-of-00002.gguf";
/// Legacy `.strata` trunk that `strata-q4-lite.exe` loads (the CUDA 12
/// package's only supported weight family).
pub const LEGACY_WEIGHTS_FILE_NAME: &str = "Qwen4-35B-A3B-Compact.strata";
/// Vision projector: the on-demand picture reader's encoder.
pub const MMPROJ_FILE_NAME: &str = "mmproj-BF16.gguf";
pub const LEGACY_INKLING_WEIGHTS_NAME: &str = "Inkling-2-Mini-SQ-10.strata";
/// Local MTP name for the legacy `.strata` builds Control pins
/// (`qwen4_family.MTP_FILE`); the remote file is the corrected PTQ revision.
pub const MTP_FILE_NAME: &str = "Qwen4-35B-A3B-MTP.strata";

/// Bytes of the pinned PolyStrata engine binaries (CUDA 13 build). Used to
/// recognise an engine package without executing it.
pub const STRATA_POLY_EXE_BYTES: u64 = 158_774_784;
pub const STRATA_VISION_EXE_BYTES: u64 = 5_224_448;
/// Bytes of `strata-q4-lite.exe` from the pinned CUDA 13 package.
pub const LEGACY_QWEN4_CUDA13_EXE_BYTES: u64 = 387_279_872;

/// True when `exe` is PolyStrata's engine (the GGUF engine Kotoba runs).
pub fn is_polystrata_engine(exe: &Path) -> bool {
    exe.file_name()
        .map(|name| name.to_string_lossy().eq_ignore_ascii_case(ENGINE_EXE_NAME))
        .unwrap_or(false)
}

/// True when `exe` is the legacy `strata-q4-lite` engine, which can only load
/// the `.strata` weight family (never the GGUF shards).
pub fn is_legacy_qwen4_engine(exe: &Path) -> bool {
    exe.file_name()
        .map(|name| {
            name.to_string_lossy()
                .eq_ignore_ascii_case(LEGACY_QWEN4_ENGINE_EXE)
        })
        .unwrap_or(false)
}

/// The engine binary inside `dir`: PolyStrata first, then the legacy engine.
pub fn engine_exe_in(dir: &Path) -> Option<PathBuf> {
    ENGINE_EXE_CANDIDATES
        .iter()
        .map(|name| dir.join(name))
        .find(|path| path.is_file())
}

/// The on-demand picture reader beside the engine, when this pair ships one.
pub fn vision_exe_in(dir: &Path) -> Option<PathBuf> {
    let path = dir.join(VISION_EXE_NAME);
    path.is_file().then_some(path)
}

/// The engine archives as they arrive from the network: PolyStrata ships a
/// `.zip`, the `strata-q4-lite` packages ship `.tar.gz`.
pub fn archive_is_zip(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".zip")
}

// ---------------------------------------------------------------------------
// CUDA variant selection
// ---------------------------------------------------------------------------

/// CUDA build of `strata-q4-lite` to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum CudaVariant {
    #[default]
    #[serde(rename = "cuda12")]
    Cuda12,
    #[serde(rename = "cuda13")]
    Cuda13,
}

/// Lowest Windows NVIDIA driver that ships a CUDA 13 runtime (from the
/// cuda13 engine package's own `engine-component.json`).
pub const CUDA13_MIN_DRIVER: &str = "580.65";
/// Lowest Windows NVIDIA driver the cuda12 package carries (`driver_floor.py`).
pub const CUDA12_MIN_DRIVER: &str = "576.02";
/// CUDA 13 dropped pre-Turing compute capabilities; 7.5 = Turing.
pub const CUDA13_MIN_COMPUTE: (u32, u32) = (7, 5);

impl CudaVariant {
    /// Driver floor carried by this engine package.
    pub const fn min_driver(self) -> &'static str {
        match self {
            Self::Cuda12 => CUDA12_MIN_DRIVER,
            Self::Cuda13 => CUDA13_MIN_DRIVER,
        }
    }
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cuda12 => "cuda12",
            Self::Cuda13 => "cuda13",
        }
    }

    /// Primary engine archive for this variant. CUDA 13 runs PolyStrata (the
    /// proven GGUF engine); CUDA 12 keeps the `strata-q4-lite` package, whose
    /// engine only loads the legacy `.strata` weights.
    pub const fn engine_url(self) -> &'static str {
        match self {
            Self::Cuda12 => "https://github.com/Niko1221/Strata/releases/download/v0.2.29/strata-q4-lite-0.1.77-windows-x86_64-cuda-cuda12.tar.gz",
            Self::Cuda13 => "https://github.com/simplexai-labs/PolyStrata/releases/download/v0.2.20-poly.12/strata-poly-windows-x64-7c16e2d38bef8f3b.zip",
        }
    }

    pub const fn engine_sha256(self) -> &'static str {
        match self {
            Self::Cuda12 => "7960a610a567d6cc3c3c14e5ca88edac75b2de9f51f4d9be1f95165d7638db8a",
            Self::Cuda13 => "6d48242b2ca251f280530652bbd434c41aba64530e72db07faa653bbf57d762c",
        }
    }

    pub const fn engine_size(self) -> u64 {
        match self {
            Self::Cuda12 => 1_165_028_368,
            Self::Cuda13 => 91_904_813,
        }
    }

    /// Parse Kotoba's own override (`KOTOBA_LOCAL_AI_CUDA=12|13`).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "12" | "cuda12" | "cuda-12" => Some(Self::Cuda12),
            "13" | "cuda13" | "cuda-13" => Some(Self::Cuda13),
            _ => None,
        }
    }

    /// Environment override used by Setup/QA to force a variant.
    pub fn from_env() -> Option<Self> {
        std::env::var("KOTOBA_LOCAL_AI_CUDA")
            .ok()
            .as_deref()
            .and_then(Self::parse)
    }
}

/// `"580.97"` / `"581.15"` -> `Some(580)`.
pub fn parse_driver_major(raw: &str) -> Option<u32> {
    let first = raw.trim().split(['.', ' ']).next()?.trim();
    first.parse::<u32>().ok()
}

/// `"8.6"` / `"12.0"` -> `Some((8, 6))`.
pub fn parse_compute_cap(raw: &str) -> Option<(u32, u32)> {
    let clean = raw.trim();
    let (major, minor) = clean.split_once('.')?;
    Some((major.trim().parse().ok()?, minor.trim().parse().ok()?))
}

/// Choose the CUDA build that this driver + GPU can actually run.
///
/// CUDA 13 requires a 580.65+ driver and a Turing-or-newer GPU. Anything below
/// that (including an unknown driver or an older GPU) uses CUDA 12, whose
/// package floor is 576.02. [`driver_is_supported`] reports whether the chosen
/// build's floor is actually met; callers block downloads when it is not.
pub fn select_cuda_variant(driver: Option<&str>, compute_cap: Option<&str>) -> CudaVariant {
    if let Some(forced) = CudaVariant::from_env() {
        return forced;
    }
    let driver_supports_13 = driver
        .map(|d| version_at_least(d, CUDA13_MIN_DRIVER))
        .unwrap_or(false);
    let compute_supports_13 = compute_cap
        .and_then(parse_compute_cap)
        .map(|compute| compute >= CUDA13_MIN_COMPUTE)
        .unwrap_or(false);
    if driver_supports_13 && compute_supports_13 {
        CudaVariant::Cuda13
    } else {
        CudaVariant::Cuda12
    }
}

/// Is the installed driver at or above the chosen package's floor? An unknown
/// driver version never blocks (it cannot be judged), but a known one below the
/// floor always does.
pub fn driver_is_supported(driver: Option<&str>, variant: CudaVariant) -> bool {
    match driver {
        Some(driver) => version_at_least(driver, variant.min_driver()),
        None => true,
    }
}

/// Parse the `CUDA Version: 13.0` header line `nvidia-smi` prints.
pub fn parse_cuda_version_header(raw: &str) -> Option<(u32, u32)> {
    for line in raw.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(idx) = lower.find("cuda version:") {
            let value = line[idx + "cuda version:".len()..].trim();
            let token = value.split_whitespace().next().unwrap_or("");
            return parse_compute_cap(token);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Pinned artifacts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArtifactRole {
    #[serde(rename = "control")]
    Control,
    #[serde(rename = "engine")]
    Engine,
    /// Runtime DLLs / fallback engine PolyStrata's own archive does not carry.
    #[serde(rename = "engine_support")]
    EngineSupport,
    #[serde(rename = "weight")]
    Weight,
    #[serde(rename = "ple")]
    Ple,
    /// Vision projector (`mmproj-BF16.gguf`) for the picture reader.
    #[serde(rename = "vision")]
    Vision,
    #[serde(rename = "mtp")]
    Mtp,
    #[serde(rename = "tokenizer")]
    Tokenizer,
}

/// One downloaded file pinned by exact size and lowercase hex SHA-256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedArtifact {
    pub role: ArtifactRole,
    /// File name used on disk (may differ from the remote name, e.g. MTP).
    pub local_name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub required: bool,
}

impl PinnedArtifact {
    pub fn is_critical(&self) -> bool {
        matches!(
            self.role,
            ArtifactRole::Control
                | ArtifactRole::Engine
                | ArtifactRole::EngineSupport
                | ArtifactRole::Weight
                | ArtifactRole::Ple
                | ArtifactRole::Mtp
        )
    }
}

pub const CONTROL_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::Control,
    local_name: "strata-control-0.1.77-windows-x86_64.zip",
    url: "https://github.com/Niko1221/Strata/releases/download/v0.2.29/strata-control-0.1.77-windows-x86_64.zip",
    sha256: "3326137c8e8a575a9fba5e82ba214d36337b2c662e208d807297f619120aab12",
    size: 63_651_130,
    required: true,
};

pub fn engine_artifact(variant: CudaVariant) -> PinnedArtifact {
    PinnedArtifact {
        role: ArtifactRole::Engine,
        local_name: match variant {
            CudaVariant::Cuda12 => "strata-q4-lite-0.1.77-windows-x86_64-cuda-cuda12.tar.gz",
            CudaVariant::Cuda13 => "strata-poly-windows-x64-7c16e2d38bef8f3b.zip",
        },
        url: variant.engine_url(),
        sha256: variant.engine_sha256(),
        size: variant.engine_size(),
        required: true,
    }
}

/// PolyStrata's release carries only `strata-poly.exe`, `strata-vision.exe` and
/// `BUILD.json`; the CUDA 13 `cublas`/`cublasLt`/MSVC runtime DLLs it links
/// against (and the `strata-q4-lite.exe` fallback for `.strata` weights) come
/// from the pinned `strata-q4-lite` CUDA 13 package, extracted under it.
pub const STRATA_Q4LITE_CUDA13_SUPPORT_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::EngineSupport,
    local_name: "strata-q4-lite-0.1.77-windows-x86_64-cuda-cuda13.tar.gz",
    url: "https://github.com/Niko1221/Strata/releases/download/v0.2.29/strata-q4-lite-0.1.77-windows-x86_64-cuda-cuda13.tar.gz",
    sha256: "01fadbf3d2e33d00c9a1be936c80a99563525a59e82b1d6fd6141341fc52b808",
    size: 694_765_674,
    required: true,
};

/// Engine-side archives this variant needs beyond the primary engine.
pub fn engine_support_artifact(variant: CudaVariant) -> Option<PinnedArtifact> {
    match variant {
        CudaVariant::Cuda13 => Some(STRATA_Q4LITE_CUDA13_SUPPORT_ARTIFACT),
        CudaVariant::Cuda12 => None,
    }
}

/// Shard 1 of `Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS` (3.25 bpw trunk, 100.2% of the
/// BF16 task average) with the Dec 7/8 `blk.40` MTP head baked in.
pub const WEIGHTS_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::Weight,
    local_name: WEIGHTS_FILE_NAME,
    url: "https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/resolve/57c1c9fe6aeb68330d48cbe970f17e514896ba88/Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf",
    sha256: "6c9edd5ee7913f23bb57160408b0f9c7acf9d92354b84dcaba7bdbc0a0e5b033",
    size: 15_537_914_144,
    required: true,
};

/// Shard 2 of the same build: the shared `IQ4_NL` PLE / n-gram table. PolyStrata
/// picks it up from the same folder as shard 1, so the local name keeps the
/// `-00002-of-00002` suffix even though the bytes come from Unsloth's repo.
pub const PLE_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::Ple,
    local_name: PLE_SHARD_FILE_NAME,
    url: "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/85a51187d937d87d799be9a10fa30732ee31432c/UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf",
    sha256: "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4",
    size: 11_520_258_240,
    required: true,
};

/// Vision projector for `strata-vision.exe`: 0 MiB of VRAM until a picture
/// arrives, so it never evicts routed experts on an 8-16 GB card.
///
/// Kept in the install set: Control's picture reader is `strata-vision.exe`
/// started on demand beside the engine, and it needs this mmproj. Only the
/// `strata` program takes `--vision`; the engine Kotoba pins (`strata-poly.exe`)
/// rejects that flag with exit 2, so a run profile must not carry a `vision`
/// section while the engine is `strata-poly.exe` (see `build_polystrata_plan`
/// in `local_ai::mod`, and `probe: strata-poly --vision` in engine-last.log).
pub const MMPROJ_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::Vision,
    local_name: MMPROJ_FILE_NAME,
    url: "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/85a51187d937d87d799be9a10fa30732ee31432c/mmproj-BF16.gguf",
    sha256: "db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e",
    size: 902_822_144,
    required: true,
};

/// Corrected PTQ MTP sidecar (Qwen draft-layer revision `e45bb9529f2e`) for the
/// legacy `.strata` builds. PolyStrata's GGUF build carries the Dec 7/8 `blk.40`
/// head inside shard 1 and never downloads this file.
pub const LEGACY_MTP_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::Mtp,
    local_name: MTP_FILE_NAME,
    url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/Qwen4-35B-A3B-MTP-ptq-e45bb9529f2e.strata",
    sha256: "33251c4b0d37c7f1daae070c85d27636310a097a7353f5595f6e9114a4632248",
    size: 375_226_368,
    required: false,
};

/// Tokenizer files Control's `qwen4_family.TOKENIZER_FILES` pins (and the
/// reference `tiktoken.model`, optional).
pub const TOKENIZER_ARTIFACTS: &[PinnedArtifact] = &[
    PinnedArtifact {
        role: ArtifactRole::Tokenizer,
        local_name: "tokenizer.json",
        url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/tokenizer/tokenizer.json",
        sha256: "acfb8b5f1aefe5b6705cb33f4bd82e0525efcd6c26658f26a15397696983262e",
        size: 13_305_274,
        required: true,
    },
    PinnedArtifact {
        role: ArtifactRole::Tokenizer,
        local_name: "tokenizer_config.json",
        url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/tokenizer/tokenizer_config.json",
        sha256: "316eca8075beddb07a7b31357de252d0a208b9e550d44ec723459e46c8dafda9",
        size: 8_645,
        required: true,
    },
    PinnedArtifact {
        role: ArtifactRole::Tokenizer,
        local_name: "chat_template.jinja",
        url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/tokenizer/chat_template.jinja",
        sha256: "33d8fe1cbc49b3320af4afe54b00b9cb14dbf26745e2284fa601bbf46eb958e0",
        size: 11_897,
        required: true,
    },
    PinnedArtifact {
        role: ArtifactRole::Tokenizer,
        local_name: "generation_config.json",
        url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/tokenizer/generation_config.json",
        sha256: "fd7aeda4b1c5c23c80381ab32a06bde66a1da9a0266a3ae75eff7395c83a09fc",
        size: 201,
        required: true,
    },
    PinnedArtifact {
        role: ArtifactRole::Tokenizer,
        local_name: "tiktoken.model",
        url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/tokenizer/tiktoken.model",
        sha256: "0962a705e31bbe4a227efd28017240ad97378a5aeb16ea0fa0b818048dda7315",
        size: 4_827_458,
        required: false,
    },
];

/// Legacy `.strata` trunk for `strata-q4-lite.exe` (the CUDA 12 package). A
/// CUDA 12 install must download this family: the legacy engine cannot read the
/// GGUF shards, and PolyStrata never reads `.strata`.
pub const LEGACY_WEIGHTS_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::Weight,
    local_name: LEGACY_WEIGHTS_FILE_NAME,
    url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/Qwen4-35B-A3B-Compact.strata",
    sha256: "57bd0ebba1813cbbc0677803fe63ea35a09bb6131273da765a8a2dde979a4829",
    size: 11_489_329_152,
    required: true,
};

/// Legacy `PLE-Q4` table `strata-q4-lite.exe` takes as `--ple-gguf` when it
/// runs the `.strata` trunk.
pub const LEGACY_PLE_ARTIFACT: PinnedArtifact = PinnedArtifact {
    role: ArtifactRole::Ple,
    local_name: "Qwen4-35B-A3B-PLE-Q4.gguf",
    url: "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/be0314cb8e869650794a139c336a62af475ec561/Qwen4-35B-A3B-PLE-Q4.gguf",
    sha256: "2d98fe1c307fa80497dfc5e10ac47afddee0154a210f420431fe51831cda2c60",
    size: 11_520_226_288,
    required: true,
};

/// The two incompatible weight families Kotoba can install.
///
/// `strata-poly.exe` (CUDA 13) loads the GGUF shards; `strata-q4-lite.exe`
/// (CUDA 12) loads the `.strata` trunk plus its `PLE-Q4.gguf` table. Pairing an
/// engine with the other family produces a runtime that cannot start, so every
/// download/resolve decision goes through this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WeightFamily {
    /// PolyStrata's GGUF build: shard 1 + shard 2 + `mmproj`.
    #[serde(rename = "gguf")]
    Gguf,
    /// The legacy `.strata` build: trunk + `PLE-Q4.gguf` + `.strata` MTP head.
    #[serde(rename = "strata")]
    LegacyStrata,
}

impl WeightFamily {
    /// Family the package for `variant` can actually load.
    pub const fn for_variant(variant: CudaVariant) -> Self {
        match variant {
            CudaVariant::Cuda13 => Self::Gguf,
            CudaVariant::Cuda12 => Self::LegacyStrata,
        }
    }

    /// Family the engine binary at `exe` can load. An absent/unknown engine
    /// keeps the GGUF default (the runtime Kotoba ships).
    pub fn for_engine(exe: Option<&Path>) -> Self {
        match exe {
            Some(exe) if is_legacy_qwen4_engine(exe) => Self::LegacyStrata,
            _ => Self::Gguf,
        }
    }

    pub const fn weights_file_name(self) -> &'static str {
        match self {
            Self::Gguf => WEIGHTS_FILE_NAME,
            Self::LegacyStrata => LEGACY_WEIGHTS_FILE_NAME,
        }
    }

    pub const fn ple_file_name(self) -> &'static str {
        match self {
            Self::Gguf => PLE_ARTIFACT.local_name,
            Self::LegacyStrata => LEGACY_PLE_ARTIFACT.local_name,
        }
    }

    pub const fn is_legacy_strata(self) -> bool {
        matches!(self, Self::LegacyStrata)
    }

    /// Every pinned file this family owns on disk, in download order.
    pub fn artifacts(self) -> Vec<PinnedArtifact> {
        match self {
            Self::Gguf => {
                let mut out = vec![WEIGHTS_ARTIFACT, PLE_ARTIFACT, MMPROJ_ARTIFACT];
                out.extend_from_slice(TOKENIZER_ARTIFACTS);
                out
            }
            Self::LegacyStrata => {
                let mut out = vec![
                    LEGACY_WEIGHTS_ARTIFACT,
                    LEGACY_PLE_ARTIFACT,
                    LEGACY_MTP_ARTIFACT,
                ];
                out.extend_from_slice(TOKENIZER_ARTIFACTS);
                out
            }
        }
    }

    /// The two files an engine needs before it can load this family.
    pub fn weight_artifacts(self) -> Vec<PinnedArtifact> {
        match self {
            Self::Gguf => vec![WEIGHTS_ARTIFACT, PLE_ARTIFACT],
            Self::LegacyStrata => vec![LEGACY_WEIGHTS_ARTIFACT, LEGACY_PLE_ARTIFACT],
        }
    }

    /// True when both weight files of this family are on disk under `root`
    /// (existence check; the download path hashes them).
    pub fn installed(self, root: &Path) -> bool {
        let dir = model_dir(root);
        dir.join(self.weights_file_name()).is_file() && dir.join(self.ple_file_name()).is_file()
    }
}

/// All pinned files the package for `variant` needs (weights, projector for
/// PolyStrata, the legacy MTP sidecar for `strata-q4-lite`, tokenizer).
pub fn weight_family_artifacts_for(variant: CudaVariant) -> Vec<PinnedArtifact> {
    WeightFamily::for_variant(variant).artifacts()
}

/// All pinned Qwen4 weight-family files (shard 1, shard 2, vision projector,
/// tokenizer). The legacy `.strata` MTP sidecar is not part of it: PolyStrata's
/// GGUF build has the Dec 7/8 head baked into shard 1.
pub fn weight_family_artifacts() -> Vec<PinnedArtifact> {
    WeightFamily::Gguf.artifacts()
}

/// True when the pinned table is self-consistent (audited by a unit test).
pub fn pinned_table_is_consistent() -> bool {
    let mut checks: Vec<PinnedArtifact> = vec![CONTROL_ARTIFACT];
    for variant in [CudaVariant::Cuda12, CudaVariant::Cuda13] {
        checks.push(engine_artifact(variant));
        if let Some(support) = engine_support_artifact(variant) {
            checks.push(support);
        }
    }
    checks.push(LEGACY_MTP_ARTIFACT);
    checks.push(LEGACY_WEIGHTS_ARTIFACT);
    checks.push(LEGACY_PLE_ARTIFACT);
    for variant in [CudaVariant::Cuda12, CudaVariant::Cuda13] {
        checks.extend(weight_family_artifacts_for(variant));
    }
    checks.extend(weight_family_artifacts());
    checks.iter().all(|a| {
        a.sha256.len() == 64
            && a.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && a.size > 0
            && !a.local_name.is_empty()
            && a.url.starts_with("https://")
    })
}

// ---------------------------------------------------------------------------
// Hashing / verification
// ---------------------------------------------------------------------------

/// Streaming SHA-256 and byte count of one file.
pub fn sha256_file(path: impl AsRef<Path>) -> io::Result<(String, u64)> {
    let mut file = fs::File::open(path.as_ref())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 256 * 1024];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        size += read as u64;
    }
    Ok((hex::encode(hasher.finalize()), size))
}

/// Verify one file against a pinned artifact. Returns a `LOCAL_AI_CHECKSUM:`
/// error string on mismatch so the UI can show a precise cause.
pub fn verify_artifact_file(
    path: impl AsRef<Path>,
    artifact: &PinnedArtifact,
) -> Result<(), String> {
    let path = path.as_ref();
    let (digest, size) = sha256_file(path)
        .map_err(|e| format!("LOCAL_AI_IO: could not read {}: {e}", path.display()))?;
    if size != artifact.size {
        return Err(format!(
            "LOCAL_AI_CHECKSUM: {} is {size} bytes, expected {} (the download was incomplete or the file was modified).",
            artifact.local_name, artifact.size
        ));
    }
    if digest != artifact.sha256 {
        return Err(format!(
            "LOCAL_AI_CHECKSUM: {} failed SHA-256 verification (got {digest}). The file was discarded; please retry.",
            artifact.local_name
        ));
    }
    Ok(())
}

/// Cheap size-only check used by status/probe paths (no hashing).
pub fn file_has_pinned_size(path: impl AsRef<Path>, artifact: &PinnedArtifact) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() == artifact.size)
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Resumable download helpers
// ---------------------------------------------------------------------------

/// `dest + ".part"` (keeps the real extension so the file stays identifiable).
pub fn part_path(dest: &Path) -> PathBuf {
    let mut raw = dest.as_os_str().to_os_string();
    raw.push(".part");
    PathBuf::from(raw)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeDecision {
    /// Continue appending at the current part-file length.
    Append,
    /// Server ignored the range or the part is unusable: truncate and restart.
    Restart,
}

/// Parse `bytes 100-499/500` (or `bytes 100-499/*`).
pub fn parse_content_range(raw: &str) -> Option<(u64, u64, u64)> {
    let rest = raw.trim().strip_prefix("bytes")?.trim();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let total = if total.trim() == "*" {
        0
    } else {
        total.trim().parse().ok()?
    };
    Some((start.trim().parse().ok()?, end.trim().parse().ok()?, total))
}

/// Decide whether a ranged response can be appended or the download must restart.
pub fn decide_resume(
    part_len: u64,
    expected_size: u64,
    status: u16,
    content_range: Option<&str>,
) -> Result<ResumeDecision, String> {
    if part_len == 0 || status == 200 {
        return Ok(ResumeDecision::Restart);
    }
    if status != 206 {
        return Ok(ResumeDecision::Restart);
    }
    let Some((start, end, total)) = content_range.and_then(parse_content_range) else {
        return Ok(ResumeDecision::Restart);
    };
    // A server that resumes at a different offset, or reports a different
    // pinned size, is not trusted: truncate the part and restart cleanly.
    if start != part_len || end < start || (total != 0 && total != expected_size) {
        return Ok(ResumeDecision::Restart);
    }
    Ok(ResumeDecision::Append)
}

/// Attempts one artifact gets before the setup job reports a failure. A
/// dropped connection resumes from the `.part` file, so a retry costs the
/// missing bytes, not the whole multi-gigabyte file.
pub const DOWNLOAD_ATTEMPTS: u32 = 4;

/// What a failed download attempt means for the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadFailure {
    /// A dropped connection, a timeout, a 5xx/408/429 answer or a body that
    /// ended early: the `.part` file is intact, so the next attempt asks only
    /// for the bytes that are still missing.
    Transient,
    /// A bad pin (SHA-256 mismatch), a disk error, air-gap mode or a
    /// cancellation: asking again changes nothing.
    Permanent,
}

/// The HTTP status named in a download error (`… (HTTP 404).`), if any.
pub fn http_status_in(message: &str) -> Option<u16> {
    let at = message.find("(HTTP ")?;
    let rest = &message[at + "(HTTP ".len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Classify a failed attempt from the message the download loop builds.
///
/// The shapes are the ones `local_ai::mod::download_once` produces, and a unit
/// test pins each of them: whatever changes there must come back here.
pub fn classify_download_failure(message: &str) -> DownloadFailure {
    // The connection ended before the pinned byte count was reached: the
    // `.part` file holds a valid prefix, so resuming is exactly what is needed.
    if message.contains("connection closed early") {
        return DownloadFailure::Transient;
    }
    // A pinned-size overrun or a SHA-256 mismatch means the bytes on disk are
    // not the pinned file: downloading the same bytes again would not help.
    if message.starts_with("LOCAL_AI_CHECKSUM") {
        return DownloadFailure::Permanent;
    }
    if message.starts_with("LOCAL_AI_IO") || message.starts_with("LOCAL_AI_CANCEL") {
        return DownloadFailure::Permanent;
    }
    if message.starts_with("LOCAL_AI_HTTP") {
        return match http_status_in(message) {
            // The server has no bytes past what is already on disk (a stale or
            // oversized part): the caller drops the part and starts over.
            Some(416) => DownloadFailure::Transient,
            // Back off and try again: throttling or a restarting mirror.
            Some(408 | 425 | 429) => DownloadFailure::Transient,
            Some(status) if (500..600).contains(&status) => DownloadFailure::Transient,
            // A 4xx (404 moved/withdrawn, 403, 451…) will answer the same way.
            Some(_) => DownloadFailure::Permanent,
            // No status: the request never completed (DNS, connect, TLS, read
            // timeout, connection reset mid-body).
            None => DownloadFailure::Transient,
        };
    }
    // Anything unexpected is final: retrying a bug hides it.
    DownloadFailure::Permanent
}

/// Wait before attempt `failed_attempt + 1`: 2 s, 4 s, 8 s (capped), so a
/// flaky minute of a large download is ridden out without hammering the host.
pub fn download_retry_delay(failed_attempt: u32) -> Duration {
    let doublings = failed_attempt.saturating_sub(1).min(3);
    Duration::from_secs(2u64 << doublings)
}

/// Human-readable decimal GB, matching the Settings card and README.
pub fn format_gib(bytes: u64) -> String {
    let gb = bytes as f64 / 1_000_000_000.0;
    if (gb - gb.round()).abs() < 0.05 {
        format!("{:.0}", gb)
    } else {
        format!("{gb:.1}")
    }
}

/// Aggregate job percent, clamped to the requested band.
pub fn aggregate_percent(done: u64, total: u64, start: f64, end: f64) -> f64 {
    if total == 0 {
        return start;
    }
    let frac = (done as f64 / total as f64).clamp(0.0, 1.0);
    (start + frac * (end - start)).clamp(start.min(end), start.max(end))
}

// ---------------------------------------------------------------------------
// Disk space
// ---------------------------------------------------------------------------

/// Bytes available to the current user on the volume that holds `dir`.
///
/// Windows uses `GetDiskFreeSpaceExW` directly (no subprocess, no dependency).
/// Other platforms fall back to `df -kP`; `None` means "unknown", which must
/// never block an install by itself.
#[cfg(windows)]
pub fn available_space_bytes(dir: impl AsRef<Path>) -> Option<u64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = dir.as_ref().as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free_to_caller = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_to_caller,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        None
    } else {
        Some(free_to_caller)
    }
}

#[cfg(not(windows))]
pub fn available_space_bytes(dir: impl AsRef<Path>) -> Option<u64> {
    let output = std::process::Command::new("df")
        .args(["-kP", &dir.as_ref().to_string_lossy()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_df_output(&String::from_utf8_lossy(&output.stdout))
}

/// Parse the last line of `df -kP` output (`Filesystem 1024-blocks Used Available Capacity Mounted`).
pub fn parse_df_output(raw: &str) -> Option<u64> {
    let line = raw.lines().rev().find(|l| !l.trim().is_empty())?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 4 {
        return None;
    }
    cols[3]
        .parse::<u64>()
        .ok()
        .map(|kib| kib.saturating_mul(1024))
}

/// Extra headroom kept free beyond the download + extraction scratch.
pub const FREE_SPACE_MARGIN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Bytes that must be free for a job: the downloads themselves, the largest
/// archive extracted beside it, and a fixed margin.
pub fn required_free_bytes(download_bytes: u64, largest_archive_bytes: u64) -> u64 {
    download_bytes
        .saturating_add(largest_archive_bytes)
        .saturating_add(FREE_SPACE_MARGIN_BYTES)
}

/// `None` free space never blocks; a known shortfall always does.
pub fn space_suffices(free: Option<u64>, required: u64) -> bool {
    match free {
        Some(free) => free >= required,
        None => true,
    }
}

// ---------------------------------------------------------------------------
// Runtime state (atomic active/previous pointers)
// ---------------------------------------------------------------------------

fn default_state_schema() -> u32 {
    RUNTIME_STATE_SCHEMA
}

/// Which on-disk files back a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairKind {
    /// `runtime/<version>-<variant>/control` + `.../engine`.
    Versioned,
    /// v0.1.5 root-level `control\` + `qwen4-engine\` layout, adopted in place.
    LegacyQwen4Root,
    /// v0.1.4 root-level `control\` + `inkling-engine\` + `inkling-model\` layout.
    LegacyInklingRoot,
    /// `KOTOBA_LOCAL_AI_DIR` provided by the developer.
    Custom,
}

/// One runtime pair recorded in `runtime/state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairRef {
    pub kind: PairKind,
    pub version: String,
    #[serde(default)]
    pub variant: Option<CudaVariant>,
    /// Relative directory (versioned pairs only).
    #[serde(default)]
    pub dir: Option<String>,
}

impl PairRef {
    pub fn versioned(
        version: impl Into<String>,
        variant: CudaVariant,
        dir: impl Into<String>,
    ) -> Self {
        Self {
            kind: PairKind::Versioned,
            version: version.into(),
            variant: Some(variant),
            dir: Some(dir.into()),
        }
    }

    pub fn legacy_qwen4(version: impl Into<String>, variant: Option<CudaVariant>) -> Self {
        Self {
            kind: PairKind::LegacyQwen4Root,
            version: version.into(),
            variant,
            dir: None,
        }
    }

    pub fn legacy_inkling(version: impl Into<String>) -> Self {
        Self {
            kind: PairKind::LegacyInklingRoot,
            version: version.into(),
            variant: None,
            dir: None,
        }
    }
}

/// `runtime/state.json`: the active complete pair and the one kept for rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeState {
    #[serde(default = "default_state_schema")]
    pub schema: u32,
    #[serde(default)]
    pub active: Option<PairRef>,
    #[serde(default)]
    pub previous: Option<PairRef>,
    /// Set by an explicit user rollback so the boot hook does not immediately
    /// replay the same upgrade. Cleared by the next explicit setup.
    #[serde(default)]
    pub auto_upgrade_suppressed: bool,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            schema: RUNTIME_STATE_SCHEMA,
            active: None,
            previous: None,
            auto_upgrade_suppressed: false,
        }
    }
}

impl RuntimeState {
    /// Swap active and previous; fails when there is no complete previous pair.
    pub fn rollback(&mut self) -> Option<PairRef> {
        let previous = self.previous.clone()?;
        let active = self.active.clone();
        self.active = Some(previous.clone());
        self.previous = active;
        Some(previous)
    }
}

/// Manifest written last inside a complete versioned pair directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairManifest {
    #[serde(default = "default_state_schema")]
    pub schema: u32,
    pub version: String,
    pub variant: CudaVariant,
    pub control_sha256: String,
    pub engine_sha256: String,
    pub adopted_at: String,
}

pub fn runtime_dir(root: &Path) -> PathBuf {
    root.join(RUNTIME_DIR)
}

pub fn state_path(root: &Path) -> PathBuf {
    runtime_dir(root).join(STATE_FILE)
}

pub fn versioned_pair_dir(root: &Path, version: &str, variant: CudaVariant) -> PathBuf {
    runtime_dir(root).join(format!("{version}-{}", variant.as_str()))
}

pub fn model_dir(root: &Path) -> PathBuf {
    root.join(MODEL_SUBDIR)
}

pub fn tokenizer_dir(root: &Path) -> PathBuf {
    root.join(TOKENIZER_SUBDIR)
}

pub fn mtp_path(root: &Path) -> PathBuf {
    model_dir(root).join(MTP_FILE_NAME)
}

pub fn mmproj_path(root: &Path) -> PathBuf {
    model_dir(root).join(MMPROJ_FILE_NAME)
}

/// Read `runtime/state.json`, defaulting to an empty state on any problem so a
/// corrupt state file can never brick the runtime (the probe falls back to the
/// on-disk layout).
pub fn read_state(root: &Path) -> RuntimeState {
    let path = state_path(root);
    let Ok(bytes) = fs::read(&path) else {
        return RuntimeState::default();
    };
    serde_json::from_slice::<RuntimeState>(&bytes)
        .ok()
        .filter(|s| s.schema == RUNTIME_STATE_SCHEMA)
        .unwrap_or_default()
}

/// Atomically replace `runtime/state.json` (temp file + rename on the same volume).
pub fn write_state_atomic(root: &Path, state: &RuntimeState) -> Result<(), String> {
    let dir = runtime_dir(root);
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let path = dir.join(STATE_FILE);
    let tmp = dir.join(format!(".{STATE_FILE}.{}.tmp", std::process::id()));
    let json = serde_json::to_vec_pretty(state)
        .map_err(|e| format!("Could not serialize Local AI runtime state: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Could not finalize {}: {e}", path.display())
    })
}

// ---------------------------------------------------------------------------
// Layout probe
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallLayout {
    None,
    Versioned {
        version: String,
        variant: CudaVariant,
        dir: PathBuf,
    },
    LegacyQwen4Root,
    LegacyInklingRoot,
    /// Complete `KOTOBA_LOCAL_AI_DIR` provided by a developer.
    Custom,
}

impl InstallLayout {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Versioned { .. } => "versioned",
            Self::LegacyQwen4Root => "legacy_qwen4",
            Self::LegacyInklingRoot => "legacy_inkling",
            Self::Custom => "custom",
        }
    }

    pub fn is_qwen_family(&self) -> bool {
        matches!(
            self,
            Self::Versioned { .. } | Self::LegacyQwen4Root | Self::Custom
        )
    }
}

/// MTP sidecar state relative to the corrected PTQ pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtpSidecar {
    Missing,
    WrongSize,
    /// Size matches; the hash is only checked on install/start.
    SizeMatches,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeProbe {
    pub layout: InstallLayout,
    pub version: Option<String>,
    pub variant: Option<CudaVariant>,
    pub control_dir: Option<PathBuf>,
    pub engine_exe: Option<PathBuf>,
    /// The on-demand picture reader beside `engine_exe` (`strata-vision.exe`).
    pub vision_exe: Option<PathBuf>,
    pub weights_file: Option<PathBuf>,
    pub ple_file: Option<PathBuf>,
    /// Vision projector (`mmproj-BF16.gguf`) beside the weights.
    pub mmproj_file: Option<PathBuf>,
    pub drafter_file: Option<PathBuf>,
    pub tokenizer_dir: Option<PathBuf>,
    pub has_qwen_weights: bool,
    pub has_qwen_ple: bool,
    pub has_qwen_mmproj: bool,
    pub has_qwen_tokenizer: bool,
    pub queued_mtp: MtpSidecar,
    pub pair_complete: bool,
    pub weights_present: bool,
    pub rollback_available: bool,
}

impl RuntimeProbe {
    pub fn installed(&self) -> bool {
        self.pair_complete && self.has_qwen_weights && self.has_qwen_ple && self.has_qwen_tokenizer
    }

    pub fn legacy_inkling(&self) -> bool {
        self.layout == InstallLayout::LegacyInklingRoot
    }

    /// True when the live pair runs PolyStrata (the GGUF engine).
    pub fn polystrata(&self) -> bool {
        self.engine_exe
            .as_deref()
            .map(is_polystrata_engine)
            .unwrap_or(false)
    }
}

fn is_control_dir(dir: &Path) -> bool {
    dir.join("strata.py").is_file() && dir.join("python").join("python.exe").is_file()
}

fn read_version_file(dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(dir.join("VERSION")).ok()?;
    let version = raw.trim();
    if version.is_empty() {
        None
    } else {
        Some(version.to_string())
    }
}

fn infer_variant_from_engine(path: &Path) -> Option<CudaVariant> {
    let size = fs::metadata(path).ok()?.len();
    if size == STRATA_POLY_EXE_BYTES || size == LEGACY_QWEN4_CUDA13_EXE_BYTES {
        return Some(CudaVariant::Cuda13);
    }
    // An unrecognised build: the DLLs beside it are the reliable signal.
    path.parent().and_then(variant_from_dlls)
}

fn versioned_pair_is_complete(dir: &Path) -> bool {
    let engine_dir = dir.join(ENGINE_SUBDIR);
    let Some(engine) = engine_exe_in(&engine_dir) else {
        return false;
    };
    // A managed CUDA 13 PolyStrata pair must carry its picture reader
    // (`strata-vision.exe`) beside `strata-poly.exe`: without it the pair is
    // incomplete and the plan must repair (re-fetch) the runtime. Legacy
    // `strata-q4-lite` pairs never ship a vision binary and are exempt.
    let vision_ok =
        !is_polystrata_engine(&engine) || dir.join(ENGINE_SUBDIR).join(VISION_EXE_NAME).is_file();
    is_control_dir(&dir.join(CONTROL_SUBDIR)) && dir.join(PAIR_MANIFEST_FILE).is_file() && vision_ok
}

type PairProbe = (
    InstallLayout,
    Option<PathBuf>,
    Option<PathBuf>,
    Option<CudaVariant>,
);

fn probe_from_pair_ref(root: &Path, pair: &PairRef) -> Option<PairProbe> {
    match pair.kind {
        PairKind::Versioned => {
            let rel = pair.dir.as_deref()?;
            let dir = root.join(rel);
            if !versioned_pair_is_complete(&dir) {
                return None;
            }
            let control = dir.join(CONTROL_SUBDIR);
            let engine = engine_exe_in(&dir.join(ENGINE_SUBDIR))?;
            let variant = pair
                .variant
                .or_else(|| read_pair_manifest(&dir).ok().map(|m| m.variant))
                .or_else(|| infer_variant_from_engine(&engine));
            Some((
                InstallLayout::Versioned {
                    version: pair.version.clone(),
                    variant: variant.unwrap_or_default(),
                    dir,
                },
                Some(control),
                Some(engine),
                variant,
            ))
        }
        PairKind::LegacyQwen4Root => {
            let control = root.join(CONTROL_SUBDIR);
            let engine = engine_exe_in(&root.join(LEGACY_ENGINE_SUBDIR))?;
            if !is_control_dir(&control) {
                return None;
            }
            let variant = pair.variant.or_else(|| infer_variant_from_engine(&engine));
            Some((
                InstallLayout::LegacyQwen4Root,
                Some(control),
                Some(engine),
                variant,
            ))
        }
        PairKind::LegacyInklingRoot => {
            let control = root.join(CONTROL_SUBDIR);
            let engine = root
                .join(LEGACY_INKLING_ENGINE_SUBDIR)
                .join(LEGACY_INKLING_ENGINE_EXE);
            if !is_control_dir(&control) || !engine.is_file() {
                return None;
            }
            Some((
                InstallLayout::LegacyInklingRoot,
                Some(control),
                Some(engine),
                None,
            ))
        }
        PairKind::Custom => None,
    }
}

/// Inspect the managed root and describe what is installed. Read-only.
pub fn probe_install(root: &Path) -> RuntimeProbe {
    let state = read_state(root);
    let mut active: Option<PairRef> = None;
    let mut from_ref: Option<PairProbe> = None;

    if let Some(pair) = state.active.clone() {
        if let Some(parts) = probe_from_pair_ref(root, &pair) {
            active = Some(pair);
            from_ref = Some(parts);
        }
    }

    // A versioned pair is selected ONLY through the committed `state.json`.
    // A renamed-but-not-yet-committed staging pair (or a pair whose startup
    // smoke test has not run) must never become the live runtime: an
    // interrupted adoption leaves it orphaned, and the next setup reuses and
    // re-commits it through the same transaction.

    // Fallback: the two legacy root layouts (v0.1.5 Qwen, v0.1.4 Inkling).
    if from_ref.is_none() {
        let qwen_control = root.join(CONTROL_SUBDIR);
        let qwen_engine = engine_exe_in(&root.join(LEGACY_ENGINE_SUBDIR));
        if let (true, Some(qwen_engine)) = (is_control_dir(&qwen_control), qwen_engine) {
            let version = read_version_file(&qwen_control);
            let variant = infer_variant_from_engine(&qwen_engine);
            active = Some(PairRef::legacy_qwen4(
                version
                    .clone()
                    .unwrap_or_else(|| UPSTREAM_RUNTIME_VERSION.to_string()),
                variant,
            ));
            from_ref = Some((
                InstallLayout::LegacyQwen4Root,
                Some(qwen_control),
                Some(qwen_engine),
                variant,
            ));
        } else {
            let ink_control = root.join(CONTROL_SUBDIR);
            let ink_engine = root
                .join(LEGACY_INKLING_ENGINE_SUBDIR)
                .join(LEGACY_INKLING_ENGINE_EXE);
            if is_control_dir(&ink_control) && ink_engine.is_file() {
                let version =
                    read_version_file(&ink_control).unwrap_or_else(|| "0.1.70".to_string());
                active = Some(PairRef::legacy_inkling(version.clone()));
                from_ref = Some((
                    InstallLayout::LegacyInklingRoot,
                    Some(ink_control),
                    Some(ink_engine),
                    None,
                ));
            }
        }
    }

    let (layout, control_dir, engine_exe, variant) = match from_ref {
        Some((layout, control, engine, variant)) => (layout, control, engine, variant),
        None => (InstallLayout::None, None, None, None),
    };

    // The live engine decides which family is even usable: `strata-q4-lite.exe`
    // only reads the legacy `.strata` pair, PolyStrata only reads the GGUF
    // shards. Reporting the other family's files would claim weights the
    // runtime cannot load.
    let weight_family = WeightFamily::for_engine(engine_exe.as_deref());
    let weights_file = {
        let p = model_dir(root).join(weight_family.weights_file_name());
        p.is_file().then_some(p)
    };
    let ple_file = {
        let p = model_dir(root).join(weight_family.ple_file_name());
        p.is_file().then_some(p)
    };
    let mmproj_file = {
        let p = mmproj_path(root);
        p.is_file().then_some(p)
    };
    let vision_exe = engine_exe
        .as_deref()
        .and_then(Path::parent)
        .and_then(vision_exe_in);
    let drafter_file = {
        let p = mtp_path(root);
        p.is_file().then_some(p)
    };
    let qwen_tokenizer = {
        let dir = tokenizer_dir(root);
        let required = TOKENIZER_ARTIFACTS.iter().filter(|a| a.required);
        let count = required.count();
        let present = TOKENIZER_ARTIFACTS
            .iter()
            .filter(|a| a.required)
            .filter(|a| dir.join(a.local_name).is_file())
            .count();
        (count > 0 && present == count).then_some(dir)
    };
    let inkling_weights = root
        .join(LEGACY_INKLING_MODEL_SUBDIR)
        .join(LEGACY_INKLING_WEIGHTS_NAME)
        .is_file();
    let queued_mtp = match fs::metadata(mtp_path(root)) {
        Ok(md) if md.is_file() && md.len() == LEGACY_MTP_ARTIFACT.size => MtpSidecar::SizeMatches,
        Ok(_) => MtpSidecar::WrongSize,
        Err(_) => MtpSidecar::Missing,
    };
    let pair_complete = layout != InstallLayout::None;
    let rollback_available = state
        .previous
        .as_ref()
        .map(|p| pair_ref_is_complete(root, p))
        .unwrap_or(false);

    RuntimeProbe {
        layout,
        version: active.as_ref().map(|p| p.version.clone()),
        variant,
        control_dir,
        engine_exe,
        vision_exe,
        weights_file,
        ple_file,
        mmproj_file,
        drafter_file,
        has_qwen_tokenizer: qwen_tokenizer.is_some(),
        tokenizer_dir: qwen_tokenizer,
        has_qwen_weights: weights_file_is_present(root, weight_family),
        has_qwen_ple: ple_file_is_present(root, weight_family),
        has_qwen_mmproj: model_dir(root).join(MMPROJ_FILE_NAME).is_file(),
        queued_mtp,
        pair_complete,
        weights_present: weight_family.installed(root) || inkling_weights,
        rollback_available,
    }
}

fn weights_file_is_present(root: &Path, family: WeightFamily) -> bool {
    model_dir(root).join(family.weights_file_name()).is_file()
}

fn ple_file_is_present(root: &Path, family: WeightFamily) -> bool {
    model_dir(root).join(family.ple_file_name()).is_file()
}

/// Split `0.1.77.1-cuda13` into `("0.1.77.1", Cuda13)`.
pub fn split_pair_dir_name(name: &str) -> Option<(String, CudaVariant)> {
    for variant in [CudaVariant::Cuda13, CudaVariant::Cuda12] {
        let suffix = format!("-{}", variant.as_str());
        if let Some(version) = name.strip_suffix(&suffix) {
            if !version.is_empty() {
                return Some((version.to_string(), variant));
            }
        }
    }
    None
}

/// True when a recorded pair still has every file it needs to start.
///
/// For Qwen pairs this also requires the weight family the pair's own
/// engine loads: `WeightFamily::for_engine(Some(&engine_path)).installed(root)`.
/// A rollback must never activate an engine (e.g. PolyStrata) whose GGUF
/// shards — or a legacy `strata-q4-lite` engine whose `.strata` trunk — are
/// missing, even when the runtime files themselves are intact. `rollback_available`
/// and `rollback_active_pair` both go through this check. The legacy
/// Inkling pair has no Qwen weight family, so it keeps its file-only check.
pub fn pair_ref_is_complete(root: &Path, pair: &PairRef) -> bool {
    match pair.kind {
        PairKind::Versioned => {
            let Some(rel) = pair.dir.as_deref() else {
                return false;
            };
            let dir = root.join(rel);
            if !versioned_pair_is_complete(&dir) {
                return false;
            }
            let Some(engine_path) = engine_exe_in(&dir.join(ENGINE_SUBDIR)) else {
                return false;
            };
            WeightFamily::for_engine(Some(&engine_path)).installed(root)
        }
        PairKind::LegacyQwen4Root => {
            if !is_control_dir(&root.join(CONTROL_SUBDIR)) {
                return false;
            }
            let Some(engine_path) = engine_exe_in(&root.join(LEGACY_ENGINE_SUBDIR)) else {
                return false;
            };
            WeightFamily::for_engine(Some(&engine_path)).installed(root)
        }
        PairKind::LegacyInklingRoot => {
            is_control_dir(&root.join(CONTROL_SUBDIR))
                && root
                    .join(LEGACY_INKLING_ENGINE_SUBDIR)
                    .join(LEGACY_INKLING_ENGINE_EXE)
                    .is_file()
        }
        PairKind::Custom => false,
    }
}

// ---------------------------------------------------------------------------
// Legacy engine package evidence
// ---------------------------------------------------------------------------

/// What a legacy root-level `qwen4-engine\` directory says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LegacyEngineEvidence {
    pub version: Option<String>,
    pub cuda_variant: Option<CudaVariant>,
    pub min_nvidia_driver: Option<String>,
    /// The engine was executed with `--features` and reported a compatible
    /// build. Strongest evidence: it runs on this machine right now.
    pub features_verified: bool,
}

impl LegacyEngineEvidence {
    pub fn trusts_upstream(&self) -> bool {
        self.features_verified || self.version.as_deref() == Some(UPSTREAM_RUNTIME_VERSION)
    }
}

/// Parse `engine-component.json` (schema 2) from a legacy engine directory.
pub fn parse_engine_component(raw: &str) -> LegacyEngineEvidence {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return LegacyEngineEvidence::default();
    };
    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let build_id = value.get("build_id").and_then(|v| v.as_str()).unwrap_or("");
    let cuda_variant =
        if build_id.to_ascii_lowercase().contains("cuda13") || build_id.contains("cuda13.0") {
            Some(CudaVariant::Cuda13)
        } else if build_id.to_ascii_lowercase().contains("cuda12") {
            Some(CudaVariant::Cuda12)
        } else {
            None
        };
    let min_nvidia_driver = value
        .get("min_driver")
        .and_then(|v| v.get("nvidia"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    LegacyEngineEvidence {
        version,
        cuda_variant,
        min_nvidia_driver,
        features_verified: false,
    }
}

/// Parse `BUILD.json` from a legacy engine directory.
pub fn parse_build_json(raw: &str) -> LegacyEngineEvidence {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return LegacyEngineEvidence::default();
    };
    let version = value
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let cuda = value.get("cuda").and_then(|v| v.as_str()).unwrap_or("");
    let cuda_variant = if cuda.starts_with("13") {
        Some(CudaVariant::Cuda13)
    } else if cuda.starts_with("12") {
        Some(CudaVariant::Cuda12)
    } else {
        None
    };
    LegacyEngineEvidence {
        version,
        cuda_variant,
        min_nvidia_driver: None,
        features_verified: false,
    }
}

/// Infer the CUDA build from the DLLs a legacy engine directory carries.
pub fn variant_from_dlls(dir: &Path) -> Option<CudaVariant> {
    if dir.join("cublas64_13.dll").is_file() || dir.join("cublasLt64_13.dll").is_file() {
        Some(CudaVariant::Cuda13)
    } else if dir.join("cublas64_12.dll").is_file() || dir.join("cublasLt64_12.dll").is_file() {
        Some(CudaVariant::Cuda12)
    } else {
        None
    }
}

/// Inspect a legacy root-level engine package without executing it.
pub fn inspect_legacy_engine_package(root: &Path) -> LegacyEngineEvidence {
    let dir = root.join(LEGACY_ENGINE_SUBDIR);
    let mut evidence = fs::read_to_string(dir.join("engine-component.json"))
        .ok()
        .map(|raw| parse_engine_component(&raw))
        .unwrap_or_default();
    if evidence.version.is_none() {
        if let Ok(raw) = fs::read_to_string(dir.join("BUILD.json")) {
            let build = parse_build_json(&raw);
            evidence.version = build.version;
            evidence.cuda_variant = evidence.cuda_variant.or(build.cuda_variant);
        }
    }
    if evidence.cuda_variant.is_none() {
        evidence.cuda_variant = variant_from_dlls(&dir);
    }
    evidence
}

/// Mark evidence as verified from `strata-q4-lite.exe --features`.
pub fn engine_features_evidence(output: &str) -> Option<LegacyEngineEvidence> {
    let mut version = None;
    let mut serve = false;
    for token in output.split_whitespace() {
        if let Some(v) = token.strip_prefix("version=") {
            version = Some(v.to_string());
        }
        if token == "serve=1" {
            serve = true;
        }
    }
    if !serve {
        return None;
    }
    Some(LegacyEngineEvidence {
        version,
        cuda_variant: None,
        min_nvidia_driver: None,
        features_verified: true,
    })
}

/// Compare dotted versions (`580.65` vs `581.15`). Unparseable parts sort low.
pub fn version_at_least(found: &str, minimum: &str) -> bool {
    fn parts(raw: &str) -> Vec<u64> {
        raw.trim()
            .split(|c: char| !c.is_ascii_digit())
            .filter(|p| !p.is_empty())
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    }
    let mut found = parts(found);
    let mut minimum = parts(minimum);
    let len = found.len().max(minimum.len());
    found.resize(len, 0);
    minimum.resize(len, 0);
    found >= minimum
}

/// Does the installed package's CUDA build run under the selected variant?
/// CUDA 12 builds run on every supported driver; a CUDA 13 build requires the
/// selector to have picked CUDA 13 for this driver + GPU.
pub fn variant_is_compatible(installed: Option<CudaVariant>, selected: CudaVariant) -> bool {
    match installed {
        Some(CudaVariant::Cuda12) | None => true,
        Some(CudaVariant::Cuda13) => selected == CudaVariant::Cuda13,
    }
}

/// True when the legacy package is the pinned upstream runtime and can run
/// under the selected CUDA variant and current driver.
pub fn legacy_engine_adoptable(
    evidence: &LegacyEngineEvidence,
    selected: CudaVariant,
    driver: Option<&str>,
) -> bool {
    if !evidence.trusts_upstream() {
        return false;
    }
    if !variant_is_compatible(evidence.cuda_variant, selected) {
        return false;
    }
    if let (Some(min), Some(driver)) = (evidence.min_nvidia_driver.as_deref(), driver) {
        if !version_at_least(driver, min) {
            return false;
        }
    }
    true
}

/// Read a versioned pair's manifest.
pub fn read_pair_manifest(dir: &Path) -> Result<PairManifest, String> {
    let path = dir.join(PAIR_MANIFEST_FILE);
    let bytes = fs::read(&path)
        .map_err(|e| format!("LOCAL_AI_IO: could not read {}: {e}", path.display()))?;
    let manifest: PairManifest = serde_json::from_slice(&bytes)
        .map_err(|e| format!("LOCAL_AI_CHECKSUM: invalid {}: {e}", path.display()))?;
    if manifest.schema != RUNTIME_STATE_SCHEMA {
        return Err(format!(
            "LOCAL_AI_CHECKSUM: unsupported pair manifest schema {} in {}",
            manifest.schema,
            path.display()
        ));
    }
    Ok(manifest)
}

/// Mark a fully extracted staging pair complete by writing its manifest last.
pub fn write_pair_manifest(
    pair_dir: &Path,
    variant: CudaVariant,
    control_sha256: &str,
    engine_sha256: &str,
) -> Result<(), String> {
    if !is_control_dir(&pair_dir.join(CONTROL_SUBDIR)) {
        return Err("LOCAL_AI_IO: the downloaded Control is incomplete.".to_string());
    }
    if engine_exe_in(&pair_dir.join(ENGINE_SUBDIR)).is_none() {
        return Err("LOCAL_AI_IO: the downloaded engine is incomplete.".to_string());
    }
    let manifest = PairManifest {
        schema: RUNTIME_STATE_SCHEMA,
        version: MANAGED_RUNTIME_VERSION.to_string(),
        variant,
        control_sha256: control_sha256.to_ascii_lowercase(),
        engine_sha256: engine_sha256.to_ascii_lowercase(),
        adopted_at: chrono::Utc::now().to_rfc3339(),
    };
    let path = pair_dir.join(PAIR_MANIFEST_FILE);
    let tmp = pair_dir.join(format!(".{PAIR_MANIFEST_FILE}.tmp"));
    let json = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("LOCAL_AI_IO: could not serialize the pair manifest: {e}"))?;
    fs::write(&tmp, json)
        .map_err(|e| format!("LOCAL_AI_IO: could not write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("LOCAL_AI_IO: could not finalize {}: {e}", path.display())
    })
}

/// Atomically rename a complete staging pair into `runtime\` and return its path.
///
/// If the destination already exists and is complete, the staging copy is
/// discarded and the existing directory is reused.
pub fn adopt_versioned_pair(
    root: &Path,
    staging_pair: &Path,
    variant: CudaVariant,
) -> Result<PathBuf, String> {
    let final_dir = versioned_pair_dir(root, MANAGED_RUNTIME_VERSION, variant);
    if versioned_pair_is_complete(&final_dir) {
        let _ = fs::remove_dir_all(staging_pair);
        return Ok(final_dir);
    }
    if final_dir.exists() {
        fs::remove_dir_all(&final_dir).map_err(|e| {
            format!(
                "LOCAL_AI_IO: could not clear the incomplete runtime at {}: {e}",
                final_dir.display()
            )
        })?;
    }
    fs::create_dir_all(runtime_dir(root)).map_err(|e| {
        format!(
            "LOCAL_AI_IO: could not create {}: {e}",
            runtime_dir(root).display()
        )
    })?;
    fs::rename(staging_pair, &final_dir).map_err(|e| {
        format!(
            "LOCAL_AI_IO: could not adopt the complete runtime pair into {}: {e}",
            final_dir.display()
        )
    })?;
    Ok(final_dir)
}

/// The complete pair the on-disk layout currently represents (state first,
/// then the legacy root layouts). Used to snapshot the pre-upgrade runtime.
pub fn current_complete_pair(root: &Path) -> Option<PairRef> {
    let state = read_state(root);
    if let Some(active) = state.active.filter(|p| pair_ref_is_complete(root, p)) {
        return Some(active);
    }
    let probe = probe_install(root);
    match probe.layout {
        InstallLayout::Versioned {
            version,
            variant,
            dir,
        } => Some(PairRef::versioned(
            version,
            variant,
            dir.strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| dir.to_string_lossy().to_string()),
        )),
        InstallLayout::LegacyQwen4Root => Some(PairRef::legacy_qwen4(
            probe.version.unwrap_or_default(),
            probe.variant,
        )),
        InstallLayout::LegacyInklingRoot => {
            Some(PairRef::legacy_inkling(probe.version.unwrap_or_default()))
        }
        InstallLayout::None | InstallLayout::Custom => None,
    }
}

/// Switch the active pair, keeping the previous complete pair for rollback.
pub fn activate_pair(root: &Path, pair: PairRef) -> Result<RuntimeState, String> {
    let mut state = read_state(root);
    if state.active.as_ref() != Some(&pair) {
        // Snapshot whatever is complete right now. This covers the unversioned
        // root install (no state.json yet) and same-revision variant changes.
        let current = current_complete_pair(root);
        if let Some(active) = current.filter(|active| active != &pair) {
            state.previous = Some(active);
        }
        state.active = Some(pair);
        state.schema = RUNTIME_STATE_SCHEMA;
        state.auto_upgrade_suppressed = false;
        write_state_atomic(root, &state)?;
    }
    Ok(state)
}

/// Swap to the retained previous pair. No downloads, no file moves. Marks the
/// rollback as manual so automatic upgrades do not replay it.
pub fn rollback_active_pair(root: &Path) -> Result<PairRef, String> {
    let mut state = read_state(root);
    let previous = state
        .previous
        .clone()
        .filter(|p| pair_ref_is_complete(root, p))
        .ok_or_else(|| {
            "LOCAL_AI_ROLLBACK: no complete previous Local AI runtime is available to roll back to."
                .to_string()
        })?;
    state.rollback();
    state.auto_upgrade_suppressed = true;
    write_state_atomic(root, &state)?;
    Ok(previous)
}

// ---------------------------------------------------------------------------
// Upgrade planning
// ---------------------------------------------------------------------------

const AIRGAP_PLAN_HINT: &str =
    "Air-gap mode is active: downloading is blocked. Import a SHA-256-verified offline model bundle from a local folder or USB drive instead.";

/// Bytes of legacy `.strata` weights that could be reclaimed once the GGUF
/// family is installed: the legacy trunk, its `PLE-Q4.gguf` table, and the
/// `MTP.strata` sidecar, counting only files that exist. Returns 0 while
/// `WeightFamily::Gguf` is not installed, because a `strata-q4-lite` engine
/// may still need those files to run.
pub fn reclaimable_legacy_bytes(root: &Path) -> u64 {
    if !WeightFamily::Gguf.installed(root) {
        return 0;
    }
    let dir = model_dir(root);
    [
        LEGACY_WEIGHTS_FILE_NAME,
        LEGACY_PLE_ARTIFACT.local_name,
        MTP_FILE_NAME,
    ]
    .iter()
    .map(|name| dir.join(name))
    .filter(|path| path.is_file())
    .filter_map(|path| fs::metadata(&path).ok())
    .map(|md| md.len())
    .fold(0u64, u64::saturating_add)
}

/// Read-only description of what an update would fetch or adopt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAiUpgradePlan {
    /// User-facing upstream Control version (`0.1.77`).
    pub target_version: String,
    /// Internal Kotoba migration revision. Never shown in the UI.
    pub managed_revision: String,
    pub installed_version: Option<String>,
    pub layout: String,
    pub update_available: bool,
    pub rollback_available: bool,
    pub legacy_inkling: bool,
    pub weights_present: bool,
    pub needs_runtime: bool,
    pub needs_weights: bool,
    /// The vision projector (`mmproj-BF16.gguf`) is missing.
    #[serde(default)]
    pub needs_vision: bool,
    pub needs_tokenizer: bool,
    pub needs_mtp_refresh: bool,
    pub adopt_legacy_in_place: bool,
    /// The legacy engine package proved it is the pinned upstream build (and
    /// its CUDA variant is compatible with this driver).
    pub legacy_engine_verified: bool,
    pub download_bytes: u64,
    pub required_free_bytes: u64,
    pub free_bytes: Option<u64>,
    pub space_ok: bool,
    pub cuda_variant: Option<String>,
    /// Weight family this plan leaves on disk (`gguf` for PolyStrata,
    /// `strata` for the legacy `strata-q4-lite` engine). Download accounting
    /// and the downloader both read it, so totals can never count the wrong
    /// family.
    #[serde(default)]
    pub weight_family: Option<WeightFamily>,
    pub driver_version: Option<String>,
    pub minimum_driver_version: Option<String>,
    pub driver_supported: bool,
    pub blocked_reason: Option<String>,
    /// Legacy `.strata` bytes reclaimable once the GGUF family is installed
    /// (see [`reclaimable_legacy_bytes`]). Defaults to 0 for plans persisted
    /// by older builds.
    #[serde(default)]
    pub reclaimable_legacy_bytes: u64,
}

/// Build the plan for `root`. `air_gap` only affects the blocked reason; the
/// needs flags are always reported so Settings can explain them.
pub fn build_plan(
    root: &Path,
    hardware_eligible: bool,
    air_gap: bool,
    selected_variant: CudaVariant,
    driver: Option<&str>,
) -> LocalAiUpgradePlan {
    build_plan_with_engine_check(
        root,
        hardware_eligible,
        air_gap,
        selected_variant,
        driver,
        None,
    )
}

/// Like [`build_plan`], but the caller may supply the result of running the
/// legacy engine's `--features` probe (metadata alone cannot prove a legacy
/// v0.1.5 `qwen4-engine\` package still runs). `None` means metadata-only.
pub fn build_plan_with_engine_check(
    root: &Path,
    hardware_eligible: bool,
    air_gap: bool,
    selected_variant: CudaVariant,
    driver: Option<&str>,
    engine_features_probe: Option<&str>,
) -> LocalAiUpgradePlan {
    let probe = probe_install(root);
    let mut engine_evidence = if probe.layout == InstallLayout::LegacyQwen4Root {
        inspect_legacy_engine_package(root)
    } else {
        LegacyEngineEvidence::default()
    };
    if let Some(output) = engine_features_probe {
        if let Some(verified) = engine_features_evidence(output) {
            engine_evidence.version = verified.version.or(engine_evidence.version);
            engine_evidence.features_verified = true;
        }
    }
    // Only adopt a legacy `strata-q4-lite` root in place when this machine is
    // staying on CUDA 12; a CUDA 13 machine upgrades to PolyStrata + GGUF + Vision.
    let legacy_adoptable = selected_variant == CudaVariant::Cuda12
        && probe.layout == InstallLayout::LegacyQwen4Root
        && probe
            .version
            .as_deref()
            .map(|v| v == UPSTREAM_RUNTIME_VERSION)
            .unwrap_or(false)
        && legacy_engine_adoptable(&engine_evidence, selected_variant, None);
    let installed_variant = probe.variant.or(engine_evidence.cuda_variant);
    let live_family = WeightFamily::for_engine(probe.engine_exe.as_deref());
    // Re-evaluate when the driver's CUDA choice changes: a CUDA 13 package is
    // unusable under a CUDA 12 choice (old driver / old GPU), and upgrading to
    // CUDA 13 migrates a legacy `strata-q4-lite` pair onto PolyStrata + Vision.
    let version_matches = probe.version.as_deref() == Some(MANAGED_RUNTIME_VERSION);
    let upgrades_to_polystrata =
        selected_variant == CudaVariant::Cuda13 && live_family.is_legacy_strata();
    let needs_runtime = if !probe.pair_complete {
        true
    } else if legacy_adoptable {
        // The pair on disk is the pinned upstream version for CUDA 12: adopt it in place.
        false
    } else {
        !version_matches
            || !variant_is_compatible(installed_variant, selected_variant)
            || upgrades_to_polystrata
    };
    // A runtime install replaces the engine, so the weights must match the
    // package that will be on disk. When the pair on disk stays, its engine
    // decides: `strata-q4-lite.exe` (CUDA 12 / adopted v0.1.5 installs) reads
    // the legacy `.strata` family, PolyStrata reads the GGUF shards.
    let live_weights_present = probe.has_qwen_weights && probe.has_qwen_ple;
    let needs_tokenizer = !probe.has_qwen_tokenizer;
    let adopt_legacy_in_place = legacy_adoptable && live_weights_present && !needs_tokenizer;
    let target_family = if needs_runtime && !adopt_legacy_in_place {
        WeightFamily::for_variant(selected_variant)
    } else {
        live_family
    };
    let needs_weights = !target_family.installed(root);
    // The picture reader (`strata-vision.exe`) ships with PolyStrata only, and
    // its projector is a GGUF file the legacy engine cannot use. The projector
    // is part of a complete PolyStrata install (~900 MB), but a legacy/custom
    // install without it still runs text-only.
    // Vision is only needed when a picture reader exists or is about to be
    // installed: either the live pair already carries `strata-vision.exe`,
    // or this plan fetches a CUDA 13 PolyStrata runtime (`needs_runtime`
    // with the CUDA 13 variant). A text-only GGUF-family install with no
    // vision binary and no runtime replacement must not demand the
    // projector forever.
    let needs_vision = !target_family.is_legacy_strata()
        && !probe.has_qwen_mmproj
        && (probe.vision_exe.is_some()
            || (needs_runtime && selected_variant == CudaVariant::Cuda13));
    // PolyStrata's GGUF build carries the Dec 7/8 MTP head inside shard 1: the
    // legacy `.strata` sidecar is only fetched for a `strata-q4-lite` install.
    let needs_mtp_refresh = target_family.is_legacy_strata()
        && (probe.queued_mtp != MtpSidecar::SizeMatches
            || probe.version.as_deref() != Some(MANAGED_RUNTIME_VERSION));
    let runtime_variant = if adopt_legacy_in_place {
        installed_variant.unwrap_or(selected_variant)
    } else {
        selected_variant
    };

    let mut download_bytes = 0u64;
    let mut largest_archive = 0u64;
    if needs_runtime {
        let engine = engine_artifact(selected_variant);
        download_bytes = download_bytes
            .saturating_add(CONTROL_ARTIFACT.size)
            .saturating_add(engine.size);
        largest_archive = largest_archive.max(engine.size);
        if let Some(support) = engine_support_artifact(selected_variant) {
            download_bytes = download_bytes.saturating_add(support.size);
            largest_archive = largest_archive.max(support.size);
        }
    }
    if needs_weights {
        for artifact in target_family.weight_artifacts() {
            download_bytes = download_bytes.saturating_add(artifact.size);
        }
    }
    if needs_vision && !air_gap {
        download_bytes = download_bytes.saturating_add(MMPROJ_ARTIFACT.size);
    }
    if needs_tokenizer {
        download_bytes = download_bytes.saturating_add(
            TOKENIZER_ARTIFACTS
                .iter()
                .filter(|a| a.required)
                .map(|a| a.size)
                .sum::<u64>(),
        );
    }
    if needs_mtp_refresh {
        // The legacy `.strata` MTP sidecar is optional. In air-gap mode it is
        // not fetched and must not make an otherwise complete install look
        // blocked.
        if !air_gap {
            download_bytes = download_bytes.saturating_add(LEGACY_MTP_ARTIFACT.size);
        }
    }
    let required_free_bytes = required_free_bytes(download_bytes, largest_archive);
    let free_bytes = available_space_bytes(root);
    let space_ok = space_suffices(free_bytes, required_free_bytes);

    // In air-gap mode a missing vision projector can never be downloaded,
    // so it must not make the plan report a permanently unsatisfiable
    // update; vision only counts toward `update_available` off air-gap.
    let update_available = !probe.legacy_inkling()
        && probe.weights_present
        && driver_is_supported(driver, selected_variant)
        && (needs_runtime
            || needs_weights
            || (needs_vision && !air_gap)
            || needs_tokenizer
            || needs_mtp_refresh);
    let driver_supported = driver_is_supported(driver, selected_variant);
    let blocked_reason = if !hardware_eligible {
        Some(
            "Built-in Local AI needs an NVIDIA graphics card with at least 8 GB of memory."
                .to_string(),
        )
    } else if !driver_supported {
        Some(format!(
            "LOCAL_AI_DRIVER: your NVIDIA driver ({}) is older than the minimum for Built-in Local AI ({} for the {} engine). Update your NVIDIA driver and try again — nothing was downloaded.",
            driver.unwrap_or("unknown"),
            selected_variant.min_driver(),
            selected_variant.as_str()
        ))
    } else if air_gap && download_bytes > 0 {
        Some(AIRGAP_PLAN_HINT.to_string())
    } else if !space_ok {
        Some(format!(
            "LOCAL_AI_NO_SPACE: need about {} GB free, but only {} GB is available.",
            format_gib(required_free_bytes),
            format_gib(free_bytes.unwrap_or(0))
        ))
    } else {
        None
    };

    LocalAiUpgradePlan {
        target_version: UPSTREAM_RUNTIME_VERSION.to_string(),
        managed_revision: MANAGED_RUNTIME_VERSION.to_string(),
        installed_version: probe.version.clone(),
        layout: probe.layout.as_str().to_string(),
        update_available,
        rollback_available: probe.rollback_available,
        legacy_inkling: probe.legacy_inkling(),
        weights_present: probe.weights_present,
        needs_runtime,
        needs_weights,
        needs_vision,
        needs_tokenizer,
        needs_mtp_refresh,
        adopt_legacy_in_place,
        legacy_engine_verified: engine_evidence.trusts_upstream()
            && variant_is_compatible(engine_evidence.cuda_variant, selected_variant),
        download_bytes,
        required_free_bytes,
        free_bytes,
        space_ok,
        cuda_variant: Some(runtime_variant.as_str().to_string()),
        weight_family: Some(target_family),
        driver_version: driver.map(str::to_string),
        minimum_driver_version: Some(selected_variant.min_driver().to_string()),
        driver_supported,
        blocked_reason,
        reclaimable_legacy_bytes: reclaimable_legacy_bytes(root),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new(tag: &str) -> Self {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("kotoba-managed-{tag}-{}-{seq}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp root");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }

        fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let dest = self.path.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).expect("parent");
            }
            fs::write(&dest, bytes).expect("write");
            dest
        }

        fn join_rel(base: &str, suffix: &str) -> String {
            if base.is_empty() {
                suffix.to_string()
            } else {
                format!("{base}/{suffix}")
            }
        }

        fn fake_control(&self, base: &str) {
            self.write(&Self::join_rel(base, "control/strata.py"), b"# control");
            self.write(
                &Self::join_rel(base, "control/python/python.exe"),
                b"python",
            );
            self.write(
                &Self::join_rel(base, "control/VERSION"),
                MANAGED_RUNTIME_VERSION.as_bytes(),
            );
        }

        /// A legacy `qwen4-engine\` package that identifies itself as the
        /// pinned 0.1.77 CUDA 13 build (metadata + DLLs, as v0.1.5 left it).
        fn fake_engine_package(&self, base: &str, variant: CudaVariant) {
            self.fake_engine_package_exe(base, variant, LEGACY_QWEN4_ENGINE_EXE);
        }

        fn fake_engine_package_exe(&self, base: &str, variant: CudaVariant, exe: &str) {
            let dir = Self::join_rel(base, LEGACY_ENGINE_SUBDIR);
            self.write(&format!("{dir}/{exe}"), b"engine");
            let (build, dll) = match variant {
                CudaVariant::Cuda13 => ("84b1e8307f54+cuda13.0", "cublas64_13.dll"),
                CudaVariant::Cuda12 => ("84b1e8307f54+cuda12.9", "cublas64_12.dll"),
            };
            self.write(
                &format!("{dir}/engine-component.json"),
                format!(
                    "{{\"schema_version\":2,\"version\":\"0.1.77\",\"build_id\":\"{build}\",\"min_driver\":{{\"nvidia\":\"{}\"}}}}",
                    variant.min_driver()
                )
                .as_bytes(),
            );
            self.write(&format!("{dir}/{dll}"), b"dll");
        }

        /// A complete Qwen4 weight family (both GGUF shards, the vision
        /// projector, the required tokenizer files).
        fn fake_weight_family(&self) {
            self.write(&format!("{MODEL_SUBDIR}/{WEIGHTS_FILE_NAME}"), b"shard1");
            self.write(
                &format!("{MODEL_SUBDIR}/{}", PLE_ARTIFACT.local_name),
                b"shard2",
            );
            self.write(&format!("{MODEL_SUBDIR}/{MMPROJ_FILE_NAME}"), b"mmproj");
            for artifact in TOKENIZER_ARTIFACTS.iter().filter(|a| a.required) {
                self.write(
                    &format!("{TOKENIZER_SUBDIR}/{}", artifact.local_name),
                    b"tok",
                );
            }
        }

        /// The legacy `.strata` family `strata-q4-lite.exe` loads (trunk,
        /// `PLE-Q4.gguf` table, `.strata` MTP head) plus the tokenizer.
        fn fake_legacy_weight_family(&self) {
            self.write(
                &format!("{MODEL_SUBDIR}/{LEGACY_WEIGHTS_FILE_NAME}"),
                b"strata",
            );
            self.write(
                &format!("{MODEL_SUBDIR}/{}", LEGACY_PLE_ARTIFACT.local_name),
                b"ple",
            );
            for artifact in TOKENIZER_ARTIFACTS.iter().filter(|a| a.required) {
                self.write(
                    &format!("{TOKENIZER_SUBDIR}/{}", artifact.local_name),
                    b"tok",
                );
            }
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn pinned_artifact_table_is_self_consistent_and_pins_polystrata_and_vision() {
        assert!(pinned_table_is_consistent());

        // Engine: PolyStrata's CUDA 13 zip, verified against the release API.
        let poly = engine_artifact(CudaVariant::Cuda13);
        assert_eq!(poly.size, 91_904_813);
        assert_eq!(
            poly.sha256,
            "6d48242b2ca251f280530652bbd434c41aba64530e72db07faa653bbf57d762c"
        );
        assert!(poly.local_name.ends_with(".zip"));
        assert!(poly.url.contains("v0.2.20-poly.12"));
        // The CUDA 13 runtime DLLs / legacy engine come from the q4-lite package.
        let support = engine_support_artifact(CudaVariant::Cuda13).expect("cuda13 support");
        assert_eq!(
            support.sha256,
            "01fadbf3d2e33d00c9a1be936c80a99563525a59e82b1d6fd6141341fc52b808"
        );
        assert!(support.local_name.ends_with(".tar.gz"));
        assert!(archive_is_zip(&poly.local_name));
        assert!(!archive_is_zip(&support.local_name));
        assert!(engine_support_artifact(CudaVariant::Cuda12).is_none());
        assert_eq!(
            engine_artifact(CudaVariant::Cuda12).sha256,
            "7960a610a567d6cc3c3c14e5ca88edac75b2de9f51f4d9be1f95165d7638db8a"
        );

        // Weights: a 2-shard GGUF build; shard 2 keeps the `00002-of-00002`
        // suffix so PolyStrata auto-loads it beside shard 1.
        assert_eq!(WEIGHTS_ARTIFACT.size, 15_537_914_144);
        assert_eq!(
            WEIGHTS_ARTIFACT.sha256,
            "6c9edd5ee7913f23bb57160408b0f9c7acf9d92354b84dcaba7bdbc0a0e5b033"
        );
        assert!(WEIGHTS_FILE_NAME.ends_with("-00001-of-00002.gguf"));
        assert_eq!(PLE_ARTIFACT.size, 11_520_258_240);
        assert_eq!(
            PLE_ARTIFACT.sha256,
            "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4"
        );
        assert_eq!(PLE_ARTIFACT.local_name, PLE_SHARD_FILE_NAME);
        assert!(PLE_ARTIFACT.local_name.ends_with("-00002-of-00002.gguf"));

        // Vision projector: pinned, required, and part of the weight family.
        assert_eq!(MMPROJ_ARTIFACT.role, ArtifactRole::Vision);
        assert_eq!(MMPROJ_ARTIFACT.size, 902_822_144);
        assert_eq!(
            MMPROJ_ARTIFACT.sha256,
            "db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e"
        );
        assert!(MMPROJ_ARTIFACT.required);
        assert!(weight_family_artifacts().contains(&MMPROJ_ARTIFACT));

        // The `.strata` MTP sidecar survives for legacy installs only.
        assert_eq!(
            LEGACY_MTP_ARTIFACT.sha256,
            "33251c4b0d37c7f1daae070c85d27636310a097a7353f5595f6e9114a4632248"
        );
        assert_eq!(LEGACY_MTP_ARTIFACT.size, 375_226_368);
        assert_eq!(LEGACY_MTP_ARTIFACT.local_name, "Qwen4-35B-A3B-MTP.strata");
        assert!(LEGACY_MTP_ARTIFACT
            .url
            .contains("Qwen4-35B-A3B-MTP-ptq-e45bb9529f2e.strata"));
        assert!(!LEGACY_MTP_ARTIFACT.required);
        assert!(weight_family_artifacts()
            .iter()
            .all(|a| a.role != ArtifactRole::Mtp));

        // Control pins only the four tokenizer files we require.
        let required: Vec<_> = TOKENIZER_ARTIFACTS.iter().filter(|a| a.required).collect();
        assert_eq!(required.len(), 4);
        assert!(required.iter().all(|a| a.sha256.len() == 64));
    }

    #[test]
    fn engine_exe_detection_prefers_polystrata_and_accepts_the_legacy_binary() {
        let root = TempRoot::new("engine-exe");
        let engine = root.path().join(ENGINE_SUBDIR);
        fs::create_dir_all(&engine).unwrap();
        assert!(engine_exe_in(&engine).is_none());

        fs::write(engine.join(LEGACY_QWEN4_ENGINE_EXE), b"legacy").unwrap();
        assert_eq!(
            engine_exe_in(&engine).as_deref(),
            Some(engine.join(LEGACY_QWEN4_ENGINE_EXE).as_path())
        );
        assert!(!is_polystrata_engine(&engine.join(LEGACY_QWEN4_ENGINE_EXE)));

        fs::write(engine.join(ENGINE_EXE_NAME), b"poly").unwrap();
        assert_eq!(
            engine_exe_in(&engine).as_deref(),
            Some(engine.join(ENGINE_EXE_NAME).as_path())
        );
        assert!(is_polystrata_engine(&engine.join(ENGINE_EXE_NAME)));
        assert!(vision_exe_in(&engine).is_none());
        fs::write(engine.join(VISION_EXE_NAME), b"vision").unwrap();
        assert_eq!(
            vision_exe_in(&engine).as_deref(),
            Some(engine.join(VISION_EXE_NAME).as_path())
        );
    }

    #[test]
    fn cuda_variant_uses_the_package_driver_floors() {
        assert_eq!(
            select_cuda_variant(Some("581.15"), Some("8.9")),
            CudaVariant::Cuda13
        );
        assert_eq!(
            select_cuda_variant(Some("580.65"), Some("7.5")),
            CudaVariant::Cuda13
        );
        assert_eq!(
            select_cuda_variant(Some("580.64"), Some("8.9")),
            CudaVariant::Cuda12
        );
        assert_eq!(
            select_cuda_variant(Some("576.02"), Some("8.9")),
            CudaVariant::Cuda12
        );
        assert_eq!(
            select_cuda_variant(Some("581.15"), Some("7.0")),
            CudaVariant::Cuda12
        );
        assert_eq!(select_cuda_variant(None, Some("8.9")), CudaVariant::Cuda12);
        assert_eq!(
            select_cuda_variant(Some("581.15"), None),
            CudaVariant::Cuda12
        );

        // Driver floor: cuda12 576.02, cuda13 580.65; unknown never blocks.
        assert!(driver_is_supported(Some("576.02"), CudaVariant::Cuda12));
        assert!(!driver_is_supported(Some("576.01"), CudaVariant::Cuda12));
        assert!(!driver_is_supported(Some("580.64"), CudaVariant::Cuda13));
        assert!(driver_is_supported(Some("580.65"), CudaVariant::Cuda13));
        assert!(driver_is_supported(None, CudaVariant::Cuda13));
        assert!(version_at_least("580.65", "580.65"));
        assert!(version_at_least("580.97", "580.65"));
        assert!(!version_at_least("580.6", "580.65"));

        assert_eq!(parse_driver_major(" 580.97 "), Some(580));
        assert_eq!(parse_driver_major("nonsense"), None);
        assert_eq!(parse_compute_cap("12.0"), Some((12, 0)));
        assert_eq!(parse_compute_cap("bad"), None);
        assert_eq!(
            parse_cuda_version_header("Fri Dec  8 15:00:00 2026\n| NVIDIA-SMI 581.15   Driver Version: 581.15   CUDA Version: 13.0 |"),
            Some((13, 0))
        );
        assert_eq!(CudaVariant::parse("13"), Some(CudaVariant::Cuda13));
        assert_eq!(CudaVariant::parse("12"), Some(CudaVariant::Cuda12));
    }

    #[test]
    fn legacy_engine_metadata_and_features_probe_gate_adoption() {
        let component = r#"{"schema_version":2,"version":"0.1.77","build_id":"84b1e8307f54+cuda13.0","min_driver":{"nvidia":"580.65"}}"#;
        let evidence = parse_engine_component(component);
        assert_eq!(evidence.version.as_deref(), Some("0.1.77"));
        assert_eq!(evidence.cuda_variant, Some(CudaVariant::Cuda13));
        assert_eq!(evidence.min_nvidia_driver.as_deref(), Some("580.65"));
        assert!(legacy_engine_adoptable(
            &evidence,
            CudaVariant::Cuda13,
            Some("581.15")
        ));
        assert!(!legacy_engine_adoptable(
            &evidence,
            CudaVariant::Cuda12,
            Some("581.15")
        ));
        assert!(!legacy_engine_adoptable(
            &evidence,
            CudaVariant::Cuda13,
            Some("580.64")
        ));

        let build = parse_build_json(r#"{"version":"0.1.77","cuda":"12.9"}"#);
        assert_eq!(build.cuda_variant, Some(CudaVariant::Cuda12));
        assert!(legacy_engine_adoptable(&build, CudaVariant::Cuda13, None));

        // A legacy package with no metadata is adopted only when the binary
        // actually answered `--features` with a serving build.
        let unknown = LegacyEngineEvidence::default();
        assert!(!legacy_engine_adoptable(
            &unknown,
            CudaVariant::Cuda13,
            None
        ));
        let probed = engine_features_evidence(
            "features vision=1 mtp=1 loop=1 parallel=1 serve=1 dflash2=1 version=0.1.77",
        )
        .unwrap();
        assert!(probed.features_verified);
        assert!(legacy_engine_adoptable(&probed, CudaVariant::Cuda13, None));
        assert!(engine_features_evidence("features serve=0 version=0.1.77").is_none());
        assert_eq!(
            variant_is_compatible(Some(CudaVariant::Cuda12), CudaVariant::Cuda13),
            true
        );
        assert_eq!(
            variant_is_compatible(Some(CudaVariant::Cuda13), CudaVariant::Cuda12),
            false
        );
    }

    #[test]
    fn resume_decisions_append_only_on_matching_ranges() {
        assert_eq!(
            decide_resume(0, 100, 200, None).unwrap(),
            ResumeDecision::Restart
        );
        assert_eq!(
            decide_resume(40, 100, 206, Some("bytes 40-99/100")).unwrap(),
            ResumeDecision::Append
        );
        assert_eq!(
            decide_resume(40, 100, 200, None).unwrap(),
            ResumeDecision::Restart
        );
        assert_eq!(
            decide_resume(40, 100, 206, None).unwrap(),
            ResumeDecision::Restart
        );
        // A mismatched resume request is discarded and restarted cleanly.
        assert_eq!(
            decide_resume(40, 100, 206, Some("bytes 10-99/100")).unwrap(),
            ResumeDecision::Restart
        );
        assert_eq!(
            decide_resume(40, 100, 206, Some("bytes 40-99/101")).unwrap(),
            ResumeDecision::Restart
        );
        assert_eq!(parse_content_range("bytes 40-99/*"), Some((40, 99, 0)));
        assert_eq!(
            part_path(Path::new("a/b/Qwen.strata")).file_name().unwrap(),
            "Qwen.strata.part"
        );
    }

    #[test]
    fn dropped_connections_resume_but_bad_bytes_do_not() {
        // The exact shapes `local_ai::mod::download_once` builds.
        assert_eq!(
            classify_download_failure(
                "LOCAL_AI_HTTP: download interrupted: error decoding response body"
            ),
            DownloadFailure::Transient,
            "a dropped body resumes from the .part file"
        );
        assert_eq!(
            classify_download_failure("LOCAL_AI_HTTP: download failed: error sending request"),
            DownloadFailure::Transient,
            "a connect/DNS/TLS failure is worth another try"
        );
        assert_eq!(
            classify_download_failure(
                "LOCAL_AI_CHECKSUM: mmproj-BF16.gguf is 1200 bytes, expected 902822144 — the connection closed early. Retry to resume the download."
            ),
            DownloadFailure::Transient,
            "a short body is a resume, not a corrupt file"
        );
        // Throttling and a restarting mirror back off and try again.
        for message in [
            "LOCAL_AI_HTTP: download failed for x.gguf (HTTP 429).",
            "LOCAL_AI_HTTP: download failed for x.gguf (HTTP 408).",
            "LOCAL_AI_HTTP: download failed for x.gguf (HTTP 503).",
        ] {
            assert_eq!(
                classify_download_failure(message),
                DownloadFailure::Transient,
                "{message}"
            );
        }
        assert_eq!(http_status_in("… (HTTP 503)."), Some(503));
        assert_eq!(http_status_in("no status here"), None);
        assert_eq!(
            classify_download_failure(
                "LOCAL_AI_HTTP: download failed for x.gguf (HTTP 416); restarting the file."
            ),
            DownloadFailure::Transient,
            "416 drops the part and starts over"
        );
        // Things another attempt cannot fix.
        assert_eq!(
            classify_download_failure(
                "LOCAL_AI_CHECKSUM: x.gguf failed SHA-256 verification. The file was discarded; please retry."
            ),
            DownloadFailure::Permanent,
            "the same bytes would hash the same way"
        );
        assert_eq!(
            classify_download_failure("LOCAL_AI_HTTP: download failed for x.gguf (HTTP 404)."),
            DownloadFailure::Permanent,
            "a withdrawn file will still be gone on the next attempt"
        );
        assert_eq!(
            classify_download_failure("LOCAL_AI_HTTP: download failed for x.gguf (HTTP 400)."),
            DownloadFailure::Permanent,
            "a request the host refuses will be refused again"
        );
        assert_eq!(
            classify_download_failure("LOCAL_AI_IO: disk write error: no space left on device"),
            DownloadFailure::Permanent
        );
        assert_eq!(
            classify_download_failure("LOCAL_AI_CANCEL: Setup was cancelled."),
            DownloadFailure::Permanent
        );
        assert_eq!(
            classify_download_failure("something nobody wrote"),
            DownloadFailure::Permanent,
            "an unrecognised failure is surfaced, never retried into a loop"
        );
    }

    #[test]
    fn retry_backoff_starts_short_and_stops_growing() {
        assert_eq!(download_retry_delay(1), Duration::from_secs(2));
        assert_eq!(download_retry_delay(2), Duration::from_secs(4));
        assert_eq!(download_retry_delay(3), Duration::from_secs(8));
        assert_eq!(download_retry_delay(4), Duration::from_secs(16));
        assert_eq!(download_retry_delay(9), Duration::from_secs(16));
        assert_eq!(download_retry_delay(0), Duration::from_secs(2));
        assert!(
            DOWNLOAD_ATTEMPTS >= 3,
            "one flaky minute should not end a 27 GB download"
        );
    }

    #[test]
    fn space_helpers_parse_df_and_only_block_on_known_shortfall() {
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted\n/dev/nvme0n1p1 1000000 400000 600000 40% /\n";
        assert_eq!(parse_df_output(df), Some(600_000 * 1024));
        assert!(space_suffices(None, u64::MAX));
        assert!(space_suffices(Some(10), 10));
        assert!(!space_suffices(Some(9), 10));
        assert_eq!(required_free_bytes(0, 0), FREE_SPACE_MARGIN_BYTES);
        assert!(required_free_bytes(5, 7) >= 12);
        assert!(aggregate_percent(50, 100, 0.0, 92.0).round() == 46.0);
        assert_eq!(aggregate_percent(0, 0, 7.0, 92.0), 7.0);
    }

    #[test]
    fn state_round_trips_atomically_and_rollback_swaps_pairs() {
        let root = TempRoot::new("state");
        let variant = CudaVariant::Cuda13;
        let pair = PairRef::versioned("0.1.77.1", variant, "runtime/0.1.77.1-cuda13");
        activate_pair(root.path(), pair.clone()).expect("activate");
        let state = read_state(root.path());
        assert_eq!(state.active, Some(pair.clone()));
        assert!(state.previous.is_none());
        assert!(state_path(root.path()).is_file());

        // Rollback without a previous pair is a typed error, never a panic.
        assert!(rollback_active_pair(root.path())
            .unwrap_err()
            .starts_with("LOCAL_AI_ROLLBACK:"));

        // Add a complete previous pair and let rollback swap the pointers.
        let older = PairRef::legacy_qwen4(UPSTREAM_RUNTIME_VERSION, Some(CudaVariant::Cuda12));
        root.fake_control("");
        fs::create_dir_all(root.path().join(LEGACY_ENGINE_SUBDIR)).unwrap();
        fs::write(
            root.path().join(LEGACY_ENGINE_SUBDIR).join(ENGINE_EXE_NAME),
            b"exe",
        )
        .unwrap();
        // The legacy pair's engine is PolyStrata, so rollback completeness
        // also requires the GGUF weight family on disk.
        root.fake_weight_family();
        let mut st = read_state(root.path());
        st.previous = Some(older.clone());
        write_state_atomic(root.path(), &st).unwrap();
        assert!(probe_install(root.path()).rollback_available);
        assert!(!read_state(root.path()).auto_upgrade_suppressed);
        assert_eq!(rollback_active_pair(root.path()).unwrap(), older);
        let after = read_state(root.path());
        assert_eq!(after.active, Some(older));
        assert_eq!(after.previous, Some(pair));
        assert!(
            after.auto_upgrade_suppressed,
            "manual rollback must not auto-replay"
        );

        // A same-revision variant change is retained for rollback too.
        let variant_root = TempRoot::new("variant-rollback");
        let staging = variant_root.path().join(STAGING_DIR).join("p").join("pair");
        variant_root.fake_control(".staging/p/pair");
        fs::create_dir_all(staging.join(ENGINE_SUBDIR)).unwrap();
        fs::write(staging.join(ENGINE_SUBDIR).join(ENGINE_EXE_NAME), b"engine").unwrap();
        fs::write(staging.join(ENGINE_SUBDIR).join(VISION_EXE_NAME), b"vision").unwrap();
        write_pair_manifest(
            &staging,
            CudaVariant::Cuda13,
            &"a".repeat(64),
            &"b".repeat(64),
        )
        .unwrap();
        let cuda13_dir =
            adopt_versioned_pair(variant_root.path(), &staging, CudaVariant::Cuda13).unwrap();
        let cuda13_rel = cuda13_dir
            .strip_prefix(variant_root.path())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        // Both pairs run PolyStrata engines, so the GGUF family must be
        // installed for either to count as a complete (rollbackable) pair.
        variant_root.fake_weight_family();
        activate_pair(
            variant_root.path(),
            PairRef::versioned(MANAGED_RUNTIME_VERSION, CudaVariant::Cuda13, cuda13_rel),
        )
        .unwrap();
        // A cuda12 pair of the SAME revision becomes active (driver change).
        let staging12 = variant_root.path().join(STAGING_DIR).join("q").join("pair");
        variant_root.fake_control(".staging/q/pair");
        fs::create_dir_all(staging12.join(ENGINE_SUBDIR)).unwrap();
        fs::write(
            staging12.join(ENGINE_SUBDIR).join(ENGINE_EXE_NAME),
            b"engine",
        )
        .unwrap();
        fs::write(
            staging12.join(ENGINE_SUBDIR).join(VISION_EXE_NAME),
            b"vision",
        )
        .unwrap();
        write_pair_manifest(
            &staging12,
            CudaVariant::Cuda12,
            &"a".repeat(64),
            &"b".repeat(64),
        )
        .unwrap();
        let cuda12_dir =
            adopt_versioned_pair(variant_root.path(), &staging12, CudaVariant::Cuda12).unwrap();
        let cuda12_rel = cuda12_dir
            .strip_prefix(variant_root.path())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let cuda12_pair =
            PairRef::versioned(MANAGED_RUNTIME_VERSION, CudaVariant::Cuda12, cuda12_rel);
        activate_pair(variant_root.path(), cuda12_pair.clone()).unwrap();
        let st = read_state(variant_root.path());
        assert_eq!(
            st.previous.as_ref().map(|p| p.variant),
            Some(Some(CudaVariant::Cuda13))
        );
        assert_eq!(
            rollback_active_pair(variant_root.path()).unwrap().variant,
            Some(CudaVariant::Cuda13)
        );
    }

    #[test]
    fn complete_pair_is_adopted_atomically_and_incomplete_staging_is_rejected() {
        let root = TempRoot::new("adopt");
        let staging = root.path().join(STAGING_DIR).join("job").join("pair");
        root.fake_control(".staging/job/pair");
        fs::create_dir_all(staging.join(ENGINE_SUBDIR)).unwrap();
        fs::write(staging.join(ENGINE_SUBDIR).join(ENGINE_EXE_NAME), b"engine").unwrap();
        fs::write(staging.join(ENGINE_SUBDIR).join(VISION_EXE_NAME), b"vision").unwrap();

        // Manifest must be written last; missing engine fails closed.
        let broken = root.path().join(STAGING_DIR).join("broken");
        root.fake_control(".staging/broken");
        assert!(write_pair_manifest(
            &broken,
            CudaVariant::Cuda13,
            &"a".repeat(64),
            &"b".repeat(64)
        )
        .is_err());

        write_pair_manifest(
            &staging,
            CudaVariant::Cuda13,
            &"a".repeat(64),
            &"b".repeat(64),
        )
        .expect("manifest");
        let final_dir =
            adopt_versioned_pair(root.path(), &staging, CudaVariant::Cuda13).expect("adopt");
        assert_eq!(
            final_dir,
            versioned_pair_dir(root.path(), MANAGED_RUNTIME_VERSION, CudaVariant::Cuda13)
        );
        assert!(final_dir.join(PAIR_MANIFEST_FILE).is_file());
        assert!(!staging.exists(), "staging pair moved, not copied");

        let manifest = read_pair_manifest(&final_dir).unwrap();
        assert_eq!(manifest.variant, CudaVariant::Cuda13);
        assert_eq!(manifest.version, MANAGED_RUNTIME_VERSION);

        // Re-adopting reuses the complete pair.
        let second = root.path().join(STAGING_DIR).join("job2").join("pair");
        root.fake_control(".staging/job2/pair");
        fs::create_dir_all(second.join(ENGINE_SUBDIR)).unwrap();
        fs::write(second.join(ENGINE_SUBDIR).join(ENGINE_EXE_NAME), b"engine").unwrap();
        fs::write(second.join(ENGINE_SUBDIR).join(VISION_EXE_NAME), b"vision").unwrap();
        write_pair_manifest(
            &second,
            CudaVariant::Cuda13,
            &"a".repeat(64),
            &"b".repeat(64),
        )
        .unwrap();
        assert_eq!(
            adopt_versioned_pair(root.path(), &second, CudaVariant::Cuda13).unwrap(),
            final_dir
        );
        assert!(!second.exists());
    }

    #[test]
    fn probe_detects_legacy_root_qwen_and_legacy_inkling_layouts() {
        let qwen = TempRoot::new("legacy-qwen");
        qwen.fake_control("");
        fs::write(
            qwen.write("control/VERSION", b"0.1.77").as_path(),
            b"0.1.77",
        )
        .unwrap();
        qwen.fake_engine_package("", CudaVariant::Cuda13);
        let probe = probe_install(qwen.path());
        assert_eq!(probe.layout, InstallLayout::LegacyQwen4Root);
        assert_eq!(probe.version.as_deref(), Some("0.1.77"));
        assert!(probe.pair_complete);
        assert!(!probe.has_qwen_weights);
        assert!(probe.legacy_inkling() == false);

        let ink = TempRoot::new("legacy-inkling");
        ink.fake_control("");
        fs::write(ink.write("control/VERSION", b"0.1.70").as_path(), b"0.1.70").unwrap();
        fs::create_dir_all(ink.path().join(LEGACY_INKLING_ENGINE_SUBDIR)).unwrap();
        fs::write(
            ink.path()
                .join(LEGACY_INKLING_ENGINE_SUBDIR)
                .join(LEGACY_INKLING_ENGINE_EXE),
            b"exe",
        )
        .unwrap();
        let probe = probe_install(ink.path());
        assert_eq!(probe.layout, InstallLayout::LegacyInklingRoot);
        assert!(probe.legacy_inkling());
        assert_eq!(probe.version.as_deref(), Some("0.1.70"));

        let empty = TempRoot::new("empty");
        let probe = probe_install(empty.path());
        assert_eq!(probe.layout, InstallLayout::None);
        assert!(!probe.pair_complete);
        assert!(!probe.installed());
    }

    #[test]
    fn plan_adopts_matching_legacy_pair_on_cuda12_and_upgrades_on_cuda13() {
        let root = TempRoot::new("plan-legacy");
        root.fake_control("");
        fs::write(root.write("control/VERSION", b"").as_path(), b"0.1.77").unwrap();
        // A v0.1.5 install: `strata-q4-lite.exe` beside the `.strata` family.
        root.fake_engine_package("", CudaVariant::Cuda12);
        root.fake_legacy_weight_family();

        // On CUDA 12, the matching legacy pair is adopted in place.
        let cuda12_plan = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda12,
            Some("576.02"),
        );
        assert_eq!(cuda12_plan.layout, "legacy_qwen4");
        assert_eq!(cuda12_plan.installed_version.as_deref(), Some("0.1.77"));
        assert!(cuda12_plan.legacy_engine_verified);
        assert!(cuda12_plan.adopt_legacy_in_place);
        assert!(
            !cuda12_plan.needs_runtime,
            "matching upstream CUDA 12 pair is adopted, not re-downloaded"
        );
        assert!(!cuda12_plan.needs_weights);
        assert!(!cuda12_plan.needs_vision);
        assert!(!cuda12_plan.needs_tokenizer);
        assert!(
            cuda12_plan.needs_mtp_refresh,
            "the legacy engine still wants the `.strata` sidecar"
        );
        assert_eq!(cuda12_plan.download_bytes, LEGACY_MTP_ARTIFACT.size);
        assert!(cuda12_plan.update_available);
        assert!(cuda12_plan.blocked_reason.is_none());

        // On CUDA 13, a legacy `strata-q4-lite` install upgrades to PolyStrata + GGUF + Vision.
        let cuda13_plan = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert!(cuda13_plan.needs_runtime);
        assert!(!cuda13_plan.adopt_legacy_in_place);
        assert_eq!(cuda13_plan.weight_family, Some(WeightFamily::Gguf));
        assert!(cuda13_plan.needs_weights);
        assert!(cuda13_plan.needs_vision);
        assert!(!cuda13_plan.needs_mtp_refresh);
        assert!(cuda13_plan.update_available);
        assert!(
            cuda13_plan.blocked_reason.is_none() || !cuda13_plan.space_ok,
            "unexpected block reason on CUDA 13 upgrade: {:?}",
            cuda13_plan.blocked_reason
        );

        // A versioned CUDA 12 pair also upgrades to PolyStrata once the machine has CUDA 13.
        let v12 = TempRoot::new("plan-v12-to-v13");
        let pair_rel = format!("{RUNTIME_DIR}/{MANAGED_RUNTIME_VERSION}-cuda12");
        v12.fake_control(&pair_rel);
        v12.write(
            &format!("{pair_rel}/{ENGINE_SUBDIR}/{LEGACY_QWEN4_ENGINE_EXE}"),
            b"engine",
        );
        write_pair_manifest(
            &v12.path().join(&pair_rel),
            CudaVariant::Cuda12,
            CONTROL_ARTIFACT.sha256,
            CudaVariant::Cuda12.engine_sha256(),
        )
        .unwrap();
        let state = RuntimeState {
            schema: RUNTIME_STATE_SCHEMA,
            active: Some(PairRef::versioned(
                MANAGED_RUNTIME_VERSION,
                CudaVariant::Cuda12,
                pair_rel,
            )),
            previous: None,
            auto_upgrade_suppressed: false,
        };
        write_state_atomic(v12.path(), &state).unwrap();
        v12.fake_legacy_weight_family();
        let upgrade = build_plan(v12.path(), true, false, CudaVariant::Cuda13, Some("581.15"));
        assert!(upgrade.needs_runtime);
        assert_eq!(upgrade.cuda_variant.as_deref(), Some("cuda13"));
        assert_eq!(upgrade.weight_family, Some(WeightFamily::Gguf));
        assert!(upgrade.needs_weights);
        assert!(upgrade.needs_vision);
        assert!(upgrade.update_available);

        // Metadata alone cannot prove a legacy package: no metadata means the
        // pinned runtime pair is fetched instead of being trusted.
        let bare = TempRoot::new("plan-legacy-bare");
        bare.fake_control("");
        fs::write(bare.write("control/VERSION", b"").as_path(), b"0.1.77").unwrap();
        bare.write("qwen4-engine/strata-q4-lite.exe", b"exe");
        bare.fake_legacy_weight_family();
        let bare_plan = build_plan(
            bare.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert!(!bare_plan.adopt_legacy_in_place);
        assert!(bare_plan.needs_runtime);

        // Air-gap with only the optional MTP refresh pending (CUDA 12 legacy adoption)
        // must NOT block: the runtime, weights and tokenizer are already complete offline.
        let airgap = build_plan(root.path(), true, true, CudaVariant::Cuda12, Some("576.02"));
        assert!(airgap.blocked_reason.is_none());
        assert_eq!(airgap.download_bytes, 0);

        // A required download in air-gap still blocks with the air-gap reason.
        let fresh = TempRoot::new("plan-airgap-required");
        let fresh_plan = build_plan(
            fresh.path(),
            true,
            true,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert!(fresh_plan
            .blocked_reason
            .unwrap()
            .starts_with("Air-gap mode is active"));

        // Offline legacy Inkling must not be presented as an automatic upgrade.
        let ink = TempRoot::new("plan-inkling");
        ink.fake_control("");
        fs::write(ink.write("control/VERSION", b"").as_path(), b"0.1.70").unwrap();
        fs::create_dir_all(ink.path().join(LEGACY_INKLING_ENGINE_SUBDIR)).unwrap();
        fs::write(
            ink.path()
                .join(LEGACY_INKLING_ENGINE_SUBDIR)
                .join(LEGACY_INKLING_ENGINE_EXE),
            b"exe",
        )
        .unwrap();
        ink.write(
            &format!("{LEGACY_INKLING_MODEL_SUBDIR}/{LEGACY_INKLING_WEIGHTS_NAME}"),
            b"w",
        );
        let plan = build_plan(ink.path(), true, false, CudaVariant::Cuda13, Some("581.15"));
        assert!(plan.legacy_inkling);
        assert!(
            !plan.update_available,
            "legacy Inkling needs explicit user consent"
        );
        assert!(
            plan.needs_weights,
            "an explicit migration fetches the Qwen weights"
        );
        assert!(plan.download_bytes > WEIGHTS_ARTIFACT.size);

        // A driver below the cuda12 floor blocks before any download.
        let blocked = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda12,
            Some("556.12"),
        );
        assert!(!blocked.driver_supported);
        assert!(blocked
            .blocked_reason
            .unwrap()
            .starts_with("LOCAL_AI_DRIVER:"));
    }

    #[test]
    fn cuda12_installs_the_strata_family_for_the_legacy_engine_only() {
        // Family tables: CUDA 13 -> PolyStrata GGUF, CUDA 12 -> `.strata`.
        let cuda13 = weight_family_artifacts_for(CudaVariant::Cuda13);
        let cuda12 = weight_family_artifacts_for(CudaVariant::Cuda12);
        assert!(cuda13.contains(&WEIGHTS_ARTIFACT));
        assert!(cuda13.contains(&PLE_ARTIFACT));
        assert!(cuda13.contains(&MMPROJ_ARTIFACT));
        assert!(!cuda13.contains(&LEGACY_WEIGHTS_ARTIFACT));
        assert!(!cuda13.contains(&LEGACY_PLE_ARTIFACT));
        assert!(cuda12.contains(&LEGACY_WEIGHTS_ARTIFACT));
        assert!(cuda12.contains(&LEGACY_PLE_ARTIFACT));
        assert!(cuda12.contains(&LEGACY_MTP_ARTIFACT));
        assert!(!cuda12.contains(&WEIGHTS_ARTIFACT));
        assert!(!cuda12.contains(&PLE_ARTIFACT));
        assert!(!cuda12.contains(&MMPROJ_ARTIFACT));
        assert_eq!(
            WeightFamily::for_variant(CudaVariant::Cuda12),
            WeightFamily::LegacyStrata
        );
        assert_eq!(
            WeightFamily::for_variant(CudaVariant::Cuda13),
            WeightFamily::Gguf
        );
        assert_eq!(
            WeightFamily::for_engine(Some(Path::new("pair/engine/strata-q4-lite.exe"))),
            WeightFamily::LegacyStrata
        );
        assert_eq!(
            WeightFamily::for_engine(Some(Path::new("pair/engine/strata-poly.exe"))),
            WeightFamily::Gguf
        );
        assert_eq!(WeightFamily::for_engine(None), WeightFamily::Gguf);
        assert_eq!(LEGACY_WEIGHTS_ARTIFACT.size, 11_489_329_152);
        assert_eq!(
            LEGACY_WEIGHTS_ARTIFACT.sha256,
            "57bd0ebba1813cbbc0677803fe63ea35a09bb6131273da765a8a2dde979a4829"
        );
        assert_eq!(LEGACY_PLE_ARTIFACT.size, 11_520_226_288);
        assert_eq!(
            LEGACY_PLE_ARTIFACT.sha256,
            "2d98fe1c307fa80497dfc5e10ac47afddee0154a210f420431fe51831cda2c60"
        );

        // A fresh CUDA 12 plan fetches Control + the `strata-q4-lite` package
        // + the `.strata` pair + the legacy MTP head + tokenizer, and never the
        // GGUF shards or the PolyStrata projector.
        let fresh = TempRoot::new("plan-cuda12");
        let plan = build_plan(
            fresh.path(),
            true,
            false,
            CudaVariant::Cuda12,
            Some("576.02"),
        );
        assert!(plan.needs_runtime);
        assert!(plan.needs_weights);
        assert!(!plan.needs_vision, "strata-q4-lite has no picture reader");
        assert!(plan.needs_mtp_refresh);
        assert_eq!(plan.cuda_variant.as_deref(), Some("cuda12"));
        assert_eq!(
            plan.download_bytes,
            CONTROL_ARTIFACT.size
                + engine_artifact(CudaVariant::Cuda12).size
                + LEGACY_WEIGHTS_ARTIFACT.size
                + LEGACY_PLE_ARTIFACT.size
                + LEGACY_MTP_ARTIFACT.size
                + TOKENIZER_ARTIFACTS
                    .iter()
                    .filter(|a| a.required)
                    .map(|a| a.size)
                    .sum::<u64>()
        );

        // An existing CUDA 12 install (`strata-q4-lite.exe` + `.strata`) is
        // recognised as complete: no replacement download of the GGUF pair.
        let legacy = TempRoot::new("probe-cuda12");
        legacy.fake_control("");
        fs::write(legacy.write("control/VERSION", b"").as_path(), b"0.1.77").unwrap();
        legacy.fake_engine_package("", CudaVariant::Cuda12);
        legacy.fake_legacy_weight_family();
        let probe = probe_install(legacy.path());
        assert!(probe.has_qwen_weights);
        assert!(probe.has_qwen_ple);
        assert!(!probe.polystrata());
        let weights = model_dir(legacy.path()).join(LEGACY_WEIGHTS_FILE_NAME);
        let ple = model_dir(legacy.path()).join(LEGACY_PLE_ARTIFACT.local_name);
        assert_eq!(probe.weights_file.as_deref(), Some(weights.as_path()));
        assert_eq!(probe.ple_file.as_deref(), Some(ple.as_path()));

        let plan = build_plan(
            legacy.path(),
            true,
            false,
            CudaVariant::Cuda12,
            Some("576.02"),
        );
        assert!(plan.adopt_legacy_in_place);
        assert!(!plan.needs_weights);
        assert!(!plan.needs_vision);
        assert_eq!(plan.download_bytes, LEGACY_MTP_ARTIFACT.size);

        // The same folder read by a PolyStrata install only reports the GGUF
        // family, so a `.strata` pair is never mistaken for GGUF weights.
        let poly = TempRoot::new("probe-cuda13");
        poly.fake_control("");
        fs::write(poly.write("control/VERSION", b"").as_path(), b"0.1.77").unwrap();
        poly.fake_engine_package("", CudaVariant::Cuda13);
        fs::write(
            poly.path().join(LEGACY_ENGINE_SUBDIR).join(ENGINE_EXE_NAME),
            b"poly",
        )
        .unwrap();
        poly.fake_legacy_weight_family();
        let probe = probe_install(poly.path());
        assert!(probe.polystrata());
        assert!(!probe.has_qwen_weights);
        assert!(!probe.has_qwen_ple);
        assert!(probe.weights_file.is_none());

        // The shipped PolyStrata pair is the GGUF one, and it is detected as
        // such (never as the `.strata` family).
        poly.fake_weight_family();
        let probe = probe_install(poly.path());
        assert!(probe.has_qwen_weights);
        assert!(probe.has_qwen_ple);
        assert_eq!(
            probe.weights_file.as_deref(),
            Some(model_dir(poly.path()).join(WEIGHTS_FILE_NAME).as_path())
        );
    }

    #[test]
    fn plan_counts_weights_for_a_fresh_install_and_blocks_short_disk() {
        let root = TempRoot::new("plan-fresh");
        let plan = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert_eq!(plan.layout, "none");
        assert!(plan.needs_runtime);
        assert!(plan.needs_weights);
        assert!(plan.needs_vision);
        assert!(plan.needs_tokenizer);
        assert!(
            !plan.update_available,
            "no previous installation: setup, not an upgrade"
        );
        assert!(plan.download_bytes > WEIGHTS_ARTIFACT.size);
        // A fresh CUDA 13 install fetches Control, PolyStrata, the q4-lite
        // support package (CUDA 13 DLLs), both shards, the projector and the
        // tokenizer: 27.9 GB of payload. The MTP sidecar is never fetched.
        assert!(
            !plan.needs_mtp_refresh,
            "PolyStrata's GGUF shard 1 carries the MTP head"
        );
        assert_eq!(
            plan.download_bytes,
            CONTROL_ARTIFACT.size
                + engine_artifact(CudaVariant::Cuda13).size
                + STRATA_Q4LITE_CUDA13_SUPPORT_ARTIFACT.size
                + WEIGHTS_ARTIFACT.size
                + PLE_ARTIFACT.size
                + MMPROJ_ARTIFACT.size
                + TOKENIZER_ARTIFACTS
                    .iter()
                    .filter(|a| a.required)
                    .map(|a| a.size)
                    .sum::<u64>()
        );
        assert!(plan.space_ok || plan.free_bytes.unwrap_or(0) < plan.required_free_bytes);
        assert_eq!(plan.cuda_variant.as_deref(), Some("cuda13"));
        assert!(plan.driver_supported);
        assert!(!plan.rollback_available);
    }

    #[test]
    fn orphan_versioned_pair_is_never_selected() {
        let root = TempRoot::new("orphan");
        let staging = root.path().join(STAGING_DIR).join("job").join("pair");
        root.fake_control(".staging/job/pair");
        fs::create_dir_all(staging.join(ENGINE_SUBDIR)).unwrap();
        fs::write(staging.join(ENGINE_SUBDIR).join(ENGINE_EXE_NAME), b"engine").unwrap();
        write_pair_manifest(
            &staging,
            CudaVariant::Cuda13,
            &"a".repeat(64),
            &"b".repeat(64),
        )
        .unwrap();
        let final_dir = adopt_versioned_pair(root.path(), &staging, CudaVariant::Cuda13).unwrap();
        assert!(final_dir.is_dir());
        // Renamed but not committed to state.json: must not be live.
        let probe = probe_install(root.path());
        assert_eq!(probe.layout, InstallLayout::None);
        assert!(!probe.pair_complete);
        assert!(read_state(root.path()).active.is_none());
    }

    /// Build a versioned pair directory in place (control + engine + manifest)
    /// and return its ref and directory. `vision` controls `strata-vision.exe`.
    fn fake_versioned_pair(
        root: &TempRoot,
        variant: CudaVariant,
        exe: &str,
        vision: bool,
    ) -> (PairRef, PathBuf) {
        let rel = format!(
            "{RUNTIME_DIR}/{MANAGED_RUNTIME_VERSION}-{}",
            variant.as_str()
        );
        root.fake_control(&rel);
        root.write(&format!("{rel}/{ENGINE_SUBDIR}/{exe}"), b"engine");
        if vision {
            root.write(
                &format!("{rel}/{ENGINE_SUBDIR}/{VISION_EXE_NAME}"),
                b"vision",
            );
        }
        let dir = root.path().join(&rel);
        write_pair_manifest(&dir, variant, &"a".repeat(64), &"b".repeat(64)).unwrap();
        (
            PairRef::versioned(MANAGED_RUNTIME_VERSION, variant, rel),
            dir,
        )
    }

    fn set_state(root: &TempRoot, active: Option<PairRef>, previous: Option<PairRef>) {
        let mut state = RuntimeState::default();
        state.active = active;
        state.previous = previous;
        write_state_atomic(root.path(), &state).unwrap();
    }

    #[test]
    fn rollback_requires_the_engines_weight_family() {
        // Versioned PolyStrata pair: complete runtime files + vision binary,
        // but no GGUF weights -> not rollbackable.
        let root = TempRoot::new("rollback-gguf-missing");
        let (pair, _dir) = fake_versioned_pair(&root, CudaVariant::Cuda13, ENGINE_EXE_NAME, true);
        assert!(
            !pair_ref_is_complete(root.path(), &pair),
            "PolyStrata rollback without GGUF weights must be refused"
        );
        set_state(&root, None, Some(pair.clone()));
        assert!(!probe_install(root.path()).rollback_available);
        assert!(rollback_active_pair(root.path())
            .unwrap_err()
            .starts_with("LOCAL_AI_ROLLBACK:"));
        root.fake_weight_family();
        assert!(pair_ref_is_complete(root.path(), &pair));
        assert!(probe_install(root.path()).rollback_available);

        // Legacy `strata-q4-lite` root: needs the `.strata` family, not GGUF.
        let legacy = TempRoot::new("rollback-strata-missing");
        legacy.fake_control("");
        legacy.fake_engine_package("", CudaVariant::Cuda12);
        let legacy_pair =
            PairRef::legacy_qwen4(UPSTREAM_RUNTIME_VERSION, Some(CudaVariant::Cuda12));
        assert!(!pair_ref_is_complete(legacy.path(), &legacy_pair));
        legacy.fake_legacy_weight_family();
        assert!(pair_ref_is_complete(legacy.path(), &legacy_pair));

        // A PolyStrata engine in the legacy root is not satisfied by the
        // `.strata` family alone.
        let wrong = TempRoot::new("rollback-wrong-family");
        wrong.fake_control("");
        wrong.write(
            &format!("{LEGACY_ENGINE_SUBDIR}/{ENGINE_EXE_NAME}"),
            b"engine",
        );
        wrong.fake_legacy_weight_family();
        let poly_pair = PairRef::legacy_qwen4(UPSTREAM_RUNTIME_VERSION, Some(CudaVariant::Cuda13));
        assert!(!pair_ref_is_complete(wrong.path(), &poly_pair));
        wrong.fake_weight_family();
        assert!(pair_ref_is_complete(wrong.path(), &poly_pair));

        // Legacy Inkling has no Qwen weight family: file completeness only.
        let ink = TempRoot::new("rollback-inkling");
        ink.fake_control("");
        ink.write(
            &format!("{LEGACY_INKLING_ENGINE_SUBDIR}/{LEGACY_INKLING_ENGINE_EXE}"),
            b"exe",
        );
        assert!(pair_ref_is_complete(
            ink.path(),
            &PairRef::legacy_inkling("0.1.70")
        ));
    }

    #[test]
    fn airgap_vision_never_counts_toward_update_and_needs_vision_is_gated() {
        // Complete PolyStrata install missing only the projector: the live
        // pair carries `strata-vision.exe`, so vision is needed off air-gap,
        // but in air-gap it must not count toward `update_available`.
        let root = TempRoot::new("airgap-vision");
        let (pair, _dir) = fake_versioned_pair(&root, CudaVariant::Cuda13, ENGINE_EXE_NAME, true);
        set_state(&root, Some(pair), None);
        root.fake_weight_family();
        fs::remove_file(model_dir(root.path()).join(MMPROJ_FILE_NAME)).unwrap();
        let online = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert!(!online.needs_runtime);
        assert!(online.needs_vision, "vision exe present, projector missing");
        assert!(online.update_available);
        assert_eq!(online.download_bytes, MMPROJ_ARTIFACT.size);
        let airgap = build_plan(root.path(), true, true, CudaVariant::Cuda13, Some("581.15"));
        assert!(airgap.needs_vision, "flag still reported for explanation");
        assert!(
            !airgap.update_available,
            "air-gap vision must not present a permanently unsatisfiable update"
        );
        assert_eq!(airgap.download_bytes, 0);

        // Text-only GGUF-family legacy root: no vision binary and no CUDA 13
        // runtime replacement, so the projector is never demanded.
        let textonly = TempRoot::new("vision-not-needed");
        textonly.fake_control("");
        textonly.write(
            &format!("{LEGACY_ENGINE_SUBDIR}/{ENGINE_EXE_NAME}"),
            b"engine",
        );
        textonly.write(&format!("{LEGACY_ENGINE_SUBDIR}/cublas64_12.dll"), b"dll");
        textonly.fake_weight_family();
        fs::remove_file(model_dir(textonly.path()).join(MMPROJ_FILE_NAME)).unwrap();
        let plan = build_plan(
            textonly.path(),
            true,
            false,
            CudaVariant::Cuda12,
            Some("576.02"),
        );
        assert!(!plan.needs_runtime);
        assert!(!plan.needs_weights);
        assert!(
            !plan.needs_vision,
            "no vision exe and no CUDA 13 runtime: projector not needed"
        );
        assert!(!plan.update_available);

        // Upgrading a legacy install to a CUDA 13 PolyStrata runtime does
        // need vision, even though the current pair has no vision binary.
        let upgrade = TempRoot::new("vision-on-cuda13-upgrade");
        upgrade.fake_control("");
        fs::write(upgrade.write("control/VERSION", b"").as_path(), b"0.1.77").unwrap();
        upgrade.fake_engine_package("", CudaVariant::Cuda12);
        upgrade.fake_legacy_weight_family();
        let plan = build_plan(
            upgrade.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert!(plan.needs_runtime);
        assert!(plan.needs_vision);
    }

    #[test]
    fn polystrata_pair_missing_vision_exe_is_incomplete_and_repairs() {
        let root = TempRoot::new("poly-vision-missing");
        let (pair, dir) = fake_versioned_pair(&root, CudaVariant::Cuda13, ENGINE_EXE_NAME, false);
        set_state(&root, Some(pair.clone()), None);
        root.fake_weight_family();
        assert!(!pair_ref_is_complete(root.path(), &pair));
        let probe = probe_install(root.path());
        assert_eq!(probe.layout, InstallLayout::None);
        assert!(!probe.pair_complete);
        let plan = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert!(plan.needs_runtime, "missing vision binary triggers repair");

        // Restoring `strata-vision.exe` makes the same pair complete again.
        fs::write(dir.join(ENGINE_SUBDIR).join(VISION_EXE_NAME), b"vision").unwrap();
        assert!(pair_ref_is_complete(root.path(), &pair));
        let probe = probe_install(root.path());
        assert!(matches!(probe.layout, InstallLayout::Versioned { .. }));
        assert!(probe.pair_complete);
        let plan = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert!(!plan.needs_runtime);
        assert!(!plan.needs_vision);

        // Legacy `strata-q4-lite` pairs never require a vision binary.
        let legacy = TempRoot::new("legacy-no-vision-ok");
        let (legacy_pair, _dir) =
            fake_versioned_pair(&legacy, CudaVariant::Cuda12, LEGACY_QWEN4_ENGINE_EXE, false);
        set_state(&legacy, Some(legacy_pair.clone()), None);
        legacy.fake_legacy_weight_family();
        assert!(pair_ref_is_complete(legacy.path(), &legacy_pair));
        let probe = probe_install(legacy.path());
        assert!(matches!(probe.layout, InstallLayout::Versioned { .. }));
        let plan = build_plan(
            legacy.path(),
            true,
            false,
            CudaVariant::Cuda12,
            Some("576.02"),
        );
        assert!(!plan.needs_runtime);
        assert!(!plan.needs_vision);
    }

    #[test]
    fn reclaimable_legacy_bytes_only_when_gguf_installed() {
        let root = TempRoot::new("reclaimable");
        // No GGUF family yet: legacy bytes are still in use, reclaimable = 0.
        root.write(
            &format!("{MODEL_SUBDIR}/{LEGACY_WEIGHTS_FILE_NAME}"),
            &[b'x'; 100],
        );
        assert_eq!(reclaimable_legacy_bytes(root.path()), 0);

        root.fake_weight_family();
        assert_eq!(
            reclaimable_legacy_bytes(root.path()),
            100,
            "only trunk exists"
        );
        root.write(
            &format!("{MODEL_SUBDIR}/{}", LEGACY_PLE_ARTIFACT.local_name),
            &[b'y'; 50],
        );
        root.write(&format!("{MODEL_SUBDIR}/{MTP_FILE_NAME}"), &[b'z'; 25]);
        assert_eq!(reclaimable_legacy_bytes(root.path()), 175);

        // The plan exposes the same total...
        let plan = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert_eq!(plan.reclaimable_legacy_bytes, 175);
        // ...round-trips through serde...
        let decoded: LocalAiUpgradePlan =
            serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
        assert_eq!(decoded.reclaimable_legacy_bytes, 175);
        // ...and defaults to 0 for JSON persisted before the field existed.
        let mut value = serde_json::to_value(&plan).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("reclaimable_legacy_bytes");
        let legacy_json: LocalAiUpgradePlan = serde_json::from_value(value).unwrap();
        assert_eq!(legacy_json.reclaimable_legacy_bytes, 0);

        // Losing a GGUF shard makes the legacy family un-reclaimable again.
        fs::remove_file(model_dir(root.path()).join(PLE_ARTIFACT.local_name)).unwrap();
        assert_eq!(reclaimable_legacy_bytes(root.path()), 0);
        let plan = build_plan(
            root.path(),
            true,
            false,
            CudaVariant::Cuda13,
            Some("581.15"),
        );
        assert_eq!(plan.reclaimable_legacy_bytes, 0);
    }
}
