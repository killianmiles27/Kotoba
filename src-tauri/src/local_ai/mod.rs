//! Built-in Local AI runtime manager for Kotoba.
//!
//! Detects NVIDIA dGPUs with 8 GB or more VRAM, installs (or reuses) a
//! versioned Strata runtime pair plus the Qwen 4 Compact weights with live
//! progress events, starts the server on-demand on first chat message, performs
//! a real generation readiness check, sleeps after 5 minutes of inactivity to
//! release 100% of VRAM, and shuts down cleanly when Kotoba exits.
//!
//! Installs are transactional: every artifact is pinned by exact size and
//! SHA-256, downloads resume from `.part` files, extraction happens in
//! `.staging`, and a runtime pair only becomes active after the complete pair
//! verifies. The previous complete pair is kept for rollback.

pub mod managed;
pub mod profiles;
pub mod tokenizer;
pub mod tuning;

pub use managed::{
    build_plan, CudaVariant, InstallLayout, LocalAiUpgradePlan, MANAGED_RUNTIME_VERSION,
    UPSTREAM_RUNTIME_VERSION,
};
pub use profiles::{
    select_dflash2_enabled, verify_offline_bundle, verify_startup_health, BundleFileRole,
    DFlash2Mode, OfflineBundleError, OfflineBundleFile, OfflineBundleVerification,
    OfflineModelBundle, PerformanceReport, RuntimeFormat, ServeSettings, StartupHealthCheck,
    StartupHealthError, StartupHealthReport, TaskKind, ThinkingEffort, VramProfile,
};

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::providers::DiscoveredModel;
use crate::secrets::SecretStore;
use crate::storage::{Database, UpsertProviderInput};

pub const LOCAL_AI_PORT: u16 = 18084;
pub const LOCAL_AI_BASE_URL: &str = "http://127.0.0.1:18084/v1";
pub const LOCAL_AI_MODEL_ID: &str = "qwen4-35b-a3b-compact";
pub const LOCAL_AI_DISPLAY_NAME: &str = "Qwen 4 (Local & Private)";
/// Model id registered by the v0.1.4 Inkling install. Kept so an existing
/// Inkling install keeps resolving its model row and its old chats keep working
/// until a verified migration to Qwen completes.
pub const LEGACY_INKLING_MODEL_ID: &str = "inkling-2-mini-sq-10";
pub const LEGACY_INKLING_DISPLAY_NAME: &str = "Local AI (Fast & Private)";
pub const LOCAL_AI_PROVIDER_KIND: &str = "local_ai";
pub const MIN_ELIGIBLE_VRAM_MIB: u64 = 7_800; // Covers 8 GB (8192 MiB), 10 GB, 12 GB, and 16 GB+ cards
const IDLE_TIMEOUT_SECS: u64 = 300; // 5 minutes idle -> release 100% of VRAM
/// Conversation id used to reserve the single turn slot for an upgrade.
const UPGRADE_SENTINEL: &str = "__local_ai_setup_upgrade__";
const STARTUP_HEALTH_TIMEOUT_SECS: u64 = 90;
const GENERATION_READY_TIMEOUT_SECS: u64 = 180;
const DOWNLOAD_BAND_END: f64 = 90.0;

/// Top-level model name registered for the Qwen runtime. It is also the
/// `model_name` written into the Strata run profile so Control can identify
/// the build (`qwen4-35b-a3b-compact` -> Compact).
const QWEN_MODEL_NAME: &str = LOCAL_AI_MODEL_ID;

/// Env keys that can activate strict air-gap mode without requiring a change
/// to the Tauri command surface. `defense_airgap` deployment profiles and any
/// `KOTOBA_AIRGAP`/`KOTOBA_AIR_GAP` truthy flag both block every network fetch.
const AIRGAP_PROFILE_ENV: &str = "KOTOBA_DEPLOYMENT_PROFILE";
const AIRGAP_FLAG_ENV: &[&str] = &["KOTOBA_AIRGAP", "KOTOBA_AIR_GAP", "KOTOBA_OFFLINE_ONLY"];
/// Test/QA hook: skip the real 1-token generation check after the server
/// reports healthy (never used in production).
const SKIP_GENERATION_CHECK_ENV: &str = "KOTOBA_LOCAL_AI_SKIP_GEN_CHECK";
/// Opt-in bounded benchmark after startup; records a tuning measurement.
const PERF_PROBE_ENV: &str = "KOTOBA_LOCAL_AI_PERF_PROBE";

fn is_truthy_airgap_flag(value: Option<&str>) -> bool {
    matches!(
        value
            .map(str::trim)
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "yes" | "on" | "defense_airgap")
    )
}

fn air_gap_mode_from_values(profile: Option<&str>, flags: &[Option<&str>]) -> bool {
    let profile_is_airgap = profile
        .map(str::trim)
        .map(|s| s.eq_ignore_ascii_case("defense_airgap"))
        .unwrap_or(false);
    profile_is_airgap || flags.iter().any(|flag| is_truthy_airgap_flag(*flag))
}

/// True when Kotoba is running in strict air-gap / local-only mode.
///
/// Two inputs are consulted so the answer is always at least as strict as any
/// single subsystem: the process environment (legacy flags, kept for CLI and
/// harness runs) and the process-wide [`crate::providers::airgap::AirGapGuard`],
/// which is the single source of truth seeded from the persisted deployment
/// profile on boot.
pub fn is_air_gap_mode() -> bool {
    let profile = std::env::var(AIRGAP_PROFILE_ENV).ok();
    let flag_values: Vec<String> = AIRGAP_FLAG_ENV
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .collect();
    let flags: Vec<Option<&str>> = flag_values.iter().map(|s| Some(s.as_str())).collect();
    air_gap_mode_from_values(profile.as_deref(), &flags)
        || crate::providers::airgap::AirGapGuard::profile().is_airgapped()
}

fn air_gap_download_error() -> String {
    "Air-gap mode is active: downloading is blocked. Import a SHA-256-verified offline model bundle from a local folder or USB drive instead.".to_string()
}

fn downloads_allowed_when(air_gap: bool) -> Result<(), String> {
    if air_gap {
        Err(air_gap_download_error())
    } else {
        Ok(())
    }
}

/// Fail-closed guard used by every download/fetch path in this module.
fn ensure_downloads_allowed() -> Result<(), String> {
    downloads_allowed_when(is_air_gap_mode())
}

fn no_space_error_for(required_free_bytes: u64, free_bytes: Option<u64>) -> String {
    format!(
        "LOCAL_AI_NO_SPACE: Local AI needs about {} GB free to finish, but only {} GB is available on this drive. Free up space and try again — nothing was downloaded.",
        managed::format_gib(required_free_bytes),
        managed::format_gib(free_bytes.unwrap_or(0))
    )
}

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------
// Public status / hardware types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAiHardwareInfo {
    pub has_nvidia_gpu: bool,
    pub gpu_name: Option<String>,
    pub vram_mib: u64,
    pub eligible: bool,
    pub recommended_profile: String,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAiStatus {
    pub hardware: LocalAiHardwareInfo,
    pub installed: bool,
    pub running: bool,
    pub starting: bool,
    pub downloading: bool,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub total_size_gb: f64,
    pub reused_existing: bool,
    // ---- additive fields (all defaulted so older frontends keep working) ----
    /// Genuine upstream Control version (`0.1.77`). This is the user-facing value.
    #[serde(default)]
    pub runtime_version: Option<String>,
    /// `versioned` | `legacy_qwen4` | `legacy_inkling` | `custom` | `none`.
    #[serde(default)]
    pub runtime_layout: String,
    /// A managed runtime update is available (Qwen-family installs only).
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub rollback_available: bool,
    #[serde(default)]
    pub weights_present: bool,
    /// `cuda12` | `cuda13`.
    #[serde(default)]
    pub cuda_variant: Option<String>,
    #[serde(default)]
    pub legacy_inkling: bool,
    /// True only after a real 1-token generation succeeded on this process.
    #[serde(default)]
    pub generation_ready: bool,
    /// NVIDIA driver that will launch the engine (for Settings copy).
    #[serde(default)]
    pub driver_version: Option<String>,
    /// Minimum NVIDIA driver for the selected CUDA build (`576.02` / `580.65`).
    #[serde(default)]
    pub minimum_driver_version: Option<String>,
    /// False when the installed driver is below the selected package's floor.
    #[serde(default)]
    pub driver_supported: bool,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAiProgressEvent {
    pub stage: String,
    pub label: String,
    pub percent: f64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f64,
    pub done: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuningProfile {
    pub id: &'static str,
    pub max_context: i64,
    pub kv_format: &'static str,
    pub kv_offload: &'static str,
    pub vram_experts_gb: &'static str,
    pub parallel: u32,
}

/// Select a provisional Qwen4 profile for the detected GPU memory.
pub fn select_tuning_profile(vram_mib: u64) -> TuningProfile {
    VramProfile::from_vram_mib(vram_mib).to_tuning_profile()
}

/// Parse `nvidia-smi --query-gpu=name,memory.total --format=csv,noheader,nounits` output.
pub fn parse_nvidia_smi_output(raw: &str) -> LocalAiHardwareInfo {
    let mut best_name: Option<String> = None;
    let mut best_vram: u64 = 0;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.rsplitn(2, ',');
        let vram_str = parts.next().unwrap_or("").trim();
        let name_str = parts.next().unwrap_or("").trim();
        if let Ok(mib) = vram_str.parse::<u64>() {
            if mib > best_vram {
                best_vram = mib;
                best_name = if name_str.is_empty() {
                    None
                } else {
                    Some(name_str.to_string())
                };
            }
        }
    }

    if best_vram == 0 {
        return LocalAiHardwareInfo {
            has_nvidia_gpu: false,
            gpu_name: None,
            vram_mib: 0,
            eligible: false,
            recommended_profile: "none".to_string(),
            reason: Some(
                "No compatible NVIDIA graphics card detected. Built-in Local AI needs an NVIDIA GPU with at least 8 GB of memory."
                    .to_string(),
            ),
        };
    }

    let eligible = best_vram >= MIN_ELIGIBLE_VRAM_MIB;
    let profile = select_tuning_profile(best_vram);
    let reason = if eligible {
        None
    } else {
        let gb = (best_vram as f64) / 1024.0;
        Some(format!(
            "Your graphics card has {:.1} GB of memory, but Built-in Local AI needs at least 8 GB.",
            gb
        ))
    };

    LocalAiHardwareInfo {
        has_nvidia_gpu: true,
        gpu_name: best_name,
        vram_mib: best_vram,
        eligible,
        recommended_profile: if eligible {
            profile.id.to_string()
        } else {
            "none".to_string()
        },
        reason,
    }
}

fn nvidia_smi_command(args: &[&str]) -> Option<std::process::Output> {
    let mut cmd = Command::new("nvidia-smi");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.output().ok()
}

/// Detect NVIDIA dGPU and VRAM silently (no console window flash on Windows).
/// Built-in Local AI currently supports Windows x64 with an 8+ GB NVIDIA GPU.
pub fn detect_hardware() -> LocalAiHardwareInfo {
    if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        return LocalAiHardwareInfo {
            has_nvidia_gpu: false,
            gpu_name: None,
            vram_mib: 0,
            eligible: false,
            recommended_profile: "none".to_string(),
            reason: Some(
                "Built-in Local AI currently requires Windows (64-bit) with an 8+ GB NVIDIA graphics card. You can still connect Ollama or an online AI."
                    .to_string(),
            ),
        };
    }

    match nvidia_smi_command(&[
        "--query-gpu=name,memory.total",
        "--format=csv,noheader,nounits",
    ]) {
        Some(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            parse_nvidia_smi_output(&text)
        }
        _ => parse_nvidia_smi_output(""),
    }
}

/// Driver + compute capability used to pick the compatible CUDA build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDriverInfo {
    pub driver_version: Option<String>,
    pub compute_cap: Option<String>,
    pub cuda: CudaVariant,
}

impl Default for GpuDriverInfo {
    fn default() -> Self {
        Self {
            driver_version: None,
            compute_cap: None,
            cuda: CudaVariant::Cuda12,
        }
    }
}

/// Parse `nvidia-smi --query-gpu=driver_version,compute_cap --format=csv,noheader,nounits`.
pub fn parse_driver_query(raw: &str) -> (Option<String>, Option<String>) {
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split(',').map(str::trim);
        let driver = parts.next().filter(|v| !v.is_empty()).map(str::to_string);
        let compute = parts.next().filter(|v| !v.is_empty()).map(str::to_string);
        return (driver, compute);
    }
    (None, None)
}

pub fn detect_gpu_driver() -> GpuDriverInfo {
    if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        return GpuDriverInfo {
            cuda: CudaVariant::from_env().unwrap_or_default(),
            ..GpuDriverInfo::default()
        };
    }
    let (mut driver, mut compute) = nvidia_smi_command(&[
        "--query-gpu=driver_version,compute_cap",
        "--format=csv,noheader,nounits",
    ])
    .filter(|out| out.status.success())
    .map(|out| parse_driver_query(&String::from_utf8_lossy(&out.stdout)))
    .unwrap_or((None, None));

    if driver.is_none() || compute.is_none() {
        if let Some(out) =
            nvidia_smi_command(&["--query-gpu=driver_version", "--format=csv,noheader"])
        {
            if out.status.success() && driver.is_none() {
                driver = parse_driver_query(&String::from_utf8_lossy(&out.stdout)).0;
            }
        }
    }
    // Older drivers have no `compute_cap` field: fall back to the CUDA
    // version header but keep compute unknown, which selects the safe CUDA 12
    // build (CUDA 13 dropped Pascal and older architectures).
    let cuda = managed::select_cuda_variant(driver.as_deref(), compute.as_deref());
    if compute.is_none() {
        if let Some(out) = nvidia_smi_command(&[]) {
            if let Some((major, minor)) =
                managed::parse_cuda_version_header(&String::from_utf8_lossy(&out.stdout))
            {
                compute = Some(format!("{major}.{minor}"));
            }
        }
    }
    GpuDriverInfo {
        driver_version: driver,
        compute_cap: compute,
        cuda,
    }
}

// ---------------------------------------------------------------------------
// Resolved paths (versioned + legacy + developer override)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ResolvedLocalPaths {
    pub managed_root: PathBuf,
    pub engine_exe: Option<PathBuf>,
    pub control_dir: Option<PathBuf>,
    pub python_exe: Option<PathBuf>,
    pub model_file: Option<PathBuf>,
    pub drafter_file: Option<PathBuf>,
    pub ple_file: Option<PathBuf>,
    pub tokenizer_dir: Option<PathBuf>,
    pub reused_existing: bool,
    pub install_layout: InstallLayout,
    /// User-facing upstream Control version (`0.1.77`).
    pub runtime_version: Option<String>,
    /// Internal managed revision recorded in `state.json` (never shown in UI).
    pub managed_revision: Option<String>,
    pub cuda_variant: Option<CudaVariant>,
    pub legacy_inkling: bool,
    pub qwen_weights_present: bool,
}

impl ResolvedLocalPaths {
    pub fn is_complete(&self) -> bool {
        self.engine_exe.is_some()
            && self.control_dir.is_some()
            && self.python_exe.is_some()
            && self.model_file.is_some()
            && self.tokenizer_dir.is_some()
            && (self.ple_file.is_some() || self.legacy_inkling)
    }

    pub fn runtime_pair_complete(&self) -> bool {
        self.engine_exe.is_some() && self.control_dir.is_some() && self.python_exe.is_some()
    }

    /// Model id matching the active runtime family.
    pub fn model_id(&self) -> &'static str {
        if self.legacy_inkling {
            LEGACY_INKLING_MODEL_ID
        } else {
            LOCAL_AI_MODEL_ID
        }
    }

    pub fn display_name(&self) -> &'static str {
        if self.legacy_inkling {
            LEGACY_INKLING_DISPLAY_NAME
        } else {
            LOCAL_AI_DISPLAY_NAME
        }
    }
}

