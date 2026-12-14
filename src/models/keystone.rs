use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Inline Keystone server stored on one source (the CLI's `--keystone-url`).
/// The bucket is chosen on the source itself and the bot key lives in the
/// secret store, so only the server location is kept here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeystoneConfig {
    pub base_url: String,
    /// Upload `manifest.json` alongside the dump artifacts.
    #[serde(default = "default_true")]
    pub upload_manifest: bool,
}

/// A saved Keystone server managed from **Settings**. Sources reference one by
/// id; exactly one target may be marked as the deployment default.
///
/// Neither the bucket nor the folder is part of a server: the source chooses
/// both, so the same server can receive several databases in different places.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeystoneTarget {
    pub id: Uuid,
    pub name: String,
    pub base_url: String,
    #[serde(default = "default_true")]
    pub upload_manifest: bool,
    #[serde(default)]
    pub is_default: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Deployment-wide Keystone defaults, edited from the web UI before named
/// targets existed. Only read while migrating an old database.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeystoneDefaults {
    pub base_url: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default = "default_true")]
    pub upload_manifest: bool,
}

pub fn default_true() -> bool {
    true
}

impl KeystoneConfig {
    pub fn normalized_base_url(&self) -> String {
        self.base_url.trim_end_matches('/').to_string()
    }
}

impl KeystoneTarget {
    /// Connection settings to use when uploading through this server.
    pub fn as_config(&self) -> KeystoneConfig {
        KeystoneConfig {
            base_url: self.base_url.clone(),
            upload_manifest: self.upload_manifest,
        }
    }

    pub fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        upload_manifest: bool,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            base_url: base_url.into(),
            upload_manifest,
            is_default: false,
            created_at: now,
            updated_at: now,
        }
    }
}
