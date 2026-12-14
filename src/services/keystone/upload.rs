use std::path::Path;

use crate::engines::Artifact;
use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, KeystoneConfig, RemoteFile, Source};
use crate::AppState;

use super::client::KeystoneClient;
use super::folder::normalize_folder;
use crate::services::versions::slugify;

/// Upload every artifact of a freshly completed dump.
pub async fn upload_version(
    state: &AppState,
    source: &Source,
    target: &KeystoneConfig,
    bot_key: &str,
    version: &BackupVersion,
    artifacts: &[Artifact],
) -> AppResult<Vec<RemoteFile>> {
    upload_artifact_list(state, source, target, bot_key, version, artifacts).await
}

/// Upload a version that is already stored on disk, using the artifact list
/// from its manifest.
pub async fn upload_stored_version(
    state: &AppState,
    source: &Source,
    target: &KeystoneConfig,
    bot_key: &str,
    version: &BackupVersion,
) -> AppResult<Vec<RemoteFile>> {
    let manifest = version
        .manifest
        .as_ref()
        .ok_or_else(|| AppError::BadRequest("version has no manifest; nothing to upload".into()))?;
    let dir = Path::new(&version.dir);
    let artifacts: Vec<Artifact> = manifest
        .artifacts
        .iter()
        .map(|info| Artifact {
            name: info.name.clone(),
            kind: info.kind.clone(),
            path: dir.join(&info.name),
        })
        .collect();
    upload_artifact_list(state, source, target, bot_key, version, &artifacts).await
}

async fn upload_artifact_list(
    state: &AppState,
    source: &Source,
    target: &KeystoneConfig,
    bot_key: &str,
    version: &BackupVersion,
    artifacts: &[Artifact],
) -> AppResult<Vec<RemoteFile>> {
    if target.base_url.trim().is_empty() {
        return Err(AppError::Keystone("Keystone base URL is empty".into()));
    }
    let bucket_name = source
        .keystone_bucket
        .as_deref()
        .map(str::trim)
        .filter(|bucket| !bucket.is_empty())
        .ok_or_else(|| {
            AppError::Keystone(
                "this source has no Keystone bucket selected; choose one in the source settings"
                    .into(),
            )
        })?;

    let client = KeystoneClient::new(state.http.clone(), &target.base_url, bot_key);

    let buckets = client.list_buckets().await?;
    let bucket = buckets
        .iter()
        .find(|b| b.name == bucket_name)
        .ok_or_else(|| {
            AppError::Keystone(format!(
                "bot cannot access bucket '{}' (available: {})",
                bucket_name,
                buckets
                    .iter()
                    .map(|b| b.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
    if !bucket.can_upload {
        return Err(AppError::Keystone(format!(
            "bot lacks upload permission on bucket '{}'",
            bucket_name
        )));
    }

    let segments = version_segments(source, &version.dir)?;

    let folder_id = client
        .ensure_folder(&bucket.name, &bucket.id, &segments)
        .await?;
    let folder_path = format!("/{}", segments.join("/"));

    let mut uploaded = Vec::with_capacity(artifacts.len() + 1);
    for artifact in artifacts {
        if !artifact.path.is_file() {
            return Err(AppError::Keystone(format!(
                "artifact '{}' is missing from '{}'",
                artifact.name, version.dir
            )));
        }
        let file = client
            .upload_file(
                &bucket.name,
                folder_id.as_deref(),
                &artifact.path,
                &artifact.name,
            )
            .await?;
        uploaded.push(RemoteFile {
            artifact: artifact.name.clone(),
            keystone_file_id: Some(file.id),
            keystone_name: Some(file.name),
            folder_path: folder_path.clone(),
        });
    }

    if target.upload_manifest {
        let manifest = Path::new(&version.dir).join("manifest.json");
        if manifest.is_file() {
            let file = client
                .upload_file(
                    &bucket.name,
                    folder_id.as_deref(),
                    &manifest,
                    "manifest.json",
                )
                .await?;
            uploaded.push(RemoteFile {
                artifact: "manifest.json".to_string(),
                keystone_file_id: Some(file.id),
                keystone_name: Some(file.name),
                folder_path,
            });
        }
    }

    Ok(uploaded)
}

pub(super) fn validate_segment(segment: &str) -> AppResult<()> {
    if segment.is_empty()
        || segment == "."
        || segment == ".."
        || segment.contains('/')
        || segment.contains('\\')
        || segment.chars().count() > 255
    {
        return Err(AppError::BadRequest(format!(
            "invalid Keystone folder segment '{segment}'"
        )));
    }
    Ok(())
}

/// Build the folder chain for one upload: `<backup folder>/<version-dir>`.
/// The backup folder mirrors the local layout — the source's `backup_dir`, or
/// a slug of its name — so a bucket holds the same structure as the backup
/// root.
fn version_segments(source: &Source, version_dir: &str) -> AppResult<Vec<String>> {
    let folder =
        normalize_folder(source.backup_dir.clone())?.unwrap_or_else(|| slugify(&source.name));
    let mut segments: Vec<String> = folder.split('/').map(str::to_string).collect();
    for segment in &segments {
        validate_segment(segment)?;
    }

    let version_name = Path::new(version_dir)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| AppError::Internal("version directory has no name".into()))?
        .to_string();
    validate_segment(&version_name)?;
    segments.push(version_name);
    Ok(segments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EngineKind, SourceDraft, SourceOptions};

    fn source(name: &str, backup_dir: Option<&str>) -> Source {
        Source::new(SourceDraft {
            name: name.into(),
            engine: EngineKind::Sqlite,
            host: None,
            port: None,
            database: "/tmp/demo.db".into(),
            username: None,
            options: SourceOptions::default(),
            backup_dir: backup_dir.map(str::to_string),
            keystone: None,
            keystone_target_id: None,
            keystone_bucket: None,
        })
    }

    #[test]
    fn rejects_unsafe_folder_segments() {
        assert!(validate_segment("backups").is_ok());
        assert!(validate_segment("").is_err());
        assert!(validate_segment("..").is_err());
        assert!(validate_segment("a/b").is_err());
        assert!(validate_segment("a\\b").is_err());
        assert!(validate_segment(&"x".repeat(300)).is_err());
    }

    #[test]
    fn upload_folder_mirrors_the_local_backup_folder() {
        let custom = source("prod-postgres", Some("database1"));
        let segments =
            version_segments(&custom, "/root/test-classicmodels/2026-12-14-10-12-50").unwrap();
        assert_eq!(segments, vec!["database1", "2026-12-14-10-12-50"]);

        let nested = source("db", Some("backups/prod"));
        let segments = version_segments(&nested, "/tmp/2026-12-14-10-12-50").unwrap();
        assert_eq!(segments, vec!["backups", "prod", "2026-12-14-10-12-50"]);

        let default = source("My App", None);
        let segments = version_segments(&default, "/tmp/2026-12-14-10-12-50").unwrap();
        assert_eq!(segments, vec!["my-app", "2026-12-14-10-12-50"]);
    }
}
