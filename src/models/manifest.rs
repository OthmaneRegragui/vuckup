use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{EngineKind, Source};

/// One artifact produced by an engine dump.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactInfo {
    pub name: String,
    pub kind: String,
    pub size_bytes: i64,
    pub blake3: String,
}

/// Stored manifest for a version. Written to `manifest.json` inside the
/// version directory and mirrored into the metadata database for fast reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub format_version: u32,
    pub version: ManifestVersion,
    pub source: ManifestSource,
    pub artifacts: Vec<ArtifactInfo>,
    pub tools: Vec<String>,
    pub duration_ms: u64,
    pub checksum: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestVersion {
    pub id: Uuid,
    pub label: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestSource {
    pub id: Uuid,
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    pub username: Option<String>,
}

impl From<&Source> for ManifestSource {
    fn from(source: &Source) -> Self {
        Self {
            id: source.id,
            name: source.name.clone(),
            engine: source.engine,
            host: source.host.clone(),
            port: source.effective_port(),
            database: source.database.clone(),
            username: source.username.clone(),
        }
    }
}