pub fn managed_local_ai_root() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("kotoba").join("local-ai");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".kotoba").join("local-ai");
    }
    PathBuf::from("local-ai")
}

fn qwen_tokenizer_complete(dir: &Path) -> bool {
    managed::TOKENIZER_ARTIFACTS
        .iter()
        .filter(|a| a.required)
        .all(|a| dir.join(a.local_name).is_file())
}

fn inkling_tokenizer_complete(dir: &Path) -> bool {
    dir.join("tokenizer.json").is_file() || dir.join("vocab.json").is_file()
}

fn resolve_control(control: PathBuf) -> (Option<PathBuf>, Option<PathBuf>) {
    if control.join("strata.py").is_file() && control.join("python").join("python.exe").is_file() {
        let python = control.join("python").join("python.exe");
        (Some(control), Some(python))
    } else {
        (None, None)
    }
}

fn control_version(control: &Option<PathBuf>) -> Option<String> {
    let dir = control.as_ref()?;
    let raw = fs::read_to_string(dir.join("VERSION")).ok()?;
    let version = raw.trim();
    (!version.is_empty()).then(|| version.to_string())
}

/// Resolve runtime/model paths inside Kotoba's managed directory. An optional
/// `KOTOBA_LOCAL_AI_DIR` environment variable may point to a pre-populated
/// local directory for development/testing without re-downloading weights.
pub fn resolve_local_paths() -> ResolvedLocalPaths {
    let custom_dir = std::env::var("KOTOBA_LOCAL_AI_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    resolve_local_paths_in(&managed_local_ai_root(), custom_dir.as_deref())
}

/// Pure path resolver used by [`resolve_local_paths`] and by unit tests.
pub fn resolve_local_paths_in(root: &Path, custom_dir: Option<&Path>) -> ResolvedLocalPaths {
    // Developer override wins only when it is actually complete.
    if let Some(custom) = custom_dir {
        let (control, python) = resolve_control(custom.join("control"));
        if let (Some(control), Some(python)) = (control, python) {
            let qwen_engine = custom.join("qwen4-engine").join(managed::ENGINE_EXE_NAME);
            let ink_engine = custom
                .join(managed::LEGACY_INKLING_ENGINE_SUBDIR)
                .join(managed::LEGACY_INKLING_ENGINE_EXE);
            let qwen_model = custom
                .join(managed::MODEL_SUBDIR)
                .join(managed::WEIGHTS_FILE_NAME);
            let ple = custom
                .join(managed::MODEL_SUBDIR)
                .join(managed::PLE_ARTIFACT.local_name);
            let tokenizer = custom.join(managed::TOKENIZER_SUBDIR);
            let mtp = custom
                .join(managed::MODEL_SUBDIR)
                .join(managed::MTP_FILE_NAME);
            if qwen_engine.is_file()
                && qwen_model.is_file()
                && ple.is_file()
                && qwen_tokenizer_complete(&tokenizer)
            {
                return ResolvedLocalPaths {
                    managed_root: custom.to_path_buf(),
                    engine_exe: Some(qwen_engine),
                    control_dir: Some(control),
                    python_exe: Some(python),
                    model_file: Some(qwen_model),
                    drafter_file: mtp.is_file().then_some(mtp),
                    ple_file: Some(ple),
                    tokenizer_dir: Some(tokenizer),
                    reused_existing: true,
                    install_layout: InstallLayout::Custom,
                    runtime_version: control_version(&Some(custom.join("control"))),
                    managed_revision: None,
                    cuda_variant: None,
                    legacy_inkling: false,
                    qwen_weights_present: true,
                };
            }
            let ink_model = custom
                .join(managed::LEGACY_INKLING_MODEL_SUBDIR)
                .join(managed::LEGACY_INKLING_WEIGHTS_NAME);
            let ink_tokenizer = custom.join("inkling-tokenizer");
            if ink_engine.is_file()
                && ink_model.is_file()
                && inkling_tokenizer_complete(&ink_tokenizer)
            {
                return ResolvedLocalPaths {
                    managed_root: custom.to_path_buf(),
                    engine_exe: Some(ink_engine),
                    control_dir: Some(control),
                    python_exe: Some(python),
                    model_file: Some(ink_model),
                    drafter_file: Some(
                        custom
                            .join(managed::LEGACY_INKLING_MODEL_SUBDIR)
                            .join("dflash2.safetensors"),
                    ),
                    ple_file: None,
                    tokenizer_dir: Some(ink_tokenizer),
                    reused_existing: true,
                    install_layout: InstallLayout::LegacyInklingRoot,
                    runtime_version: control_version(&Some(custom.join("control"))),
                    managed_revision: None,
                    cuda_variant: None,
                    legacy_inkling: true,
                    qwen_weights_present: false,
                };
            }
        }
    }

    let probe = managed::probe_install(root);
    let mut paths = ResolvedLocalPaths {
        managed_root: root.to_path_buf(),
        engine_exe: probe.engine_exe.clone(),
        control_dir: probe.control_dir.clone(),
        python_exe: probe
            .control_dir
            .as_ref()
            .map(|d| d.join("python").join("python.exe")),
        model_file: probe.weights_file.clone(),
        drafter_file: probe.drafter_file.clone(),
        ple_file: probe.ple_file.clone(),
        tokenizer_dir: probe.tokenizer_dir.clone(),
        reused_existing: probe
            .engine_exe
            .as_ref()
            .map(|p| !p.starts_with(root))
            .unwrap_or(false),
        install_layout: probe.layout.clone(),
        runtime_version: control_version(&probe.control_dir),
        managed_revision: probe.version.clone(),
        cuda_variant: probe.variant,
        legacy_inkling: probe.legacy_inkling(),
        qwen_weights_present: probe.has_qwen_weights,
    };

    if paths.legacy_inkling {
        let model_dir = root.join(managed::LEGACY_INKLING_MODEL_SUBDIR);
        paths.model_file = {
            let p = model_dir.join(managed::LEGACY_INKLING_WEIGHTS_NAME);
            p.is_file().then_some(p)
        };
        paths.drafter_file = {
            let p = model_dir.join("dflash2.safetensors");
            p.is_file().then_some(p)
        };
        paths.ple_file = None;
        paths.tokenizer_dir = {
            let dir = root.join("inkling-tokenizer");
            inkling_tokenizer_complete(&dir).then_some(dir)
        };
    } else if matches!(paths.install_layout, InstallLayout::None) && !probe.has_qwen_weights {
        // No runtime pair and no weights: nothing usable yet.
        paths.engine_exe = None;
        paths.control_dir = None;
        paths.python_exe = None;
    }

    paths
}

// ---------------------------------------------------------------------------
// Manager state
// ---------------------------------------------------------------------------

struct RuntimeState {
    child: Option<Child>,
    child_pid: Option<u32>,
    profile_path: Option<PathBuf>,
    running: bool,
    starting: bool,
    downloading: bool,
    last_used: Instant,
    download_cancel: Option<CancellationToken>,
    active_conversation: Option<String>,
    /// Number of live guards reserving the slot for `active_conversation`.
    /// Ref-counted so a duplicate guard dropping can never release the slot
    /// while the real owner is still generating.
    active_holds: u32,
    /// Set only after a real generation request succeeded.
    generation_ready: bool,
    /// Last setup/upgrade failure, surfaced through [`LocalAiStatus`].
    last_error: Option<String>,
}

/// RAII guard ensuring only one Local AI chat turn runs at a time on the
/// single-slot local GPU server (`--parallel 1`). Automatically releases on
/// normal completion, error, or cancellation.
pub struct LocalAiTurnGuard {
    manager: Arc<LocalAiManager>,
    conversation_id: String,
}

impl Drop for LocalAiTurnGuard {
    fn drop(&mut self) {
        let mut st = self.manager.state.lock().unwrap_or_else(|e| e.into_inner());
        // Only the last guard for this conversation releases the slot, and
        // only if the slot is still ours (a slot taken over by another
        // conversation must never be cleared by a stale guard).
        if st.active_conversation.as_deref() == Some(self.conversation_id.as_str()) {
            st.active_holds = st.active_holds.saturating_sub(1);
            if st.active_holds == 0 {
                st.active_conversation = None;
            }
        }
        st.last_used = Instant::now();
    }
}

pub struct LocalAiManager {
    state: Mutex<RuntimeState>,
    start_lock: AsyncMutex<()>,
    hardware_cache: Mutex<Option<LocalAiHardwareInfo>>,
    driver_cache: Mutex<Option<GpuDriverInfo>>,
    /// Path + result of the corrected MTP sidecar hash check (375 MB, once per process).
    mtp_check_cache: Mutex<Option<(PathBuf, bool)>>,
}

impl Default for LocalAiManager {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalAiManager {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(RuntimeState {
                child: None,
                child_pid: None,
                profile_path: None,
                running: false,
                starting: false,
                downloading: false,
                last_used: Instant::now(),
                download_cancel: None,
                active_conversation: None,
                active_holds: 0,
                generation_ready: false,
                last_error: None,
            }),
            start_lock: AsyncMutex::new(()),
            hardware_cache: Mutex::new(None),
            driver_cache: Mutex::new(None),
            mtp_check_cache: Mutex::new(None),
        }
    }

    pub fn hardware(&self) -> LocalAiHardwareInfo {
        let mut guard = self
            .hardware_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref hw) = *guard {
            return hw.clone();
        }
        let hw = detect_hardware();
        *guard = Some(hw.clone());
        hw
    }

    pub fn gpu_driver(&self) -> GpuDriverInfo {
        let mut guard = self.driver_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref info) = *guard {
            return info.clone();
        }
        let info = detect_gpu_driver();
        *guard = Some(info.clone());
        info
    }

    pub fn status(&self, db: &Database) -> LocalAiStatus {
        let hardware = self.hardware();
        let driver = self.gpu_driver();
        let paths = resolve_local_paths();
        let plan = managed::build_plan(
            &paths.managed_root,
            hardware.eligible,
            is_air_gap_mode(),
            driver.cuda,
            driver.driver_version.as_deref(),
        );
        let (running, starting, downloading, generation_ready, last_error) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut ch) = st.child {
                if let Ok(Some(_)) = ch.try_wait() {
                    st.child = None;
                    st.child_pid = None;
                    st.running = false;
                    st.generation_ready = false;
                }
            }
            (
                st.running,
                st.starting,
                st.downloading,
                st.generation_ready,
                st.last_error.clone(),
            )
        };

        let (provider_id, model_id) = find_registered_provider_and_model(db, paths.model_id());
        let installed = paths.is_complete() && provider_id.is_some();
        let runtime_variant = paths.cuda_variant.unwrap_or(driver.cuda);
        let auto_upgrade_suppressed =
            managed::read_state(&paths.managed_root).auto_upgrade_suppressed;

        LocalAiStatus {
            hardware,
            installed,
            running,
            starting,
            downloading,
            provider_id,
            model_id,
            total_size_gb: plan.download_bytes as f64 / 1_000_000_000.0,
            reused_existing: paths.reused_existing,
            runtime_version: paths.runtime_version.clone(),
            runtime_layout: paths.install_layout.as_str().to_string(),
            update_available: plan.update_available && !auto_upgrade_suppressed,
            rollback_available: plan.rollback_available,
            weights_present: path_weights_present(&paths),
            cuda_variant: Some(runtime_variant.as_str().to_string()),
            legacy_inkling: paths.legacy_inkling,
            generation_ready,
            driver_version: driver.driver_version.clone(),
            minimum_driver_version: Some(runtime_variant.min_driver().to_string()),
            driver_supported: managed::driver_is_supported(
                driver.driver_version.as_deref(),
                runtime_variant,
            ),
            last_error,
        }
    }

    /// Cheap, read-only predicate for the app-boot background upgrade check.
    ///
    /// True only when ALL of these hold: the GPU is eligible, egress is
    /// permitted, no install/start is in flight, a previous Qwen-family install
    /// exists, the active layout is not the legacy v0.1.4 Inkling install
    /// (migrating that needs explicit consent because it downloads ~23 GB), and
    /// the internal managed runtime revision is not the current one.
    pub fn needs_managed_upgrade(&self, db: &Database) -> bool {
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.downloading || st.starting {
                return false;
            }
        }
        if !self.hardware().eligible || is_air_gap_mode() {
            return false;
        }
        let paths = resolve_local_paths();
        if paths.legacy_inkling {
            return false;
        }
        if managed::read_state(&paths.managed_root).auto_upgrade_suppressed {
            // The user manually rolled this PC back; do not replay the upgrade.
            return false;
        }
        let provider_enabled = local_ai_provider(db).map(|p| p.enabled).unwrap_or(false);
        let previous_install = paths.is_complete()
            || paths.qwen_weights_present
            || (provider_enabled && paths.runtime_pair_complete());
        if !previous_install {
            return false;
        }
        let driver = self.gpu_driver();
        if !managed::driver_is_supported(driver.driver_version.as_deref(), driver.cuda) {
            return false;
        }
        let plan = managed::build_plan(
            &paths.managed_root,
            true,
            false,
            driver.cuda,
            driver.driver_version.as_deref(),
        );
        plan.update_available
    }

    /// Read-only upgrade plan for Settings (no network, no writes).
    pub fn upgrade_plan(&self, _db: &Database) -> LocalAiUpgradePlan {
        let driver = self.gpu_driver();
        managed::build_plan(
            &managed_local_ai_root(),
            self.hardware().eligible,
            is_air_gap_mode(),
            driver.cuda,
            driver.driver_version.as_deref(),
        )
    }

    /// Stop, swap the active managed pair with the retained previous complete
    /// pair, and re-register the provider/model for it. No downloads.
    pub fn rollback_runtime(
        self: &Arc<Self>,
        app: Option<&AppHandle>,
        db: &Database,
        secrets: &SecretStore,
    ) -> Result<LocalAiStatus, String> {
        {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.downloading {
                return Err(
                    "LOCAL_AI_BUSY: Local AI is installing, so the runtime cannot roll back right now. Nothing was changed."
                        .to_string(),
                );
            }
            if let Some(active) = st.active_conversation.clone() {
                return Err(format!(
                    "LOCAL_AI_BUSY:{active}:Local AI is finishing another chat, so the runtime cannot roll back right now. Nothing was changed."
                ));
            }
        }
        // Reserve the turn slot for the whole swap so a chat cannot start
        // while the engine is being stopped/re-registered.
        let _guard = self.try_acquire_turn(UPGRADE_SENTINEL).map_err(|busy| {
            format!(
                "LOCAL_AI_BUSY: Local AI is finishing another chat, so the runtime cannot roll back right now. Nothing was changed. ({busy})"
            )
        })?;
        self.stop_sync();
        let root = managed_local_ai_root();
        managed::rollback_active_pair(&root)?;
        let paths = resolve_local_paths();
        let context = if paths.legacy_inkling {
            select_tuning_profile(self.hardware().vram_mib).max_context
        } else {
            ServeSettings::conservative(self.hardware().vram_mib, paths.drafter_file.is_some())
                .max_context
        };
        register_local_ai_provider(db, secrets, context, paths.model_id(), paths.display_name())?;
        let st = self.status(db);
        if let Some(app) = app {
            let _ = app.emit("local_ai://status", &st);
        }
        Ok(st)
    }

    pub fn mark_used(&self) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_used = Instant::now();
    }

    /// Acquire exclusive single-slot access for a Local AI chat turn.
    /// Rejects a second concurrent chat from a *different* conversation with a
    /// clear, friendly message. A repeated acquire from the same conversation
    /// ref-counts the reservation, so whichever guard drops first never frees
    /// the slot while the other owner is still generating.
    pub fn try_acquire_turn(
        self: &Arc<Self>,
        conversation_id: &str,
    ) -> Result<LocalAiTurnGuard, String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match st.active_conversation.as_deref() {
            Some(active) if active != conversation_id => {
                return Err(format!(
                    "LOCAL_AI_BUSY:{active}:Local AI is finishing another chat — it answers one chat at a time on your PC. Wait a moment or stop the other chat first."
                ));
            }
            Some(_) => st.active_holds = st.active_holds.saturating_add(1),
            None => {
                st.active_conversation = Some(conversation_id.to_string());
                st.active_holds = 1;
            }
        }
        st.last_used = Instant::now();
        Ok(LocalAiTurnGuard {
            manager: Arc::clone(self),
            conversation_id: conversation_id.to_string(),
        })
    }

    pub fn cancel_setup(&self) {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref token) = st.download_cancel {
            token.cancel();
        }
    }

    fn set_last_error(&self, error: Option<String>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.last_error = error;
    }

    /// Take the live process handles out of the state under the state lock so
    /// the (slow) kill can happen without holding it.
    fn take_runtime(&self) -> (Option<u32>, Option<Child>, Option<PathBuf>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.starting = false;
        st.generation_ready = false;
        (st.child_pid.take(), st.child.take(), st.profile_path.take())
    }

    /// Kill one taken runtime (shared by `stop_sync` and the idle watchdog).
    fn kill_runtime((pid, child, profile_path): (Option<u32>, Option<Child>, Option<PathBuf>)) {
        if let Some(pid) = pid {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                let _ = Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .status();
            }
        }
        if let Some(mut ch) = child {
            let _ = ch.kill();
            let _ = ch.wait();
        }
        if let Some(p) = profile_path {
            let _ = fs::remove_file(p);
        }
    }

    /// Synchronously kill the local AI process tree and release 100% of VRAM.
    pub fn stop_sync(&self) {
        Self::kill_runtime(self.take_runtime());
    }

    /// Sleep the server only when it is genuinely idle.
    ///
    /// The whole decision is made under the state lock: an active turn
    /// reservation (`active_conversation`), a start in progress, or a
    /// non-expired idle window all veto the stop. The watchdog therefore can
    /// never kill the engine while a chat turn is streaming — the previous
    /// check-then-kill window is closed, and taking the process handles under
    /// the same lock means a turn that starts right after us calls
    /// `ensure_running`, which spawns a fresh engine instead of inheriting a
    /// half-killed one.
    fn stop_if_idle(&self) -> bool {
        let idle = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let expired = st.running
                && !st.starting
                && st.active_conversation.is_none()
                && st.last_used.elapsed() >= Duration::from_secs(IDLE_TIMEOUT_SECS);
            if expired {
                st.running = false;
                st.starting = false;
                st.generation_ready = false;
                Some((st.child_pid.take(), st.child.take(), st.profile_path.take()))
            } else {
                None
            }
        };
        match idle {
            Some(runtime) => {
                Self::kill_runtime(runtime);
                true
            }
            None => false,
        }
    }

    pub fn stop(&self, app: Option<&AppHandle>, db: &Database) -> LocalAiStatus {
        self.stop_sync();
        let st = self.status(db);
        if let Some(app) = app {
            let _ = app.emit("local_ai://status", &st);
        }
        st
    }

    /// Stop Built-in Local AI, unregister its provider/model, and delete the
    /// managed `%LOCALAPPDATA%\kotoba\local-ai\` directory.
    pub fn uninstall(
        &self,
        app: Option<&AppHandle>,
        db: &Database,
        secrets: &SecretStore,
    ) -> Result<LocalAiStatus, String> {
        self.cancel_setup();
        self.stop_sync();

        #[cfg(windows)]
        std::thread::sleep(Duration::from_millis(250));

        if let Ok(providers) = db.list_providers() {
            for p in providers
                .into_iter()
                .filter(|p| p.kind == LOCAL_AI_PROVIDER_KIND)
            {
                let _ = secrets.delete_secret(&format!("provider:{}", p.id));
                let _ = db.delete_provider(&p.id);
            }
        }

        let root = managed_local_ai_root();
        if root.exists() {
            fs::remove_dir_all(&root).map_err(|e| {
                format!(
                    "Could not remove all Local AI files in {}: {e}. Close any running chat and try again.",
                    root.display()
                )
            })?;
        }
        self.set_last_error(None);

        let st = self.status(db);
        if let Some(app) = app {
            let _ = app.emit("local_ai://status", &st);
        }
        Ok(st)
    }

    // -----------------------------------------------------------------------
    // Startup
    // -----------------------------------------------------------------------

    /// Headless start helper (zero `tauri::AppHandle` dependency) used by both
    /// `ensure_running` and standalone eval/CLI harnesses.
    pub async fn ensure_running_headless(
        self: &Arc<Self>,
        api_key: &str,
    ) -> Result<String, String> {
        let settings = self.recommended_settings(&resolve_local_paths());
        self.ensure_running_with_hook(api_key, settings, || {})
            .await
    }

    /// Ensure the local server is running and ready to accept OpenAI-compatible
    /// `/v1/chat/completions` requests. Starts it on-demand if asleep.
    pub async fn ensure_running(
        self: &Arc<Self>,
        app: Option<&AppHandle>,
        db: &Database,
        api_key: &str,
    ) -> Result<String, String> {
        let settings = self.recommended_settings(&resolve_local_paths());
        self.ensure_running_with_settings(app, db, api_key, settings)
            .await
    }

    /// Ensure the engine is running with an explicit serving profile. Used by
    /// calibration/benchmark patches to measure one drafting mode at a time.
    pub async fn ensure_running_with_settings(
        self: &Arc<Self>,
        app: Option<&AppHandle>,
        db: &Database,
        api_key: &str,
        settings: ServeSettings,
    ) -> Result<String, String> {
        self.ensure_running_with_hook(api_key, settings, || {
            if let Some(app) = app {
                let _ = app.emit("local_ai://status", self.status(db));
            }
        })
        .await
    }

    /// Conservative preset + cached measurement, as one value.
    pub fn recommended_settings(&self, paths: &ResolvedLocalPaths) -> ServeSettings {
        if paths.legacy_inkling {
            let profile = select_tuning_profile(self.hardware().vram_mib);
            return ServeSettings {
                max_context: profile.max_context,
                kv_format: profile.kv_format,
                parallel: profile.parallel,
                mtp_enabled: false,
            };
        }
        let mtp_available = paths.drafter_file.is_some();
        let conservative = ServeSettings::conservative(self.hardware().vram_mib, mtp_available);
        let picked = tuning::recommend(
            &paths.managed_root,
            &self.tuning_gpu_key(),
            tuning::Recommendation {
                max_ctx: conservative.max_context,
                mtp: conservative.mtp_enabled,
                source: "conservative".to_string(),
            },
        );
        let mut settings = ServeSettings {
            max_context: picked.max_ctx,
            kv_format: conservative.kv_format,
            parallel: 1,
            mtp_enabled: picked.mtp,
        }
        .clamped(mtp_available);
        // QA/troubleshooting override: force MTP for one session.
        if std::env::var("KOTOBA_LOCAL_AI_MTP").ok().as_deref() == Some("1") {
            settings.mtp_enabled = mtp_available;
        }
        settings
    }

    /// Stable cache key: GPU + driver + CUDA build + runtime + MTP revision.
    pub fn tuning_gpu_key(&self) -> String {
        let hw = self.hardware();
        let driver = self.gpu_driver();
        format!(
            "{}|{}MiB|driver:{}|cuda:{}|strata:{}|mtp:ptq-e45bb9529f2e",
            hw.gpu_name.as_deref().unwrap_or("unknown-gpu"),
            hw.vram_mib,
            driver.driver_version.as_deref().unwrap_or("unknown"),
            driver.cuda.as_str(),
            UPSTREAM_RUNTIME_VERSION
        )
    }

    async fn ensure_running_with_hook<F>(
        self: &Arc<Self>,
        api_key: &str,
        settings: ServeSettings,
        on_status: F,
    ) -> Result<String, String>
    where
        F: Fn(),
    {
        let _guard = self.start_lock.lock().await;

        // Fast path: already running and healthy.
        if is_server_healthy(LOCAL_AI_PORT, api_key).await {
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.running = true;
                st.starting = false;
                st.last_used = Instant::now();
            }
            let needs_generation_check = {
                let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                !st.generation_ready
            };
            if needs_generation_check {
                let paths = resolve_local_paths();
                if verify_generation_ready(LOCAL_AI_PORT, api_key, paths.model_id())
                    .await
                    .is_ok()
                {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.generation_ready = true;
                }
            }
            return Ok(LOCAL_AI_BASE_URL.to_string());
        }

        let hw = self.hardware();
        if !hw.eligible {
            return Err(hw.reason.unwrap_or_else(|| {
                "This PC does not meet the 8 GB graphics memory requirement for Built-in Local AI."
                    .to_string()
            }));
        }

        let paths = resolve_local_paths();
        if !paths.is_complete() {
            return Err(
                "Local AI is not set up yet. Open Settings → AI Models and click Set Up Local AI."
                    .to_string(),
            );
        }
        self.start_engine_for_paths(&paths, &hw, api_key, settings, on_status)
            .await
    }

    /// Start (or restart) the engine from explicit paths. Used by the normal
    /// on-demand path, by setup's pre-activation generation smoke test, and by
    /// calibration patches.
    async fn start_engine_for_paths<F>(
        self: &Arc<Self>,
        paths: &ResolvedLocalPaths,
        hw: &LocalAiHardwareInfo,
        api_key: &str,
        settings: ServeSettings,
        on_status: F,
    ) -> Result<String, String>
    where
        F: Fn(),
    {
        let control_dir = paths
            .control_dir
            .clone()
            .ok_or_else(|| "Local AI runtime is missing. Re-run Set Up Local AI.".to_string())?;
        let python_exe = paths
            .python_exe
            .clone()
            .ok_or_else(|| "Local AI runtime is incomplete. Re-run Set Up Local AI.".to_string())?;
        let raw_tokenizer = paths.tokenizer_dir.clone().ok_or_else(|| {
            "Local AI language files are missing. Re-run Set Up Local AI.".to_string()
        })?;
        let tokenizer_dir = if paths.legacy_inkling {
            raw_tokenizer
        } else {
            // Strata Serve reads the converted vocabulary + merges, not the raw
            // Hugging Face files (corrected Control prepares them with
            // tools/strata_tokenizer.py extract_hf(..., pre=qwen35)).
            tokenizer::prepare_qwen_tokenizer(
                &python_exe,
                &control_dir,
                &raw_tokenizer,
                &paths.managed_root,
            )
            .await?
        };

        // The MTP sidecar is optional: a stale/wrong file is ignored and the
        // engine starts without it rather than running with unverified weights.
        let mtp_path = if settings.mtp_enabled && !paths.legacy_inkling {
            self.verified_mtp_path(paths)
        } else {
            None
        };
        if settings.mtp_enabled && mtp_path.is_none() && !paths.legacy_inkling {
            self.set_last_error(Some(
                "The speed booster (MTP) did not verify, so Local AI started without it. Re-run Set Up Local AI to repair it."
                    .to_string(),
            ));
        }

        let profile = select_tuning_profile(hw.vram_mib);
        let run_profile = build_engine_plan(
            paths,
            &profile,
            settings,
            api_key,
            mtp_path.as_deref(),
            &control_dir,
            &tokenizer_dir,
        )?;

        // Clean up any stale child before spawning fresh.
        self.stop_sync();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.starting = true;
            st.generation_ready = false;
            st.last_used = Instant::now();
        }
        on_status();

        let root = paths.managed_root.clone();
        fs::create_dir_all(&root).map_err(|e| format!("Failed to create Local AI folder: {e}"))?;
        let profile_path = root.join("runtime-profile.json");
        let log_path = root.join("engine-last.log");
        let profile_json = inject_profile_paths(run_profile, &log_path);
        fs::write(
            &profile_path,
            serde_json::to_string_pretty(&profile_json).unwrap_or_default(),
        )
        .map_err(|e| format!("Failed to write Local AI runtime profile: {e}"))?;

        let strata_py = control_dir.join("strata.py");
        let mut cmd = Command::new(&python_exe);
        cmd.args([
            "-E",
            "-s",
            "-X",
            "utf8",
            &strata_py.to_string_lossy(),
            "serve",
            "--profile",
            &profile_path.to_string_lossy(),
        ])
        .current_dir(&control_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("Could not start Local AI engine: {e}"))?;
        let pid = child.id();

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.child = Some(child);
            st.child_pid = Some(pid);
            st.profile_path = Some(profile_path);
            st.last_used = Instant::now();
        }

        // Poll until the HTTP server reports it is loaded.
        let deadline = Instant::now() + Duration::from_secs(STARTUP_HEALTH_TIMEOUT_SECS);
        let mut healthy = false;
        while Instant::now() < deadline {
            if is_server_healthy(LOCAL_AI_PORT, api_key).await {
                healthy = true;
                break;
            }
            let exited = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref mut ch) = st.child {
                    matches!(ch.try_wait(), Ok(Some(_)))
                } else {
                    true
                }
            };
            if exited {
                let tail = read_log_tail(&log_path, 2_000);
                self.stop_sync();
                let err = format!(
                    "Local AI engine stopped unexpectedly while starting. Make sure no other local AI app is using all of your graphics memory.{}",
                    tail.map(|t| format!("\n\nEngine log:\n{t}")).unwrap_or_default()
                );
                self.set_last_error(Some(err.clone()));
                return Err(err);
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        if !healthy {
            let tail = read_log_tail(&log_path, 2_000);
            self.stop_sync();
            let err = format!(
                "Local AI took too long to wake up (timed out after {STARTUP_HEALTH_TIMEOUT_SECS}s).{}",
                tail.map(|t| format!("\n\nEngine log:\n{t}")).unwrap_or_default()
            );
            self.set_last_error(Some(err.clone()));
            return Err(err);
        }

        // Real generation readiness: a loaded server can still fail on the
        // first request (bad tokenizer, VRAM edge). Only mark running after a
        // 1-token completion actually succeeds.
        let skip = std::env::var(SKIP_GENERATION_CHECK_ENV).ok().as_deref() == Some("1");
        let mut readiness_error: Option<String> = None;
        if !skip {
            match verify_generation_ready(LOCAL_AI_PORT, api_key, paths.model_id()).await {
                Ok(probe) => {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.generation_ready = true;
                    st.running = true;
                    st.starting = false;
                    st.last_used = Instant::now();
                    st.last_error = None;
                    let _ = probe;
                }
                Err(e) => {
                    readiness_error = Some(e);
                }
            }
        } else {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.running = true;
            st.starting = false;
            st.generation_ready = true;
            st.last_used = Instant::now();
        }

        if let Some(e) = readiness_error {
            let tail = read_log_tail(&log_path, 2_000);
            self.stop_sync();
            let err = format!(
                "Local AI loaded but could not answer a test message: {e}{}",
                tail.map(|t| format!("\n\nEngine log:\n{t}"))
                    .unwrap_or_default()
            );
            self.set_last_error(Some(err.clone()));
            return Err(err);
        }

        on_status();
        self.spawn_idle_watchdog();

        // Optional, bounded, never fatal: measure this profile and cache the
        // result for the tuning recommender.
        if std::env::var(PERF_PROBE_ENV).ok().as_deref() == Some("1") {
            if let Ok(report) =
                measure_local_ai_generation(LOCAL_AI_PORT, api_key, paths.model_id(), 16).await
            {
                let _ = tuning::record(
                    &root,
                    &tuning::Measurement {
                        gpu_key: self.tuning_gpu_key(),
                        max_ctx: settings.max_context,
                        mtp: mtp_path.is_some(),
                        tokens_per_second: report.tokens_per_second,
                        first_token_ms: report.first_token_ms,
                        verified: true,
                    },
                );
            }
        }

        Ok(LOCAL_AI_BASE_URL.to_string())
    }

    /// Return the corrected MTP sidecar only when its pinned SHA-256 verifies.
    /// Cached per path for the process lifetime.
    fn verified_mtp_path(&self, paths: &ResolvedLocalPaths) -> Option<PathBuf> {
        let path = paths.drafter_file.clone()?;
        if paths.legacy_inkling {
            return Some(path);
        }
        if !managed::file_has_pinned_size(&path, &managed::MTP_ARTIFACT) {
            return None;
        }
        {
            let cache = self
                .mtp_check_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some((cached, ok)) = cache.as_ref() {
                if cached == &path {
                    return ok.then(|| path.clone());
                }
            }
        }
        let ok = managed::verify_artifact_file(&path, &managed::MTP_ARTIFACT).is_ok();
        *self
            .mtp_check_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((path.clone(), ok));
        ok.then_some(path)
    }

    fn spawn_idle_watchdog(self: &Arc<Self>) {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                {
                    // `running` is cleared by stop_sync/stop_if_idle, so this
                    // read is only a fast exit for an already-stopped engine.
                    let running = mgr.state.lock().unwrap_or_else(|e| e.into_inner()).running;
                    if !running {
                        return;
                    }
                }
                // Idle recheck happens under the state lock inside
                // `stop_if_idle`, which also refuses to stop while a turn
                // reservation is held.
                if mgr.stop_if_idle() {
                    return;
                }
            }
        });
    }

    // -----------------------------------------------------------------------
    // Transactional setup / targeted upgrade
    // -----------------------------------------------------------------------

    /// Install or update Local AI, atomically, and register the provider/model.
    ///
    /// This is the single entry point for a first install, a targeted Qwen
    /// runtime update, and (when invoked explicitly by the user) a migration
    /// from the legacy v0.1.4 Inkling install. It never modifies Inkling files
    /// and never activates a new pair until every artifact verifies, so a
    /// failed/cancelled migration leaves the previous runtime fully usable.
    pub async fn setup_and_register(
        self: &Arc<Self>,
        app: Option<&AppHandle>,
        db: &Database,
        secrets: &SecretStore,
    ) -> Result<LocalAiStatus, String> {
        let hw = self.hardware();
        if !hw.eligible {
            let msg = hw.reason.unwrap_or_else(|| {
                "Built-in Local AI needs an NVIDIA graphics card with at least 8 GB of memory."
                    .to_string()
            });
            emit_progress(app, "error", &msg, 0.0, 0, 0, 0.0, true, Some(msg.clone()));
            return Err(msg);
        }

        let cancel = CancellationToken::new();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.downloading {
                return Err("Local AI setup is already in progress.".to_string());
            }
            if let Some(active) = st.active_conversation.clone() {
                return Err(format!(
                    "LOCAL_AI_BUSY:{active}:Local AI is finishing another chat, so setup was not started. Nothing was changed; try again when the chat finishes."
                ));
            }
            st.downloading = true;
            st.download_cancel = Some(cancel.clone());
        }

        let result = self.run_setup_inner(app, db, secrets, &hw, &cancel).await;

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.downloading = false;
            st.download_cancel = None;
        }

        if let Err(ref e) = result {
            self.set_last_error(Some(e.clone()));
            emit_progress(
                app,
                "error",
                "Setup stopped",
                0.0,
                0,
                0,
                0.0,
                true,
                Some(e.clone()),
            );
            return result;
        }

        // The status built inside `run_setup_inner` still saw `downloading =
        // true`; always hand back (and broadcast) the refreshed state.
        let status = self.status(db);
        if let Some(app) = app {
            let _ = app.emit("local_ai://status", &status);
        }
        Ok(status)
    }

    async fn run_setup_inner(
        self: &Arc<Self>,
        app: Option<&AppHandle>,
        db: &Database,
        secrets: &SecretStore,
        hw: &LocalAiHardwareInfo,
        cancel: &CancellationToken,
    ) -> Result<LocalAiStatus, String> {
        emit_progress(
            app,
            "preparing",
            "Checking your PC…",
            2.0,
            0,
            0,
            0.0,
            false,
            None,
        );

        let root = managed_local_ai_root();
        fs::create_dir_all(&root).map_err(|e| format!("Failed to create Local AI folder: {e}"))?;

        // A developer-provided complete directory is adopted as-is.
        if let Some(custom) = std::env::var("KOTOBA_LOCAL_AI_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
        {
            let custom_paths = resolve_local_paths_in(&managed_local_ai_root(), Some(&custom));
            if custom_paths.managed_root == custom && custom_paths.is_complete() {
                let profile = select_tuning_profile(hw.vram_mib);
                register_local_ai_provider(
                    db,
                    secrets,
                    profile.max_context,
                    custom_paths.model_id(),
                    custom_paths.display_name(),
                )?;
                let status = self.status(db);
                emit_progress(
                    app,
                    "ready",
                    "Local AI is ready (reused existing files)!",
                    100.0,
                    0,
                    0,
                    0.0,
                    true,
                    None,
                );
                if let Some(app) = app {
                    let _ = app.emit("local_ai://status", &status);
                }
                return Ok(status);
            }
        }

        let driver = self.gpu_driver();
        let variant = driver.cuda;
        if !managed::driver_is_supported(driver.driver_version.as_deref(), variant) {
            let msg = format!(
                "LOCAL_AI_DRIVER: your NVIDIA driver ({}) is older than the minimum for Built-in Local AI ({} for the {} engine). Update your NVIDIA driver and try again — nothing was downloaded.",
                driver.driver_version.as_deref().unwrap_or("unknown"),
                variant.min_driver(),
                variant.as_str()
            );
            emit_progress(
                app,
                "error",
                "Update your NVIDIA driver",
                0.0,
                0,
                0,
                0.0,
                true,
                Some(msg.clone()),
            );
            return Err(msg);
        }

        // A v0.1.5 root install may lack engine metadata; ask the binary itself
        // before deciding whether its package can be adopted in place.
        let features_probe =
            if managed::probe_install(&root).layout == InstallLayout::LegacyQwen4Root {
                probe_legacy_engine_features(
                    &root
                        .join(managed::LEGACY_ENGINE_SUBDIR)
                        .join(managed::ENGINE_EXE_NAME),
                )
            } else {
                None
            };
        let plan = managed::build_plan_with_engine_check(
            &root,
            hw.eligible,
            is_air_gap_mode(),
            variant,
            driver.driver_version.as_deref(),
            features_probe.as_deref(),
        );
        let (total_bytes, mtp_needed) = setup_totals(&root, &plan, variant, is_air_gap_mode());

        if is_air_gap_mode() && total_bytes > 0 {
            return Err(air_gap_download_error());
        }
        let largest_archive = if plan.needs_runtime && !plan.adopt_legacy_in_place {
            managed::engine_artifact(variant).size
        } else {
            0
        };
        let required_free = managed::required_free_bytes(total_bytes, largest_archive);
        if !managed::space_suffices(plan.free_bytes, required_free) {
            return Err(no_space_error_for(required_free, plan.free_bytes));
        }

        let client = if total_bytes > 0 {
            Some(
                reqwest::Client::builder()
                    .timeout(Duration::from_secs(3600))
                    .user_agent("Kotoba-LocalAI/0.2")
                    .build()
                    .map_err(|e| format!("HTTP client error: {e}"))?,
            )
        } else {
            None
        };
        let mut job = SetupJob::new(app, cancel, total_bytes);

        let mut new_pair: Option<managed::PairRef> = None;
        if plan.needs_runtime {
            if plan.adopt_legacy_in_place {
                job.stage(
                    app,
                    "installing",
                    "Using the Local AI files already on this PC…",
                    88.0,
                );
                new_pair = Some(managed::PairRef::legacy_qwen4(
                    MANAGED_RUNTIME_VERSION,
                    plan.cuda_variant
                        .as_deref()
                        .and_then(CudaVariant::parse)
                        .or(Some(variant)),
                ));
            } else {
                let client = client.as_ref().ok_or_else(|| {
                    "LOCAL_AI_IO: missing HTTP client for the runtime download.".to_string()
                })?;
                new_pair = Some(install_runtime_pair(&root, &mut job, client, variant, app).await?);
            }
        }

        // An explicit setup/migration always fetches the Qwen weights and
        // tokenizer, including when the current runtime is legacy Inkling.
        // Nothing touches `inkling-*`; the old install stays fully usable
        // until the new complete set verifies and is activated below.
        if plan.needs_weights {
            let client = client.as_ref().ok_or_else(|| {
                "LOCAL_AI_IO: missing HTTP client for the model download.".to_string()
            })?;
            download_weight_family(&root, &mut job, client, app, true, plan.needs_tokenizer)
                .await?;
        } else if plan.needs_tokenizer {
            let client = client.as_ref().ok_or_else(|| {
                "LOCAL_AI_IO: missing HTTP client for the tokenizer download.".to_string()
            })?;
            download_tokenizer(&root, &mut job, client, app).await?;
        }

        // Best-effort MTP refresh (optional sidecar, never fails setup).
        let mut mtp_note: Option<String> = None;
        if mtp_needed {
            if let Some(client) = client.as_ref() {
                if let Err(e) = refresh_mtp(&root, &mut job, client, app).await {
                    mtp_note = Some(e);
                }
            }
        }

        // Decide the target Qwen pair. A migration from Inkling always targets
        // a versioned Qwen pair (existing or freshly downloaded), never the
        // Inkling files.
        let current_probe = managed::probe_install(&root);
        let migrating_inkling = plan.legacy_inkling;
        let target_pair = if let Some(pair) = new_pair.or_else(|| {
            if migrating_inkling {
                existing_versioned_pair(&root, variant)
            } else {
                None
            }
        }) {
            pair
        } else if let Some(active) = managed::read_state(&root).active {
            active
        } else {
            match current_probe.layout {
                InstallLayout::Versioned {
                    version,
                    variant,
                    dir,
                } => managed::PairRef::versioned(
                    version,
                    variant,
                    dir.strip_prefix(&root)
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_else(|_| dir.to_string_lossy().to_string()),
                ),
                InstallLayout::LegacyQwen4Root => {
                    managed::PairRef::legacy_qwen4(MANAGED_RUNTIME_VERSION, current_probe.variant)
                }
                _ => return Err(
                    "Local AI setup finished without a complete runtime pair — please try again."
                        .to_string(),
                ),
            }
        };

        emit_progress(
            app,
            "installing",
            "Verifying the new Local AI runtime…",
            96.0,
            job.done_bytes,
            job.total_bytes,
            job.speed_mbps(),
            false,
            None,
        );

        // Real pre-activation smoke test. A staged/renamed pair is NOT trusted
        // until its engine actually answers one generation. Nothing is
        // activated (and Inkling stays the live runtime) if this fails.

        // Hold the single-slot turn reservation for the whole activation, so a
        // background upgrade can never stop a live chat (and a live chat makes
        // the upgrade fail recoverably instead of killing it).
        let _upgrade_guard = self.try_acquire_turn(UPGRADE_SENTINEL).map_err(|busy| {
            format!(
                "LOCAL_AI_BUSY: Local AI is finishing another chat, so the update was not applied. Nothing was changed; try again in a moment. ({busy})"
            )
        })?;
        if cancel.is_cancelled() {
            return Err(
                "LOCAL_AI_CANCEL: Setup was cancelled before activation. Your existing Local AI files and chat were left unchanged."
                    .to_string(),
            );
        }

        let smoke_key = "kotoba-local-smoke";
        let smoke_result = self
            .smoke_test_new_pair(&root, &target_pair, hw, smoke_key)
            .await;
        if let Err(e) = smoke_result {
            self.stop_sync();
            return Err(e);
        }
        self.stop_sync();

        if cancel.is_cancelled() {
            return Err(
                "LOCAL_AI_CANCEL: Setup was cancelled after verification. Your existing Local AI runtime and chat were left unchanged."
                    .to_string(),
            );
        }

        if !matches!(target_pair.kind, managed::PairKind::LegacyInklingRoot) {
            managed::activate_pair(&root, target_pair)?;
        }

        let final_paths = resolve_local_paths();
        if !final_paths.is_complete() {
            return Err(
                "Local AI setup finished with missing files — please try again.".to_string(),
            );
        }

        let context_window = if final_paths.legacy_inkling {
            select_tuning_profile(hw.vram_mib).max_context
        } else {
            ServeSettings::conservative(hw.vram_mib, final_paths.drafter_file.is_some()).max_context
        };
        register_local_ai_provider(
            db,
            secrets,
            context_window,
            final_paths.model_id(),
            final_paths.display_name(),
        )?;

        if let Some(note) = mtp_note {
            self.set_last_error(Some(format!(
                "The optional speed booster (MTP) could not be refreshed; Local AI works without it. {note}"
            )));
        } else {
            self.set_last_error(None);
        }

        let status = self.status(db);
        let ready_label = if status.reused_existing {
            "Local AI is ready (reused existing files on this PC)!"
        } else {
            "Local AI is ready!"
        };
        emit_progress(
            app,
            "ready",
            ready_label,
            100.0,
            job.done_bytes,
            job.total_bytes,
            job.speed_mbps(),
            true,
            None,
        );
        if let Some(app) = app {
            let _ = app.emit("local_ai://status", &status);
        }
        Ok(status)
    }

    /// Start a target pair from its staged/explicit paths, prove it generates,
    /// then measure plain vs MTP once per driver/runtime. Stops the engine
    /// before returning; the caller activates the pair only after success.
    async fn smoke_test_new_pair(
        self: &Arc<Self>,
        root: &Path,
        pair: &managed::PairRef,
        hw: &LocalAiHardwareInfo,
        api_key: &str,
    ) -> Result<(), String> {
        if std::env::var(SKIP_GENERATION_CHECK_ENV).ok().as_deref() == Some("1") {
            return Ok(());
        }
        let smoke_paths = smoke_paths_for_pair(root, pair)?;
        let mtp_available = smoke_paths.drafter_file.is_some();
        let conservative =
            ServeSettings::conservative(hw.vram_mib, mtp_available).clamped(mtp_available);
        let gpu_key = self.tuning_gpu_key();
        let model_id = smoke_paths.model_id();

        let start_lock = self.start_lock.lock().await;
        let plain = self
            .start_engine_for_paths(&smoke_paths, hw, api_key, conservative, || {})
            .await
            .map_err(|e| {
                format!(
                    "Local AI downloaded correctly but could not run on this PC, so the previous runtime was kept: {e}"
                )
            })?;
        let _ = plain;

        // One bounded benchmark per mode for this driver/runtime; cached and
        // never fatal. A failed measurement never fails the install.
        let calibrate = std::env::var("KOTOBA_LOCAL_AI_CALIBRATE").ok().as_deref() != Some("0");
        if calibrate && !tuning::has_measurement(root, &gpu_key, conservative.max_context, false) {
            if let Ok(measurement) = tuning::measure_profile(
                LOCAL_AI_PORT,
                api_key,
                model_id,
                &gpu_key,
                conservative.max_context,
                false,
            )
            .await
            {
                let _ = tuning::record(root, &measurement);
            }
        }
        self.stop_sync();

        if calibrate
            && mtp_available
            && !tuning::has_measurement(root, &gpu_key, conservative.max_context, true)
        {
            let with_mtp = ServeSettings {
                mtp_enabled: true,
                ..conservative
            }
            .clamped(true);
            if self
                .start_engine_for_paths(&smoke_paths, hw, api_key, with_mtp, || {})
                .await
                .is_ok()
            {
                if let Ok(measurement) = tuning::measure_profile(
                    LOCAL_AI_PORT,
                    api_key,
                    model_id,
                    &gpu_key,
                    conservative.max_context,
                    true,
                )
                .await
                {
                    let _ = tuning::record(root, &measurement);
                }
            }
            self.stop_sync();
        }

        drop(start_lock);
        Ok(())
    }
}

