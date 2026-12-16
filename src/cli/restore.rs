use crate::error::{AppError, AppResult};
use crate::models::EngineKind;
use crate::services::restore::{self, RestoreOptions};
use crate::store::secrets::accounts;

use super::args::RestoreArgs;
use super::common::{load_state, load_version};

pub(super) async fn restore_version(args: RestoreArgs) -> AppResult<()> {
    let state = load_state().await?;
    let version = load_version(&state, &args.version)?;
    let source = state.store.find_source(version.source_id)?;
    let engine = match args.engine {
        Some(engine) => engine,
        None => source
            .as_ref()
            .map(|s| s.engine)
            .or_else(|| version.manifest.as_ref().map(|m| m.source.engine))
            .ok_or_else(|| AppError::BadRequest("cannot infer engine; pass --engine".into()))?,
    };

    let env_password_present = match engine {
        EngineKind::Postgres => std::env::var_os("PGPASSWORD").is_some(),
        EngineKind::Mysql => std::env::var_os("MYSQL_PWD").is_some(),
        EngineKind::Sqlite => true,
    };
    let password = match args.target_password {
        Some(password) => Some(password),
        None if env_password_present => None,
        None => state
            .secrets
            .get(&accounts::db_password(&version.source_id.to_string()))?,
    };
    let sslmode = args.sslmode.or_else(|| {
        source
            .as_ref()
            .and_then(|source| source.options.sslmode.clone())
    });

    let report = restore::restore_with_options(
        &version,
        engine,
        RestoreOptions {
            target: args.target,
            host: args.host,
            port: args.port,
            username: args.username,
            password,
            sslmode,
        },
        args.artifact.as_deref(),
        args.yes,
    )
    .await?;
    println!(
        "restored '{}' into '{}' using artifact {}",
        version.id, report.target, report.artifact
    );
    Ok(())
}
