use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

use crate::models::{EngineKind, KeystoneConfig, Schedule, Source, SourceOptions};

#[derive(Debug, Deserialize)]
pub struct CreateSourceRequest {
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub options: SourceOptions,
    pub backup_dir: Option<String>,
    pub keystone: Option<KeystoneRequest>,
    #[serde(default)]
    pub keystone_target_id: Option<uuid::Uuid>,
    /// Bucket on the Keystone server that receives this source's uploads.
    #[serde(default)]
    pub keystone_bucket: Option<String>,
    /// Automatic backup rule; `null`/omitted leaves the source manual-only.
    #[serde(default)]
    pub schedule: Option<Schedule>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateSourceRequest {
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    pub username: Option<String>,
    /// `None` keeps the stored password, `Some("")` clears it, anything else
    /// replaces it.
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub options: SourceOptions,
    pub backup_dir: Option<String>,
    /// `None` keeps the current target; `Some` replaces it.
    pub keystone: Option<KeystoneRequest>,
    #[serde(default)]
    pub clear_keystone: bool,
    /// `None` keeps the current saved target; `Some` replaces it.
    #[serde(default)]
    pub keystone_target_id: Option<uuid::Uuid>,
    #[serde(default)]
    pub clear_keystone_target: bool,
    /// `None` clears the bucket, which disables uploads for this source.
    #[serde(default)]
    pub keystone_bucket: Option<String>,
    /// `None` (or omitted) keeps the current schedule, `Some(None)` disables
    /// it, and `Some(Some(rule))` replaces it.
    #[serde(default, deserialize_with = "double_option")]
    pub schedule: Option<Option<Schedule>>,
}

fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
pub struct KeystoneRequest {
    pub base_url: String,
    #[serde(default)]
    pub bot_key: Option<String>,
    #[serde(default)]
    pub upload_manifest: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct KeystoneDto {
    pub base_url: String,
    pub upload_manifest: bool,
    pub has_bot_key: bool,
}

#[derive(Debug, Serialize)]
pub struct SourceDto {
    pub id: String,
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    pub username: Option<String>,
    pub endpoint: String,
    pub options: SourceOptions,
    pub backup_dir: Option<String>,
    pub keystone: Option<KeystoneDto>,
    pub keystone_target_id: Option<String>,
    pub keystone_bucket: Option<String>,
    pub schedule: Option<Schedule>,
    pub next_backup_at: Option<DateTime<Utc>>,
    pub has_password: bool,
    pub has_keystone_bot_key: bool,
    pub version_count: i64,
    pub last_backup_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub fn keystone_dto(config: &KeystoneConfig, has_bot_key: bool) -> KeystoneDto {
    KeystoneDto {
        base_url: config.base_url.clone(),
        upload_manifest: config.upload_manifest,
        has_bot_key,
    }
}

pub fn source_dto(
    source: &Source,
    has_password: bool,
    has_keystone_bot_key: bool,
    version_count: i64,
    last_backup_at: Option<DateTime<Utc>>,
) -> SourceDto {
    SourceDto {
        id: source.id.to_string(),
        name: source.name.clone(),
        engine: source.engine,
        host: source.host.clone(),
        port: source.port,
        database: source.database.clone(),
        username: source.username.clone(),
        endpoint: source.endpoint(),
        options: source.options.clone(),
        backup_dir: source.backup_dir.clone(),
        keystone: source
            .keystone
            .as_ref()
            .map(|k| keystone_dto(k, has_keystone_bot_key)),
        keystone_target_id: source.keystone_target_id.map(|id| id.to_string()),
        keystone_bucket: source.keystone_bucket.clone(),
        schedule: source.schedule.clone(),
        next_backup_at: source.next_backup_at,
        has_password,
        has_keystone_bot_key,
        version_count,
        last_backup_at,
        created_at: source.created_at,
        updated_at: source.updated_at,
    }
}
