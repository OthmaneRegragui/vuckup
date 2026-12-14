use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::models::{BackupVersion, Manifest, RemoteUpload};

#[derive(Debug, Serialize)]
pub struct VersionDto {
    pub id: String,
    pub source_id: String,
    pub source_name: String,
    pub label: Option<String>,
    pub status: String,
    pub dir: String,
    pub size_bytes: i64,
    pub artifact_count: i64,
    pub checksum: Option<String>,
    pub remote: Option<RemoteUpload>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

impl From<BackupVersion> for VersionDto {
    fn from(version: BackupVersion) -> Self {
        Self {
            id: version.id.to_string(),
            source_id: version.source_id.to_string(),
            source_name: version.source_name,
            label: version.label,
            status: version.status.as_str().to_string(),
            dir: version.dir,
            size_bytes: version.size_bytes,
            artifact_count: version.artifact_count,
            checksum: version.checksum,
            remote: version.remote,
            error: version.error,
            created_at: version.created_at,
            completed_at: version.completed_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct VersionDetailDto {
    #[serde(flatten)]
    pub version: VersionDto,
    pub manifest: Option<Manifest>,
}

#[derive(Debug, Serialize)]
pub struct BackupResponse {
    pub version: VersionDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct CreateBackupRequest {
    pub label: Option<String>,
    /// Defaults to true. A no-op when no Keystone target is configured.
    pub upload: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct PruneRequest {
    pub keep: Option<usize>,
    pub older_than_days: Option<u64>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Deserialize)]
pub struct VersionsQuery {
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_limit() -> usize {
    50
}
