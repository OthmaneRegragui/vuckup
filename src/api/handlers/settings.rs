use std::sync::Arc;

use axum::extract::{Query, State};
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;

use crate::api::dto::{
    keystone_target_dto, KeystoneTargetDto, KeystoneTargetRequest, SettingsDto,
    TestKeystoneRequest, TestResponse, UpdateKeystoneDefaultsRequest,
};
use crate::error::{AppError, AppResult};
use crate::models::KeystoneTarget;
use crate::services::keystone::{self, KbBucket, KeystoneClient};
use crate::store::secrets::accounts;
use crate::AppState;

pub(super) fn target_has_key(state: &AppState, id: Uuid) -> bool {
    state
        .secrets
        .has(&accounts::keystone_target_bot_key(&id.to_string()))
}

pub(super) fn target_dto(state: &AppState, target: &KeystoneTarget) -> KeystoneTargetDto {
    keystone_target_dto(target, target_has_key(state, target.id))
}

pub(super) fn settings_dto(state: &AppState) -> AppResult<SettingsDto> {
    let targets = state.store.list_keystone_targets()?;
    let default = targets.iter().find(|target| target.is_default);
    Ok(SettingsDto {
        keystone: default.map(|target| target_dto(state, target)),
        keystone_targets: targets.iter().map(|t| target_dto(state, t)).collect(),
        login_enabled: state.login_enabled(),
        token_enabled: state.settings.api_token.is_some(),
    })
}

pub(super) fn normalize_target_fields(name: &str, base_url: &str) -> AppResult<(String, String)> {
    let name = name.trim().to_string();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(AppError::BadRequest(
            "Keystone server name must be 1..=100 characters".into(),
        ));
    }
    let base_url = base_url.trim().trim_end_matches('/').to_string();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(AppError::BadRequest(
            "Keystone base URL must start with http:// or https://".into(),
        ));
    }
    Ok((name, base_url))
}

pub(super) fn apply_bot_key(
    state: &AppState,
    target_id: Uuid,
    bot_key: Option<String>,
) -> AppResult<()> {
    let Some(bot_key) = bot_key else {
        return Ok(());
    };
    let account = accounts::keystone_target_bot_key(&target_id.to_string());
    if bot_key.trim().is_empty() {
        state.secrets.delete(&account)?;
    } else {
        state.secrets.set(&account, bot_key.trim())?;
    }
    Ok(())
}

pub(super) fn build_target(
    existing: Option<&KeystoneTarget>,
    body: KeystoneTargetRequest,
    make_default: bool,
) -> AppResult<KeystoneTarget> {
    let (name, base_url) = normalize_target_fields(&body.name, &body.base_url)?;
    let now = chrono::Utc::now();
    Ok(match existing {
        Some(current) => KeystoneTarget {
            id: current.id,
            name,
            base_url,
            upload_manifest: body.upload_manifest.unwrap_or(current.upload_manifest),
            is_default: make_default || (current.is_default && body.is_default != Some(false)),
            created_at: current.created_at,
            updated_at: now,
        },
        None => KeystoneTarget {
            id: Uuid::new_v4(),
            name,
            base_url,
            upload_manifest: body.upload_manifest.unwrap_or(true),
            is_default: make_default,
            created_at: now,
            updated_at: now,
        },
    })
}

/// List the buckets a bot key can reach, so the source editor can offer a
/// picker. `source_id` uses that source's resolved key; otherwise `target_id`
/// (or the default server) supplies both URL and key.
#[derive(Debug, Default, Deserialize)]
pub struct BucketQuery {
    #[serde(default)]
    pub target_id: Option<Uuid>,
    #[serde(default)]
    pub source_id: Option<Uuid>,
}

