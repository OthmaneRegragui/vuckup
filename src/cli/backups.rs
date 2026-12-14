use crate::error::{AppError, AppResult};
use crate::services::backup;

use super::args::{BackupAllArgs, BackupArgs};
use super::common::{load_state, resolve_source};

pub(super) async fn backup_one(args: BackupArgs) -> AppResult<()> {
    let state = load_state().await?;
    let source = resolve_source(&state, &args.source)?;
    let outcome = backup::backup_source(&state, &source, args.label, !args.no_upload).await?;
    print_backup(&outcome, &source.name);
    Ok(())
}

pub(super) async fn backup_all(args: BackupAllArgs) -> AppResult<()> {
    let state = load_state().await?;
    let sources = state.store.list_sources()?;
    if sources.is_empty() {
        println!("no sources configured");
        return Ok(());
    }
    let mut failures = 0usize;
    for source in sources {
        match backup::backup_source(&state, &source, args.label.clone(), !args.no_upload).await {
            Ok(outcome) => print_backup(&outcome, &source.name),
            Err(err) => {
                failures += 1;
                eprintln!("backup failed for '{}': {err}", source.name);
            }
        }
    }
    if failures > 0 {
        return Err(AppError::Engine(format!("{failures} backup(s) failed")));
    }
    Ok(())
}

fn print_backup(outcome: &backup::BackupOutcome, name: &str) {
    let version = &outcome.version;
    println!(
        "backup completed for '{}': {} ({} artifacts, {} bytes)",
        name, version.id, version.artifact_count, version.size_bytes
    );
    println!("  dir: {}", version.dir);
    if let Some(warning) = &outcome.warning {
        eprintln!("warning: {warning}");
    }
}
