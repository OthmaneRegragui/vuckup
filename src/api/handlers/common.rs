use std::collections::HashMap;
use std::path::Path as FsPath;

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::api::dto::{source_dto, KeystoneRequest, SourceDto};
use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, EngineKind, KeystoneConfig, Source, SourceOptions};
use crate::store::secrets::accounts;
use crate::AppState;

/// Resolve a source by UUID or name, or return a 404.
pub(super) fn resolve_source(state: &AppState, needle: &str) -> AppResult<Source> {
    state
        .store
        .resolve_source(needle)?
        .ok_or_else(|| AppError::NotFound(format!("source '{needle}' not found")))
}

/// Parse a version UUID and load it, or return the appropriate error.
pub(super) fn load_version(state: &AppState, needle: &str) -> AppResult<BackupVersion> {
    let id =
        Uuid::parse_str(needle).map_err(|_| AppError::BadRequest("invalid version id".into()))?;
    state
        .store
        .find_version(id)?
        .ok_or_else(|| AppError::NotFound(format!("version '{needle}' not found")))
}

pub(super) fn source_to_dto(
    state: &AppState,
    source: &Source,
    counts: &HashMap<Uuid, i64>,
    last: &HashMap<Uuid, DateTime<Utc>>,
) -> SourceDto {
    let has_password = state
        .secrets
        .has(&accounts::db_password(&source.id.to_string()));
    let has_keystone_bot_key = state
        .secrets
        .has(&accounts::keystone_bot_key(&source.id.to_string()));
    source_dto(
        source,
        has_password,
        has_keystone_bot_key,
        counts.get(&source.id).copied().unwrap_or(0),
        last.get(&source.id).copied(),
    )
}

pub(super) fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub(super) fn validate_source_fields(
    name: &str,
    engine: EngineKind,
    database: &str,
    port: Option<u16>,
    options: &SourceOptions,
) -> AppResult<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(AppError::BadRequest(
            "source name must be 1..=100 characters".into(),
        ));
    }
    if database.trim().is_empty() {
        return Err(AppError::BadRequest(if engine == EngineKind::Sqlite {
            "SQLite source needs a database file path".into()
        } else {
            "database name is required".into()
        }));
    }
    if engine == EngineKind::Sqlite && !FsPath::new(database).is_file() {
        return Err(AppError::BadRequest(format!(
            "SQLite database '{}' does not exist",
            database
        )));
    }
    if port == Some(0) {
        return Err(AppError::BadRequest("port must be 1..=65535".into()));
    }
    if engine == EngineKind::Mysql {
        crate::engines::mysql::TlsMode::from_options(options)?;
    }
    if options.extra_args.len() > 64 {
        return Err(AppError::BadRequest(
            "too many extra_args entries (maximum 64)".into(),
        ));
    }
    if options.extra_args.iter().any(|a| a.chars().count() > 512) {
        return Err(AppError::BadRequest(
            "an extra_args entry is longer than 512 characters".into(),
        ));
    }
    Ok(())
}

/// Validate a Keystone target, persist its bot key (when supplied), and attach
/// it to the source. A missing key keeps whatever is already stored.
pub(super) fn apply_keystone(
    state: &AppState,
    source: &mut Source,
    request: KeystoneRequest,
) -> AppResult<()> {
    let base_url = request.base_url.trim().trim_end_matches('/').to_string();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(AppError::BadRequest(
            "Keystone base_url must start with http:// or https://".into(),
        ));
    }

    if let Some(bot_key) = request.bot_key {
        let account = accounts::keystone_bot_key(&source.id.to_string());
        if bot_key.is_empty() {
            state.secrets.delete(&account)?;
        } else {
            state.secrets.set(&account, &bot_key)?;
        }
    }

    source.keystone = Some(KeystoneConfig {
        base_url,
        upload_manifest: request.upload_manifest.unwrap_or(true),
    });
    source.updated_at = Utc::now();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_validation_rejects_empty_names() {
        let err = validate_source_fields(
            "  ",
            EngineKind::Postgres,
            "db",
            None,
            &SourceOptions::default(),
        );
        assert!(matches!(err, Err(AppError::BadRequest(_))));
    }

    #[test]
    fn source_validation_requires_a_real_sqlite_file() {
        let err = validate_source_fields(
            "local",
            EngineKind::Sqlite,
            "/definitely/not/here.db",
            None,
            &SourceOptions::default(),
        );
        assert!(matches!(err, Err(AppError::BadRequest(_))));
    }
}
