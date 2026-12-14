use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::Utc;

use crate::api::dto::{
    CreateSourceRequest, MessageResponse, SourceDto, TestResponse, UpdateSourceRequest,
};
use crate::engines;
use crate::error::{AppError, AppResult};
use crate::models::{Source, SourceDraft, VersionStatus};
use crate::services::{keystone, schedule as scheduling, versions};
use crate::store::secrets::accounts;
use crate::AppState;

use super::common::{
    apply_keystone, normalize_optional, resolve_source, source_to_dto, validate_source_fields,
};

pub async fn list_sources(State(state): State<Arc<AppState>>) -> AppResult<Json<Vec<SourceDto>>> {
    let sources = state.store.list_sources()?;
    let counts = state.store.source_version_counts()?;
    let last = state.store.last_version_times()?;
    let dtos = sources
        .iter()
        .map(|source| source_to_dto(&state, source, &counts, &last))
        .collect();
    Ok(Json(dtos))
}

pub async fn get_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<SourceDto>> {
    let source = resolve_source(&state, &id)?;
    let counts = state.store.source_version_counts()?;
    let last = state.store.last_version_times()?;
    Ok(Json(source_to_dto(&state, &source, &counts, &last)))
}

pub async fn create_source(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateSourceRequest>,
) -> AppResult<Json<SourceDto>> {
    validate_source_fields(
        &body.name,
        body.engine,
        &body.database,
        body.port,
        &body.options,
    )?;

    let schedule = match body.schedule {
        Some(rule) => {
            let rule = scheduling::normalize(rule)?;
            let next = scheduling::next_run(&rule, Utc::now())?;
            Some((rule, next))
        }
        None => None,
    };

    let mut source = Source::new(SourceDraft {
        name: body.name.trim().to_string(),
        engine: body.engine,
        host: normalize_optional(body.host),
        port: body.port,
        database: body.database.trim().to_string(),
        username: normalize_optional(body.username),
        options: body.options,
        backup_dir: versions::normalize_backup_dir(body.backup_dir)?,
        keystone: None,
        keystone_target_id: body.keystone_target_id,
        keystone_bucket: normalize_optional(body.keystone_bucket),
    });
    if let Some((rule, next)) = schedule {
        source.schedule = Some(rule);
        source.next_backup_at = Some(next);
    }

    if let Some(target_id) = body.keystone_target_id {
        if state.store.find_keystone_target(target_id)?.is_none() {
            return Err(AppError::BadRequest(
                "selected Keystone server no longer exists".into(),
            ));
        }
    }

    if let Some(keystone) = body.keystone {
        apply_keystone(&state, &mut source, keystone)?;
    }
    if let Some(password) = body.password {
        if !password.is_empty() {
            state
                .secrets
                .set(&accounts::db_password(&source.id.to_string()), &password)?;
        }
    }

    state.store.insert_source(&source)?;
    let mut counts = HashMap::new();
    counts.insert(source.id, 0);
    Ok(Json(source_to_dto(
        &state,
        &source,
        &counts,
        &HashMap::new(),
    )))
}

