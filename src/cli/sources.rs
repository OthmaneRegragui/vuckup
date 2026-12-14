use serde_json::json;

use crate::engines;
use crate::error::{AppError, AppResult};
use crate::models::{
    EngineKind, Frequency, KeystoneConfig, Schedule, Source, SourceDraft, SourceOptions,
    VersionStatus,
};
use crate::services::{schedule as scheduling, versions};
use crate::store::secrets::accounts;
use crate::AppState;

use super::args::{
    AddSourceArgs, ScheduleFrequency, SetKeystoneArgs, SetScheduleArgs, SourceCommand,
};
use super::common::{load_state, read_secret, resolve_source, validate_name};

pub(super) async fn source_command(command: SourceCommand) -> AppResult<()> {
    let state = load_state().await?;
    match command {
        SourceCommand::Add(args) => add_source(&state, args).await,
        SourceCommand::List => list_sources(&state).await,
        SourceCommand::Show { source } => show_source(&state, &source).await,
        SourceCommand::Remove {
            source,
            keep_versions,
        } => remove_source(&state, &source, keep_versions).await,
        SourceCommand::Test { source } => test_source(&state, &source).await,
        SourceCommand::SetPassword { source, stdin } => set_password(&state, &source, stdin).await,
        SourceCommand::SetKeystone(args) => set_keystone(&state, args).await,
        SourceCommand::SetBackupDir { source, dir } => set_backup_dir(&state, &source, &dir).await,
        SourceCommand::Schedule(args) => set_schedule(&state, args).await,
    }
}

async fn add_source(state: &AppState, args: AddSourceArgs) -> AppResult<()> {
    validate_name(&args.name)?;
    if args.engine == EngineKind::Sqlite && !std::path::Path::new(&args.database).is_file() {
        return Err(AppError::BadRequest(format!(
            "SQLite database '{}' does not exist",
            args.database
        )));
    }

    let password = read_secret(
        args.password,
        args.password_stdin,
        Some("VUCKUP_DB_PASSWORD"),
        "Database password (empty uses native auth): ",
    )?;
    let bot_key = read_secret(
        args.keystone_bot_key,
        args.keystone_bot_key_stdin,
        None,
        "Keystone bot API key: ",
    )?;

    let options = SourceOptions {
        sslmode: args.sslmode.clone(),
        mysql_tls: args.mysql_tls.clone(),
        include_globals: args.include_globals,
        sqlite_snapshot: args.sqlite_snapshot,
        extra_args: args.extra_args,
        timeout_secs: args.timeout_secs,
    };
    if args.engine == EngineKind::Mysql {
        engines::mysql::TlsMode::from_options(&options)?;
    }

    let mut source = Source::new(SourceDraft {
        name: args.name.trim().to_string(),
        engine: args.engine,
        host: args.host,
        port: args.port,
        database: args.database.trim().to_string(),
        username: args.username,
        options,
        backup_dir: versions::normalize_backup_dir(args.backup_dir)?,
        keystone: None,
        keystone_target_id: None,
        keystone_bucket: None,
    });

    if let Some(url) = args.keystone_url {
        let bucket = args.keystone_bucket.ok_or_else(|| {
            AppError::BadRequest("--keystone-bucket is required with --keystone-url".into())
        })?;
        source.keystone = Some(KeystoneConfig {
            base_url: url.trim_end_matches('/').to_string(),
            upload_manifest: true,
        });
        source.keystone_bucket = Some(bucket.trim().to_string());
    }

    state.store.insert_source(&source)?;
    let id = source.id.to_string();
    if let Some(password) = password {
        state.secrets.set(&accounts::db_password(&id), &password)?;
    }
    if let Some(bot_key) = bot_key {
        state
            .secrets
            .set(&accounts::keystone_bot_key(&id), &bot_key)?;
    }

    println!("source '{}' added ({})", source.name, source.id);
    Ok(())
}

