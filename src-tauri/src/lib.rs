#![recursion_limit = "512"]
//! Kotoba — Tauri v2 application library.
//!
//! Responsibilities: tracing init, database + secrets setup, QA mode
//! detection, and the Tauri builder. The binary in `main.rs` is a thin
//! wrapper over [`run`].

pub mod browser;
pub mod commands;
pub mod knowledge;
pub mod local_ai;
pub mod mcp;
pub mod office;
pub mod providers;
pub mod qa;
pub mod scheduler;
pub mod secrets;
pub mod sandbox;
pub mod storage;
pub mod updater;
pub mod web;
pub mod workspace_fs;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use secrets::SecretStore;
use storage::Database;
use tauri::Manager;

/// Tracks in-flight streaming tasks so `cancel_chat_stream` can signal
/// their `CancellationToken`.
pub type ActiveStreams = Arc<Mutex<HashMap<String, tokio_util::sync::CancellationToken>>>;

/// Pending tool-call approvals: `request_id -> oneshot::Sender<bool>`.
/// The agent loop inserts a sender before emitting
/// `agent://approval_needed`; `respond_tool_approval` resolves it.
pub type PendingApprovals =
    Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>;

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
}

impl AppState {
    pub fn register_stream(&self, conversation_id: &str, cancel: tokio_util::sync::CancellationToken) {
        self.streams.lock().expect("streams mutex poisoned").insert(conversation_id.to_string(), cancel);
    }

    pub fn unregister_stream(&self, conversation_id: &str) {
        self.streams.lock().expect("streams mutex poisoned").remove(conversation_id);
    }

    pub fn cancel_stream(&self, conversation_id: &str) {
        if let Some(token) = self.streams.lock().expect("streams mutex poisoned").get(conversation_id) {
            token.cancel();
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

    let state = AppState {
        db: db.clone(),
        secrets,
        streams: Arc::new(Mutex::new(HashMap::new())),
        pending_approvals: Arc::new(Mutex::new(HashMap::new())),
        pending_human_help: Arc::new(Mutex::new(HashMap::new())),
        local_ai: local_ai_mgr,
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
            commands::get_conversation_usage,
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
            commands::start_local_ai,
            commands::stop_local_ai,
            commands::uninstall_local_ai,
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| {
            eprintln!("error while building Kotoba: {e}");
            std::process::exit(1);
        })
        .run(move |_app_handle, event| {
            if matches!(event, tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }) {
                local_ai_for_exit.stop_sync();
            }
        });
}