impl Drop for LocalAiManager {
    fn drop(&mut self) {
        self.stop_sync();
    }
}

fn path_weights_present(paths: &ResolvedLocalPaths) -> bool {
    if paths.legacy_inkling {
        paths.model_file.is_some()
    } else {
        paths.model_file.is_some() && paths.ple_file.is_some()
    }
}

/// A complete versioned pair for this exact managed revision + CUDA variant.
fn existing_versioned_pair(root: &Path, variant: CudaVariant) -> Option<managed::PairRef> {
    let dir = managed::versioned_pair_dir(root, MANAGED_RUNTIME_VERSION, variant);
    let rel = dir
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| dir.to_string_lossy().to_string());
    let pair = managed::PairRef::versioned(MANAGED_RUNTIME_VERSION, variant, rel);
    managed::pair_ref_is_complete(root, &pair).then_some(pair)
}

/// Paths that point at an as-yet-unactivated pair plus the freshly verified
/// Qwen weights. Used only for the pre-activation smoke test.
fn smoke_paths_for_pair(
    root: &Path,
    pair: &managed::PairRef,
) -> Result<ResolvedLocalPaths, String> {
    let (control, engine, layout, version) =
        match pair.kind {
            managed::PairKind::Versioned => {
                let rel = pair.dir.as_deref().ok_or_else(|| {
                    "LOCAL_AI_IO: the new Local AI runtime is missing its folder.".to_string()
                })?;
                let dir = root.join(rel);
                (
                    dir.join(managed::CONTROL_SUBDIR),
                    dir.join(managed::ENGINE_SUBDIR)
                        .join(managed::ENGINE_EXE_NAME),
                    InstallLayout::Versioned {
                        version: pair.version.clone(),
                        variant: pair.variant.unwrap_or_default(),
                        dir,
                    },
                    pair.version.clone(),
                )
            }
            managed::PairKind::LegacyQwen4Root => (
                root.join(managed::CONTROL_SUBDIR),
                root.join(managed::LEGACY_ENGINE_SUBDIR)
                    .join(managed::ENGINE_EXE_NAME),
                InstallLayout::LegacyQwen4Root,
                pair.version.clone(),
            ),
            _ => return Err(
                "LOCAL_AI_IO: the target runtime is not a Qwen runtime; refusing to activate it."
                    .to_string(),
            ),
        };
    let python = control.join("python").join("python.exe");
    if !control.join("strata.py").is_file() || !python.is_file() || !engine.is_file() {
        return Err(
            "LOCAL_AI_IO: the new Local AI runtime is incomplete, so the previous runtime was kept."
                .to_string(),
        );
    }
    let model = managed::model_dir(root).join(managed::WEIGHTS_FILE_NAME);
    let ple = managed::model_dir(root).join(managed::PLE_ARTIFACT.local_name);
    let tokenizer = managed::tokenizer_dir(root);
    if !model.is_file() || !ple.is_file() || !tokenizer.is_dir() {
        return Err(
            "LOCAL_AI_IO: the new Local AI model files are incomplete, so the previous runtime was kept."
                .to_string(),
        );
    }
    let mtp = managed::mtp_path(root);
    Ok(ResolvedLocalPaths {
        managed_root: root.to_path_buf(),
        engine_exe: Some(engine),
        control_dir: Some(control.clone()),
        python_exe: Some(python),
        model_file: Some(model),
        drafter_file: mtp.is_file().then_some(mtp),
        ple_file: Some(ple),
        tokenizer_dir: Some(tokenizer),
        reused_existing: false,
        install_layout: layout,
        runtime_version: control_version(&Some(control)),
        managed_revision: Some(version),
        cuda_variant: pair.variant,
        legacy_inkling: false,
        qwen_weights_present: true,
    })
}

