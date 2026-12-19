#![recursion_limit = "512"]
//! Kotoba — Tauri v2 application library.
//!
//! Responsibilities: tracing init, database + secrets setup, QA mode
//! detection, and the Tauri builder. The binary in `main.rs` is a thin
//! wrapper over [`run`].

pub mod audit;
pub mod browser;
pub mod commands;
pub mod evidence;
pub mod kernel;
pub mod knowledge;
pub mod local_ai;
pub mod mcp;
pub mod office;
pub mod policy;
pub mod providers;
pub mod qa;
pub mod quick_assistant;
pub mod scheduler;
pub mod secrets;
pub mod sandbox;
pub mod skills;
pub mod storage;
pub mod updater;
pub mod web;
pub mod workspace_fs;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use providers::airgap::{AirGapGuard, DeploymentProfile as AirGapProfile};
use secrets::SecretStore;
use storage::Database;
use tauri::Manager;

/// One in-flight streaming turn registered in [`ActiveStreams`].
#[derive(Debug, Clone)]
pub struct ActiveStream {
    /// Signalled by `cancel_chat_stream`.
    pub token: tokio_util::sync::CancellationToken,
    /// Monotonic per-process registration id. A guard only removes the entry
    /// it created, so a late `Drop` (panic unwind, aborted task, deferred
    /// cleanup) can never evict a newer turn registered for the same
    /// conversation.
    pub generation: u64,
}

/// Tracks in-flight streaming tasks so `cancel_chat_stream` can signal
/// their `CancellationToken`.
pub type ActiveStreams = Arc<Mutex<HashMap<String, ActiveStream>>>;

static NEXT_STREAM_GENERATION: AtomicU64 = AtomicU64::new(1);

/// RAII registration for one entry in [`AppState::streams`].
///
/// Register with [`ActiveStreamGuard::try_register`] and hold the guard for the
/// whole turn: a normal return, an early `?` error, a panic unwind or an
/// aborted `tokio` task all run `Drop`, which removes the entry. Without this a
/// single failed turn (or a headless setup error before the loop starts) left a
/// permanent "busy" entry and every later message on that conversation was
/// rejected with "already has an active response".
pub struct ActiveStreamGuard {
    streams: ActiveStreams,
    conversation_id: String,
    generation: u64,
    token: tokio_util::sync::CancellationToken,
}

impl ActiveStreamGuard {
    /// Claim the conversation, or fail with the user-facing busy message when
    /// another turn already owns it.
    pub fn try_register(streams: ActiveStreams, conversation_id: &str) -> Result<Self, String> {
        let (token, generation) = {
            let mut active = streams.lock().unwrap_or_else(|e| e.into_inner());
            if active.contains_key(conversation_id) {
                return Err("This conversation already has an active response".to_string());
            }
            let token = tokio_util::sync::CancellationToken::new();
            let generation = NEXT_STREAM_GENERATION.fetch_add(1, Ordering::Relaxed);
            active.insert(
                conversation_id.to_string(),
                ActiveStream { token: token.clone(), generation },
            );
            (token, generation)
        };
        Ok(Self {
            streams,
            conversation_id: conversation_id.to_string(),
            generation,
            token,
        })
    }

    /// Cancellation token for this turn (clone it into the agent loop).
    pub fn token(&self) -> &tokio_util::sync::CancellationToken {
        &self.token
    }

    pub fn token_cloned(&self) -> tokio_util::sync::CancellationToken {
        self.token.clone()
    }

    pub fn conversation_id(&self) -> &str {
        &self.conversation_id
    }

    /// Release the entry before the scope ends (the `Drop` becomes a no-op).
    pub fn release(&mut self) {
        self.remove_entry();
    }

    fn remove_entry(&self) {
        let mut active = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        if active
            .get(&self.conversation_id)
            .is_some_and(|entry| entry.generation == self.generation)
        {
            active.remove(&self.conversation_id);
        }
    }
}

impl Drop for ActiveStreamGuard {
    fn drop(&mut self) {
        // Poison-safe: a panic elsewhere must not turn this cleanup into a
        // second panic during unwind (that would abort the process).
        self.remove_entry();
    }
}

/// Pending tool-call approvals: `request_id -> oneshot::Sender<bool>`.
/// The agent loop inserts a sender before emitting
/// `agent://approval_needed`; `respond_tool_approval` resolves it.
pub type PendingApprovals =
    Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>;