async fn list_sources(state: &AppState) -> AppResult<()> {
    let sources = state.store.list_sources()?;
    if sources.is_empty() {
        println!("no sources configured");
        return Ok(());
    }
    let counts = state.store.source_version_counts()?;
    println!(
        "{:<24} {:<9} {:<34} {:>8}  KEYSTONE",
        "NAME", "ENGINE", "ENDPOINT", "VERSIONS"
    );
    for source in sources {
        println!(
            "{:<24} {:<9} {:<34} {:>8}  {}",
            source.name,
            source.engine.as_str(),
            source.endpoint(),
            counts.get(&source.id).copied().unwrap_or(0),
            source
                .keystone
                .as_ref()
                .map(|k| {
                    format!(
                        "{} / {}",
                        k.base_url,
                        source.keystone_bucket.as_deref().unwrap_or("-")
                    )
                })
                .unwrap_or_else(|| {
                    source
                        .keystone_bucket
                        .as_deref()
                        .map(|bucket| format!("default server / {bucket}"))
                        .unwrap_or_else(|| "-".to_string())
                })
        );
    }
    Ok(())
}

async fn show_source(state: &AppState, needle: &str) -> AppResult<()> {
    let source = resolve_source(state, needle)?;
    let has_password = state
        .secrets
        .has(&accounts::db_password(&source.id.to_string()));
    let has_bot_key = state
        .secrets
        .has(&accounts::keystone_bot_key(&source.id.to_string()));
    let value = json!({
        "id": source.id,
        "name": source.name,
        "engine": source.engine,
        "host": source.host,
        "port": source.effective_port(),
        "database": source.database,
        "username": source.username,
        "options": source.options,
        "backup_dir": source.backup_dir,
        "keystone_target_id": source.keystone_target_id,
        "keystone_bucket": source.keystone_bucket,
        "schedule": source.schedule,
        "next_backup_at": source.next_backup_at,
        "keystone": source.keystone.map(|k| json!({
            "base_url": k.base_url,
            "upload_manifest": k.upload_manifest,
            "has_bot_key": has_bot_key,
        })),
        "has_password": has_password,
        "created_at": source.created_at,
        "updated_at": source.updated_at,
    });
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

async fn remove_source(state: &AppState, needle: &str, keep_versions: bool) -> AppResult<()> {
    let source = resolve_source(state, needle)?;
    let all = state.store.list_versions(source.id, 1_000_000)?;
    if !keep_versions {
        if all.iter().any(|v| v.status == VersionStatus::Pending) {
            return Err(AppError::Conflict(
                "a backup is still running for this source".into(),
            ));
        }
        for version in &all {
            versions::remove_version_dir(version)?;
        }
        versions::remove_empty_source_root(&state.settings.backup_root, &source);
    }
    state.store.delete_source(source.id)?;
    state
        .secrets
        .delete(&accounts::db_password(&source.id.to_string()))?;
    state
        .secrets
        .delete(&accounts::keystone_bot_key(&source.id.to_string()))?;
    println!(
        "source '{}' removed{}{}",
        source.name,
        if keep_versions {
            " (versions kept on disk)"
        } else {
            ""
        },
        if keep_versions {
            format!(" — {} version(s) remain", all.len())
        } else {
            String::new()
        }
    );
    Ok(())
}

async fn test_source(state: &AppState, needle: &str) -> AppResult<()> {
    let source = resolve_source(state, needle)?;
    let secret = state
        .secrets
        .get(&accounts::db_password(&source.id.to_string()))?
        .unwrap_or_default();
    let message = engines::probe(&source, &secret).await?;
    println!("ok: {message}");
    Ok(())
}

async fn set_password(state: &AppState, needle: &str, stdin: bool) -> AppResult<()> {
    let source = resolve_source(state, needle)?;
    let password = read_secret(
        None,
        stdin,
        Some("VUCKUP_DB_PASSWORD"),
        "New database password: ",
    )?
    .ok_or_else(|| AppError::BadRequest("no password supplied".into()))?;
    state
        .secrets
        .set(&accounts::db_password(&source.id.to_string()), &password)?;
    println!("password updated for '{}'", source.name);
    Ok(())
}

async fn set_keystone(state: &AppState, args: SetKeystoneArgs) -> AppResult<()> {
    let mut source = resolve_source(state, &args.source)?;
    let account = accounts::keystone_bot_key(&source.id.to_string());

    if args.clear {
        source.keystone = None;
        source.keystone_bucket = None;
        state.secrets.delete(&account)?;
        source.updated_at = chrono::Utc::now();
        state.store.update_source(&source)?;
        println!("Keystone target removed from '{}'", source.name);
        return Ok(());
    }

    let existing = source.keystone.clone();
    let url = args
        .url
        .or_else(|| existing.as_ref().map(|k| k.base_url.clone()))
        .ok_or_else(|| AppError::BadRequest("--url is required".into()))?;
    let bucket = args
        .bucket
        .or_else(|| source.keystone_bucket.clone())
        .ok_or_else(|| AppError::BadRequest("--bucket is required".into()))?;
    let upload_manifest = !args.no_manifest;

    let bot_key = read_secret(
        args.bot_key,
        args.bot_key_stdin,
        None,
        "Keystone bot API key: ",
    )?;
    if let Some(bot_key) = bot_key {
        state.secrets.set(&account, &bot_key)?;
    }

    source.keystone_bucket = Some(bucket.trim().to_string());
    source.keystone = Some(KeystoneConfig {
        base_url: url.trim_end_matches('/').to_string(),
        upload_manifest,
    });
    source.updated_at = chrono::Utc::now();
    state.store.update_source(&source)?;
    println!("Keystone target updated for '{}'", source.name);
    Ok(())
}

async fn set_backup_dir(state: &AppState, needle: &str, dir: &str) -> AppResult<()> {
    let mut source = resolve_source(state, needle)?;
    source.backup_dir = versions::normalize_backup_dir(Some(dir.to_string()))?;
    source.updated_at = chrono::Utc::now();
    state.store.update_source(&source)?;
    println!(
        "backup directory for '{}' {}",
        source.name,
        source
            .backup_dir
            .as_deref()
            .map(|d| format!("set to {d}"))
            .unwrap_or_else(|| "reset to the default".to_string())
    );
    Ok(())
}

async fn set_schedule(state: &AppState, args: SetScheduleArgs) -> AppResult<()> {
    let mut source = resolve_source(state, &args.source)?;

    if args.disable {
        source.schedule = None;
        source.next_backup_at = None;
        source.updated_at = chrono::Utc::now();
        state.store.update_source(&source)?;
        println!("automatic backups disabled for '{}'", source.name);
        return Ok(());
    }

    let current = source.schedule.clone();
    let frequency = match args.frequency {
        Some(ScheduleFrequency::Daily) => Frequency::Daily,
        Some(ScheduleFrequency::Weekly) => Frequency::Weekly,
        Some(ScheduleFrequency::Monthly) => Frequency::Monthly,
        None => current
            .as_ref()
            .map(|schedule| schedule.frequency)
            .ok_or_else(|| {
                AppError::BadRequest(
                    "--frequency is required the first time a source gets a schedule".into(),
                )
            })?,
    };
    let rule = Schedule {
        frequency,
        weekday: args
            .weekday
            .or_else(|| current.as_ref().and_then(|schedule| schedule.weekday)),
        day: args
            .day
            .or_else(|| current.as_ref().and_then(|schedule| schedule.day)),
        time: args
            .time
            .or_else(|| current.as_ref().map(|schedule| schedule.time.clone()))
            .unwrap_or_else(|| "03:00".to_string()),
        timezone: args
            .timezone
            .or_else(|| current.as_ref().map(|schedule| schedule.timezone.clone()))
            .unwrap_or_else(|| "UTC".to_string()),
    };
    let rule = scheduling::normalize(rule)?;
    let next = scheduling::next_run(&rule, chrono::Utc::now())?;

    source.schedule = Some(rule);
    source.next_backup_at = Some(next);
    source.updated_at = chrono::Utc::now();
    state.store.update_source(&source)?;
    println!(
        "automatic backups for '{}': {} ({})",
        source.name,
        source
            .schedule
            .as_ref()
            .map(Schedule::describe)
            .unwrap_or_default(),
        next.to_rfc3339()
    );
    Ok(())
}