pub async fn list_buckets(
    State(state): State<Arc<AppState>>,
    Query(query): Query<BucketQuery>,
) -> AppResult<Json<Vec<KbBucket>>> {
    let (base_url, bot_key) = if let Some(source_id) = query.source_id {
        let source = state
            .store
            .find_source(source_id)?
            .ok_or_else(|| AppError::NotFound("source not found".into()))?;
        let resolved = keystone::resolve_keystone(&state, &source)?.ok_or_else(|| {
            AppError::BadRequest("this source has no Keystone server configured".into())
        })?;
        let key = resolved.bot_key.ok_or_else(|| {
            AppError::BadRequest("no Keystone bot key configured for this source".into())
        })?;
        (resolved.config.base_url, key)
    } else {
        let target = match query.target_id {
            Some(id) => state.store.find_keystone_target(id)?,
            None => state.store.default_keystone_target()?,
        }
        .ok_or_else(|| AppError::BadRequest("no Keystone server configured".into()))?;
        let account = accounts::keystone_target_bot_key(&target.id.to_string());
        let key = state
            .secrets
            .get(&account)?
            .or(state.secrets.get(&accounts::global_keystone_bot_key())?)
            .ok_or_else(|| {
                AppError::BadRequest(format!(
                    "no bot key stored for Keystone server '{}'",
                    target.name
                ))
            })?;
        (target.base_url, key)
    };

    let client = KeystoneClient::new(state.http.clone(), &base_url, &bot_key);
    Ok(Json(client.list_buckets().await?))
}

pub async fn get_settings(State(state): State<Arc<AppState>>) -> AppResult<Json<SettingsDto>> {
    Ok(Json(settings_dto(&state)?))
}

/// Legacy endpoint: update (or create) the default saved target.
pub async fn update_keystone(
    State(state): State<Arc<AppState>>,
    Json(body): Json<UpdateKeystoneDefaultsRequest>,
) -> AppResult<Json<SettingsDto>> {
    let existing = state.store.default_keystone_target()?;
    let request = KeystoneTargetRequest {
        name: existing
            .as_ref()
            .map(|target| target.name.clone())
            .unwrap_or_else(|| "Default".to_string()),
        base_url: body.base_url,
        upload_manifest: body.upload_manifest,
        bot_key: None,
        is_default: Some(true),
    };
    let target = build_target(existing.as_ref(), request, true)?;
    match existing {
        Some(_) => state.store.update_keystone_target(&target)?,
        None => state.store.insert_keystone_target(&target)?,
    }
    apply_bot_key(&state, target.id, body.bot_key)?;
    Ok(Json(settings_dto(&state)?))
}

pub async fn clear_keystone(State(state): State<Arc<AppState>>) -> AppResult<Json<SettingsDto>> {
    if let Some(default) = state.store.default_keystone_target()? {
        state.store.delete_keystone_target(default.id)?;
        state
            .secrets
            .delete(&accounts::keystone_target_bot_key(&default.id.to_string()))?;
    }
    Ok(Json(settings_dto(&state)?))
}

/// Probe a Keystone target. The request body may carry unsaved form values;
/// blank or missing fields fall back to the identified or default target.
pub async fn test_keystone(
    State(state): State<Arc<AppState>>,
    Json(body): Json<TestKeystoneRequest>,
) -> AppResult<Json<TestResponse>> {
    Ok(Json(test_target_values(&state, body).await?))
}

pub(super) async fn test_target_values(
    state: &AppState,
    body: TestKeystoneRequest,
) -> AppResult<TestResponse> {
    let stored = match body.target_id {
        Some(id) => state.store.find_keystone_target(id)?,
        None => state.store.default_keystone_target()?,
    };

    let non_empty = |value: Option<String>| {
        value
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let base_url = non_empty(body.base_url)
        .or_else(|| stored.as_ref().map(|d| d.base_url.clone()))
        .ok_or_else(|| AppError::BadRequest("no Keystone base URL configured".into()))?;
    // The bucket is optional here: without one the test just reports how many
    // buckets the bot can see.
    let bucket = non_empty(body.bucket).unwrap_or_default();
    let bot_key = match non_empty(body.bot_key) {
        Some(key) => key,
        None => stored
            .as_ref()
            .and_then(|target| {
                state
                    .secrets
                    .get(&accounts::keystone_target_bot_key(&target.id.to_string()))
                    .ok()
                    .flatten()
            })
            .or_else(|| {
                state
                    .secrets
                    .get(&accounts::global_keystone_bot_key())
                    .ok()
                    .flatten()
            })
            .ok_or_else(|| AppError::BadRequest("no Keystone bot key configured".into()))?,
    };

    let base_url = base_url.trim_end_matches('/');
    match keystone::test_target(&state.http, base_url, &bot_key, &bucket).await {
        Ok(message) => Ok(TestResponse { ok: true, message }),
        Err(err) => Ok(TestResponse {
            ok: false,
            message: err.to_string(),
        }),
    }
}
