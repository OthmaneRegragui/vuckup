use std::sync::Arc;

use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;

use crate::api::auth;
use crate::error::{AppError, AppResult};
use crate::AppState;

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub password: String,
}

/// Public: report how the UI should authenticate.
pub async fn session(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Json<serde_json::Value> {
    Json(json!({
        "authenticated": !state.auth_required() || auth::is_authenticated(&state, &headers),
        "auth_required": state.auth_required(),
        "login_enabled": state.login_enabled(),
        "token_enabled": state.settings.api_token.is_some(),
    }))
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    Json(body): Json<LoginRequest>,
) -> AppResult<Response> {
    if !state.login_enabled() {
        return Err(AppError::BadRequest(
            "password login is not enabled (set VUCKUP_ADMIN_PASSWORD)".into(),
        ));
    }
    if !auth::password_matches(&state, &body.password) {
        return Err(AppError::Unauthorized("incorrect password".into()));
    }
    let token = state.sessions.create();
    Ok((
        [(header::SET_COOKIE, auth::session_cookie(&token))],
        Json(json!({ "ok": true })),
    )
        .into_response())
}

pub async fn logout(
    State(state): State<Arc<AppState>>,
    headers: axum::http::HeaderMap,
) -> Response {
    if let Some(token) = auth::session_token(&headers) {
        state.sessions.revoke(&token);
    }
    (
        [(header::SET_COOKIE, auth::clear_session_cookie())],
        Json(json!({ "ok": true })),
    )
        .into_response()
}