/// RAII registration for one entry in [`AppState::pending_approvals`].
///
/// `check_tool_approval` awaits the user's answer while the sender is stored in
/// the shared map. If that await is dropped (turn cancelled, `JoinSet` aborted,
/// task panicked) the previous code leaked the sender forever: the map grew and
/// `respond_tool_approval` could resolve an approval nobody was waiting for.
/// Dropping this guard removes the entry on every exit path.
pub struct PendingApprovalGuard {
    pending: PendingApprovals,
    request_id: String,
}

impl PendingApprovalGuard {
    pub fn register(
        pending: PendingApprovals,
        request_id: impl Into<String>,
        sender: tokio::sync::oneshot::Sender<bool>,
    ) -> Self {
        let request_id = request_id.into();
        pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request_id.clone(), sender);
        Self { pending, request_id }
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }
}

impl Drop for PendingApprovalGuard {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.request_id);
    }
}

/// Pending live-browser human-help requests:
/// `help_id -> oneshot::Sender<(resumed, note)>`. The agent loop inserts a
/// sender before emitting `agent://human_help_needed`;
/// `resolve_human_help` resolves it.
pub type PendingHumanHelp = Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<(bool, Option<String>)>>>>;

/// Shared application state injected into every Tauri command.
#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub secrets: SecretStore,
    pub streams: ActiveStreams,
    pub pending_approvals: PendingApprovals,
    pub pending_human_help: PendingHumanHelp,
    pub local_ai: Arc<local_ai::LocalAiManager>,
    /// Work-harness policy / audit / evidence / kernel state.
    pub harness: Arc<commands::harness::HarnessState>,
}

impl AppState {
    /// Claim a conversation for a streaming turn. The returned guard removes
    /// the entry on drop (see [`ActiveStreamGuard`]).
    pub fn register_stream(
        &self,
        conversation_id: &str,
    ) -> Result<ActiveStreamGuard, String> {
        ActiveStreamGuard::try_register(self.streams.clone(), conversation_id)
    }

    pub fn unregister_stream(&self, conversation_id: &str) {
        self.streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(conversation_id);
    }

    pub fn cancel_stream(&self, conversation_id: &str) {
        if let Some(entry) = self
            .streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(conversation_id)
        {
            entry.token.cancel();
        }
    }

    pub fn load_api_key(&self, provider_id: &str) -> Option<String> {
        self.secrets.get_secret(&format!("provider:{provider_id}")).ok().flatten()
    }
}

/// Resolve where the SQLite file lives.
///
/// Normal mode: `%LOCALAPPDATA%\kotoba\kotoba.db` (Windows) /
/// `~/.local/share/kotoba/kotoba.db` fallback. QA mode: `APP_QA_DB_PATH`
/// if set, otherwise the OS temp dir, so QA never touches user data.
fn resolve_db_path(qa_mode: bool) -> PathBuf {
    if qa_mode {
        if let Ok(p) = std::env::var("APP_QA_DB_PATH") {
            if !p.trim().is_empty() {
                return PathBuf::from(p);
            }
        }
        return std::env::temp_dir().join("kotoba-qa.db");
    }

    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("kotoba").join("kotoba.db");
        }
    }

    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("kotoba")
                .join("kotoba.db");
        }
    }

    std::env::temp_dir().join("kotoba.db")
}

fn qa_mode_enabled() -> bool {
    std::env::var("APP_QA_MODE").map(|v| v == "1").unwrap_or(false)
}

/// Map the transport-level profile onto the harness/policy profile.
///
/// The two enums intentionally live in different modules (`providers::airgap`
/// stays free of policy imports so it can be unit-tested on its own), so this
/// is the one place that bridges them at boot.
fn policy_profile_for(profile: AirGapProfile) -> crate::policy::DeploymentProfile {
    match profile {
        AirGapProfile::Standard => crate::policy::DeploymentProfile::Standard,
        AirGapProfile::Enterprise => crate::policy::DeploymentProfile::Enterprise,
        AirGapProfile::HealthcareHipaa => crate::policy::DeploymentProfile::HealthcareHipaa,
        AirGapProfile::DefenseAirgap => crate::policy::DeploymentProfile::DefenseAirgap,
    }
}

