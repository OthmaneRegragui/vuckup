use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::Json;
use tokio_util::io::ReaderStream;

use crate::api::dto::{MessageResponse, PruneRequest, VersionDetailDto, VersionDto, VersionsQuery};
use crate::error::{AppError, AppResult};
use crate::models::VersionStatus;
use crate::services::{keystone, versions};
use crate::AppState;

use super::common::{load_version, resolve_source};

pub async fn list_versions(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<VersionsQuery>,
) -> AppResult<Json<Vec<VersionDto>>> {
    let source = resolve_source(&state, &id)?;
    let limit = query.limit.clamp(1, 1000);
    let versions = state.store.list_versions(source.id, limit)?;
    Ok(Json(versions.into_iter().map(VersionDto::from).collect()))
}

pub async fn recent_versions(
    State(state): State<Arc<AppState>>,
    Query(query): Query<VersionsQuery>,
) -> AppResult<Json<Vec<VersionDto>>> {
    let limit = query.limit.clamp(1, 1000);
    let versions = state.store.list_recent_versions(limit)?;
    Ok(Json(versions.into_iter().map(VersionDto::from).collect()))
}

pub async fn get_version(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<VersionDetailDto>> {
    let version = load_version(&state, &id)?;
    let manifest = version.manifest.clone();
    Ok(Json(VersionDetailDto {
        version: version.into(),
        manifest,
    }))
}

pub async fn download_artifact(
    State(state): State<Arc<AppState>>,
    Path((id, artifact)): Path<(String, String)>,
) -> AppResult<Response> {
    let version = load_version(&state, &id)?;
    let path = versions::artifact_path(&version, &artifact)?;
    let file = tokio::fs::File::open(&path).await?;
    let stream = ReaderStream::new(file);
    let disposition = format!("attachment; filename=\"{}\"", artifact.replace('"', ""));
    let disposition = HeaderValue::from_str(&disposition)
        .unwrap_or_else(|_| HeaderValue::from_static("attachment"));
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

pub async fn delete_version(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<MessageResponse>> {
    let version = load_version(&state, &id)?;
    versions::delete_one(&state.store, &version)?;
    Ok(Json(MessageResponse {
        message: format!("version {} deleted", version.id),
    }))
}

pub async fn upload_version(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> AppResult<Json<VersionDto>> {
    let version = load_version(&state, &id)?;
    if version.status != VersionStatus::Completed {
        return Err(AppError::Conflict(
            "only completed versions can be uploaded".into(),
        ));
    }
    let source = state
        .store
        .find_source(version.source_id)?
        .ok_or_else(|| AppError::NotFound("source not found".into()))?;
    let resolved = keystone::resolve_keystone(&state, &source)?.ok_or_else(|| {
        AppError::BadRequest("no Keystone target configured for this source".into())
    })?;
    let bot_key = resolved.bot_key.as_deref().ok_or_else(|| {
        AppError::BadRequest("no Keystone bot key configured for this source or target".into())
    })?;

    let remote =
        match keystone::upload_stored_version(&state, &source, &resolved.config, bot_key, &version)
            .await
        {
            Ok(files) => crate::models::RemoteUpload::uploaded(files),
            Err(err) => {
                let remote = crate::models::RemoteUpload::failed(err.to_string());
                state.store.update_version_remote(version.id, &remote)?;
                return Err(err);
            }
        };
    state.store.update_version_remote(version.id, &remote)?;

    let mut updated = load_version(&state, &id)?;
    updated.remote = Some(remote);
    Ok(Json(updated.into()))
}

pub async fn prune_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(body): Json<PruneRequest>,
) -> AppResult<Json<versions::PruneReport>> {
    let source = resolve_source(&state, &id)?;
    let keep = body.keep.or(state.settings.version_keep);
    let report = versions::prune(
        &state.store,
        &source,
        keep,
        body.older_than_days,
        body.dry_run,
    )?;
    Ok(Json(report))
}
