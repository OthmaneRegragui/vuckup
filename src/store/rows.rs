use std::str::FromStr;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, EngineKind, Source, SourceOptions, VersionStatus};

pub(super) fn parse_ts(value: &str) -> Result<DateTime<Utc>, chrono::ParseError> {
    Ok(DateTime::parse_from_rfc3339(value)?.with_timezone(&Utc))
}

pub(super) fn row_to_source(row: &rusqlite::Row<'_>) -> rusqlite::Result<AppResult<Source>> {
    let id: String = row.get("id")?;
    let engine: String = row.get("engine")?;
    let options_json: String = row.get("options_json")?;
    let keystone_json: Option<String> = row.get("keystone_json")?;
    let keystone_target_id: Option<String> = row.get("keystone_target_id")?;
    let keystone_bucket: Option<String> = row.get("keystone_bucket")?;
    let schedule_json: Option<String> = row.get("schedule_json")?;
    let next_backup_at: Option<String> = row.get("next_backup_at")?;
    let created_at: String = row.get("created_at")?;
    let updated_at: String = row.get("updated_at")?;

    Ok((|| {
        Ok(Source {
            id: Uuid::parse_str(&id)
                .map_err(|e| AppError::Internal(format!("invalid source id: {e}")))?,
            name: row.get("name")?,
            engine: EngineKind::from_str(&engine).map_err(AppError::Internal)?,
            host: row.get("host")?,
            port: row.get::<_, Option<i64>>("port")?.map(|p| p as u16),
            database: row.get("database_name")?,
            username: row.get("username")?,
            options: serde_json::from_str::<SourceOptions>(&options_json).unwrap_or_default(),
            backup_dir: row.get("backup_dir")?,
            keystone: keystone_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(AppError::from)?,
            keystone_target_id: keystone_target_id
                .as_deref()
                .map(|id| {
                    Uuid::parse_str(id)
                        .map_err(|e| AppError::Internal(format!("invalid keystone target id: {e}")))
                })
                .transpose()?,
            keystone_bucket,
            schedule: schedule_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(AppError::from)?,
            next_backup_at: next_backup_at
                .as_deref()
                .map(parse_ts)
                .transpose()
                .map_err(|e| {
                    AppError::Internal(format!("invalid next_backup_at timestamp: {e}"))
                })?,
            created_at: parse_ts(&created_at)
                .map_err(|e| AppError::Internal(format!("invalid created_at timestamp: {e}")))?,
            updated_at: parse_ts(&updated_at)
                .map_err(|e| AppError::Internal(format!("invalid updated_at timestamp: {e}")))?,
        })
    })())
}

pub(super) fn row_to_version(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<AppResult<BackupVersion>> {
    let id: String = row.get("id")?;
    let source_id: String = row.get("source_id")?;
    let status: String = row.get("status")?;
    let manifest_json: Option<String> = row.get("manifest_json")?;
    let remote_json: Option<String> = row.get("remote_json")?;
    let created_at: String = row.get("created_at")?;
    let completed_at: Option<String> = row.get("completed_at")?;

    Ok((|| {
        Ok(BackupVersion {
            id: Uuid::parse_str(&id)
                .map_err(|e| AppError::Internal(format!("invalid version id: {e}")))?,
            source_id: Uuid::parse_str(&source_id)
                .map_err(|e| AppError::Internal(format!("invalid source id: {e}")))?,
            source_name: row.get("source_name")?,
            label: row.get("label")?,
            status: VersionStatus::from_str(&status).map_err(AppError::Internal)?,
            dir: row.get("dir")?,
            size_bytes: row.get("size_bytes")?,
            artifact_count: row.get("artifact_count")?,
            checksum: row.get("checksum")?,
            manifest: manifest_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(AppError::from)?,
            remote: remote_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(AppError::from)?,
            error: row.get("error")?,
            created_at: parse_ts(&created_at)
                .map_err(|e| AppError::Internal(format!("invalid created_at timestamp: {e}")))?,
            completed_at: completed_at
                .as_deref()
                .map(parse_ts)
                .transpose()
                .map_err(|e| AppError::Internal(format!("invalid completed_at timestamp: {e}")))?,
        })
    })())
}