/// Seed the process-wide egress guard from the deployment environment or the
/// profile persisted in SQLite, then keep SQLite in sync from then on.
///
/// Single source of truth: `AirGapGuard` is the only reader used by providers,
/// web tools, the browser, updater and Local AI, and the observer installed
/// here persists every later change (`set_deployment_profile`) into the
/// `settings` table, so a restart can never silently widen egress.
fn init_deployment_profile(db: &Database, harness: &commands::harness::HarnessState) -> AirGapProfile {
    let persisted = db.load_deployment_profile();
    let profile = AirGapProfile::resolve_boot_profile(persisted);
    AirGapGuard::configure(profile, db.load_deployment_allowlist());
    let observer_db = db.clone();
    AirGapGuard::set_profile_observer(Arc::new(move |profile| {
        if let Err(error) = observer_db.persist_deployment_profile(profile) {
            tracing::warn!(%error, profile = %profile, "could not persist deployment profile");
        }
    }));
    // The harness policy engine and MCP broker start in lockstep with the
    // transport guard instead of silently defaulting to `standard`.
    let policy_profile = policy_profile_for(profile);
    *harness
        .deployment_profile
        .write()
        .unwrap_or_else(|e| e.into_inner()) = policy_profile;
    *harness.policy.write().unwrap_or_else(|e| e.into_inner()) =
        crate::policy::PolicyEngine::new(policy_profile);
    profile
}

