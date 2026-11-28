//! Dev-only QA HTTP RPC server, started when `APP_QA_MODE=1`.
//!
//! Binds `127.0.0.1:<port>` (default `9333`, override with `APP_QA_PORT`)
//! and exposes `GET /health`, `POST /reset`, and `POST /seed` so the
//! `scripts/ui-qa.mjs` harness and CI can reset and seed deterministic
//! fixtures without touching real credentials or a real database.

use std::sync::Arc;

use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde_json::json;

use crate::storage::Database;

pub async fn serve(db: Database, port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let app = Router::new()
        .route("/health", get(health))
        .route("/reset", post(reset_handler))
        .route("/seed", post(seed_handler))
        .route("/seed-empty", post(seed_empty_handler))
        .with_state(Arc::new(db));

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    tracing::info!(port, "QA RPC server listening");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true, "mode": "qa" }))
}

async fn reset_handler(State(db): State<Arc<Database>>) -> (StatusCode, Json<serde_json::Value>) {
    match db.reset_all() {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn seed_handler(State(db): State<Arc<Database>>) -> (StatusCode, Json<serde_json::Value>) {
    match db.seed_qa() {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}

async fn seed_empty_handler(State(db): State<Arc<Database>>) -> (StatusCode, Json<serde_json::Value>) {
    match db.seed_empty() {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        ),
    }
}
