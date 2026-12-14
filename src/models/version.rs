use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{Manifest, RemoteUpload};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionStatus {
    Pending,
    Completed,
    Failed,
}

impl VersionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

impl std::str::FromStr for VersionStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "pending" => Ok(Self::Pending),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            other => Err(format!("unknown version status '{other}'")),
        }
    }
}

/// A backup version row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupVersion {
    pub id: Uuid,
    pub source_id: Uuid,
    pub source_name: String,
    pub label: Option<String>,
    pub status: VersionStatus,
    pub dir: String,
    pub size_bytes: i64,
    pub artifact_count: i64,
    pub checksum: Option<String>,
    pub manifest: Option<Manifest>,
    pub remote: Option<RemoteUpload>,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}