// ---------------------------------------------------------------------------
// Run-profile construction
// ---------------------------------------------------------------------------

/// Build the Strata run-config JSON (`<root>/runtime-profile.json`).
///
/// Qwen uses the upstream Control fields: the corrected MTP sidecar goes into
/// `qwen4_mtp` (not `--mtp` in `args`) with `drafting: "mtp"` and
/// `qwen4_mtp_mode: "auto"`. Inkling keeps the v0.1.4 `--native` arguments.
pub fn build_engine_plan(
    paths: &ResolvedLocalPaths,
    tuning: &TuningProfile,
    settings: ServeSettings,
    api_key: &str,
    mtp_path: Option<&Path>,
    control_dir: &Path,
    tokenizer_dir: &Path,
) -> Result<serde_json::Value, String> {
    let engine_exe = paths
        .engine_exe
        .as_ref()
        .ok_or_else(|| "Local AI engine is missing. Re-run Set Up Local AI.".to_string())?;
    let model_file = paths
        .model_file
        .as_ref()
        .ok_or_else(|| "Local AI model weights are missing. Re-run Set Up Local AI.".to_string())?;

    if paths.legacy_inkling {
        let args = vec![
            "--native".to_string(),
            model_file.to_string_lossy().to_string(),
            "--max-context".to_string(),
            tuning.max_context.to_string(),
            "--kv".to_string(),
            tuning.kv_format.to_string(),
            "--kv-offload".to_string(),
            tuning.kv_offload.to_string(),
            "--vram-experts-gb".to_string(),
            tuning.vram_experts_gb.to_string(),
            "--parallel".to_string(),
            tuning.parallel.to_string(),
        ];
        return Ok(serde_json::json!({
            "exe": engine_exe.to_string_lossy(),
            "args": args,
            "cwd": control_dir.to_string_lossy(),
            "host": "127.0.0.1",
            "port": LOCAL_AI_PORT,
            "parallel": tuning.parallel,
            "drafting": if paths.drafter_file.is_some() { "dflash2" } else { "off" },
            "tokenizer": tokenizer_dir.to_string_lossy(),
            "arch": "inkling2_loop",
            "model_name": LEGACY_INKLING_MODEL_ID,
            "backend": "cuda",
            "api_key": api_key,
        }));
    }

    let ple = paths.ple_file.as_ref().ok_or_else(|| {
        "Local AI model lookup table is missing. Re-run Set Up Local AI.".to_string()
    })?;
    let args = vec![
        "--model".to_string(),
        model_file.to_string_lossy().to_string(),
        "--ple-gguf".to_string(),
        ple.to_string_lossy().to_string(),
        "--max-ctx".to_string(),
        settings.max_context.to_string(),
        "--kv".to_string(),
        settings.kv_format.to_string(),
    ];
    let mut profile = serde_json::json!({
        "exe": engine_exe.to_string_lossy(),
        "args": args,
        "cwd": control_dir.to_string_lossy(),
        "host": "127.0.0.1",
        "port": LOCAL_AI_PORT,
        "parallel": settings.parallel,
        "drafting": if mtp_path.is_some() { "mtp" } else { "off" },
        "tokenizer": tokenizer_dir.to_string_lossy(),
        "model_name": QWEN_MODEL_NAME,
        "arch": "qwen4exp_q4_lite",
        "backend": "cuda",
        "api_key": api_key,
    });
    if let Some(mtp) = mtp_path {
        profile["qwen4_mtp"] = serde_json::json!(mtp.to_string_lossy());
        profile["qwen4_mtp_mode"] = serde_json::json!("auto");
    }
    Ok(profile)
}