pub async fn update_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<UpdateSourceRequest>,
) -> AppResult<Json<SourceDto>> {
    let mut source = resolve_source(&state, &id)?;
    validate_source_fields(
        &body.name,
        body.engine,
        &body.database,
        body.port,
        &body.options,
    )?;

    source.name = body.name.trim().to_string();
    source.engine = body.engine;
    source.host = normalize_optional(body.host);
    source.port = body.port;
    source.database = body.database.trim().to_string();
    source.username = normalize_optional(body.username);
    source.options = body.options;
    source.backup_dir = versions::normalize_backup_dir(body.backup_dir)?;
    source.keystone_bucket = normalize_optional(body.keystone_bucket);
    match body.schedule {
        None => {}
        Some(None) => {
            source.schedule = None;
            source.next_backup_at = None;
        }
        Some(Some(rule)) => {
            let rule = scheduling::normalize(rule)?;
            // Re-computing an unchanged rule would only shift a missed run
            // (for example after downtime) into the future, so keep the
            // cached instant unless the rule actually changed.
            if source.schedule.as_ref() != Some(&rule) || source.next_backup_at.is_none() {
                source.next_backup_at = Some(scheduling::next_run(&rule, Utc::now())?);
            }
            source.schedule = Some(rule);
        }
    }
    source.updated_at = Utc::now();

    if let Some(password) = body.password {
        let account = accounts::db_password(&source.id.to_string());
        if password.is_empty() {
            state.secrets.delete(&account)?;
        } else {
            state.secrets.set(&account, &password)?;
        }
    }

    if body.clear_keystone {
        state
            .secrets
            .delete(&accounts::keystone_bot_key(&source.id.to_string()))?;
        source.keystone = None;
        source.keystone_target_id = None;
    } else if let Some(keystone) = body.keystone {
        apply_keystone(&state, &mut source, keystone)?;
    }

    if let Some(target_id) = body.keystone_target_id {
        if state.store.find_keystone_target(target_id)?.is_none() {
            return Err(AppError::BadRequest(
                "selected Keystone server no longer exists".into(),
            ));
        }
        source.keystone_target_id = Some(target_id);
    }
    if body.clear_keystone_target {
        source.keystone_target_id = None;
    }

    state.store.update_source(&source)?;
    let counts = state.store.source_version_counts()?;
    let last = state.store.last_version_times()?;
    Ok(Json(source_to_dto(&state, &source, &counts, &last)))
}

#[derive(Debug, serde::Deserialize)]
pub struct DeleteSourceQuery {
    #[serde(default)]
    pub keep_versions: bool,
}

pub async fn delete_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<DeleteSourceQuery>,
) -> AppResult<Json<MessageResponse>> {
    let source = resolve_source(&state, &id)?;
    let versions = state.store.list_versions(source.id, 1_000_000)?;

    if !query.keep_versions {
        if versions.iter().any(|v| v.status == VersionStatus::Pending) {
            return Err(AppError::Conflict(
                "a backup is still running for this source; wait or use keep_versions".into(),
            ));
        }
        for version in &versions {
            versions::remove_version_dir(version)?;
        }
        versions::remove_empty_source_root(&state.settings.backup_root, &source);
    }

    state.store.delete_source(source.id)?;
    state
        .secrets
        .delete(&accounts::db_password(&source.id.to_string()))?;
    state
        .secrets
        .delete(&accounts::keystone_bot_key(&source.id.to_string()))?;

    Ok(Json(MessageResponse {
        message: format!(
            "source '{}' deleted{}",
            source.name,
            if query.keep_versions {
                " (backup files kept on disk)"
            } else {
                ""
            }
        ),
    }))
}

pub async fn test_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<TestResponse>> {
    let source = resolve_source(&state, &id)?;
    let secret = state
        .secrets
        .get(&accounts::db_password(&source.id.to_string()))?
        .unwrap_or_default();
    match engines::probe(&source, &secret).await {
        Ok(message) => Ok(Json(TestResponse { ok: true, message })),
        Err(err) => Ok(Json(TestResponse {
            ok: false,
            message: err.to_string(),
        })),
    }
}

pub async fn test_source_keystone(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<TestResponse>> {
    let source = resolve_source(&state, &id)?;
    let resolved = keystone::resolve_keystone(&state, &source)?.ok_or_else(|| {
        AppError::BadRequest("no Keystone target configured for this source".into())
    })?;
    let bot_key = resolved.bot_key.as_deref().ok_or_else(|| {
        AppError::BadRequest("no Keystone bot key configured for this source or target".into())
    })?;
    let bucket = source.keystone_bucket.as_deref().unwrap_or_default();
    match keystone::test_target(&state.http, &resolved.config.base_url, bot_key, bucket).await {
        Ok(message) => Ok(Json(TestResponse { ok: true, message })),
        Err(err) => Ok(Json(TestResponse {
            ok: false,
            message: err.to_string(),
        })),
    }
}
