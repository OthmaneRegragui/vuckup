use std::sync::Arc;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::Json;
use serde_json::json;

use crate::api::dto::{StatsDto, VersionDto};
use crate::error::AppResult;
use crate::AppState;

/// Public liveness probe. Also tells the UI whether it needs a bearer token
/// before calling the rest of the API.
pub async fn health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let db_ok = state.store.count_sources().is_ok();
    (
        if db_ok {
            axum::http::StatusCode::OK
        } else {
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        },
        Json(json!({
            "status": if db_ok { "ok" } else { "degraded" },
            "service": "vuckup",
            "version": env!("CARGO_PKG_VERSION"),
            "database": if db_ok { "ok" } else { "error" },
            "auth_required": state.auth_required(),
            "login_enabled": state.login_enabled(),
        })),
    )
}

pub async fn config(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    Json(json!({
        "auth_required": state.auth_required(),
        "login_enabled": state.login_enabled(),
        "token_enabled": state.settings.api_token.is_some(),
        "secret_backend": state.secrets.active_backend(),
        "backup_root": state.settings.backup_root.display().to_string(),
        "data_dir": state.settings.data_dir.display().to_string(),
        "version_keep": state.settings.version_keep,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

pub async fn stats(State(state): State<Arc<AppState>>) -> AppResult<Json<StatsDto>> {
    let recent = state.store.list_recent_versions(10)?;
    Ok(Json(StatsDto {
        sources: state.store.count_sources()?,
        versions: state.store.count_versions()?,
        total_bytes: state.store.total_backup_bytes()?,
        recent_versions: recent.into_iter().map(VersionDto::from).collect(),
    }))
}
