//! Built-in Local AI runtime manager for Kotoba.
//!
//! Automatically detects NVIDIA dGPUs with >10 GB VRAM, downloads (or reuses
//! existing local copies of) the tuned local runtime + weights with live
//! progress events, starts the server on-demand on first chat message, sleeps
//! after 5 minutes of inactivity to release 100% of VRAM, and shuts down
//! cleanly when Kotoba exits.

pub mod profiles;

pub use profiles::{
    select_dflash2_enabled, verify_offline_bundle, verify_startup_health, BundleFileRole,
    DFlash2Mode, OfflineBundleError, OfflineBundleFile, OfflineBundleVerification,
    OfflineModelBundle, RuntimeFormat, StartupHealthCheck, StartupHealthError,
    StartupHealthReport, TaskKind, ThinkingEffort, VramProfile,
};

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::providers::DiscoveredModel;
use crate::secrets::SecretStore;
use crate::storage::{Database, UpsertProviderInput};

pub const LOCAL_AI_PORT: u16 = 18084;
pub const LOCAL_AI_BASE_URL: &str = "http://127.0.0.1:18084/v1";
pub const LOCAL_AI_MODEL_ID: &str = "inkling-2-mini-sq-10";
pub const LOCAL_AI_DISPLAY_NAME: &str = "Local AI (Fast & Private)";
pub const LOCAL_AI_PROVIDER_KIND: &str = "local_ai";
pub const MIN_ELIGIBLE_VRAM_MIB: u64 = 10_000; // Covers 10 GB (10240 MiB), 12 GB (12288 MiB), and 16 GB+ cards
const IDLE_TIMEOUT_SECS: u64 = 300; // 5 minutes idle -> release 100% of VRAM

// Pinned official release URLs (Strata v0.2.23 + Inkling-2-Mini SQ-10 + DFlash 2)
const CONTROL_ZIP_URL: &str =
    "https://github.com/Niko1221/Strata/releases/download/v0.2.23/strata-control-0.1.70-windows-x86_64.zip";
const ENGINE_TAR_GZ_URL: &str =
    "https://github.com/Niko1221/Strata/releases/download/v0.2.23/strata-inkling-0.1.71-windows-x86_64-cuda-cuda13.tar.gz";
const MODEL_URL: &str =
    "https://huggingface.co/strata-engine/Inkling-2-Mini-Strata/resolve/5623ceb47d7a01db827460ce1c23e7818a75661b/Inkling-2-Mini-SQ-10.strata";
const DRAFTER_URL: &str =
    "https://huggingface.co/strata-engine/Inkling-2-Mini-DFlash2/resolve/04ecd36faef74e696f0a7b6b3c119264442a6234/Inkling-2-Mini-DFlash2-mix.safetensors";
const TOKENIZER_BASE_URL: &str =
    "https://huggingface.co/strata-engine/Inkling-2-Mini-Strata/resolve/5623ceb47d7a01db827460ce1c23e7818a75661b";
const TOKENIZER_FILES: &[&str] = &[
    "tokenizer.json",
    "chat_template.jinja",
    "vocab.json",
    "merges.txt",
    "token_type.json",
];

/// Env keys that can activate strict air-gap mode without requiring a change
/// to the Tauri command surface. `defense_airgap` deployment profiles and any
/// `KOTOBA_AIRGAP`/`KOTOBA_AIR_GAP` truthy flag both block every network fetch.
const AIRGAP_PROFILE_ENV: &str = "KOTOBA_DEPLOYMENT_PROFILE";
const AIRGAP_FLAG_ENV: &[&str] = &["KOTOBA_AIRGAP", "KOTOBA_AIR_GAP", "KOTOBA_OFFLINE_ONLY"];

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
/// harness runs) and the process-wide [`AirGapGuard`], which is the single
/// source of truth seeded from the persisted deployment profile on boot.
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

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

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

