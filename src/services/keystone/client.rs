use std::path::Path;

use reqwest::multipart::{Form, Part};
use reqwest::{Client, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::error::{AppError, AppResult};

/// Minimal client for Keystone's bot-only API (`/api/bot/*`).
pub struct KeystoneClient {
    http: Client,
    base_url: String,
    bot_key: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct KbBucket {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub can_upload: bool,
    #[serde(default)]
    pub can_download: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct FolderResolve {
    folder_id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct FolderCreated {
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct FolderContent {
    #[serde(default)]
    folders: Vec<FolderEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct FolderEntry {
    id: String,
    name: String,
}

#[derive(Debug, Clone, Deserialize)]
struct UploadResponse {
    file: UploadedFile,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UploadedFile {
    pub id: String,
    pub name: String,
}

impl KeystoneClient {
    pub fn new(http: Client, base_url: &str, bot_key: &str) -> Self {
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            bot_key: bot_key.to_string(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    pub async fn list_buckets(&self) -> AppResult<Vec<KbBucket>> {
        let response = self
            .http
            .get(self.url("/api/bot/buckets"))
            .bearer_auth(&self.bot_key)
            .send()
            .await
            .map_err(|err| self.transport_error(err))?;
        self.parse(response, "GET", "/api/bot/buckets").await
    }

    pub async fn resolve_folder(&self, bucket_id: &str, path: &str) -> AppResult<Option<String>> {
        let response = self
            .http
            .get(self.url("/api/bot/folders/resolve"))
            .bearer_auth(&self.bot_key)
            .query(&[("bucket_id", bucket_id), ("path", path)])
            .send()
            .await
            .map_err(|err| self.transport_error(err))?;

        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(AppError::Keystone(format!(
                "could not resolve folder '{path}' (HTTP {status}): {}",
                truncate(&body)
            )));
        }

        let dto: FolderResolve = response
            .json()
            .await
            .map_err(|e| AppError::Keystone(format!("invalid folder response: {e}")))?;
        // The bucket root is represented as the nil UUID.
        let is_root = uuid::Uuid::parse_str(&dto.folder_id)
            .map(|id| id.is_nil())
            .unwrap_or(false);
        Ok(if is_root { None } else { Some(dto.folder_id) })
    }

    /// Create a folder. Returns `Ok(None)` when Keystone answers 409: the name
    /// is already taken at that location (for example by a folder sitting in
    /// the bucket's trash, which `resolve` no longer reports).
    pub async fn create_folder(
        &self,
        bucket_name: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> AppResult<Option<String>> {
        let body = serde_json::json!({
            "name": name,
            "bucket_name": bucket_name,
            "parent_id": parent_id,
        });
        let response = self
            .http
            .post(self.url("/api/bot/folders"))
            .bearer_auth(&self.bot_key)
            .json(&body)
            .send()
            .await
            .map_err(|err| self.transport_error(err))?;
        if response.status() == StatusCode::CONFLICT {
            return Ok(None);
        }
        let dto: FolderCreated = self.parse(response, "POST", "/api/bot/folders").await?;
        Ok(Some(dto.id))
    }

    /// Find a direct child folder by name.
    async fn find_child_folder(
        &self,
        bucket_name: &str,
        parent_id: Option<&str>,
        name: &str,
    ) -> AppResult<Option<String>> {
        let mut request = self
            .http
            .get(self.url("/api/bot/folders"))
            .bearer_auth(&self.bot_key)
            .query(&[("bucket", bucket_name)]);
        if let Some(parent_id) = parent_id {
            request = request.query(&[("folder_id", parent_id)]);
        }
        let response = request
            .send()
            .await
            .map_err(|err| self.transport_error(err))?;
        let content: FolderContent = self.parse(response, "GET", "/api/bot/folders").await?;
        Ok(content
            .folders
            .into_iter()
            .find(|folder| folder.name == name)
            .map(|folder| folder.id))
    }

    /// Ensure a nested folder chain exists, returning the deepest folder id
    /// (or `None` for the bucket root).
    pub async fn ensure_folder(
        &self,
        bucket_name: &str,
        bucket_id: &str,
        segments: &[String],
    ) -> AppResult<Option<String>> {
        if segments.is_empty() {
            return Ok(None);
        }

        let full_path = format!("/{}", segments.join("/"));
        if let Some(id) = self.resolve_folder(bucket_id, &full_path).await? {
            return Ok(Some(id));
        }

        let mut parent: Option<String> = None;
        let mut current = String::new();
        for segment in segments {
            current.push('/');
            current.push_str(segment);
            if let Some(id) = self.resolve_folder(bucket_id, &current).await? {
                parent = Some(id);
                continue;
            }
            let id = match self
                .create_folder(bucket_name, segment, parent.as_deref())
                .await?
            {
                Some(id) => id,
                None => {
                    // Either another writer won the race, or Keystone still has
                    // a (trashed) folder with this name in the same place.
                    self.find_child_folder(bucket_name, parent.as_deref(), segment)
                        .await?
                        .ok_or_else(|| {
                            AppError::Keystone(format!(
                                "Keystone already has a folder named '{segment}' at this \
                                 location, but it is not accessible — it is probably in the \
                                 bucket's trash. Empty the trash for bucket '{bucket_name}' or \
                                 choose a different backup folder for this source."
                            ))
                        })?
                }
            };
            parent = Some(id);
        }
        Ok(parent)
    }

    pub async fn upload_file(
        &self,
        bucket: &str,
        folder_id: Option<&str>,
        path: &Path,
        name: &str,
    ) -> AppResult<UploadedFile> {
        let file = tokio::fs::File::open(path).await.map_err(|e| {
            AppError::Keystone(format!(
                "failed to open '{}' for upload: {e}",
                path.display()
            ))
        })?;
        let length = file
            .metadata()
            .await
            .map_err(|e| AppError::Keystone(format!("failed to stat upload file: {e}")))?
            .len();
        let stream = tokio_util::io::ReaderStream::new(file);
        let body = reqwest::Body::wrap_stream(stream);
        let mime = mime_guess::from_path(name)
            .first_raw()
            .unwrap_or("application/octet-stream");
        let part = Part::stream_with_length(body, length)
            .file_name(name.to_string())
            .mime_str(mime)
            .map_err(|e| AppError::Keystone(format!("invalid MIME type: {e}")))?;

        let mut form = Form::new()
            .part("file", part)
            .text("bucket", bucket.to_string())
            .text("on_conflict", "overwrite".to_string());
        if let Some(folder_id) = folder_id {
            form = form.text("folder_id", folder_id.to_string());
        }

        let response = self
            .http
            .post(self.url("/api/bot/files"))
            .bearer_auth(&self.bot_key)
            .multipart(form)
            .send()
            .await
            .map_err(|err| self.transport_error(err))?;
        let uploaded: UploadResponse = self.parse(response, "POST", "/api/bot/files").await?;
        Ok(uploaded.file)
    }

    /// Turn a transport failure into a message that points at the actual
    /// problem (unreachable host, timeout) instead of reqwest's generic text.
    fn transport_error(&self, err: reqwest::Error) -> AppError {
        if err.is_connect() {
            return AppError::Keystone(format!(
                "could not connect to Keystone at {}: the host did not accept the \
                 connection. Check the base URL and that Keystone is running; inside \
                 Docker, localhost refers to the vuckup container, so use \
                 host.docker.internal or the Keystone service name.",
                self.base_url
            ));
        }
        if err.is_timeout() {
            return AppError::Keystone(format!(
                "Keystone at {} did not respond in time",
                self.base_url
            ));
        }
        AppError::Keystone(format!(
            "Keystone request to {} failed: {err}",
            self.base_url
        ))
    }

    async fn parse<T: DeserializeOwned>(
        &self,
        response: reqwest::Response,
        method: &str,
        path: &str,
    ) -> AppResult<T> {
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(AppError::Keystone(format!(
                "{method} {path} failed with HTTP {status}: {}",
                truncate(&body)
            )));
        }
        serde_json::from_str::<T>(&body).map_err(|e| {
            AppError::Keystone(format!(
                "{method} {path} returned invalid JSON: {e}: {}",
                truncate(&body)
            ))
        })
    }
}

fn truncate(body: &str) -> String {
    const MAX: usize = 600;
    if body.chars().count() <= MAX {
        body.to_string()
    } else {
        let truncated: String = body.chars().take(MAX).collect();
        format!("{truncated}…")
    }
}