fn inject_profile_paths(mut profile: serde_json::Value, log_path: &Path) -> serde_json::Value {
    profile["log"] = serde_json::json!(log_path.to_string_lossy());
    profile
}

// ---------------------------------------------------------------------------
// Setup job bookkeeping + progress
// ---------------------------------------------------------------------------

struct SetupJob<'a> {
    app: Option<&'a AppHandle>,
    cancel: &'a CancellationToken,
    total_bytes: u64,
    done_bytes: u64,
    started: Instant,
    last_emit: Instant,
}

impl<'a> SetupJob<'a> {
    fn new(app: Option<&'a AppHandle>, cancel: &'a CancellationToken, total_bytes: u64) -> Self {
        Self {
            app,
            cancel,
            total_bytes,
            done_bytes: 0,
            started: Instant::now(),
            last_emit: Instant::now() - Duration::from_secs(1),
        }
    }

    fn speed_mbps(&self) -> f64 {
        let secs = self.started.elapsed().as_secs_f64().max(0.1);
        (self.done_bytes as f64 / 1_000_000.0) / secs
    }

    fn check_cancelled(&self) -> Result<(), String> {
        if self.cancel.is_cancelled() {
            Err("LOCAL_AI_CANCEL: Setup was cancelled. Your existing Local AI files were left unchanged.".to_string())
        } else {
            Ok(())
        }
    }

    fn progress(&mut self, stage: &str, label: &str, force: bool) {
        if !force && self.last_emit.elapsed() < Duration::from_millis(200) {
            return;
        }
        self.last_emit = Instant::now();
        let percent =
            managed::aggregate_percent(self.done_bytes, self.total_bytes, 2.0, DOWNLOAD_BAND_END);
        emit_progress(
            self.app,
            stage,
            label,
            percent,
            self.done_bytes,
            self.total_bytes,
            self.speed_mbps(),
            false,
            None,
        );
    }

    fn stage(&mut self, app: Option<&AppHandle>, stage: &str, label: &str, percent: f64) {
        let _ = app;
        self.last_emit = Instant::now();
        emit_progress(
            self.app,
            stage,
            label,
            percent,
            self.done_bytes,
            self.total_bytes,
            self.speed_mbps(),
            false,
            None,
        );
    }
}

/// Exact bytes this run will fetch plus whether the MTP sidecar needs a refresh.
fn setup_totals(
    root: &Path,
    plan: &LocalAiUpgradePlan,
    variant: CudaVariant,
    air_gap: bool,
) -> (u64, bool) {
    let mut total = 0u64;
    if plan.needs_runtime && !plan.adopt_legacy_in_place {
        total = total
            .saturating_add(managed::CONTROL_ARTIFACT.size)
            .saturating_add(managed::engine_artifact(variant).size);
    }
    if plan.needs_weights {
        total = total
            .saturating_add(managed::WEIGHTS_ARTIFACT.size)
            .saturating_add(managed::PLE_ARTIFACT.size);
    }
    // Missing required tokenizer files are counted individually (an upgrade
    // that already has them fetches nothing here).
    if plan.needs_tokenizer {
        let dir = managed::tokenizer_dir(root);
        for artifact in managed::TOKENIZER_ARTIFACTS.iter().filter(|a| a.required) {
            if !dir.join(artifact.local_name).is_file() {
                total = total.saturating_add(artifact.size);
            }
        }
    }
    let want_mtp = (plan.needs_mtp_refresh || plan.needs_weights) && !air_gap;
    let mtp_needed = want_mtp
        && managed::verify_artifact_file(managed::mtp_path(root), &managed::MTP_ARTIFACT).is_err();
    if mtp_needed {
        total = total.saturating_add(managed::MTP_ARTIFACT.size);
    }
    (total, mtp_needed)
}

// ---------------------------------------------------------------------------
// Downloads + extraction
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn fetch_artifact(
    job: &mut SetupJob<'_>,
    client: &reqwest::Client,
    artifact: &managed::PinnedArtifact,
    dest: &Path,
) -> Result<(), String> {
    // Defense in depth: even a future caller cannot fetch in air-gap mode.
    ensure_downloads_allowed()?;
    job.check_cancelled()?;

    if dest.is_file() {
        if managed::file_has_pinned_size(dest, artifact) {
            return Ok(());
        }
        let _ = fs::remove_file(dest);
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("LOCAL_AI_IO: could not create {}: {e}", parent.display()))?;
    }
    let part = managed::part_path(dest);
    let mut part_len = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if part_len > artifact.size {
        let _ = fs::remove_file(&part);
        part_len = 0;
    }

    // A previously completed `.part` is verified and adopted without a request.
    if part_len == artifact.size {
        job.stage(
            job.app,
            "verifying",
            &format!("Verifying {}…", artifact.local_name),
            DOWNLOAD_BAND_END,
        );
        match managed::verify_artifact_file(&part, artifact) {
            Ok(()) => {
                fs::rename(&part, dest).map_err(|e| {
                    format!(
                        "LOCAL_AI_IO: could not finalize {}: {e}",
                        artifact.local_name
                    )
                })?;
                return Ok(());
            }
            Err(_) => {
                let _ = fs::remove_file(&part);
                part_len = 0;
            }
        }
    }

    let label = match artifact.role {
        managed::ArtifactRole::Weight => "Downloading Local AI model…".to_string(),
        managed::ArtifactRole::Ple => "Downloading model lookup table…".to_string(),
        managed::ArtifactRole::Mtp => "Downloading speed booster…".to_string(),
        managed::ArtifactRole::Engine => "Downloading GPU engine…".to_string(),
        managed::ArtifactRole::Control => "Downloading AI runtime…".to_string(),
        managed::ArtifactRole::Tokenizer => "Downloading language files…".to_string(),
    };
    job.progress("downloading", &label, true);

    let mut hasher = Sha256::new();
    if part_len > 0 {
        let mut existing = fs::File::open(&part)
            .map_err(|e| format!("LOCAL_AI_IO: could not reopen {}: {e}", part.display()))?;
        let mut buf = [0u8; 256 * 1024];
        let mut read_total = 0u64;
        loop {
            job.check_cancelled()?;
            let read = existing
                .read(&mut buf)
                .map_err(|e| format!("LOCAL_AI_IO: could not read {}: {e}", part.display()))?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
            read_total += read as u64;
        }
        if read_total != part_len {
            let _ = fs::remove_file(&part);
            part_len = 0;
            hasher = Sha256::new();
        }
    }
    job.done_bytes = job.done_bytes.saturating_add(part_len);

    let mut request = client.get(artifact.url);
    if part_len > 0 {
        request = request.header("Range", format!("bytes={part_len}-"));
    }
    let resp = request
        .send()
        .await
        .map_err(|e| format!("LOCAL_AI_HTTP: download failed: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!(
            "LOCAL_AI_HTTP: download failed for {} (HTTP {}).",
            artifact.local_name, status
        ));
    }
    let content_range = resp
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let decision = managed::decide_resume(
        part_len,
        artifact.size,
        status.as_u16(),
        content_range.as_deref(),
    )?;
    let mut file = match decision {
        managed::ResumeDecision::Append => fs::OpenOptions::new()
            .append(true)
            .open(&part)
            .map_err(|e| format!("LOCAL_AI_IO: could not resume {}: {e}", part.display()))?,
        managed::ResumeDecision::Restart => {
            job.done_bytes = job.done_bytes.saturating_sub(part_len);
            part_len = 0;
            hasher = Sha256::new();
            fs::File::create(&part)
                .map_err(|e| format!("LOCAL_AI_IO: could not create {}: {e}", part.display()))?
        }
    };

    let mut written = part_len;
    let mut stream = resp.bytes_stream();
    loop {
        let next = tokio::select! {
            _ = job.cancel.cancelled() => {
                let _ = file.flush();
                return Err("LOCAL_AI_CANCEL: Setup was cancelled. Your existing Local AI files were left unchanged.".to_string());
            }
            item = stream.next() => item,
        };
        let Some(chunk_res) = next else {
            break;
        };
        let chunk = chunk_res.map_err(|e| format!("LOCAL_AI_HTTP: download interrupted: {e}"))?;
        if written + chunk.len() as u64 > artifact.size {
            let _ = file.flush();
            return Err(format!(
                "LOCAL_AI_CHECKSUM: {} sent more bytes than its pinned size ({}). The download was stopped.",
                artifact.local_name, artifact.size
            ));
        }
        file.write_all(&chunk)
            .map_err(|e| format!("LOCAL_AI_IO: disk write error: {e}"))?;
        hasher.update(&chunk);
        written += chunk.len() as u64;
        job.done_bytes = job.done_bytes.saturating_add(chunk.len() as u64);
        job.progress("downloading", &label, false);
    }
    file.flush()
        .map_err(|e| format!("LOCAL_AI_IO: disk flush error: {e}"))?;
    drop(file);

    if written != artifact.size {
        return Err(format!(
            "LOCAL_AI_CHECKSUM: {} is {written} bytes, expected {} — the connection closed early. Retry to resume the download.",
            artifact.local_name, artifact.size
        ));
    }

    job.stage(
        job.app,
        "verifying",
        &format!("Verifying {}…", artifact.local_name),
        DOWNLOAD_BAND_END,
    );
    let digest = hex::encode(hasher.finalize());
    if digest != artifact.sha256 {
        let _ = fs::remove_file(&part);
        job.done_bytes = job.done_bytes.saturating_sub(written);
        return Err(format!(
            "LOCAL_AI_CHECKSUM: {} failed SHA-256 verification. The file was discarded; please retry.",
            artifact.local_name
        ));
    }
    fs::rename(&part, dest).map_err(|e| {
        format!(
            "LOCAL_AI_IO: could not finalize {}: {e}",
            artifact.local_name
        )
    })?;
    Ok(())
}