/// Choose the optimal empirically benchmarked tuning profile for the detected
/// GPU memory (see INKLING-2-MINI-RESULTS.md). Supports 10 GB, 12 GB, and 16 GB+ cards.
pub fn select_tuning_profile(vram_mib: u64) -> TuningProfile {
    if vram_mib >= 14_500 {
        // 16 GB+ cards (e.g., RTX 4060 Ti 16 GB, 4080, 4090, 5090):
        // Fast 112K — all experts & k8v8 KV stay on GPU (~119.7 tok/s mixed).
        TuningProfile {
            id: "fast_112k",
            max_context: 114_688,
            kv_format: "k8v8",
            kv_offload: "off",
            vram_experts_gb: "8.6",
            parallel: 1,
        }
    } else if vram_mib >= 11_800 {
        // 12 GB cards (e.g., RTX 3060 12 GB, RTX 4070 / 4070 Super / 5070 12 GB):
        // Keep KV fully on GPU with k8v4 and 6.0 GB expert cap (~9.5 GB total VRAM).
        TuningProfile {
            id: "balanced_64k",
            max_context: 65_536,
            kv_format: "k8v4",
            kv_offload: "off",
            vram_experts_gb: "6.0",
            parallel: 1,
        }
    } else {
        // 10–11 GB cards (e.g., RTX 3080 10 GB, GTX 1080 Ti 11 GB):
        // Keep KV fully on GPU with k8v4 and 4.5 GB expert cap (~7.5 GB total VRAM).
        TuningProfile {
            id: "compact_32k",
            max_context: 32_768,
            kv_format: "k8v4",
            kv_offload: "off",
            vram_experts_gb: "4.5",
            parallel: 1,
        }
    }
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
                "No compatible NVIDIA graphics card detected. Built-in Local AI needs an NVIDIA GPU with more than 10 GB of memory."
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
            "Your graphics card has {:.1} GB of memory, but Built-in Local AI needs more than 10 GB.",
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

/// Detect NVIDIA dGPU and VRAM silently (no console window flash on Windows).
/// Built-in Local AI currently supports Windows x64 with a 10+ GB NVIDIA GPU.
pub fn detect_hardware() -> LocalAiHardwareInfo {
    if !cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        return LocalAiHardwareInfo {
            has_nvidia_gpu: false,
            gpu_name: None,
            vram_mib: 0,
            eligible: false,
            recommended_profile: "none".to_string(),
            reason: Some(
                "Built-in Local AI currently requires Windows (64-bit) with a 10+ GB NVIDIA graphics card. You can still connect Ollama or an online AI."
                    .to_string(),
            ),
        };
    }

    let mut cmd = Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=name,memory.total",
        "--format=csv,noheader,nounits",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match cmd.output() {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            parse_nvidia_smi_output(&text)
        }
        _ => parse_nvidia_smi_output(""),
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedLocalPaths {
    pub managed_root: PathBuf,
    pub engine_exe: Option<PathBuf>,
    pub control_dir: Option<PathBuf>,
    pub python_exe: Option<PathBuf>,
    pub model_file: Option<PathBuf>,
    pub drafter_file: Option<PathBuf>,
    pub tokenizer_dir: Option<PathBuf>,
    pub reused_existing: bool,
}

impl ResolvedLocalPaths {
    pub fn is_complete(&self) -> bool {
        self.engine_exe.is_some()
            && self.control_dir.is_some()
            && self.python_exe.is_some()
            && self.model_file.is_some()
            && self.tokenizer_dir.is_some()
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

fn find_first_existing(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.exists()).cloned()
}

/// Resolve runtime/model paths inside Kotoba's managed directory
/// (`%LOCALAPPDATA%\kotoba\local-ai\`). An optional `KOTOBA_LOCAL_AI_DIR`
/// environment variable may point to a pre-populated local directory for
/// development/testing without re-downloading weights.
pub fn resolve_local_paths() -> ResolvedLocalPaths {
    let root = managed_local_ai_root();
    let custom_dir = std::env::var("KOTOBA_LOCAL_AI_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let mut engine_candidates = vec![root.join("inkling-engine").join("strata-inkling.exe")];
    let mut control_candidates = vec![root.join("control")];
    let mut model_candidates = vec![root.join("inkling-model").join("Inkling-2-Mini-SQ-10.strata")];
    let mut drafter_candidates = vec![root.join("inkling-model").join("dflash2.safetensors")];
    let mut tokenizer_candidates = vec![root.join("inkling-tokenizer")];

    if let Some(ref custom) = custom_dir {
        engine_candidates.push(custom.join("inkling-engine").join("strata-inkling.exe"));
        control_candidates.push(custom.join("control"));
        model_candidates.push(custom.join("inkling-model").join("Inkling-2-Mini-SQ-10.strata"));
        drafter_candidates.push(custom.join("inkling-model").join("dflash2.safetensors"));
        tokenizer_candidates.push(custom.join("inkling-tokenizer"));
    }

    let engine_exe = find_first_existing(&engine_candidates);
    let control_dir = control_candidates
        .iter()
        .find(|d| d.join("strata.py").is_file() && d.join("python").join("python.exe").is_file())
        .cloned();
    let python_exe = control_dir
        .as_ref()
        .map(|d| d.join("python").join("python.exe"));
    let model_file = find_first_existing(&model_candidates);
    let drafter_file = find_first_existing(&drafter_candidates);
    let tokenizer_dir = tokenizer_candidates
        .iter()
        .find(|d| d.join("tokenizer.json").is_file() || d.join("vocab.json").is_file())
        .cloned();

    let reused_existing = engine_exe
        .as_ref()
        .map(|p| !p.starts_with(&root))
        .unwrap_or(false)
        || model_file
            .as_ref()
            .map(|p| !p.starts_with(&root))
            .unwrap_or(false);

    ResolvedLocalPaths {
        managed_root: root,
        engine_exe,
        control_dir,
        python_exe,
        model_file,
        drafter_file,
        tokenizer_dir,
        reused_existing,
    }
}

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
        let mut st = self
            .manager
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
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
            }),
            start_lock: AsyncMutex::new(()),
            hardware_cache: Mutex::new(None),
        }
    }

    pub fn hardware(&self) -> LocalAiHardwareInfo {
        let mut guard = self.hardware_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref hw) = *guard {
            return hw.clone();
        }
        let hw = detect_hardware();
        *guard = Some(hw.clone());
        hw
    }

    pub fn status(&self, db: &Database) -> LocalAiStatus {
        let hardware = self.hardware();
        let paths = resolve_local_paths();
        let (running, starting, downloading) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(ref mut ch) = st.child {
                if let Ok(Some(_)) = ch.try_wait() {
                    st.child = None;
                    st.child_pid = None;
                    st.running = false;
                }
            }
            (st.running, st.starting, st.downloading)
        };

        let (provider_id, model_id) = find_registered_provider_and_model(db);
        let installed = paths.is_complete() && provider_id.is_some();

        LocalAiStatus {
            hardware,
            installed,
            running,
            starting,
            downloading,
            provider_id,
            model_id,
            total_size_gb: if paths.is_complete() { 0.0 } else { 11.6 },
            reused_existing: paths.reused_existing,
        }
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

    /// Take the live process handles out of the state under the state lock so
    /// the (slow) kill can happen without holding it.
    fn take_runtime(&self) -> (Option<u32>, Option<Child>, Option<PathBuf>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.running = false;
        st.starting = false;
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
    /// managed `%LOCALAPPDATA%\kotoba\local-ai\` directory (~11 GB).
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
            for p in providers.into_iter().filter(|p| p.kind == LOCAL_AI_PROVIDER_KIND) {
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

        let st = self.status(db);
        if let Some(app) = app {
            let _ = app.emit("local_ai://status", &st);
        }
        Ok(st)
    }

    /// Headless start helper (zero `tauri::AppHandle` dependency) used by both
    /// `ensure_running` and standalone eval/CLI harnesses.
    pub async fn ensure_running_headless(
        self: &Arc<Self>,
        api_key: &str,
    ) -> Result<String, String> {
        self.ensure_running_with_hook(api_key, || {}).await
    }

    /// Ensure the local server is running and ready to accept OpenAI-compatible
    /// `/v1/chat/completions` requests. Starts it on-demand if asleep.
    pub async fn ensure_running(
        self: &Arc<Self>,
        app: Option<&AppHandle>,
        db: &Database,
        api_key: &str,
    ) -> Result<String, String> {
        self.ensure_running_with_hook(api_key, || {
            if let Some(app) = app {
                let _ = app.emit("local_ai://status", self.status(db));
            }
        })
        .await
    }

    async fn ensure_running_with_hook<F>(
        self: &Arc<Self>,
        api_key: &str,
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
            return Ok(LOCAL_AI_BASE_URL.to_string());
        }

        let hw = self.hardware();
        if !hw.eligible {
            return Err(hw.reason.unwrap_or_else(|| {
                "This PC does not meet the 10 GB graphics memory requirement for Built-in Local AI."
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

        let engine_exe = paths.engine_exe.unwrap();
        let control_dir = paths.control_dir.unwrap();
        let python_exe = paths.python_exe.unwrap();
        let model_file = paths.model_file.unwrap();
        let tokenizer_dir = paths.tokenizer_dir.unwrap();
        let verified = resolve_local_paths();
        if !verified.is_complete() {
            return Err("Local AI setup finished with missing files — please try again.".to_string());
        }

        let profile = select_tuning_profile(hw.vram_mib);

        // Clean up any stale child before spawning fresh.
        self.stop_sync();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.starting = true;
            st.last_used = Instant::now();
        }
        on_status();

        fs::create_dir_all(&paths.managed_root)
            .map_err(|e| format!("Failed to create Local AI folder: {e}"))?;
        let profile_path = paths.managed_root.join("runtime-profile.json");
        let log_path = paths.managed_root.join("engine-last.log");

        let engine_args = vec![
            "--native".to_string(),
            model_file.to_string_lossy().to_string(),
            "--max-context".to_string(),
            profile.max_context.to_string(),
            "--kv".to_string(),
            profile.kv_format.to_string(),
            "--kv-offload".to_string(),
            profile.kv_offload.to_string(),
            "--vram-experts-gb".to_string(),
            profile.vram_experts_gb.to_string(),
            "--parallel".to_string(),
            profile.parallel.to_string(),
        ];

        let run_profile = serde_json::json!({
            "exe": engine_exe.to_string_lossy(),
            "args": engine_args,
            "cwd": control_dir.to_string_lossy(),
            "host": "127.0.0.1",
            "port": LOCAL_AI_PORT,
            "parallel": profile.parallel,
            "drafting": if paths.drafter_file.is_some() { "dflash2" } else { "off" },
            "tokenizer": tokenizer_dir.to_string_lossy(),
            "arch": "inkling2_loop",
            "model_name": LOCAL_AI_MODEL_ID,
            "log": log_path.to_string_lossy(),
            "api_key": api_key,
        });

        fs::write(
            &profile_path,
            serde_json::to_string_pretty(&run_profile).unwrap_or_default(),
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

        // Poll until ready (~8–15s on RTX 4060 Ti).
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if is_server_healthy(LOCAL_AI_PORT, api_key).await {
                {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.running = true;
                    st.starting = false;
                    st.last_used = Instant::now();
                }
                on_status();
                self.spawn_idle_watchdog();
                return Ok(LOCAL_AI_BASE_URL.to_string());
            }

            // Detect early exit so we don't wait 60s on a crash.
            let exited = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref mut ch) = st.child {
                    matches!(ch.try_wait(), Ok(Some(_)))
                } else {
                    true
                }
            };
            if exited {
                self.stop_sync();
                return Err(
                    "Local AI engine stopped unexpectedly while starting. Make sure no other local AI app is using all of your graphics memory."
                        .to_string(),
                );
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }

        self.stop_sync();
        Err("Local AI took too long to wake up (timed out after 60s).".to_string())
    }

    fn spawn_idle_watchdog(self: &Arc<Self>) {
        let mgr = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                {
                    // `running` is cleared by stop_sync/stop_if_idle, so this
                    // read is only a fast exit for an already-stopped engine.
                    let running = mgr
                        .state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .running;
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

    /// Download any missing components (or immediately adopt existing local files)
    /// and register the Local AI provider + model in SQLite + OS keyring.
    pub async fn setup_and_register(
        self: &Arc<Self>,
        app: Option<&AppHandle>,
        db: &Database,
        secrets: &SecretStore,
    ) -> Result<LocalAiStatus, String> {
        let hw = self.hardware();
        if !hw.eligible {
            let msg = hw.reason.unwrap_or_else(|| {
                "Built-in Local AI needs an NVIDIA graphics card with more than 10 GB of memory."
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
            st.downloading = true;
            st.download_cancel = Some(cancel.clone());
        }

        let result = self
            .run_setup_inner(app, db, secrets, &hw, &cancel)
            .await;

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.downloading = false;
            st.download_cancel = None;
        }

        if let Err(ref e) = result {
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
        }
        result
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

        let paths = resolve_local_paths();
        fs::create_dir_all(&paths.managed_root)
            .map_err(|e| format!("Failed to create Local AI folder: {e}"))?;

        if !paths.is_complete() {
            // Air-gap deployments may only adopt a verified offline bundle;
            // never construct an HTTP client or issue a request.
            ensure_downloads_allowed()?;
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(3600))
                .user_agent("Kotoba-LocalAI/0.1")
                .build()
                .map_err(|e| format!("HTTP client error: {e}"))?;

            // 1. Control runtime (.zip)
            if paths.control_dir.is_none() {
                let zip_path = paths.managed_root.join("control.zip");
                stream_download(
                    &client,
                    CONTROL_ZIP_URL,
                    &zip_path,
                    "downloading",
                    "Downloading AI runtime (1/4)…",
                    2.0,
                    8.0,
                    app,
                    cancel,
                )
                .await?;
                emit_progress(
                    app,
                    "installing",
                    "Unpacking AI runtime…",
                    9.0,
                    0,
                    0,
                    0.0,
                    false,
                    None,
                );
                let target_dir = paths.managed_root.join("control");
                extract_zip(&zip_path, &target_dir)?;
                let _ = fs::remove_file(&zip_path);
            }

            // 2. GPU engine (.tar.gz)
            if paths.engine_exe.is_none() {
                let tgz_path = paths.managed_root.join("engine.tar.gz");
                stream_download(
                    &client,
                    ENGINE_TAR_GZ_URL,
                    &tgz_path,
                    "downloading",
                    "Downloading GPU engine (2/4)…",
                    10.0,
                    18.0,
                    app,
                    cancel,
                )
                .await?;
                emit_progress(
                    app,
                    "installing",
                    "Unpacking GPU engine…",
                    19.0,
                    0,
                    0,
                    0.0,
                    false,
                    None,
                );
                let target_dir = paths.managed_root.join("inkling-engine");
                fs::create_dir_all(&target_dir)
                    .map_err(|e| format!("Failed to create engine dir: {e}"))?;
                extract_tar_gz(&tgz_path, &target_dir)?;
                let _ = fs::remove_file(&tgz_path);
            }

            // 3. Tokenizer + Drafter
            if paths.tokenizer_dir.is_none() {
                let tok_dir = paths.managed_root.join("inkling-tokenizer");
                fs::create_dir_all(&tok_dir)
                    .map_err(|e| format!("Failed to create tokenizer dir: {e}"))?;
                for file in TOKENIZER_FILES {
                    let url = format!("{TOKENIZER_BASE_URL}/{file}");
                    let dest = tok_dir.join(file);
                    stream_download(
                        &client,
                        &url,
                        &dest,
                        "downloading",
                        "Downloading language files (3/4)…",
                        20.0,
                        22.0,
                        app,
                        cancel,
                    )
                    .await?;
                }
            }

            if paths.drafter_file.is_none() {
                let model_dir = paths.managed_root.join("inkling-model");
                fs::create_dir_all(&model_dir)
                    .map_err(|e| format!("Failed to create model dir: {e}"))?;
                let dest = model_dir.join("dflash2.safetensors");
                stream_download(
                    &client,
                    DRAFTER_URL,
                    &dest,
                    "downloading",
                    "Downloading speed booster (3/4)…",
                    22.0,
                    28.0,
                    app,
                    cancel,
                )
                .await?;
            }

            // 4. Main model weights (~10.5 GB)
            if paths.model_file.is_none() {
                let model_dir = paths.managed_root.join("inkling-model");
                fs::create_dir_all(&model_dir)
                    .map_err(|e| format!("Failed to create model dir: {e}"))?;
                let dest = model_dir.join("Inkling-2-Mini-SQ-10.strata");
                stream_download(
                    &client,
                    MODEL_URL,
                    &dest,
                    "downloading",
                    "Downloading Local AI model (4/4)…",
                    28.0,
                    96.0,
                    app,
                    cancel,
                )
                .await?;
            }
        }

        emit_progress(
            app,
            "installing",
            "Configuring best settings for your graphics card…",
            98.0,
            0,
            0,
            0.0,
            false,
            None,
        );

        let verified = resolve_local_paths();
        if !verified.is_complete() {
            return Err("Local AI setup finished with missing files — please try again.".to_string());
        }

        let profile = select_tuning_profile(hw.vram_mib);
        let (provider_id, _model_id) = register_local_ai_provider(db, secrets, &profile)?;

        let status = self.status(db);
        emit_progress(
            app,
            "ready",
            if status.reused_existing {
                "Local AI is ready (reused existing files on this PC)!"
            } else {
                "Local AI is ready!"
            },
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
        let _ = provider_id;
        Ok(status)
    }
}

impl Drop for LocalAiManager {
    fn drop(&mut self) {
        self.stop_sync();
    }
}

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

#[allow(clippy::too_many_arguments)]
async fn stream_download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    stage: &str,
    label: &str,
    pct_start: f64,
    pct_end: f64,
    app: Option<&AppHandle>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    // Defense in depth: even a future caller cannot fetch in air-gap mode.
    ensure_downloads_allowed()?;
    if dest.exists() {
        return Ok(());
    }
    let part = dest.with_extension("part");
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download failed (HTTP {})", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut file =
        fs::File::create(&part).map_err(|e| format!("Failed to create temp file: {e}"))?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let started = Instant::now();
    let mut last_emit = Instant::now();

    while let Some(chunk_res) = tokio::select! {
        _ = cancel.cancelled() => {
            drop(file);
            let _ = fs::remove_file(&part);
            return Err("Download cancelled.".to_string());
        }
        item = stream.next() => item,
    } {
        let chunk = chunk_res.map_err(|e| format!("Download interrupted: {e}"))?;
        file.write_all(&chunk)
            .map_err(|e| format!("Disk write error: {e}"))?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(200) {
            last_emit = Instant::now();
            let frac = if total > 0 {
                (downloaded as f64 / total as f64).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let pct = pct_start + frac * (pct_end - pct_start);
            let secs = started.elapsed().as_secs_f64().max(0.1);
            let speed_mbps = (downloaded as f64 / (1024.0 * 1024.0)) / secs;
            emit_progress(app, stage, label, pct, downloaded, total, speed_mbps, false, None);
        }
    }

    file.flush().map_err(|e| format!("Disk flush error: {e}"))?;
    drop(file);
    fs::rename(&part, dest).map_err(|e| format!("Failed to finalize download: {e}"))?;
    Ok(())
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
            std::io::copy(&mut entry, &mut out)
                .map_err(|e| format!("Extract file failed: {e}"))?;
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

fn find_registered_provider_and_model(db: &Database) -> (Option<String>, Option<String>) {
    let Ok(providers) = db.list_providers() else {
        return (None, None);
    };
    let Some(prov) = providers
        .into_iter()
        .find(|p| p.kind == LOCAL_AI_PROVIDER_KIND)
    else {
        return (None, None);
    };
    let model_id = db.list_models().ok().and_then(|models| {
        models
            .into_iter()
            .find(|m| m.provider_id == prov.id)
            .map(|m| m.id)
    });
    (Some(prov.id), model_id)
}

fn register_local_ai_provider(
    db: &Database,
    secrets: &SecretStore,
    profile: &TuningProfile,
) -> Result<(String, String), String> {
    let existing = db
        .list_providers()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.kind == LOCAL_AI_PROVIDER_KIND);

    let provider = db
        .upsert_provider(UpsertProviderInput {
            id: existing.map(|p| p.id),
            name: "Local AI".to_string(),
            kind: LOCAL_AI_PROVIDER_KIND.to_string(),
            base_url: Some(LOCAL_AI_BASE_URL.to_string()),
            enabled: Some(true),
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

    let discovered = vec![DiscoveredModel {
        model_id: LOCAL_AI_MODEL_ID.to_string(),
        display_name: LOCAL_AI_DISPLAY_NAME.to_string(),
        context_window: Some(profile.max_context),
        capabilities: vec!["tools".to_string(), "reasoning".to_string()],
        is_recommended: true,
    }];
    let models = db
        .replace_provider_models(&provider_id, &discovered)
        .map_err(|e| e.to_string())?;
    let model_row_id = models
        .into_iter()
        .next()
        .map(|m| m.id)
        .unwrap_or_else(|| LOCAL_AI_MODEL_ID.to_string());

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
        assert!(!rtx4060_8g.eligible);
        assert!(rtx4060_8g.reason.is_some());

        let none = parse_nvidia_smi_output("");
        assert!(!none.has_nvidia_gpu);
        assert!(!none.eligible);
    }

    #[test]
    fn tuning_profiles_match_benchmarked_settings() {
        let fast = select_tuning_profile(16_380);
        assert_eq!(fast.max_context, 114_688);
        assert_eq!(fast.kv_format, "k8v8");
        assert_eq!(fast.kv_offload, "off");
        assert_eq!(fast.vram_experts_gb, "8.6");

        let bal = select_tuning_profile(12_288);
        assert_eq!(bal.id, "balanced_64k");
        assert_eq!(bal.max_context, 65_536);
        assert_eq!(bal.kv_format, "k8v4");
        assert_eq!(bal.kv_offload, "off");
        assert_eq!(bal.vram_experts_gb, "6.0");

        let compact = select_tuning_profile(10_240);
        assert_eq!(compact.id, "compact_32k");
        assert_eq!(compact.max_context, 32_768);
        assert_eq!(compact.kv_format, "k8v4");
        assert_eq!(compact.kv_offload, "off");
        assert_eq!(compact.vram_experts_gb, "4.5");
    }

    #[test]
    fn concurrent_local_ai_turns_are_blocked_until_first_finishes() {
        let mgr = Arc::new(LocalAiManager::new());
        let g1 = mgr.try_acquire_turn("conv-1").expect("first chat acquires slot");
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
        let guard = mgr.try_acquire_turn("conv-1").expect("turn reserves the slot");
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
            assert!(hw.eligible, "GPU must have >10 GB VRAM");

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
