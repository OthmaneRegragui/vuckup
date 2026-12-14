use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use chrono::Utc;

use crate::api::dto::{BackupResponse, CreateBackupRequest, VersionDto};
use crate::error::AppResult;
use crate::services::backup;
use crate::AppState;

use super::common::resolve_source;

pub async fn create_backup(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    body: Option<Json<CreateBackupRequest>>,
) -> AppResult<Json<BackupResponse>> {
    let source = resolve_source(&state, &id)?;
    let body = body.map(|Json(body)| body).unwrap_or_default();
    let outcome =
        backup::backup_source(&state, &source, body.label, body.upload.unwrap_or(true)).await?;
    Ok(Json(BackupResponse {
        version: outcome.version.into(),
        warning: outcome.warning,
    }))
}

pub async fn backup_all(
    State(state): State<Arc<AppState>>,
    body: Option<Json<CreateBackupRequest>>,
) -> AppResult<Json<Vec<BackupResponse>>> {
    let body = body.map(|Json(body)| body).unwrap_or_default();
    let sources = state.store.list_sources()?;
    let mut results = Vec::with_capacity(sources.len());
    for source in sources {
        match backup::backup_source(
            &state,
            &source,
            body.label.clone(),
            body.upload.unwrap_or(true),
        )
        .await
        {
            Ok(outcome) => results.push(BackupResponse {
                version: outcome.version.into(),
                warning: outcome.warning,
            }),
            Err(err) => {
                tracing::warn!(source = %source.name, error = %err, "backup-all entry failed");
                results.push(BackupResponse {
                    version: VersionDto {
                        id: String::new(),
                        source_id: source.id.to_string(),
                        source_name: source.name.clone(),
                        label: body.label.clone(),
                        status: "failed".into(),
                        dir: String::new(),
                        size_bytes: 0,
                        artifact_count: 0,
                        checksum: None,
                        remote: None,
                        error: Some(err.to_string()),
                        created_at: Utc::now(),
                        completed_at: Some(Utc::now()),
                    },
                    warning: Some(err.to_string()),
                });
            }
        }
    }
    Ok(Json(results))
}
