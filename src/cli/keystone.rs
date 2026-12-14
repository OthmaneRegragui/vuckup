use crate::error::{AppError, AppResult};
use crate::services::keystone;

use super::args::KeystoneCommand;
use super::common::{load_state, load_version, read_secret, resolve_source};

pub(super) async fn keystone_command(command: KeystoneCommand) -> AppResult<()> {
    let state = load_state().await?;
    match command {
        KeystoneCommand::Test {
            source,
            url,
            bucket,
            bot_key,
        } => {
            let (base_url, bucket, bot_key) = match source {
                Some(needle) => {
                    let source = resolve_source(&state, &needle)?;
                    let resolved =
                        keystone::resolve_keystone(&state, &source)?.ok_or_else(|| {
                            AppError::BadRequest(
                                "no Keystone target configured for this source".into(),
                            )
                        })?;
                    let key = resolved.bot_key.ok_or_else(|| {
                        AppError::BadRequest(
                            "no Keystone bot key configured for this source or target".into(),
                        )
                    })?;
                    (
                        resolved.config.base_url,
                        source.keystone_bucket.unwrap_or_default(),
                        key,
                    )
                }
                None => {
                    let base_url = url.ok_or_else(|| {
                        AppError::BadRequest("--url or a source is required".into())
                    })?;
                    let bucket = bucket.unwrap_or_default();
                    let bot_key = read_secret(bot_key, false, None, "Keystone bot API key: ")?
                        .ok_or_else(|| {
                            AppError::BadRequest(
                                "--bot-key is required when no source is given".into(),
                            )
                        })?;
                    (base_url, bucket, bot_key)
                }
            };
            let message = keystone::test_target(&state.http, &base_url, &bot_key, &bucket).await?;
            println!("ok: {message}");
        }
        KeystoneCommand::Upload { version } => {
            let version = load_version(&state, &version)?;
            let source = state
                .store
                .find_source(version.source_id)?
                .ok_or_else(|| AppError::NotFound("source not found".into()))?;
            let resolved = keystone::resolve_keystone(&state, &source)?.ok_or_else(|| {
                AppError::BadRequest("no Keystone target configured for this source".into())
            })?;
            let bot_key = resolved.bot_key.as_deref().ok_or_else(|| {
                AppError::BadRequest(
                    "no Keystone bot key configured for this source or target".into(),
                )
            })?;
            let files = keystone::upload_stored_version(
                &state,
                &source,
                &resolved.config,
                bot_key,
                &version,
            )
            .await?;
            let remote = crate::models::RemoteUpload::uploaded(files);
            state.store.update_version_remote(version.id, &remote)?;
            println!(
                "uploaded version {} ({} files) to {}/{}",
                version.id,
                remote.files.len(),
                resolved.config.base_url,
                source.keystone_bucket.as_deref().unwrap_or("-")
            );
        }
    }
    Ok(())
}

pub(super) async fn repair() -> AppResult<()> {
    let state = load_state().await?;
    let recovered = state.recover_interrupted()?;
    println!("marked {recovered} interrupted version(s) as failed");
    Ok(())
}
