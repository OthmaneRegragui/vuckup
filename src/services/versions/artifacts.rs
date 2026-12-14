use std::path::{Component, Path, PathBuf};

use tokio::io::AsyncReadExt;

use crate::engines::Artifact;
use crate::error::{AppError, AppResult};
use crate::models::{ArtifactInfo, BackupVersion, Manifest};

/// Hash every artifact and return metadata for the manifest.
pub async fn artifact_infos(artifacts: &[Artifact]) -> AppResult<Vec<ArtifactInfo>> {
    let mut infos = Vec::with_capacity(artifacts.len());
    for artifact in artifacts {
        let (size_bytes, blake3) = hash_file(&artifact.path).await?;
        infos.push(ArtifactInfo {
            name: artifact.name.clone(),
            kind: artifact.kind.clone(),
            size_bytes: size_bytes as i64,
            blake3,
        });
    }
    Ok(infos)
}

async fn hash_file(path: &Path) -> AppResult<(u64, String)> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| AppError::Internal(format!("failed to open '{}': {e}", path.display())))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((total, hasher.finalize().to_hex().to_string()))
}

/// Stable checksum over `name\0blake3\n` for every artifact.
pub fn manifest_checksum(artifacts: &[ArtifactInfo]) -> String {
    let mut sorted: Vec<&ArtifactInfo> = artifacts.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut hasher = blake3::Hasher::new();
    for artifact in sorted {
        hasher.update(artifact.name.as_bytes());
        hasher.update(&[0]);
        hasher.update(artifact.blake3.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

pub fn write_manifest(dir: &Path, manifest: &Manifest) -> AppResult<PathBuf> {
    let path = dir.join("manifest.json");
    let pretty = serde_json::to_vec_pretty(manifest)?;
    std::fs::write(&path, pretty)?;
    Ok(path)
}

/// Resolve an artifact name to a path inside the version directory, rejecting
/// separators, traversal, and names not listed in the manifest.
pub fn artifact_path(version: &BackupVersion, name: &str) -> AppResult<PathBuf> {
    let path = Path::new(name);
    let mut components = path.components();
    let only = components.next();
    if components.next().is_some() {
        return Err(AppError::BadRequest("invalid artifact name".into()));
    }
    match only {
        Some(Component::Normal(_)) if !name.is_empty() && name != ".." && name != "." => {}
        _ => return Err(AppError::BadRequest("invalid artifact name".into())),
    }

    let listed = version
        .manifest
        .as_ref()
        .map(|m| m.artifacts.iter().any(|a| a.name == name))
        .unwrap_or(false);
    if !listed && name != "manifest.json" {
        return Err(AppError::NotFound(format!("artifact '{name}' not found")));
    }

    let path = PathBuf::from(&version.dir).join(name);
    if !path.is_file() {
        return Err(AppError::NotFound(format!(
            "artifact '{name}' is missing on disk"
        )));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    #[test]
    fn checksum_is_order_independent() {
        let a = ArtifactInfo {
            name: "a.sql".into(),
            kind: "x".into(),
            size_bytes: 1,
            blake3: "aa".into(),
        };
        let b = ArtifactInfo {
            name: "b.sql".into(),
            kind: "x".into(),
            size_bytes: 1,
            blake3: "bb".into(),
        };
        assert_eq!(
            manifest_checksum(&[a.clone(), b.clone()]),
            manifest_checksum(&[b, a])
        );
    }

    #[test]
    fn artifact_names_cannot_escape_the_version_dir() {
        let now = Utc::now();
        let version = BackupVersion {
            id: Uuid::new_v4(),
            source_id: Uuid::new_v4(),
            source_name: "s".into(),
            label: None,
            status: crate::models::VersionStatus::Completed,
            dir: "/tmp/version".into(),
            size_bytes: 0,
            artifact_count: 0,
            checksum: None,
            manifest: None,
            remote: None,
            error: None,
            created_at: now,
            completed_at: None,
        };
        assert!(artifact_path(&version, "../etc/passwd").is_err());
        assert!(artifact_path(&version, "/etc/passwd").is_err());
        assert!(artifact_path(&version, "sub/file.sql").is_err());
    }
}
