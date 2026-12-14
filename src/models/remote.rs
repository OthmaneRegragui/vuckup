use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Result of uploading a version's artifacts to a Keystone bucket.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteUpload {
    pub status: String,
    pub uploaded_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub files: Vec<RemoteFile>,
    pub error: Option<String>,
}

impl RemoteUpload {
    pub fn uploaded(files: Vec<RemoteFile>) -> Self {
        Self {
            status: "uploaded".to_string(),
            uploaded_at: Some(Utc::now()),
            files,
            error: None,
        }
    }

    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            status: "failed".to_string(),
            uploaded_at: None,
            files: Vec::new(),
            error: Some(error.into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteFile {
    pub artifact: String,
    pub keystone_file_id: Option<String>,
    pub keystone_name: Option<String>,
    pub folder_path: String,
}
