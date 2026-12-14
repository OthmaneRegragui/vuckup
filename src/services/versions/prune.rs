use chrono::{Duration, Utc};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, Source, VersionStatus};
use crate::store::MetadataStore;

use super::paths::remove_version_dir;

#[derive(Debug, serde::Serialize)]
pub struct PruneReport {
    pub dry_run: bool,
    pub deleted: Vec<Uuid>,
    pub kept: usize,
    pub freed_bytes: i64,
}

/// Delete versions according to a keep-count and/or age cutoff.
///
/// A version is removed when it is both (a) beyond the newest `keep` entries
/// (when set) and (b) older than the cutoff (when set). Pending versions are
/// never pruned, so a running backup cannot be deleted out from under itself.
pub fn prune(
    store: &MetadataStore,
    source: &Source,
    keep: Option<usize>,
    older_than_days: Option<u64>,
    dry_run: bool,
) -> AppResult<PruneReport> {
    if keep.is_none() && older_than_days.is_none() {
        return Err(AppError::BadRequest(
            "prune needs --keep and/or --older-than-days".into(),
        ));
    }

    let versions = store.list_versions(source.id, 1_000_000)?;
    let cutoff = older_than_days.map(|days| Utc::now() - Duration::days(days as i64));

    let mut deleted = Vec::new();
    let mut kept = 0usize;
    let mut freed_bytes = 0i64;

    for (index, version) in versions.iter().enumerate() {
        let pending = version.status == VersionStatus::Pending;
        let beyond_keep = keep.map(|k| index >= k).unwrap_or(true);
        let past_cutoff = cutoff.map(|c| version.created_at < c).unwrap_or(true);

        if pending || !beyond_keep || !past_cutoff {
            kept += 1;
            continue;
        }

        if !dry_run {
            remove_version_dir(version)?;
            store.delete_version(version.id)?;
        }
        freed_bytes += version.size_bytes;
        deleted.push(version.id);
    }

    Ok(PruneReport {
        dry_run,
        deleted,
        kept,
        freed_bytes,
    })
}

/// Delete a single version and its directory.
pub fn delete_one(store: &MetadataStore, version: &BackupVersion) -> AppResult<()> {
    if version.status == VersionStatus::Pending {
        return Err(AppError::Conflict(
            "cannot delete a version while its backup is still running".into(),
        ));
    }
    remove_version_dir(version)?;
    store.delete_version(version.id)?;
    Ok(())
}
