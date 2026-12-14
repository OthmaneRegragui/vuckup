use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use uuid::Uuid;

use crate::api::dto::{
    KeystoneTargetDto, KeystoneTargetRequest, TestKeystoneRequest, TestResponse,
};
use crate::error::{AppError, AppResult};
use crate::store::secrets::accounts;
use crate::AppState;

use super::settings::{apply_bot_key, build_target, target_dto, test_target_values};

fn parse_id(id: &str) -> AppResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| AppError::BadRequest("invalid Keystone server id".into()))
}

fn load_target(state: &AppState, id: Uuid) -> AppResult<crate::models::KeystoneTarget> {
    state
        .store
        .find_keystone_target(id)?
        .ok_or_else(|| AppError::NotFound(format!("Keystone server '{id}' not found")))
}

pub async fn list_targets(
    State(state): State<Arc<AppState>>,
) -> AppResult<Json<Vec<KeystoneTargetDto>>> {
    let targets = state.store.list_keystone_targets()?;
    Ok(Json(
        targets
            .iter()
            .map(|target| target_dto(&state, target))
            .collect(),
    ))
}

pub async fn create_target(
    State(state): State<Arc<AppState>>,
    Json(body): Json<KeystoneTargetRequest>,
) -> AppResult<Json<KeystoneTargetDto>> {
    let make_default = match body.is_default {
        Some(value) => value,
        None => state.store.list_keystone_targets()?.is_empty(),
    };
    let bot_key = body.bot_key.clone();
    let target = build_target(None, body, make_default)?;
    state.store.insert_keystone_target(&target)?;
    apply_bot_key(&state, target.id, bot_key)?;
    Ok(Json(target_dto(&state, &target)))
}

pub async fn update_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<KeystoneTargetRequest>,
) -> AppResult<Json<KeystoneTargetDto>> {
    let current = load_target(&state, parse_id(&id)?)?;
    let make_default = body.is_default == Some(true);
    let bot_key = body.bot_key.clone();
    let target = build_target(Some(&current), body, make_default)?;
    state.store.update_keystone_target(&target)?;
    apply_bot_key(&state, target.id, bot_key)?;
    Ok(Json(target_dto(&state, &target)))
}

pub async fn delete_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let id = parse_id(&id)?;
    if !state.store.delete_keystone_target(id)? {
        return Err(AppError::NotFound("Keystone server not found".into()));
    }
    state
        .secrets
        .delete(&accounts::keystone_target_bot_key(&id.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn make_default(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let id = parse_id(&id)?;
    state.store.set_default_keystone_target(Some(id))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn test_target(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<TestResponse>> {
    let target = load_target(&state, parse_id(&id)?)?;
    let response = test_target_values(
        &state,
        TestKeystoneRequest {
            target_id: Some(target.id),
            base_url: None,
            bucket: None,
            bot_key: None,
        },
    )
    .await?;
    Ok(Json(response))
}

pub async fn test_unsaved(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TestKeystoneRequest>,
) -> AppResult<Json<TestResponse>> {
    Ok(Json(test_target_values(&state, body).await?))
}
