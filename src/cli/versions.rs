use serde_json::json;

use crate::error::AppResult;
use crate::services::versions;

use super::args::{PruneArgs, VersionsArgs};
use super::common::{load_state, load_version, resolve_source};

pub(super) async fn list_versions(args: VersionsArgs) -> AppResult<()> {
    let state = load_state().await?;
    let source = resolve_source(&state, &args.source)?;
    let versions = state
        .store
        .list_versions(source.id, args.limit.clamp(1, 1000))?;
    if versions.is_empty() {
        println!("no versions for '{}'", source.name);
        return Ok(());
    }
    println!(
        "{:<22} {:<38} {:<10} {:>12} {:>4}  LABEL/REMOTE",
        "CREATED", "ID", "STATUS", "BYTES", "ARTS"
    );
    for version in versions {
        let extra = version
            .label
            .clone()
            .or_else(|| {
                version
                    .remote
                    .as_ref()
                    .map(|r| format!("remote: {}", r.status))
            })
            .unwrap_or_default();
        println!(
            "{:<22} {:<38} {:<10} {:>12} {:>4}  {}",
            version.created_at.format("%Y-%m-%d %H:%M:%S"),
            version.id,
            version.status.as_str(),
            version.size_bytes,
            version.artifact_count,
            extra
        );
    }
    Ok(())
}

pub(super) async fn show_version(needle: &str) -> AppResult<()> {
    let state = load_state().await?;
    let version = load_version(&state, needle)?;
    println!("{}", serde_json::to_string_pretty(&version)?);
    Ok(())
}

pub(super) async fn prune(args: PruneArgs) -> AppResult<()> {
    let state = load_state().await?;
    let source = resolve_source(&state, &args.source)?;
    let keep = args.keep.or(state.settings.version_keep);
    let report = versions::prune(
        &state.store,
        &source,
        keep,
        args.older_than_days,
        args.dry_run,
    )?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

pub(super) async fn stat() -> AppResult<()> {
    let state = load_state().await?;
    let stats = json!({
        "sources": state.store.count_sources()?,
        "versions": state.store.count_versions()?,
        "total_bytes": state.store.total_backup_bytes()?,
        "backup_root": state.settings.backup_root.display().to_string(),
    });
    println!("{}", serde_json::to_string_pretty(&stats)?);
    Ok(())
}