async fn install_runtime_pair(
    root: &Path,
    job: &mut SetupJob<'_>,
    client: &reqwest::Client,
    variant: CudaVariant,
    app: Option<&AppHandle>,
) -> Result<managed::PairRef, String> {
    // A fixed staging path keeps a cancelled/interrupted download resumable:
    // the verified archives stay on disk and the next attempt reuses them.
    // Setup is single-flight, so no two jobs share this directory.
    let staging_root = root.join(managed::STAGING_DIR).join("runtime");
    fs::create_dir_all(&staging_root).map_err(|e| {
        format!(
            "LOCAL_AI_IO: could not create {}: {e}",
            staging_root.display()
        )
    })?;
    let pair_dir = staging_root.join("pair");
    let _ = fs::remove_dir_all(&pair_dir);
    let result = install_runtime_pair_staged(root, job, client, variant, app, &staging_root).await;
    if result.is_ok() {
        let _ = fs::remove_dir_all(&staging_root);
    } else {
        // Keep the downloaded archives (resume), drop the partial extraction.
        let _ = fs::remove_dir_all(&pair_dir);
    }
    result
}

async fn install_runtime_pair_staged(
    root: &Path,
    job: &mut SetupJob<'_>,
    client: &reqwest::Client,
    variant: CudaVariant,
    app: Option<&AppHandle>,
    staging_root: &Path,
) -> Result<managed::PairRef, String> {
    let pair_dir = staging_root.join("pair");
    let control_dir = pair_dir.join(managed::CONTROL_SUBDIR);
    let engine_dir = pair_dir.join(managed::ENGINE_SUBDIR);
    fs::create_dir_all(&control_dir).map_err(|e| {
        format!(
            "LOCAL_AI_IO: could not create {}: {e}",
            control_dir.display()
        )
    })?;
    fs::create_dir_all(&engine_dir).map_err(|e| {
        format!(
            "LOCAL_AI_IO: could not create {}: {e}",
            engine_dir.display()
        )
    })?;

    // 1. Control (.zip)
    let control_zip = staging_root.join(managed::CONTROL_ARTIFACT.local_name);
    fetch_artifact(job, client, &managed::CONTROL_ARTIFACT, &control_zip).await?;
    job.stage(app, "installing", "Unpacking AI runtime…", 92.0);
    extract_zip(&control_zip, &control_dir)?;
    let _ = fs::remove_file(&control_zip);
    if !control_dir.join("strata.py").is_file()
        || !control_dir.join("python").join("python.exe").is_file()
    {
        return Err("LOCAL_AI_IO: the downloaded AI runtime is incomplete.".to_string());
    }

    // 2. Engine (.tar.gz)
    let engine_artifact = managed::engine_artifact(variant);
    let engine_tgz = staging_root.join(engine_artifact.local_name);
    fetch_artifact(job, client, &engine_artifact, &engine_tgz).await?;
    job.stage(app, "installing", "Unpacking GPU engine…", 95.0);
    extract_tar_gz(&engine_tgz, &engine_dir)?;
    let _ = fs::remove_file(&engine_tgz);
    normalize_engine_dir(&engine_dir)?;

    // 3. Complete pair manifest LAST, then one atomic rename.
    managed::write_pair_manifest(
        &pair_dir,
        variant,
        managed::CONTROL_ARTIFACT.sha256,
        engine_artifact.sha256,
    )?;
    let final_dir = managed::adopt_versioned_pair(root, &pair_dir, variant)?;
    let rel = final_dir
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| final_dir.to_string_lossy().to_string());
    Ok(managed::PairRef::versioned(
        MANAGED_RUNTIME_VERSION,
        variant,
        rel,
    ))
}

fn normalize_engine_dir(dir: &Path) -> Result<(), String> {
    let direct = dir.join(managed::ENGINE_EXE_NAME);
    if direct.is_file() {
        return Ok(());
    }
    let mut subdirs: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                subdirs.push(entry.path());
            }
        }
    }
    for sub in subdirs {
        if sub.join(managed::ENGINE_EXE_NAME).is_file() {
            if let Ok(entries) = fs::read_dir(&sub) {
                for entry in entries.flatten() {
                    let source = entry.path();
                    let target = dir.join(entry.file_name());
                    fs::rename(&source, &target).map_err(|e| {
                        format!("LOCAL_AI_IO: could not normalize the engine archive: {e}")
                    })?;
                }
            }
            let _ = fs::remove_dir(&sub);
            if direct.is_file() {
                return Ok(());
            }
        }
    }
    Err(
        "LOCAL_AI_IO: the downloaded GPU engine archive did not contain strata-q4-lite.exe."
            .to_string(),
    )
}

async fn download_weight_family(
    root: &Path,
    job: &mut SetupJob<'_>,
    client: &reqwest::Client,
    app: Option<&AppHandle>,
    needs_weights: bool,
    needs_tokenizer: bool,
) -> Result<(), String> {
    let model_dir = managed::model_dir(root);
    fs::create_dir_all(&model_dir)
        .map_err(|e| format!("LOCAL_AI_IO: could not create {}: {e}", model_dir.display()))?;
    if needs_weights {
        fetch_artifact(
            job,
            client,
            &managed::WEIGHTS_ARTIFACT,
            &model_dir.join(managed::WEIGHTS_ARTIFACT.local_name),
        )
        .await?;
        fetch_artifact(
            job,
            client,
            &managed::PLE_ARTIFACT,
            &model_dir.join(managed::PLE_ARTIFACT.local_name),
        )
        .await?;
    }
    if needs_tokenizer {
        download_tokenizer(root, job, client, app).await?;
    }
    Ok(())
}

async fn download_tokenizer(
    root: &Path,
    job: &mut SetupJob<'_>,
    client: &reqwest::Client,
    app: Option<&AppHandle>,
) -> Result<(), String> {
    let dir = managed::tokenizer_dir(root);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("LOCAL_AI_IO: could not create {}: {e}", dir.display()))?;
    for artifact in managed::TOKENIZER_ARTIFACTS {
        let dest = dir.join(artifact.local_name);
        if artifact.required && !dest.is_file() {
            job.stage(app, "downloading", "Downloading language files…", 88.0);
        }
        fetch_artifact(job, client, artifact, &dest).await?;
    }
    Ok(())
}

/// Replace a stale/absent MTP sidecar with the corrected PTQ revision. Keeps
/// the previous file beside it and never fails the surrounding install.
async fn refresh_mtp(
    root: &Path,
    job: &mut SetupJob<'_>,
    client: &reqwest::Client,
    _app: Option<&AppHandle>,
) -> Result<(), String> {
    let dest = managed::mtp_path(root);
    if managed::verify_artifact_file(&dest, &managed::MTP_ARTIFACT).is_ok() {
        return Ok(());
    }
    let previous = dest.with_file_name("Qwen4-35B-A3B-MTP.previous.strata");
    let moved_aside = dest.is_file();
    if moved_aside {
        let _ = fs::remove_file(&previous);
        let _ = fs::rename(&dest, &previous);
    }
    match fetch_artifact(job, client, &managed::MTP_ARTIFACT, &dest).await {
        Ok(()) => Ok(()),
        Err(e) => {
            // Leave the old sidecar usable when the refresh fails.
            if moved_aside && !dest.is_file() && previous.is_file() {
                let _ = fs::rename(&previous, &dest);
            }
            Err(e)
        }
    }
}

/// Run `strata-q4-lite.exe --features` for a legacy package (bounded, silent).
fn probe_legacy_engine_features(exe: &Path) -> Option<String> {
    if !exe.is_file() {
        return None;
    }
    let mut cmd = Command::new(exe);
    cmd.arg("--features")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    managed::engine_features_evidence(&text).map(|_| text)
}

// ---------------------------------------------------------------------------
// Progress + extraction helpers
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn emit_progress(
    app: Option<&AppHandle>,
    stage: &str,
    label: &str,
    percent: f64,
    downloaded_bytes: u64,
    total_bytes: u64,
    speed_mbps: f64,
    done: bool,
    error: Option<String>,
) {
    if let Some(app) = app {
        let _ = app.emit(
            "local_ai://progress",
            LocalAiProgressEvent {
                stage: stage.to_string(),
                label: label.to_string(),
                percent: percent.clamp(0.0, 100.0),
                downloaded_bytes,
                total_bytes,
                speed_mbps,
                done,
                error,
            },
        );
    }
}

fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("Failed to create dir: {e}"))?;
    let file = fs::File::open(zip_path).map_err(|e| format!("Open zip failed: {e}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Invalid zip archive: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Zip entry error: {e}"))?;
        let Some(rel) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        let out_path = dest_dir.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("Create dir failed: {e}"))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Create parent failed: {e}"))?;
            }
            let mut out =
                fs::File::create(&out_path).map_err(|e| format!("Create file failed: {e}"))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("Extract file failed: {e}"))?;
        }
    }
    Ok(())
}

fn extract_tar_gz(tgz_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let mut cmd = Command::new("tar");
    cmd.args([
        "-xzf",
        &tgz_path.to_string_lossy(),
        "-C",
        &dest_dir.to_string_lossy(),
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to unpack engine archive: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Failed to unpack engine archive: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

fn read_log_tail(path: &Path, max_chars: usize) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let start = chars.len().saturating_sub(max_chars);
    Some(chars[start..].iter().collect())
}

// ---------------------------------------------------------------------------
// Readiness + performance probes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ReadinessProbe {
    pub model_id: String,
    pub elapsed_ms: f64,
}

fn local_ai_client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

async fn served_model_id(port: u16, api_key: &str) -> Option<String> {
    let client = local_ai_client(Duration::from_secs(10)).ok()?;
    let mut req = client.get(format!("http://127.0.0.1:{port}/v1/models"));
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let value: serde_json::Value = resp.json().await.ok()?;
    value
        .get("data")?
        .as_array()?
        .first()?
        .get("id")?
        .as_str()
        .map(str::to_string)
}

async fn completion_attempt(
    port: u16,
    api_key: &str,
    model_id: &str,
    max_tokens: u32,
) -> Result<serde_json::Value, String> {
    let client = local_ai_client(Duration::from_secs(GENERATION_READY_TIMEOUT_SECS))?;
    let mut req = client
        .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
        .json(&serde_json::json!({
            "model": model_id,
            "messages": [{"role": "user", "content": "ping"}],
            "max_tokens": max_tokens,
            "temperature": 0,
            "stream": false,
        }));
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!(
            "HTTP {status}: {}",
            text.chars().take(400).collect::<String>()
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("invalid JSON: {e}"))
}

/// Parse a non-streaming chat completion response and confirm it produced a choice.
pub fn completion_response_is_usable(value: &serde_json::Value) -> bool {
    value
        .get("choices")
        .and_then(|c| c.as_array())
        .map(|choices| {
            !choices.is_empty()
                && choices.iter().any(|choice| {
                    choice.get("message").is_some()
                        || choice.get("delta").is_some()
                        || choice.get("text").is_some()
                })
        })
        .unwrap_or(false)
}

/// Real readiness: ask the loaded server for one token. Retries once with the
/// served model id when the engine names the model differently.
pub async fn verify_generation_ready(
    port: u16,
    api_key: &str,
    preferred_model_id: &str,
) -> Result<ReadinessProbe, String> {
    let started = Instant::now();
    match completion_attempt(port, api_key, preferred_model_id, 1).await {
        Ok(value) if completion_response_is_usable(&value) => Ok(ReadinessProbe {
            model_id: preferred_model_id.to_string(),
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        }),
        first => {
            let served = served_model_id(port, api_key).await;
            if let Some(served) = served.as_deref().filter(|id| *id != preferred_model_id) {
                let retry_started = Instant::now();
                let value = completion_attempt(port, api_key, served, 1).await?;
                if completion_response_is_usable(&value) {
                    return Ok(ReadinessProbe {
                        model_id: served.to_string(),
                        elapsed_ms: retry_started.elapsed().as_secs_f64() * 1000.0,
                    });
                }
            }
            match first {
                Ok(_) => Err("the server returned a completion without choices".to_string()),
                Err(e) => Err(e),
            }
        }
    }
}

/// Bounded streaming benchmark used by the opt-in perf probe and by calibration
/// patches. Returns token throughput and time-to-first-token for this profile.
pub async fn measure_local_ai_generation(
    port: u16,
    api_key: &str,
    model_id: &str,
    max_tokens: u32,
) -> Result<PerformanceReport, String> {
    let client = local_ai_client(Duration::from_secs(300))?;
    let mut req = client
        .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
        .json(&serde_json::json!({
            "model": model_id,
            "messages": [{"role": "user", "content": "Write one short sentence about the ocean."}],
            "max_tokens": max_tokens.max(1),
            "temperature": 0.2,
            "stream": true,
        }));
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    let started = Instant::now();
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {} from Local AI", resp.status()));
    }
    let mut first_token: Option<Instant> = None;
    let mut deltas: u32 = 0;
    let mut buffer = String::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        buffer.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim().to_string();
            buffer.drain(..=pos);
            let Some(payload) = line.strip_prefix("data:") else {
                continue;
            };
            let payload = payload.trim();
            if payload == "[DONE]" {
                let seconds = started.elapsed().as_secs_f64().max(0.001);
                let first_ms = first_token
                    .map(|t| t.duration_since(started).as_secs_f64() * 1000.0)
                    .unwrap_or(seconds * 1000.0);
                return Ok(PerformanceReport::from_measurement(
                    deltas.max(1),
                    seconds,
                    first_ms,
                ));
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(payload) else {
                continue;
            };
            let content = value
                .get("choices")
                .and_then(|c| c.as_array())
                .and_then(|c| c.first())
                .and_then(|c| c.get("delta"))
                .and_then(|d| d.get("content"))
                .and_then(|c| c.as_str())
                .unwrap_or("");
            if !content.is_empty() {
                first_token.get_or_insert_with(Instant::now);
                deltas = deltas.saturating_add(1);
                if deltas >= max_tokens.max(1) {
                    let seconds = started.elapsed().as_secs_f64().max(0.001);
                    let first_ms = first_token
                        .map(|t| t.duration_since(started).as_secs_f64() * 1000.0)
                        .unwrap_or(seconds * 1000.0);
                    return Ok(PerformanceReport::from_measurement(
                        deltas, seconds, first_ms,
                    ));
                }
            }
        }
    }
    let seconds = started.elapsed().as_secs_f64().max(0.001);
    let first_ms = first_token
        .map(|t| t.duration_since(started).as_secs_f64() * 1000.0)
        .unwrap_or(seconds * 1000.0);
    Ok(PerformanceReport::from_measurement(
        deltas.max(1),
        seconds,
        first_ms,
    ))
}