fn qa_port() -> u16 {
    std::env::var("APP_QA_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(9333)
}

pub fn run() {
    // Tracing (no-op if a subscriber is already installed).
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let qa_mode = qa_mode_enabled();
    let db_path = resolve_db_path(qa_mode);
    tracing::info!(path = %db_path.display(), qa_mode, "opening database");

    let db = Database::open(&db_path).unwrap_or_else(|e| {
        eprintln!("failed to open database {}: {e}", db_path.display());
        std::process::exit(1);
    });
    let secrets = SecretStore::new(qa_mode);

    let local_ai_mgr = Arc::new(local_ai::LocalAiManager::new());
    let local_ai_for_exit = Arc::clone(&local_ai_mgr);

    let harness = Arc::new(commands::harness::HarnessState::new(&db).unwrap_or_else(|e| {
        eprintln!("failed to initialize work harness: {e}");
        std::process::exit(1);
    }));

    // Restore the deployment profile before any command can run: providers,
    // web tools, the browser, the updater and Local AI all consult the guard.
    let deployment_profile = init_deployment_profile(&db, &harness);
    tracing::info!(profile = %deployment_profile, "deployment profile active");

    let state = AppState {
        db: db.clone(),
        secrets,
        streams: Arc::new(Mutex::new(HashMap::new())),
        pending_approvals: Arc::new(Mutex::new(HashMap::new())),
        pending_human_help: Arc::new(Mutex::new(HashMap::new())),
        local_ai: local_ai_mgr,
        harness,
    };
    // M6 scheduler: 60s background ticker (cheap; logs ticks only).
    // Due tasks are materialized, announced via `scheduler://task_due`,
    // and run headlessly through the real agent loop (see
    // `commands::run_chat_turn_headless`). The ticker is spawned in
    // `setup` below, after the app handle is registered: its first
    // `interval.tick()` fires immediately, so spawning it here (before
    // the builder runs) would let a due task materialize before
    // `register_app_handle`, losing both the event and the headless run.
    let qa_port = qa_port();

    tauri::Builder::default()
        .manage(state)
        .setup(move |app| {
            let scheduler_db = app.state::<AppState>().db.clone();
            scheduler::spawn_background_ticker_with_app(scheduler_db, app.handle().clone());
            if !qa_mode {
                let handle = app.handle().clone();
                let state = app.state::<AppState>();
                let manager = state.local_ai.clone();
                let db = state.db.clone();
                let secrets = state.secrets.clone();
                tauri::async_runtime::spawn(async move {
                    if manager.needs_managed_upgrade(&db) {
                        if let Err(error) = manager.setup_and_register(Some(&handle), &db, &secrets).await {
                            tracing::warn!(%error, "Local AI upgrade stopped");
                        }
                    }
                });
            }
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
            if qa_mode {
                let app_db = app.state::<AppState>().db.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = qa::serve(app_db, qa_port).await {
                        tracing::error!(error = %e, "QA server exited with error");
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_app_bootstrap,
            commands::list_conversations,
            commands::create_conversation,
            commands::update_conversation,
            commands::delete_conversation,
            commands::list_projects,
            commands::create_project,
            commands::delete_project,
            commands::list_artifacts,
            commands::get_settings,
            commands::set_setting,
            commands::save_secret,
            commands::has_secret,
            commands::delete_secret,
            commands::detect_local_providers,
            commands::list_providers,
            commands::add_provider,
            commands::update_provider,
            commands::delete_provider,
            commands::validate_and_sync_models,
            commands::set_model_enabled,
            commands::bulk_set_models_enabled,
            commands::add_manual_model,
            commands::start_chatgpt_oauth,
            commands::start_mistral_vibe_login,
            commands::list_messages,
            commands::send_chat_message,
            commands::cancel_chat_stream,
            commands::search_workspace,
            commands::respond_tool_approval,
            commands::check_for_update,
            commands::install_update,
            commands::resolve_human_help,
            commands::truncate_messages_from,
            commands::fork_conversation_from,
            commands::list_conversation_snapshots,
            commands::restore_conversation_snapshot,
            quick_assistant::get_quick_assistant_config,
            quick_assistant::save_quick_assistant_config,
            quick_assistant::open_quick_assistant,
            quick_assistant::hide_quick_assistant,
            quick_assistant::quit_quick_assistant,
            quick_assistant::continue_in_main_workspace,
            commands::create_artifact,
            commands::get_artifact,
            commands::update_artifact,
            commands::duplicate_artifact,
            commands::delete_artifact,
            commands::list_artifact_versions,
            commands::restore_artifact_version,
            commands::list_artifact_comments,
            commands::add_artifact_comment,
            commands::resolve_artifact_comment,
            commands::delete_artifact_comment,
            commands::export_artifact,
            commands::open_path_in_default_app,
            commands::open_external_url,
            commands::export_and_open_artifact,
            commands::stream_doc_draft,
            commands::browser_open,
            commands::browser_set_bounds,
            commands::browser_navigate,
            commands::browser_eval,
            commands::browser_hide,
            commands::browser_close,
            commands::browser_fetch_markdown,
            commands::list_memories,
            commands::add_memory,
            commands::update_memory,
            commands::delete_memory,
            commands::list_mcp_servers,
            commands::upsert_mcp_server,
            commands::set_mcp_server_enabled,
            commands::delete_mcp_server,
            commands::probe_mcp_server,
            commands::list_scheduled_tasks,
            commands::create_scheduled_task,
            commands::set_scheduled_task_enabled,
            commands::delete_scheduled_task,
            commands::run_scheduled_task_now,
            commands::transcribe_audio,
            commands::attach_file,
            commands::attach_file_bytes,
            commands::list_attachments,
            commands::delete_attachment,
            commands::mount_project_folder,
            commands::add_project_knowledge_file,
            commands::list_project_knowledge_files,
            commands::delete_project_knowledge_file,
            commands::browser_capture_screenshot,
            commands::reset_browser_session,
            commands::get_conversation_usage,
            commands::compact_conversation,
            commands::get_web_search_config,
            commands::set_web_search_provider,
            commands::test_web_search,
            commands::pick_local_folder,
            commands::pick_local_pdf,
            commands::read_local_pdf,
            commands::check_muse_code_auth,
            commands::set_project_mount_mode,
            commands::list_skills,
            commands::create_skill,
            commands::update_skill,
            commands::delete_skill,
            commands::get_usage_summary,
            commands::get_local_ai_status,
            commands::setup_local_ai,
            commands::cancel_local_ai_setup,
            commands::rollback_local_ai,
            commands::start_local_ai,
            commands::stop_local_ai,
            commands::uninstall_local_ai,
            commands::get_harness_overview,
            commands::get_deployment_profile,
            commands::set_deployment_profile,
            commands::evaluate_policy_action,
            commands::create_bound_approval_request,
            commands::list_bound_approvals,
            commands::resolve_bound_approval,
            commands::scan_dlp_text,
            commands::get_audit_chain_status,
            commands::list_audit_events,
            commands::create_audit_checkpoint,
            commands::export_audit_siem_bundle,
            commands::ingest_evidence_source,
            commands::list_evidence_sources,
            commands::verify_claims_ledger,
            commands::list_signed_skills,
            commands::verify_skill_package,
            commands::list_pinned_mcp_servers,
            commands::pin_mcp_server,
            commands::verify_mcp_server_pin,
            commands::inspect_office_file_safety,
            commands::get_kernel_task_state,
            commands::advance_kernel_stage,
            commands::get_local_ai_vram_profiles,
            commands::list_legal_holds,
            commands::set_legal_hold,
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            eprintln!("error while building Kotoba: {e}");
            std::process::exit(1);
        })
        .run(move |app_handle, event| {
            if matches!(event, tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }) {
                local_ai_for_exit.stop_sync();
            }
            // App exit: ephemeral captures and the live browser session must
            // never outlive the process. Both calls are best-effort and
            // report instead of failing.
            if matches!(event, tauri::RunEvent::Exit) {
                let _ = browser::cleanup_stale_captures(app_handle, browser::MAX_CAPTURE_AGE_SECS);
                let _ = browser::reset_browser_session(app_handle);
            }
        });
}
