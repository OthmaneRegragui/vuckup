use std::time::Instant;

use chrono::Utc;
use tracing::{info, warn};
use uuid::Uuid;

use crate::engines::{self, DumpContext};
use crate::error::{AppError, AppResult};
use crate::models::{
    BackupVersion, EngineKind, Manifest, ManifestSource, ManifestVersion, RemoteUpload, Source,
    VersionStatus,
};
use crate::store::secrets::accounts;
use crate::AppState;

use super::versions;

pub struct BackupOutcome {
    pub version: BackupVersion,
    /// Non-fatal problem, e.g. a failed Keystone upload after a successful
    /// local backup.
    pub warning: Option<String>,
}

/// Run a versioned backup for one source.
pub async fn backup_source(
    state: &AppState,
    source: &Source,
    label: Option<String>,
    upload: bool,
) -> AppResult<BackupOutcome> {
    if let Some(label) = &label {
        if label.chars().count() > 200 {
            return Err(AppError::BadRequest(
                "backup label must be at most 200 characters".into(),
            ));
        }
    }

    // One backup at a time keeps disk and network load predictable and avoids
    // two writers racing on the same source.
    let _guard = state.backup_lock.lock().await;

    let id = Uuid::new_v4();
    let created_at = Utc::now();
    let dir = versions::version_dir(&state.settings.backup_root, source, created_at, id);
    std::fs::create_dir_all(&dir)
        .map_err(|e| AppError::Internal(format!("failed to create '{}': {e}", dir.display())))?;

    let version = BackupVersion {
        id,
        source_id: source.id,
        source_name: source.name.clone(),
        label: label.clone(),
        status: VersionStatus::Pending,
        dir: dir.to_string_lossy().to_string(),
        size_bytes: 0,
        artifact_count: 0,
        checksum: None,
        manifest: None,
        remote: None,
        error: None,
        created_at,
        completed_at: None,
    };
    state.store.insert_version(&version)?;

    info!(
        source = %source.name,
        engine = %source.engine,
        version = %id,
        dir = %dir.display(),
        "starting backup"
    );

    let secret = load_db_password(state, source)?;
    if source.engine != EngineKind::Sqlite && secret.is_none() {
        warn!(
            source = %source.name,
            "no stored password; relying on the native tool's own auth (for example .pgpass, \
             peer auth, or ~/.my.cnf)"
        );
    }

    let started = Instant::now();
    let dump = engines::dump(&DumpContext {
        source,
        secret: secret.as_deref().unwrap_or(""),
        out_dir: &dir,
    })
    .await;

    let output = match dump {
        Ok(output) => output,
        Err(err) => {
            let message = err.to_string();
            state.store.fail_version(id, &message)?;
            warn!(source = %source.name, version = %id, error = %message, "backup failed");
            return Err(err);
        }
    };

    let artifacts = versions::artifact_infos(&output.artifacts).await?;
    let checksum = versions::manifest_checksum(&artifacts);
    let size_bytes: i64 = artifacts.iter().map(|a| a.size_bytes).sum();
    let manifest = Manifest {
        format_version: 1,
        version: ManifestVersion {
            id,
            label: label.clone(),
            created_at,
        },
        source: ManifestSource::from(source),
        artifacts,
        tools: output.tools.clone(),
        duration_ms: started.elapsed().as_millis() as u64,
        checksum: checksum.clone(),
    };
    versions::write_manifest(&dir, &manifest)?;
    state.store.complete_version(
        id,
        size_bytes,
        manifest.artifacts.len() as i64,
        &checksum,
        &manifest,
    )?;

    let mut version = state
        .store
        .find_version(id)?
        .ok_or_else(|| AppError::Internal("version disappeared after completion".into()))?;
    version.manifest = Some(manifest);

    info!(
        source = %source.name,
        version = %id,
        size = size_bytes,
        artifacts = version.artifact_count,
        duration_ms = started.elapsed().as_millis(),
        "backup completed"
    );

    let mut warning = None;
    if upload {
        if let Some(resolved) = super::keystone::resolve_keystone(state, source)? {
            let remote = match resolved.bot_key.as_deref() {
                None => {
                    let message = "no Keystone bot key configured for this source or its target";
                    warning = Some(format!(
                        "local backup succeeded, Keystone upload skipped: {message}"
                    ));
                    RemoteUpload::failed(message.to_string())
                }
                Some(bot_key) => {
                    match super::keystone::upload_version(
                        state,
                        source,
                        &resolved.config,
                        bot_key,
                        &version,
                        &output.artifacts,
                    )
                    .await
                    {
                        Ok(files) => {
                            info!(source = %source.name, version = %id, files = files.len(), "uploaded to Keystone");
                            RemoteUpload::uploaded(files)
                        }
                        Err(err) => {
                            warn!(source = %source.name, version = %id, error = %err, "Keystone upload failed");
                            warning = Some(format!(
                                "local backup succeeded, Keystone upload failed: {err}"
                            ));
                            RemoteUpload::failed(err.to_string())
                        }
                    }
                }
            };
            state.store.update_version_remote(id, &remote)?;
            version.remote = Some(remote);
        }
    }

    Ok(BackupOutcome { version, warning })
}

fn load_db_password(state: &AppState, source: &Source) -> AppResult<Option<String>> {
    let account = accounts::db_password(&source.id.to_string());
    state.secrets.get(&account)
}