async fn is_server_healthy(port: u16, api_key: &str) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
    else {
        return false;
    };
    let url = format!("http://127.0.0.1:{port}/v1/models");
    let mut req = client.get(&url);
    if !api_key.is_empty() {
        req = req.bearer_auth(api_key);
    }
    match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(text) = resp.text().await {
                !text.contains("\"loading\"")
            } else {
                true
            }
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Provider registration
// ---------------------------------------------------------------------------

fn local_ai_provider(db: &Database) -> Option<crate::storage::Provider> {
    db.list_providers()
        .ok()?
        .into_iter()
        .find(|p| p.kind == LOCAL_AI_PROVIDER_KIND)
}

fn find_registered_provider_and_model(
    db: &Database,
    expected_model_id: &str,
) -> (Option<String>, Option<String>) {
    let Ok(providers) = db.list_providers() else {
        return (None, None);
    };
    let Some(prov) = providers
        .into_iter()
        .find(|p| p.kind == LOCAL_AI_PROVIDER_KIND)
    else {
        return (None, None);
    };
    let models = db
        .list_models_for_provider(Some(&prov.id))
        .or_else(|_| db.list_models());
    let model_id = models.ok().and_then(|models| {
        models
            .iter()
            .find(|m| m.model_id == expected_model_id)
            .or_else(|| models.first())
            .map(|m| m.id.clone())
    });
    (Some(prov.id), model_id)
}

