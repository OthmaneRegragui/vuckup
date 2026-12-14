use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, EngineKind, VersionStatus};

use super::versions;

#[derive(Debug)]
pub struct RestoreReport {
    pub artifact: String,
    pub target: String,
}

/// Restore a version into a target database.
///
/// This is intentionally destructive and never runs without `confirmed`. The
/// target is separate from the source so a restore cannot accidentally
/// overwrite the database vuckup just backed up unless the operator explicitly
/// points it there.
pub async fn restore(
    version: &BackupVersion,
    engine: EngineKind,
    target: &str,
    artifact_name: Option<&str>,
    target_password: Option<&str>,
    confirmed: bool,
) -> AppResult<RestoreReport> {
    if !confirmed {
        return Err(AppError::BadRequest(
            "restore is destructive; re-run with --yes to confirm".into(),
        ));
    }
    if version.status != VersionStatus::Completed {
        return Err(AppError::Conflict(format!(
            "version {} is {}, not completed",
            version.id,
            version.status.as_str()
        )));
    }
    if target.trim().is_empty() {
        return Err(AppError::BadRequest("restore target is empty".into()));
    }

    let artifact = match artifact_name {
        Some(name) => versions::artifact_path(version, name)?,
        None => default_artifact(version, engine)?,
    };
    let artifact_name = artifact
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact")
        .to_string();

    match engine {
        EngineKind::Sqlite if artifact_name.ends_with(".sqlite") => {
            copy_sqlite_snapshot(&artifact, target)?;
        }
        EngineKind::Sqlite => {
            run_with_stdin("sqlite3", &[target.to_string()], &artifact, &[]).await?;
        }
        EngineKind::Postgres => {
            let args = vec![
                "--no-psqlrc".to_string(),
                "--set=ON_ERROR_STOP=1".to_string(),
                format!("--dbname={target}"),
                format!("--file={}", artifact.display()),
            ];
            let env = password_env("PGPASSWORD", target_password);
            run_with_stdin("psql", &args, Path::new("/dev/null"), &env).await?;
        }
        EngineKind::Mysql => {
            let args = vec![
                format!("--database={target}"),
                "--default-character-set=utf8mb4".to_string(),
            ];
            let env = password_env("MYSQL_PWD", target_password);
            run_with_stdin("mysql", &args, &artifact, &env).await?;
        }
    }

    Ok(RestoreReport {
        artifact: artifact_name,
        target: target.to_string(),
    })
}

fn default_artifact(version: &BackupVersion, engine: EngineKind) -> AppResult<PathBuf> {
    let preferred = match engine {
        EngineKind::Postgres => "postgres.sql",
        EngineKind::Mysql => "mysql.sql",
        EngineKind::Sqlite => "sqlite.sql",
    };
    if let Ok(path) = versions::artifact_path(version, preferred) {
        return Ok(path);
    }
    // SQLite snapshots are the fallback when the CLI dump is unavailable.
    if engine == EngineKind::Sqlite {
        if let Ok(path) = versions::artifact_path(version, "snapshot.sqlite") {
            return Ok(path);
        }
    }
    Err(AppError::NotFound(format!(
        "version has no usable '{preferred}' artifact; pass --artifact <name>"
    )))
}

fn copy_sqlite_snapshot(source: &Path, target: &str) -> AppResult<()> {
    let target = Path::new(target);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    if target.exists() {
        std::fs::remove_file(target)?;
    }
    std::fs::copy(source, target).map_err(|e| {
        AppError::Engine(format!(
            "failed to copy snapshot to '{}': {e}",
            target.display()
        ))
    })?;
    Ok(())
}

fn password_env(name: &str, password: Option<&str>) -> Vec<(String, String)> {
    match password.filter(|p| !p.is_empty()) {
        Some(password) => vec![(name.to_string(), password.to_string())],
        None => Vec::new(),
    }
}

async fn run_with_stdin(
    program: &str,
    args: &[String],
    stdin_path: &Path,
    env: &[(String, String)],
) -> AppResult<()> {
    let stdin = if stdin_path == Path::new("/dev/null") {
        Stdio::null()
    } else {
        Stdio::from(std::fs::File::open(stdin_path).map_err(|e| {
            AppError::Engine(format!(
                "failed to open '{}' for restore: {e}",
                stdin_path.display()
            ))
        })?)
    };

    let output = Command::new(program)
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(stdin)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| AppError::Engine(format!("failed to run '{program}': {e}")))?;

    if !output.status.success() {
        return Err(AppError::Engine(format!(
            "'{program}' restore failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_without_confirmation() {
        let version = sample_version();
        let err = futures_lite_block_on(restore(
            &version,
            EngineKind::Sqlite,
            "/tmp/x.db",
            None,
            None,
            false,
        ));
        assert!(matches!(err, Err(AppError::BadRequest(_))));
    }

    #[test]
    fn password_env_is_only_set_when_present() {
        assert!(password_env("PGPASSWORD", None).is_empty());
        assert!(password_env("PGPASSWORD", Some("")).is_empty());
        assert_eq!(
            password_env("PGPASSWORD", Some("pw")),
            vec![("PGPASSWORD".to_string(), "pw".to_string())]
        );
    }

    fn sample_version() -> BackupVersion {
        BackupVersion {
            id: uuid::Uuid::new_v4(),
            source_id: uuid::Uuid::new_v4(),
            source_name: "s".into(),
            label: None,
            status: VersionStatus::Completed,
            dir: "/tmp/nonexistent".into(),
            size_bytes: 0,
            artifact_count: 0,
            checksum: None,
            manifest: None,
            remote: None,
            error: None,
            created_at: chrono::Utc::now(),
            completed_at: None,
        }
    }

    fn futures_lite_block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }
}
