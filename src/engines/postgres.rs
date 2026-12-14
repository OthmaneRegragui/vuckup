use std::process::Stdio;

use tokio::process::Command;

use super::{execute_plans, tool_version, DumpContext, DumpOutput, PlannedArtifact};
use crate::error::{AppError, AppResult};
use crate::models::Source;

pub async fn dump(ctx: &DumpContext<'_>) -> AppResult<DumpOutput> {
    let plans = dump_plans(ctx.source, ctx.secret);
    let mut output = execute_plans(ctx.out_dir, plans).await?;
    if let Some(version) = tool_version("pg_dump").await {
        if !output.tools.iter().any(|t| t.starts_with("pg_dump")) {
            output.tools.push(version);
        }
    }
    Ok(output)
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
