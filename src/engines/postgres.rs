use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::Command;

use super::{execute_plans, tool_version, DumpContext, DumpOutput, PlannedArtifact};
use crate::error::{AppError, AppResult};
use crate::models::Source;

pub async fn dump(ctx: &DumpContext<'_>) -> AppResult<DumpOutput> {
    let plans = dump_plans(ctx.source, ctx.secret);
    let mut output = execute_plans(ctx.out_dir, plans).await?;
    for artifact in &output.artifacts {
        if artifact.name.ends_with(".sql") {
            sanitize_plain_dump(&artifact.path).await?;
        }
    }
    if let Some(version) = tool_version("pg_dump").await {
        if !output.tools.iter().any(|t| t.starts_with("pg_dump")) {
            output.tools.push(version);
        }
    }
    Ok(output)
}

/// Remove psql-only/version-specific preamble and footer commands from a
/// `pg_dump` plain SQL file so it restores with both the target server's
/// client tools and older PostgreSQL servers. COPY data is streamed verbatim:
/// only top-level header/footer lines are filtered.
async fn sanitize_plain_dump(path: &Path) -> AppResult<()> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || -> AppResult<()> {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| AppError::Internal("dump artifact has no file name".into()))?;
        let temp_path: PathBuf = path.with_file_name(format!("{file_name}.tmp"));

        let write_result = (|| -> std::io::Result<()> {
            let source = std::fs::File::open(&path)?;
            let mut reader = BufReader::new(source);
            let destination = std::fs::File::create(&temp_path)?;
            let mut writer = BufWriter::new(destination);
            let mut filter = PlainSqlFilter::new();
            let mut line = Vec::new();
            loop {
                line.clear();
                let read = reader.read_until(b'\n', &mut line)?;
                if read == 0 {
                    break;
                }
                if filter.keep_line(&line) {
                    writer.write_all(&line)?;
                }
            }
            writer.flush()?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = std::fs::remove_file(&temp_path);
            return Err(AppError::from(err));
        }

        if let Err(err) = std::fs::rename(&temp_path, &path) {
            // Windows does not replace an existing destination on rename.
            if path.exists() {
                std::fs::remove_file(&path)?;
                std::fs::rename(&temp_path, &path)?;
            } else {
                let _ = std::fs::remove_file(&temp_path);
                return Err(AppError::from(err));
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| AppError::Internal(format!("dump normalisation task failed: {e}")))?
}

/// Streaming filter for plain-SQL PostgreSQL dumps.
///
/// PostgreSQL 17's pg_dump emits `SET transaction_timeout = 0`, a GUC that
/// newer clients send even when the target server is older (for example
/// PostgreSQL 16). It also emits `\restrict` / `\unrestrict` psql meta-commands
/// that older psql clients do not understand. Drop those preamble/footer lines
/// while streaming the dump, but never touch COPY data.
pub(crate) struct PlainSqlFilter {
    in_copy: bool,
}

impl PlainSqlFilter {
    pub(crate) fn new() -> Self {
        Self { in_copy: false }
    }

    pub(crate) fn keep_line(&mut self, line: &[u8]) -> bool {
        let trimmed = trim_line(line);

        if self.in_copy {
            if trimmed == b"\\." {
                self.in_copy = false;
            }
            return true;
        }

        if is_copy_from_stdin(trimmed) {
            self.in_copy = true;
            return true;
        }

        if is_meta_restrict_command(trimmed) || is_pg17_transaction_timeout(trimmed) {
            return false;
        }
        true
    }
}

fn trim_line(line: &[u8]) -> &[u8] {
    let mut line = line.strip_suffix(b"\n").unwrap_or(line);
    line = line.strip_suffix(b"\r").unwrap_or(line);
    line
}

fn is_meta_restrict_command(line: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(line) else {
        return false;
    };
    let text = text.trim_start();
    text == "\\restrict"
        || text.starts_with("\\restrict ")
        || text.starts_with("\\restrict\t")
        || text == "\\unrestrict"
        || text.starts_with("\\unrestrict ")
        || text.starts_with("\\unrestrict\t")
}

fn is_pg17_transaction_timeout(line: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(line) else {
        return false;
    };
    let text = text.trim().to_ascii_lowercase();
    if !text.starts_with("set transaction_timeout") {
        return false;
    }
    text.contains('=') && text.ends_with(';')
}

fn is_copy_from_stdin(line: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(line) else {
        return false;
    };
    let text = text.trim().to_ascii_lowercase();
    text.starts_with("copy ") && text.ends_with("from stdin;")
}

/// Build the `pg_dump` (and optional `pg_dumpall`) invocations.
///
/// The plain-SQL dump includes tables, views, sequences, functions, triggers,
/// types, extensions, and table data. `--clean --if-exists` makes the dump
/// restorable over an existing schema; `--no-owner --no-privileges` keeps it
/// portable across users/servers.
pub fn dump_plans(source: &Source, secret: &str) -> Vec<PlannedArtifact> {
    let mut plans = Vec::new();

    let mut dump = PlannedArtifact::new("postgres.sql", "schema+data", "pg_dump")
        .args([
            "--format=plain",
            "--encoding=UTF8",
            "--clean",
            "--if-exists",
            "--no-owner",
            "--no-privileges",
            "--no-comments",
        ])
        .timeout(source.options.timeout_secs);
    dump.env = connection_env(source, secret);
    dump.args.extend(source.options.extra_args.iter().cloned());
    plans.push(dump);

    if source.options.include_globals {
        let mut globals = PlannedArtifact::new("globals.sql", "roles", "pg_dumpall")
            .args(["--globals-only", "--no-role-passwords"])
            .timeout(source.options.timeout_secs);
        globals.env = connection_env(source, secret);
        plans.push(globals);
    }

    plans
}

fn connection_env(source: &Source, secret: &str) -> Vec<(String, String)> {
    let mut env = vec![
        ("PGDATABASE".to_string(), source.database.clone()),
        (
            "PGHOST".to_string(),
            source
                .host
                .clone()
                .filter(|h| !h.trim().is_empty())
                .unwrap_or_else(|| "localhost".to_string()),
        ),
        ("PGCONNECT_TIMEOUT".to_string(), "10".to_string()),
    ];
    if let Some(port) = source.effective_port() {
        env.push(("PGPORT".to_string(), port.to_string()));
    }
    if let Some(user) = source.username.as_deref().filter(|u| !u.is_empty()) {
        env.push(("PGUSER".to_string(), user.to_string()));
    }
    if !secret.is_empty() {
        env.push(("PGPASSWORD".to_string(), secret.to_string()));
    }
    if let Some(sslmode) = source.options.sslmode.as_deref().filter(|s| !s.is_empty()) {
        env.push(("PGSSLMODE".to_string(), sslmode.to_string()));
    }
    env
}

/// Verify connectivity. Prefers `psql`; falls back to a schema-only `pg_dump`
/// (which connects to the server even though its output is discarded).
pub async fn probe(source: &Source, secret: &str) -> AppResult<String> {
    let env = connection_env(source, secret);

    if which::which("psql").is_ok() {
        let output = Command::new("psql")
            .args([
                "--no-psqlrc",
                "--tuples-only",
                "--no-align",
                "--set=ON_ERROR_STOP=1",
                "--command",
                "SELECT current_database() || ' | ' || version();",
            ])
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| AppError::Engine(format!("failed to run psql: {e}")))?;
        if !output.status.success() {
            return Err(AppError::Engine(format!(
                "PostgreSQL connection failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Ok(if text.is_empty() {
            "connected".to_string()
        } else {
            text
        });
    }

    if which::which("pg_dump").is_ok() {
        let output = Command::new("pg_dump")
            .args(["--schema-only", "--no-owner", "--no-privileges"])
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| AppError::Engine(format!("failed to run pg_dump: {e}")))?;
        if !output.status.success() {
            return Err(AppError::Engine(format!(
                "PostgreSQL connection failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        return Ok("connected (verified with pg_dump; install psql for a version banner)".into());
    }

    Err(AppError::Engine(
        "neither 'psql' nor 'pg_dump' is on PATH; install the PostgreSQL client tools".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EngineKind, SourceOptions};
    use chrono::Utc;
    use uuid::Uuid;

    fn source() -> Source {
        let now = Utc::now();
        Source {
            id: Uuid::new_v4(),
            name: "app".into(),
            engine: EngineKind::Postgres,
            host: Some("db.internal".into()),
            port: None,
            database: "appdb".into(),
            username: Some("backup".into()),
            options: SourceOptions::default(),
            backup_dir: None,
            keystone: None,
            keystone_target_id: None,
            keystone_bucket: None,
            schedule: None,
            next_backup_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn plan_uses_env_for_credentials() {
        let plans = dump_plans(&source(), "pw");
        assert_eq!(plans.len(), 1);
        let plan = &plans[0];
        assert_eq!(plan.program, "pg_dump");
        assert!(plan.args.iter().any(|a| a == "--clean"));
        assert!(plan.args.iter().any(|a| a == "--if-exists"));
        assert!(plan.args.iter().any(|a| a == "--no-owner"));
        // The password never appears in argv.
        assert!(!plan.args.iter().any(|a| a.contains("pw")));
        assert!(plan.env.iter().any(|(k, v)| k == "PGPASSWORD" && v == "pw"));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "PGDATABASE" && v == "appdb"));
        assert!(plan.env.iter().any(|(k, v)| k == "PGPORT" && v == "5432"));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "PGHOST" && v == "db.internal"));
    }

    #[test]
    fn plan_dumps_schema_and_data_on_a_custom_docker_port() {
        let mut src = source();
        src.host = Some("postgres-service".into());
        src.port = Some(5433);
        let plans = dump_plans(&src, "pw");
        let plan = &plans[0];
        assert!(!plan
            .args
            .iter()
            .any(|a| a == "--schema-only" || a == "--data-only"));
        assert!(!plan
            .args
            .iter()
            .any(|a| a.starts_with("--exclude-table-data")));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "PGHOST" && v == "postgres-service"));
        assert!(plan.env.iter().any(|(k, v)| k == "PGPORT" && v == "5433"));
    }

    #[test]
    fn globals_are_opt_in_and_never_include_passwords() {
        let mut src = source();
        src.options.include_globals = true;
        let plans = dump_plans(&src, "pw");
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[1].program, "pg_dumpall");
        assert!(plans[1].args.iter().any(|a| a == "--globals-only"));
        assert!(plans[1].args.iter().any(|a| a == "--no-role-passwords"));
    }
}
