use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

use crate::engines::mysql::{self, ClientFamily, TlsMode};
use crate::engines::postgres::PlainSqlFilter;
use crate::engines::tool_version;
use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, EngineKind, VersionStatus};

use super::versions;

#[derive(Debug)]
pub struct RestoreReport {
    pub artifact: String,
    pub target: String,
}

/// Connection settings for a restore target.
///
/// `target` is the target database name (or, for PostgreSQL, a libpq
/// connection URI / `key=value` conninfo string). Host, port, username and
/// password override what is stored in the version manifest / environment.
#[derive(Debug, Clone, Default)]
pub struct RestoreOptions {
    pub target: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub sslmode: Option<String>,
}

impl RestoreOptions {
    pub fn new(target: impl Into<String>) -> Self {
        Self {
            target: target.into(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RestoreCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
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
    let mut options = RestoreOptions::new(target);
    options.password = target_password.map(str::to_string);
    restore_with_options(version, engine, options, artifact_name, confirmed).await
}

/// Restore a version using explicit target connection settings.
pub async fn restore_with_options(
    version: &BackupVersion,
    engine: EngineKind,
    options: RestoreOptions,
    artifact_name: Option<&str>,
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
    if options.target.trim().is_empty() {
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
            copy_sqlite_snapshot(&artifact, &options.target)?;
        }
        EngineKind::Sqlite => {
            run_with_stdin(
                "sqlite3",
                std::slice::from_ref(&options.target),
                &artifact,
                &[],
            )
            .await?;
        }
        EngineKind::Postgres => {
            let env_present = |name: &str| {
                std::env::var(name)
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(false)
            };
            let plan = postgres_restore_plan(version, &options, &env_present);
            run_postgres_restore(&plan.program, &plan.args, &plan.env, &artifact).await?;
        }
        EngineKind::Mysql => {
            let env_present = |name: &str| {
                std::env::var(name)
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(false)
            };
            let family = ClientFamily::from_version(tool_version("mysql").await.as_deref());
            let plan = mysql_restore_plan(version, &options, family, &env_present);
            run_mysql_restore(&plan.program, &plan.args, &plan.env, &artifact).await?;
        }
    }

    Ok(RestoreReport {
        artifact: artifact_name,
        target: options.target.trim().to_string(),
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

fn clean_option(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// PostgreSQL accepts either a database name or a libpq URI / keyword/value
/// connection string for `--dbname`. When the caller supplies the latter, its
/// connection fields must not be overwritten by manifest defaults.
fn looks_like_pg_conninfo(target: &str) -> bool {
    let target = target.trim();
    if target.starts_with("postgres://") || target.starts_with("postgresql://") {
        return true;
    }
    target
        .split_whitespace()
        .any(|token| match token.split_once('=') {
            Some((key, _)) => matches!(
                key,
                "host"
                    | "hostaddr"
                    | "port"
                    | "dbname"
                    | "user"
                    | "password"
                    | "sslmode"
                    | "service"
                    | "options"
                    | "connect_timeout"
                    | "application_name"
            ),
            None => false,
        })
}

pub(crate) fn postgres_restore_plan(
    version: &BackupVersion,
    options: &RestoreOptions,
    env_present: &dyn Fn(&str) -> bool,
) -> RestoreCommand {
    let target = options.target.trim();
    let manifest = version.manifest.as_ref().map(|m| &m.source);
    let conninfo = looks_like_pg_conninfo(target);
    let service = env_present("PGSERVICE");
    let use_manifest = !conninfo && !service;

    let explicit_host = clean_option(options.host.as_deref());
    let host = explicit_host.or_else(|| {
        if use_manifest && !env_present("PGHOST") {
            manifest.and_then(|source| clean_option(source.host.as_deref()))
        } else {
            None
        }
    });

    let explicit_port = options.port;
    let port = explicit_port.or_else(|| {
        if use_manifest && !env_present("PGPORT") {
            manifest.and_then(|source| source.port)
        } else {
            None
        }
    });

    let explicit_user = clean_option(options.username.as_deref());
    let username = explicit_user.or_else(|| {
        if use_manifest && !env_present("PGUSER") {
            manifest.and_then(|source| clean_option(source.username.as_deref()))
        } else {
            None
        }
    });

    let mut args = vec![
        "--no-psqlrc".to_string(),
        "--set=ON_ERROR_STOP=1".to_string(),
    ];
    if let Some(host) = host {
        args.push(format!("--host={host}"));
    }
    if let Some(port) = port {
        args.push(format!("--port={port}"));
    }
    if let Some(username) = username {
        args.push(format!("--username={username}"));
    }
    // psql reads a script from stdin when --file is not supplied. Feeding the
    // dump on stdin lets us normalise cross-version preamble commands and
    // still gives psql the inline COPY data blocks from the dump.
    args.push(format!("--dbname={target}"));

    let mut env = password_env("PGPASSWORD", options.password.as_deref());
    if let Some(sslmode) = clean_option(options.sslmode.as_deref()) {
        env.push(("PGSSLMODE".to_string(), sslmode));
    }

    RestoreCommand {
        program: "psql".to_string(),
        args,
        env,
    }
}

pub(crate) fn mysql_restore_plan(
    version: &BackupVersion,
    options: &RestoreOptions,
    family: ClientFamily,
    env_present: &dyn Fn(&str) -> bool,
) -> RestoreCommand {
    let target = options.target.trim();
    let manifest = version.manifest.as_ref().map(|m| &m.source);

    let host = clean_option(options.host.as_deref()).or_else(|| {
        if !env_present("MYSQL_HOST") {
            manifest.and_then(|source| clean_option(source.host.as_deref()))
        } else {
            None
        }
    });
    let port = options.port.or_else(|| {
        if !env_present("MYSQL_TCP_PORT") {
            manifest.and_then(|source| source.port)
        } else {
            None
        }
    });
    let username = clean_option(options.username.as_deref()).or_else(|| {
        if !env_present("MYSQL_USER") {
            manifest.and_then(|source| clean_option(source.username.as_deref()))
        } else {
            None
        }
    });

    let mut args = vec![
        format!("--database={target}"),
        "--default-character-set=utf8mb4".to_string(),
    ];
    for flag in mysql::tls_flags(TlsMode::Prefer, family) {
        args.push(flag);
    }
    if let Some(host) = host {
        args.push(format!("--host={host}"));
    }
    if let Some(port) = port {
        args.push(format!("--port={port}"));
    }
    if let Some(username) = username {
        args.push(format!("--user={username}"));
    }

    RestoreCommand {
        program: "mysql".to_string(),
        args,
        env: password_env("MYSQL_PWD", options.password.as_deref()),
    }
}

/// MySQL dumps created with `mysqldump --databases` contain
/// `CREATE DATABASE` and `USE` statements for the source database. Strip those
/// when replaying into the explicitly selected restore target so `--database`
/// actually controls where rows land.
struct MysqlScriptFilter;

impl MysqlScriptFilter {
    fn keep_line(&self, line: &[u8]) -> bool {
        let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        let Ok(text) = std::str::from_utf8(trimmed) else {
            return true;
        };
        let text = text.trim();
        if !text.ends_with(';') {
            return true;
        }
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("create database ")
            || lower.starts_with("drop database ")
            || lower.starts_with("use ")
        {
            return false;
        }
        true
    }
}

async fn feed_filtered_script<F>(
    path: &Path,
    stdin: &mut tokio::process::ChildStdin,
    mut keep_line: F,
) -> std::io::Result<()>
where
    F: FnMut(&[u8]) -> bool,
{
    let file = tokio::fs::File::open(path).await?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();

    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).await?;
        if read == 0 {
            break;
        }
        if !keep_line(&line) {
            continue;
        }
        stdin.write_all(&line).await?;
    }
    stdin.flush().await?;
    Ok(())
}

async fn run_filtered_restore<F>(
    program: &str,
    args: &[String],
    env: &[(String, String)],
    artifact: &Path,
    keep_line: F,
) -> AppResult<()>
where
    F: FnMut(&[u8]) -> bool,
{
    // Open the artifact before spawning so a missing/unreadable file fails
    // without leaving a child process waiting for input.
    let source = tokio::fs::File::open(artifact).await.map_err(|e| {
        AppError::Engine(format!(
            "failed to open '{}' for restore: {e}",
            artifact.display()
        ))
    })?;
    drop(source);

    let mut child = Command::new(program)
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::Engine(format!("failed to run '{program}': {e}")))?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| AppError::Engine(format!("failed to open stdin for '{program}'")))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AppError::Engine(format!("failed to capture stderr from '{program}'")))?;
    let stderr_task = tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut stderr = stderr;
        use tokio::io::AsyncReadExt;
        let _ = stderr.read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf).to_string()
    });

    let feed_result = feed_filtered_script(artifact, &mut stdin, keep_line).await;
    drop(stdin);

    let status = match child.wait().await {
        Ok(status) => status,
        Err(e) => {
            let _ = stderr_task.await;
            return Err(AppError::Engine(format!(
                "failed to wait for '{program}': {e}"
            )));
        }
    };
    let stderr_text = stderr_task.await.unwrap_or_default();
    let stderr_text = stderr_text.trim();

    if !status.success() {
        let detail = if stderr_text.is_empty() {
            format!("exited with status {status}")
        } else {
            stderr_text.to_string()
        };
        return Err(AppError::Engine(format!(
            "'{program}' restore failed: {detail}"
        )));
    }
    if let Err(err) = feed_result {
        // If the client exited early because it rejected the connection or
        // SQL, the non-zero status above is the actionable error. A broken
        // pipe with a zero exit status still means the dump was not fully
        // delivered.
        if !matches!(
            err.kind(),
            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
        ) {
            return Err(AppError::Engine(format!(
                "failed to stream '{}' to '{program}': {err}",
                artifact.display()
            )));
        }
        if !stderr_text.is_empty() {
            return Err(AppError::Engine(format!(
                "'{program}' restore failed: {stderr_text}"
            )));
        }
        return Err(AppError::Engine(format!(
            "'{program}' exited successfully before consuming the complete restore dump"
        )));
    }
    Ok(())
}

