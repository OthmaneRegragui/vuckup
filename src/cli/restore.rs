use crate::error::{AppError, AppResult};
use crate::services::restore;

use super::args::RestoreArgs;
use super::common::{load_state, load_version};

pub(super) async fn restore_version(args: RestoreArgs) -> AppResult<()> {
    let state = load_state().await?;
    let version = load_version(&state, &args.version)?;
    let engine = match args.engine {
        Some(engine) => engine,
        None => state
            .store
            .find_source(version.source_id)?
            .map(|s| s.engine)
            .or_else(|| version.manifest.as_ref().map(|m| m.source.engine))
            .ok_or_else(|| AppError::BadRequest("cannot infer engine; pass --engine".into()))?,
    };
    let report = restore::restore(
        &version,
        engine,
        &args.target,
        args.artifact.as_deref(),
        args.target_password.as_deref(),
        args.yes,
    )
    .await?;
    println!(
        "restored '{}' into '{}' using artifact {}",
        version.id, report.target, report.artifact
    );
    Ok(())
}