/// Register/refresh the Local AI provider and its active model.
///
/// The provider's existing `enabled` preference is preserved; the model row is
/// upserted through `Database::upsert_builtin_local_model` so a migration from
/// Inkling never deletes model rows that old conversations reference.
fn register_local_ai_provider(
    db: &Database,
    secrets: &SecretStore,
    context_window: i64,
    model_id: &str,
    display_name: &str,
) -> Result<(String, String), String> {
    let existing = local_ai_provider(db);
    let enabled = existing.as_ref().map(|p| p.enabled).unwrap_or(true);

    let provider = db
        .upsert_provider(UpsertProviderInput {
            id: existing.map(|p| p.id),
            name: "Local AI".to_string(),
            kind: LOCAL_AI_PROVIDER_KIND.to_string(),
            base_url: Some(LOCAL_AI_BASE_URL.to_string()),
            enabled: Some(enabled),
        })
        .map_err(|e| e.to_string())?;
    let provider_id = provider.id;

    // Reuse or generate a 32-char local-only key stored in OS keyring.
    let secret_key = format!("provider:{provider_id}");
    if secrets
        .get_secret(&secret_key)
        .ok()
        .flatten()
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
    {
        let key = format!(
            "kotoba-local-{}",
            uuid::Uuid::new_v4().to_string().replace('-', "")
        );
        secrets.save_secret(&secret_key, &key)?;
    }

    let discovered = DiscoveredModel {
        model_id: model_id.to_string(),
        display_name: display_name.to_string(),
        context_window: Some(context_window),
        capabilities: vec!["tools".to_string(), "reasoning".to_string()],
        is_recommended: true,
    };
    let model_row_id = db
        .upsert_builtin_local_model(&provider_id, &discovered)
        .map_err(|e| e.to_string())?;

    Ok((provider_id, model_row_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_gap_mode_blocks_all_download_paths() {
        assert!(air_gap_mode_from_values(Some("defense_airgap"), &[]));
        assert!(air_gap_mode_from_values(Some(" DEFENSE_AIRGAP "), &[]));
        assert!(!air_gap_mode_from_values(Some("enterprise"), &[]));
        assert!(air_gap_mode_from_values(None, &[Some("1")]));
        assert!(air_gap_mode_from_values(None, &[Some("true"), None]));
        assert!(air_gap_mode_from_values(None, &[None, Some("yes")]));
        assert!(!air_gap_mode_from_values(None, &[Some("0"), Some("false")]));

        let err = downloads_allowed_when(true).expect_err("air-gap must fail closed");
        assert!(err.contains("Air-gap mode is active"));
        assert!(err.contains("offline model bundle"));
        assert!(downloads_allowed_when(false).is_ok());
    }

    #[test]
    fn hardened_profile_types_are_reexported_from_local_ai() {
        let profile: VramProfile = VramProfile::from_vram_mib(12_288);
        assert_eq!(profile, VramProfile::Balanced64k);
        assert_eq!(RuntimeFormat::Strata.extension(), ".strata");
        assert_eq!(ThinkingEffort::parse("high"), Some(ThinkingEffort::High));
        assert_eq!(DFlash2Mode::Auto, DFlash2Mode::default());
        assert!(verify_startup_health(65_536, 65_536, 0).is_ok());
        assert!(select_dflash2_enabled(DFlash2Mode::Auto, TaskKind::LongFormProse, 16.0) == false);
    }

    #[test]
    fn gpu_detection_parses_vram_and_enforces_10gb_threshold() {
        let rtx4060ti = parse_nvidia_smi_output("NVIDIA GeForce RTX 4060 Ti, 16380\n");
        assert!(rtx4060ti.has_nvidia_gpu);
        assert!(rtx4060ti.eligible);
        assert_eq!(rtx4060ti.vram_mib, 16380);
        assert_eq!(rtx4060ti.recommended_profile, "fast_112k");
        assert!(rtx4060ti.reason.is_none());

        let rtx3060_12g = parse_nvidia_smi_output("NVIDIA GeForce RTX 3060, 12288\n");
        assert!(rtx3060_12g.eligible);
        assert_eq!(rtx3060_12g.recommended_profile, "balanced_64k");

        let rtx4060_8g = parse_nvidia_smi_output("NVIDIA GeForce RTX 4060, 8192\n");
        assert!(rtx4060_8g.has_nvidia_gpu);
        assert!(rtx4060_8g.eligible);
        assert_eq!(rtx4060_8g.recommended_profile, "compact_8gb");

        let none = parse_nvidia_smi_output("");
        assert!(!none.has_nvidia_gpu);
        assert!(!none.eligible);
    }

    #[test]
    fn tuning_profiles_match_benchmarked_settings() {
        let fast = select_tuning_profile(16_380);
        assert_eq!(fast.max_context, 65_536);
        assert_eq!(fast.kv_format, "int8");
        assert_eq!(fast.kv_offload, "off");
        assert_eq!(fast.vram_experts_gb, "8.6");

        let bal = select_tuning_profile(12_288);
        assert_eq!(bal.id, "balanced_64k");
        assert_eq!(bal.max_context, 32_768);
        assert_eq!(bal.kv_format, "int8");
        assert_eq!(bal.kv_offload, "off");
        assert_eq!(bal.vram_experts_gb, "6.0");

        let compact = select_tuning_profile(10_240);
        assert_eq!(compact.id, "compact_32k");
        assert_eq!(compact.max_context, 32_768);
        assert_eq!(compact.kv_format, "int8");
        assert_eq!(compact.kv_offload, "off");
        assert_eq!(compact.vram_experts_gb, "4.5");
    }

    #[test]
    fn concurrent_local_ai_turns_are_blocked_until_first_finishes() {
        let mgr = Arc::new(LocalAiManager::new());
        let g1 = mgr
            .try_acquire_turn("conv-1")
            .expect("first chat acquires slot");
        let err = mgr
            .try_acquire_turn("conv-2")
            .err()
            .expect("second concurrent chat must be rejected");
        assert!(err.starts_with("LOCAL_AI_BUSY:conv-1:"));
        drop(g1);
        let _g2 = mgr
            .try_acquire_turn("conv-2")
            .expect("second chat acquires slot after first drops");
    }

    #[test]
    fn duplicate_guard_for_same_conversation_refcounts_the_slot() {
        let mgr = Arc::new(LocalAiManager::new());
        let owner = mgr.try_acquire_turn("conv-1").expect("owner acquires slot");
        let duplicate = mgr
            .try_acquire_turn("conv-1")
            .expect("same-conversation re-acquire is ref-counted, not a second slot");
        drop(owner);
        assert!(
            mgr.try_acquire_turn("conv-2").is_err(),
            "dropping a duplicate guard must not release the owner's live slot"
        );
        drop(duplicate);
        assert!(
            mgr.try_acquire_turn("conv-2").is_ok(),
            "the slot frees once the last guard for the conversation drops"
        );
    }

    #[test]
    fn idle_watchdog_never_stops_a_server_with_a_live_turn_reservation() {
        let mgr = Arc::new(LocalAiManager::new());
        let guard = mgr
            .try_acquire_turn("conv-1")
            .expect("turn reserves the slot");
        let expire = |mgr: &LocalAiManager| {
            let mut st = mgr.state.lock().unwrap_or_else(|e| e.into_inner());
            st.running = true;
            st.last_used = Instant::now() - Duration::from_secs(IDLE_TIMEOUT_SECS + 60);
        };
        expire(&mgr);
        assert!(
            !mgr.stop_if_idle(),
            "an active turn reservation must veto the idle stop"
        );
        drop(guard);
        expire(&mgr);
        assert!(
            mgr.stop_if_idle(),
            "an expired idle window with no reservation stops the engine"
        );
    }

    #[test]
    fn qwen_run_profile_uses_control_mtp_fields_and_never_drafting_off() {
        let paths = qwen_paths_fixture();
        let profile = select_tuning_profile(16_380);
        let settings = ServeSettings::conservative(16_380, true);
        let mtp = Path::new("C:/kotoba/Qwen4-35B-A3B-MTP.strata");
        let run = build_engine_plan(
            &paths,
            &profile,
            settings,
            "test-key",
            Some(mtp),
            Path::new("C:/kotoba/control"),
            Path::new("C:/kotoba/qwen4-serving-tokenizer-v1"),
        )
        .expect("qwen profile");

        assert_eq!(run["drafting"], "mtp");
        assert_eq!(run["arch"], "qwen4exp_q4_lite");
        assert_eq!(run["backend"], "cuda");
        assert_eq!(run["qwen4_mtp_mode"], "auto");
        assert_eq!(run["qwen4_mtp"], mtp.to_string_lossy().as_ref());
        assert_eq!(run["tokenizer"], "C:/kotoba/qwen4-serving-tokenizer-v1");
        let args: Vec<&str> = run["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        // Control strips `--mtp` when drafting is off; the sidecar must only
        // travel through `qwen4_mtp`, never through `args`.
        assert!(!args.contains(&"--mtp"));
        assert!(!args.contains(&"--serve"));
        assert!(args.contains(&"--ple-gguf"));
        assert!(args.contains(&"--max-ctx"));

        // Without a verified sidecar the profile is plain, not broken.
        let plain = build_engine_plan(
            &paths,
            &profile,
            settings,
            "test-key",
            None,
            Path::new("C:/kotoba/control"),
            Path::new("C:/kotoba/qwen4-serving-tokenizer-v1"),
        )
        .unwrap();
        assert_eq!(plain["drafting"], "off");
        assert!(plain.get("qwen4_mtp").is_none());
    }

    #[test]
    fn legacy_inkling_profile_keeps_v014_arguments_and_arch() {
        let mut paths = qwen_paths_fixture();
        paths.legacy_inkling = true;
        paths.ple_file = None;
        paths.model_file = Some(PathBuf::from(
            "C:/kotoba/inkling-model/Inkling-2-Mini-SQ-10.strata",
        ));
        paths.drafter_file = Some(PathBuf::from("C:/kotoba/inkling-model/dflash2.safetensors"));
        paths.tokenizer_dir = Some(PathBuf::from("C:/kotoba/inkling-tokenizer"));
        let profile = select_tuning_profile(16_380);
        let run = build_engine_plan(
            &paths,
            &profile,
            ServeSettings::conservative(16_380, false),
            "test-key",
            None,
            Path::new("C:/kotoba/control"),
            Path::new("C:/kotoba/inkling-tokenizer"),
        )
        .expect("inkling profile");
        assert_eq!(run["arch"], "inkling2_loop");
        assert_eq!(run["model_name"], LEGACY_INKLING_MODEL_ID);
        assert_eq!(run["drafting"], "dflash2");
        let args: Vec<&str> = run["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(args.first().copied(), Some("--native"));
        assert!(args.contains(&"--max-context"));
        assert!(args.contains(&"--vram-experts-gb"));
        assert!(!args.contains(&"--model"));
    }

    #[test]
    fn readiness_and_driver_parsers_are_fail_closed() {
        assert!(completion_response_is_usable(&serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": "p"}}]
        })));
        assert!(!completion_response_is_usable(
            &serde_json::json!({"choices": []})
        ));
        assert!(!completion_response_is_usable(&serde_json::json!({})));

        assert_eq!(
            parse_driver_query("581.15, 8.9\n"),
            (Some("581.15".to_string()), Some("8.9".to_string()))
        );
        assert_eq!(parse_driver_query("\n"), (None, None));
        assert_eq!(
            managed::parse_cuda_version_header("x CUDA Version: 13.0 |"),
            Some((13, 0))
        );
    }

    fn qwen_paths_fixture() -> ResolvedLocalPaths {
        ResolvedLocalPaths {
            managed_root: PathBuf::from("C:/kotoba/local-ai"),
            engine_exe: Some(PathBuf::from(
                "C:/kotoba/runtime/pair/engine/strata-q4-lite.exe",
            )),
            control_dir: Some(PathBuf::from("C:/kotoba/runtime/pair/control")),
            python_exe: Some(PathBuf::from(
                "C:/kotoba/runtime/pair/control/python/python.exe",
            )),
            model_file: Some(PathBuf::from(
                "C:/kotoba/qwen4-model/Qwen4-35B-A3B-Compact.strata",
            )),
            drafter_file: Some(PathBuf::from(
                "C:/kotoba/qwen4-model/Qwen4-35B-A3B-MTP.strata",
            )),
            ple_file: Some(PathBuf::from(
                "C:/kotoba/qwen4-model/Qwen4-35B-A3B-PLE-Q4.gguf",
            )),
            tokenizer_dir: Some(PathBuf::from("C:/kotoba/qwen4-tokenizer")),
            reused_existing: false,
            install_layout: InstallLayout::Versioned {
                version: MANAGED_RUNTIME_VERSION.to_string(),
                variant: CudaVariant::Cuda13,
                dir: PathBuf::from("C:/kotoba/runtime/pair"),
            },
            runtime_version: Some(UPSTREAM_RUNTIME_VERSION.to_string()),
            managed_revision: Some(MANAGED_RUNTIME_VERSION.to_string()),
            cuda_variant: Some(CudaVariant::Cuda13),
            legacy_inkling: false,
            qwen_weights_present: true,
        }
    }

    /// Live 5-case multi-tool hillclimb against the local Inkling-2-Mini SQ-10
    /// model on this PC (zero re-download). Run with:
    ///   cargo test --manifest-path src-tauri/Cargo.toml --lib local_ai::tests::live_inkling_5case_hillclimb -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_inkling_5case_hillclimb() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_stack_size(8 * 1024 * 1024)
            .build()
            .expect("tokio runtime");
        rt.block_on(async {
            use crate::browser::fetch_page_markdown;
            use crate::commands::SYSTEM_PROMPT;
            use crate::office::export_artifact_bytes;
            use crate::providers::{
                build_provider, AssistantToolCall, StreamEvent, ToolDefinition,
                UnifiedChatRequest, UnifiedMessage,
            };
            use crate::sandbox::{execute_code, CodeLanguage};
            use crate::storage::Provider;
            use crate::web::{fetch_and_extract, search::search, SearchKeys, SearchOptions, WebCache};
            use serde_json::{json, Value};

            let mgr = Arc::new(LocalAiManager::new());
            let hw = mgr.hardware();
            println!(
                "Detected GPU: {:?} ({} MiB) | eligible={} | profile={}",
                hw.gpu_name, hw.vram_mib, hw.eligible, hw.recommended_profile
            );
            assert!(hw.eligible, "GPU must have 8 GB or more VRAM");

            let api_key = "kotoba-local-hillclimb-key";
            let boot_start = Instant::now();
            println!("Starting Built-in Local AI on {LOCAL_AI_BASE_URL}...");
            mgr.ensure_running_headless(api_key)
                .await
                .expect("ensure_running_headless failed");
            println!("Local AI READY in {:.1}s!", boot_start.elapsed().as_secs_f64());

            let provider_row = Provider {
                id: "local-ai-test".into(),
                name: "Local AI".into(),
                kind: LOCAL_AI_PROVIDER_KIND.into(),
                base_url: Some(LOCAL_AI_BASE_URL.into()),
                enabled: true,
                created_at: String::new(),
                updated_at: String::new(),
            };
            let provider = build_provider(&provider_row, Some(api_key.to_string())).unwrap();
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36")
                .build()
                .unwrap();
            let cache = WebCache::open_in_memory().unwrap();

            let tools = vec![
                ToolDefinition {
                    name: "web_search".into(),
                    description: "Search the web locally across DDG, Bing RSS, arXiv, Crossref, Wikipedia, HN.".into(),
                    parameters: json!({"type":"object","properties":{"query":{"type":"string"},"max_results":{"type":"integer"}},"required":["query"]}),
                },
                ToolDefinition {
                    name: "read_urls_batch".into(),
                    description: "Fetch and extract clean Markdown from 1-5 public URLs.".into(),
                    parameters: json!({"type":"object","properties":{"urls":{"type":"array","items":{"type":"string"}},"focus":{"type":"string"}},"required":["urls"]}),
                },
                ToolDefinition {
                    name: "browser_open".into(),
                    description: "Open a live web page and return its title, markdown content, and clickable links.".into(),
                    parameters: json!({"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}),
                },
                ToolDefinition {
                    name: "execute_code".into(),
                    description: "Run Python or JavaScript locally for math and verification.".into(),
                    parameters: json!({"type":"object","properties":{"language":{"type":"string","enum":["python","javascript"]},"code":{"type":"string"}},"required":["language","code"]}),
                },
                ToolDefinition {
                    name: "create_doc".into(),
                    description: "Create a publication-grade HTML document in Docs Studio.".into(),
                    parameters: json!({"type":"object","properties":{"title":{"type":"string"},"html":{"type":"string"}},"required":["title","html"]}),
                },
                ToolDefinition {
                    name: "create_slides".into(),
                    description: "Create a 1280x720 presentation deck in Slides Studio.".into(),
                    parameters: json!({"type":"object","properties":{"title":{"type":"string"},"slides":{"type":"array","items":{"type":"object","properties":{"kicker":{"type":"string"},"title":{"type":"string"},"subtitle":{"type":"string"},"stat":{"type":"string"},"stat_label":{"type":"string"},"bullets":{"type":"array","items":{"type":"string"}},"notes":{"type":"string"}},"required":["title"]}}},"required":["title","slides"]}),
                },
                ToolDefinition {
                    name: "create_sheet".into(),
                    description: "Create a spreadsheet workbook in Sheets Studio with sheets[{name, rows}].".into(),
                    parameters: json!({"type":"object","properties":{"title":{"type":"string"},"sheets":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"rows":{"type":"array","items":{"type":"array","items":{"type":"string"}}}},"required":["name","rows"]}}},"required":["title","sheets"]}),
                },
                ToolDefinition {
                    name: "create_design".into(),
                    description: "Create a visual design artboard (HTML/CSS poster/card) in Design Studio.".into(),
                    parameters: json!({"type":"object","properties":{"title":{"type":"string"},"width":{"type":"integer"},"height":{"type":"integer"},"html":{"type":"string"}},"required":["title","html"]}),
                },
            ];

            let cases: Vec<(usize, &str, &str)> = vec![
                (
                    1,
                    "Live Browser Navigation + Release Hunting (Rust + Tauri v2)",
                    "Find two exact live facts from primary sources: (1) the latest stable Rust release version and date from blog.rust-lang.org/releases/ and (2) the latest stable Tauri v2 core release version from github.com/tauri-apps/tauri/releases. Use browser_open and/or read_urls_batch to verify directly from those pages, then give a crisp summary citing only URLs you opened.",
                ),
                (
                    2,
                    "Multi-Tool: IRS 2025/2026 Research + Python Math + Publication Doc (.docx/.pdf)",
                    "Look up the official IRS 2025 and 2026 401(k) contribution limits (under-50, age 50+, and SECURE 2.0 age 60-63 catch-up) via web_search and read_urls_batch. Then use execute_code (Python) to compute the exact 5-year future value difference at 7% annual compounding between a 61-year-old maxing the 2026 super catch-up vs the standard under-50 limit. Finally, create a clean 500-word HTML guide using create_doc.",
                ),
                (
                    3,
                    "Live Research + 6-Slide Executive Deck (.pptx/.pdf)",
                    "Research current Tauri v2 vs Electron desktop benchmarks (installer size, idle RAM, cold start) with 1-2 web_search + read_urls_batch calls, then create a crisp 6-slide executive deck using create_slides.",
                ),
                (
                    4,
                    "Financial Model Workbook (.xlsx/.csv/.pdf)",
                    "Build a 5-year SaaS financial projection spreadsheet (2026-2030) starting at $250,000 ARR growing 60% YoY, 78% gross margin, OpEx starting at $300,000 growing 30% YoY, and EBITDA = Gross Profit - OpEx, with a Summary sheet using real spreadsheet formulas (=SUM, etc.). Use create_sheet.",
                ),
                (
                    5,
                    "Visual Design Poster (.html/.svg)",
                    "Design a crisp, high-contrast 1200x800 launch poster for 'Kotoba Local AI — Private, Fast, Offline' using create_design with clean typography, dark editorial palette, and 3 feature badges.",
                ),
            ];

            for (case_num, name, prompt) in cases {
                println!("\n================================================================");
                println!("LOCAL AI CASE {case_num}: {name}");
                println!("================================================================");
                let started = Instant::now();
                let mut messages = vec![UnifiedMessage::text("user", prompt)];
                let mut visited_urls: Vec<String> = Vec::new();
                let mut artifact: Option<(String, String, String)> = None;
                let mut final_reply = String::new();
                let mut last_tps = 0.0;
                let mut total_tool_calls = 0usize;

                for round in 0..8 {
                    let req = UnifiedChatRequest {
                        messages: messages.clone(),
                        model_id: LOCAL_AI_MODEL_ID.to_string(),
                        effort: Some("high".to_string()),
                        system_prompt: Some(SYSTEM_PROMPT.to_string()),
                        session_id: Some(format!("local-hc-{case_num}")),
                        tools: tools.clone(),
                    };
                    let cancel = CancellationToken::new();
                    let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(256);
                    let mut text = String::new();
                    let mut calls: Vec<AssistantToolCall> = Vec::new();
                    let mut out_tokens: u64 = 0;
                    let mut first_at: Option<Instant> = None;
                    let mut chars: usize = 0;

                    let stream_fut = provider.stream_chat(req, tx, cancel);
                    let drain_fut = async {
                        while let Some(ev) = rx.recv().await {
                            match ev {
                                StreamEvent::TextDelta { delta, .. } => {
                                    if first_at.is_none() { first_at = Some(Instant::now()); }
                                    chars += delta.chars().count();
                                    text.push_str(&delta);
                                }
                                StreamEvent::ThinkingDelta { delta, .. } => {
                                    if first_at.is_none() { first_at = Some(Instant::now()); }
                                    chars += delta.chars().count();
                                }
                                StreamEvent::ToolCallStart { tool_call_id, name, args_json, .. } => {
                                    calls.push(AssistantToolCall { id: tool_call_id, name, arguments: args_json });
                                }
                                StreamEvent::Usage { tokens_out, .. } => { out_tokens = out_tokens.max(tokens_out); }
                                StreamEvent::Error { error, .. } => return Err(error),
                                StreamEvent::Done { .. } => break,
                                _ => {}
                            }
                        }
                        Ok(())
                    };
                    let (rs, rd) = tokio::join!(stream_fut, drain_fut);
                    if let Err(e) = rd { println!("  [ERR r{round}] {e}"); break; }
                    if let Err(e) = rs { println!("  [ERR r{round}] {e}"); break; }

                    let tps = first_at.map(|t0| {
                        let secs = t0.elapsed().as_secs_f64().max(0.05);
                        let toks = if out_tokens > 0 { out_tokens as f64 } else { chars as f64 / 4.0 };
                        toks / secs
                    }).unwrap_or(0.0);
                    last_tps = tps;
                    total_tool_calls += calls.len();
                    println!("  [round {round}] text={} calls={} tps={tps:.1}", text.len(), calls.len());

                    if calls.is_empty() {
                        final_reply = text;
                        break;
                    }
                    messages.push(UnifiedMessage {
                        role: "assistant".into(),
                        content: text,
                        images: Vec::new(),
                        tool_calls: calls.clone(),
                        tool_call_id: None,
                        reasoning_content: None,
                        response_items: Vec::new(),
                    });
                    let clen = calls.len();
                    for (idx, call) in calls.into_iter().enumerate() {
                        let args_val: Value = serde_json::from_str(&call.arguments).unwrap_or(json!({}));
                        let mut res = match call.name.as_str() {
                            "web_search" => {
                                let q = args_val.get("query").and_then(|v| v.as_str()).unwrap_or("");
                                let opts = SearchOptions { query: q.into(), max_results: 6, fresh: None, site: None };
                                match search(&client, &cache, &opts, &SearchKeys::default()).await {
                                    Ok(out) => { println!("    [web_search] q={q:?} -> {} hits", out.results.len()); serde_json::to_string(&out).unwrap_or_default() }
                                    Err(e) => { println!("    [web_search ERR] {e}"); json!({"error": e}).to_string() }
                                }
                            }
                            "read_urls_batch" => {
                                let urls: Vec<String> = args_val.get("urls").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                                let focus = args_val.get("focus").and_then(|v| v.as_str()).unwrap_or("");
                                let mut pages = Vec::new();
                                for u in urls.into_iter().take(5) {
                                    visited_urls.push(u.clone());
                                    match fetch_and_extract(&client, &cache, &u, focus, 4500).await {
                                        Ok(p) => { println!("    [read_url] {u} -> status={} md={}", p.status, p.markdown.len()); pages.push(json!({"url": p.url, "title": p.title, "status": p.status, "markdown": p.markdown, "passages": p.passages})); }
                                        Err(e) => { println!("    [read_url ERR] {u} -> {e}"); pages.push(json!({"url": u, "error": e.to_string()})); }
                                    }
                                }
                                json!({"pages": pages}).to_string()
                            }
                            "browser_open" => {
                                let u = args_val.get("url").and_then(|v| v.as_str()).unwrap_or("");
                                visited_urls.push(u.to_string());
                                match fetch_page_markdown(u).await {
                                    Ok(snap) => {
                                        println!("    [browser_open] {} -> title={:?} excerpt={} links={}", snap.url, snap.title, snap.excerpt.len(), snap.links.len());
                                        let links: Vec<Value> = snap.links.iter().take(36).map(|l| json!({"text": l.text, "href": l.href})).collect();
                                        json!({"url": snap.url, "title": snap.title, "markdown": snap.excerpt.chars().take(7000).collect::<String>(), "links": links}).to_string()
                                    }
                                    Err(e) => { println!("    [browser_open ERR] {u} -> {e}"); json!({"url": u, "error": e}).to_string() }
                                }
                            }
                            "execute_code" => {
                                let lang = args_val.get("language").and_then(|v| v.as_str()).unwrap_or("python");
                                let code = args_val.get("code").and_then(|v| v.as_str()).unwrap_or("");
                                match CodeLanguage::parse(lang) {
                                    Ok(l) => match execute_code(l, code, None, 15).await {
                                        Ok(r) => { println!("    [execute_code] exit={} stdout={:?}", r.exit_code, r.stdout.trim()); serde_json::to_string(&r).unwrap_or_default() }
                                        Err(e) => json!({"error": e}).to_string(),
                                    },
                                    Err(e) => json!({"error": e}).to_string(),
                                }
                            }
                            "create_doc" => {
                                let title = args_val.get("title").and_then(|v| v.as_str()).unwrap_or("Doc").to_string();
                                let html = args_val.get("html").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                println!("    [create_doc] title={title:?} html_chars={}", html.len());
                                artifact = Some(("doc".into(), title, json!({"html": html}).to_string()));
                                json!({"ok": true}).to_string()
                            }
                            "create_slides" => {
                                let title = args_val.get("title").and_then(|v| v.as_str()).unwrap_or("Deck").to_string();
                                let slides = args_val.get("slides").cloned().unwrap_or(json!([]));
                                let cnt = slides.as_array().map(|a| a.len()).unwrap_or(0);
                                println!("    [create_slides] title={title:?} slides={cnt}");
                                artifact = Some(("slides".into(), title, json!({"slides": slides}).to_string()));
                                json!({"ok": true, "slides": cnt}).to_string()
                            }
                            "create_sheet" => {
                                let title = args_val.get("title").and_then(|v| v.as_str()).unwrap_or("Sheet").to_string();
                                let sheets = args_val.get("sheets").cloned().unwrap_or(json!([]));
                                let cnt = sheets.as_array().map(|a| a.len()).unwrap_or(0);
                                println!("    [create_sheet] title={title:?} sheets={cnt}");
                                artifact = Some(("sheet".into(), title, json!({"sheets": sheets}).to_string()));
                                json!({"ok": true, "sheets": cnt}).to_string()
                            }
                            "create_design" => {
                                let title = args_val.get("title").and_then(|v| v.as_str()).unwrap_or("Design").to_string();
                                let html = args_val.get("html").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                println!("    [create_design] title={title:?} html_chars={}", html.len());
                                artifact = Some(("design".into(), title, json!({"width": 1200, "height": 800, "html": html}).to_string()));
                                json!({"ok": true}).to_string()
                            }
                            other => json!({"error": format!("unsupported: {other}")}).to_string(),
                        };
                        if round >= 4 && idx + 1 == clen {
                            res.push_str("\n\n[System note: synthesize and create the requested output now.]");
                        }
                        messages.push(UnifiedMessage {
                            role: "tool".into(),
                            content: res,
                            images: Vec::new(),
                            tool_calls: Vec::new(),
                            tool_call_id: Some(call.id),
                            reasoning_content: None,
                            response_items: Vec::new(),
                        });
                    }
                }

                println!(
                    "  [SUMMARY] elapsed={:.1}s last_tps={last_tps:.1} tool_calls={total_tool_calls} visited_urls={}",
                    started.elapsed().as_secs_f64(),
                    visited_urls.len()
                );
                if let Some((kind, title, content_json)) = &artifact {
                    let fmts: &[&str] = match kind.as_str() {
                        "slides" => &["pptx", "pdf"],
                        "sheet" => &["xlsx", "csv", "pdf"],
                        "design" => &["html", "svg"],
                        _ => &["docx", "pdf"],
                    };
                    for fmt in fmts {
                        match export_artifact_bytes(title, content_json, fmt) {
                            Ok(b) => println!("  [EXPORT] .{fmt} OK ({} bytes)", b.len()),
                            Err(e) => println!("  [EXPORT ERR] .{fmt}: {e}"),
                        }
                    }
                }
                println!("  [REPLY]\n{}\n", final_reply.chars().take(500).collect::<String>());
            }

            println!("Stopping Built-in Local AI cleanly...");
            mgr.stop_sync();
            println!("Local AI stopped — 0 MB VRAM held.");
        });
    }
}