async fn run_postgres_restore(
    program: &str,
    args: &[String],
    env: &[(String, String)],
    artifact: &Path,
) -> AppResult<()> {
    let mut filter = PlainSqlFilter::new();
    run_filtered_restore(program, args, env, artifact, |line| filter.keep_line(line)).await
}

async fn run_mysql_restore(
    program: &str,
    args: &[String],
    env: &[(String, String)],
    artifact: &Path,
) -> AppResult<()> {
    let filter = MysqlScriptFilter;
    run_filtered_restore(program, args, env, artifact, |line| filter.keep_line(line)).await
}

async fn run_with_stdin(
    program: &str,
    args: &[String],
    stdin_path: &Path,
    env: &[(String, String)],
) -> AppResult<()> {
    let file = std::fs::File::open(stdin_path).map_err(|e| {
        AppError::Engine(format!(
            "failed to open '{}' for restore: {e}",
            stdin_path.display()
        ))
    })?;

    let output = Command::new(program)
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::from(file))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| AppError::Engine(format!("failed to run '{program}': {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        let detail = if stderr.is_empty() {
            format!("exited with status {}", output.status)
        } else {
            stderr.to_string()
        };
        return Err(AppError::Engine(format!(
            "'{program}' restore failed: {detail}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ArtifactInfo, Manifest, ManifestSource, ManifestVersion};
    use chrono::Utc;
    use uuid::Uuid;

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

    #[test]
    fn postgres_restore_uses_manifest_connection_and_target_database() {
        let version = sample_version_with_manifest();
        let options = RestoreOptions {
            target: "restored_db".into(),
            password: Some("secret".into()),
            ..RestoreOptions::default()
        };
        let plan = postgres_restore_plan(&version, &options, &|_| false);
        assert_eq!(plan.program, "psql");
        assert!(plan.args.iter().any(|a| a == "--set=ON_ERROR_STOP=1"));
        assert!(plan.args.iter().any(|a| a == "--dbname=restored_db"));
        assert!(plan.args.iter().any(|a| a == "--host=pg.internal"));
        assert!(plan.args.iter().any(|a| a == "--port=5433"));
        assert!(plan.args.iter().any(|a| a == "--username=backup"));
        assert!(!plan.args.iter().any(|a| a.contains("secret")));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "PGPASSWORD" && v == "secret"));
    }

    #[test]
    fn postgres_restore_explicit_options_override_manifest_and_env() {
        let version = sample_version_with_manifest();
        let options = RestoreOptions {
            target: "restored_db".into(),
            host: Some("127.0.0.1".into()),
            port: Some(55432),
            username: Some("tester".into()),
            password: Some("pw".into()),
            sslmode: Some("require".into()),
        };
        let plan = postgres_restore_plan(&version, &options, &|name| {
            matches!(name, "PGHOST" | "PGPORT" | "PGUSER")
        });
        assert!(plan.args.iter().any(|a| a == "--host=127.0.0.1"));
        assert!(plan.args.iter().any(|a| a == "--port=55432"));
        assert!(plan.args.iter().any(|a| a == "--username=tester"));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "PGSSLMODE" && v == "require"));
    }

    #[test]
    fn postgres_restore_respects_environment_over_manifest_defaults() {
        let version = sample_version_with_manifest();
        let options = RestoreOptions::new("restored_db");
        let plan = postgres_restore_plan(&version, &options, &|name| {
            matches!(name, "PGHOST" | "PGPORT" | "PGUSER")
        });
        assert!(!plan.args.iter().any(|a| a.starts_with("--host=")));
        assert!(!plan.args.iter().any(|a| a.starts_with("--port=")));
        assert!(!plan.args.iter().any(|a| a.starts_with("--username=")));
        assert!(plan.args.iter().any(|a| a == "--dbname=restored_db"));
    }

    #[test]
    fn postgres_restore_does_not_override_connection_uri_fields() {
        let version = sample_version_with_manifest();
        let options = RestoreOptions::new("postgresql://tester@127.0.0.1:55432/restored_db");
        let plan = postgres_restore_plan(&version, &options, &|_| false);
        assert!(!plan.args.iter().any(|a| a.starts_with("--host=")));
        assert!(!plan.args.iter().any(|a| a.starts_with("--port=")));
        assert!(!plan.args.iter().any(|a| a.starts_with("--username=")));
        assert!(plan
            .args
            .iter()
            .any(|a| a == "--dbname=postgresql://tester@127.0.0.1:55432/restored_db"));
    }

    #[test]
    fn mysql_restore_uses_manifest_connection_and_tls_policy() {
        let version = sample_version_with_manifest();
        let options = RestoreOptions {
            target: "restored_db".into(),
            password: Some("secret".into()),
            ..RestoreOptions::default()
        };
        let plan = mysql_restore_plan(&version, &options, ClientFamily::MariaDb, &|_| false);
        assert_eq!(plan.program, "mysql");
        assert!(plan.args.iter().any(|a| a == "--database=restored_db"));
        assert!(plan.args.iter().any(|a| a == "--host=pg.internal"));
        assert!(plan.args.iter().any(|a| a == "--port=5433"));
        assert!(plan.args.iter().any(|a| a == "--user=backup"));
        assert!(plan.args.iter().any(|a| a == "--ssl-verify-server-cert=0"));
        assert!(!plan.args.iter().any(|a| a.contains("secret")));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "MYSQL_PWD" && v == "secret"));
    }

    #[test]
    fn mysql_filter_strips_database_selection_but_keeps_data() {
        let filter = MysqlScriptFilter;
        assert!(!filter.keep_line(
            b"CREATE DATABASE /*!32312 IF NOT EXISTS*/ `testdb` /*!40100 DEFAULT CHARACTER SET utf8mb4 */;\n"
        ));
        assert!(!filter.keep_line(b"USE `testdb`;\n"));
        assert!(filter.keep_line(b"CREATE TABLE `users` (`id` int NOT NULL);\n"));
        assert!(filter.keep_line(
            b"INSERT INTO `users` VALUES (1,'Alice','line starting with USE \\`x\\`;');\n"
        ));
    }

    #[test]
    fn psql_filter_only_strips_header_and_footer_lines() {
        let mut filter = PlainSqlFilter::new();
        assert!(!filter.keep_line(b"\\restrict abc123\n"));
        assert!(!filter.keep_line(b"SET transaction_timeout = 0;\n"));
        assert!(filter.keep_line(b"SET client_encoding = 'UTF8';\n"));
        assert!(filter.keep_line(b"COPY public.users (id, name) FROM stdin;\n"));
        // A data row that happens to look like the stripped SET must survive.
        assert!(filter.keep_line(b"SET transaction_timeout = 0;\n"));
        assert!(filter.keep_line(b"1\tAlice\n"));
        assert!(filter.keep_line(b"\\.\n"));
        assert!(!filter.keep_line(b"\\unrestrict abc123\n"));
        assert!(filter.keep_line(b"COPY public.posts (id) FROM stdin;\n"));
        assert!(filter.keep_line(b"\\restrict abc123\n"));
    }

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn postgres_restore_streams_filtered_dump_and_checks_exit_code() {
        let tmp = tempfile::tempdir().unwrap();
        let version = sample_version_with_manifest_in(tmp.path());
        let artifact = PathBuf::from(&version.dir).join("postgres.sql");
        std::fs::create_dir_all(&version.dir).unwrap();
        std::fs::write(
            &artifact,
            "\\restrict k\nSET transaction_timeout = 0;\nSET client_encoding = 'UTF8';\nCOPY t (a) FROM stdin;\n1\tSET transaction_timeout = 0;\n\\.\n\\unrestrict k\n",
        )
        .unwrap();

        let captured = tmp.path().join("captured.sql");
        let script = write_script(
            tmp.path(),
            "psql-ok",
            &format!("#!/bin/sh\ncat > '{}'\n", captured.display()),
        );
        futures_lite_block_on(run_postgres_restore(
            script.to_str().unwrap(),
            &["--dbname=test".into()],
            &[],
            &artifact,
        ))
        .unwrap();
        let received = std::fs::read_to_string(&captured).unwrap();
        assert!(!received.contains("\\restrict"));
        assert!(!received.contains("\\unrestrict"));
        assert!(!received.contains("SET transaction_timeout = 0;\nSET"));
        assert!(received.contains("COPY t (a) FROM stdin;"));
        assert!(received.contains("1\tSET transaction_timeout = 0;\n"));

        let failing = write_script(
            tmp.path(),
            "psql-fail",
            "#!/bin/sh\ncat >/dev/null\necho 'psql: error: relation \"missing\" does not exist' >&2\nexit 3\n",
        );
        let err = futures_lite_block_on(run_postgres_restore(
            failing.to_str().unwrap(),
            &["--dbname=test".into()],
            &[],
            &artifact,
        ))
        .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("restore failed"), "{message}");
        assert!(
            message.contains("relation \"missing\" does not exist"),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_with_stdin_reports_nonzero_exit_and_stderr() {
        let tmp = tempfile::tempdir().unwrap();
        let artifact = tmp.path().join("dump.sql");
        std::fs::write(&artifact, "SELECT 1;\n").unwrap();
        let script = write_script(
            tmp.path(),
            "restore-fail",
            "#!/bin/sh\ncat >/dev/null\necho 'ERROR 1064 (42000): syntax error' >&2\nexit 1\n",
        );
        let err = futures_lite_block_on(run_with_stdin(
            script.to_str().unwrap(),
            &["--database=test".into()],
            &artifact,
            &[],
        ))
        .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("restore failed"), "{message}");
        assert!(message.contains("syntax error"), "{message}");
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

    fn sample_version_with_manifest() -> BackupVersion {
        let mut version = sample_version();
        version.manifest = Some(sample_manifest());
        version
    }

    fn sample_version_with_manifest_in(dir: &Path) -> BackupVersion {
        let mut version = sample_version_with_manifest();
        version.dir = dir.to_string_lossy().to_string();
        version.manifest.as_mut().unwrap().artifacts = vec![ArtifactInfo {
            name: "postgres.sql".into(),
            kind: "schema+data".into(),
            size_bytes: 1,
            blake3: "0".into(),
        }];
        version
    }

    fn sample_manifest() -> Manifest {
        Manifest {
            format_version: 1,
            version: ManifestVersion {
                id: Uuid::new_v4(),
                label: None,
                created_at: Utc::now(),
            },
            source: ManifestSource {
                id: Uuid::new_v4(),
                name: "app".into(),
                engine: EngineKind::Postgres,
                host: Some("pg.internal".into()),
                port: Some(5433),
                database: "appdb".into(),
                username: Some("backup".into()),
            },
            artifacts: vec![ArtifactInfo {
                name: "postgres.sql".into(),
                kind: "schema+data".into(),
                size_bytes: 1,
                blake3: "0".into(),
            }],
            tools: vec![],
            duration_ms: 0,
            checksum: "0".into(),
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
