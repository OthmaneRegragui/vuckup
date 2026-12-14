pub mod mysql;
pub mod postgres;
pub mod sqlite;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tracing::info;

use crate::error::{AppError, AppResult};
use crate::models::Source;

/// Input shared by every engine dump.
pub struct DumpContext<'a> {
    pub source: &'a Source,
    /// Database password. Empty for SQLite.
    pub secret: &'a str,
    pub out_dir: &'a Path,
}

/// A file produced by an engine dump.
#[derive(Debug, Clone)]
pub struct Artifact {
    pub name: String,
    pub kind: String,
    pub path: PathBuf,
}

pub struct DumpOutput {
    pub artifacts: Vec<Artifact>,
    /// Human-readable versions of the native tools used, e.g.
    /// `pg_dump (PostgreSQL) 16.2`.
    pub tools: Vec<String>,
}

/// A native tool invocation. The tool's stdout is written to the artifact file.
pub struct PlannedArtifact {
    pub name: String,
    pub kind: String,
    pub program: String,
    pub args: Vec<String>,
    /// Environment variables. May contain the database password; never logged.
    pub env: Vec<(String, String)>,
    pub timeout_secs: Option<u64>,
}

impl PlannedArtifact {
    pub fn new(
        name: impl Into<String>,
        kind: impl Into<String>,
        program: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
            timeout_secs: None,
        }
    }

    pub fn arg(mut self, value: impl Into<String>) -> Self {
        self.args.push(value.into());
        self
    }

    pub fn args<I, S>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(values.into_iter().map(Into::into));
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn timeout(mut self, timeout_secs: Option<u64>) -> Self {
        self.timeout_secs = timeout_secs;
        self
    }
}

/// Dump a source using the engine selected on the source row.
pub async fn dump(ctx: &DumpContext<'_>) -> AppResult<DumpOutput> {
    let result = match ctx.source.engine {
        crate::models::EngineKind::Postgres => postgres::dump(ctx).await,
        crate::models::EngineKind::Mysql => mysql::dump(ctx).await,
        crate::models::EngineKind::Sqlite => sqlite::dump(ctx).await,
    };
    result.map_err(|err| with_connection_hint(ctx.source, running_in_container(), err))
}

/// Connection failures printed by the native client tools.
const CONNECTION_FAILURE_PATTERNS: [&str; 8] = [
    "can't connect",
    "cannot connect",
    "could not connect",
    "connection refused",
    "connection timed out",
    "no route to host",
    "could not translate host name",
    "name or service not known",
];

/// Explain the most common container mistake: a loopback database host points
/// at vuckup itself, not at the machine running the database.
fn loopback_connection_hint(
    engine: crate::models::EngineKind,
    host: Option<&str>,
    in_container: bool,
    message: &str,
) -> Option<&'static str> {
    if engine == crate::models::EngineKind::Sqlite || !in_container {
        return None;
    }
    let loopback = match host.map(str::trim) {
        None | Some("") => true,
        Some(host) => {
            let host = host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_ascii_lowercase();
            matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1")
        }
    };
    if !loopback {
        return None;
    }
    let message = message.to_ascii_lowercase();
    if !CONNECTION_FAILURE_PATTERNS
        .iter()
        .any(|pattern| message.contains(pattern))
    {
        return None;
    }
    Some(
        "inside the vuckup container the localhost hostname points at vuckup itself. Use \
         host.docker.internal to reach a database on the Docker host, or the database's service \
         name on a shared Docker network.",
    )
}

/// Append [`loopback_connection_hint`] to engine errors when it applies.
fn with_connection_hint(source: &Source, in_container: bool, err: AppError) -> AppError {
    let hint = loopback_connection_hint(
        source.engine,
        source.host.as_deref(),
        in_container,
        &err.to_string(),
    );
    match (hint, err) {
        (Some(hint), AppError::Engine(message)) => {
            AppError::Engine(format!("{message}. Hint: {hint}"))
        }
        (_, err) => err,
    }
}

fn running_in_container() -> bool {
    Path::new("/.dockerenv").exists()
        || Path::new("/run/.containerenv").exists()
        || std::env::var_os("container").is_some()
}

/// Execute a set of native tool plans and return the artifacts they produced.
///
/// Each tool's stdout is redirected straight to its artifact file, so a large
/// dump never has to fit in memory. A non-zero exit leaves no artifact behind.
pub async fn execute_plans(out_dir: &Path, plans: Vec<PlannedArtifact>) -> AppResult<DumpOutput> {
    std::fs::create_dir_all(out_dir)?;
    let mut artifacts = Vec::with_capacity(plans.len());
    let mut tools = Vec::new();

    for plan in plans {
        let program_path = which::which(&plan.program).map_err(|_| {
            AppError::Engine(format!(
                "required tool '{}' was not found on PATH. Install it to back up this engine \
                 (see the README for package names).",
                plan.program
            ))
        })?;

        let output_path = out_dir.join(&plan.name);
        if output_path.exists() {
            std::fs::remove_file(&output_path)?;
        }
        let file = std::fs::File::create(&output_path)?;

        info!(
            tool = %plan.program,
            args = ?plan.args,
            artifact = %plan.name,
            "running dump tool"
        );

        let mut command = Command::new(&program_path);
        command
            .args(&plan.args)
            .envs(plan.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::from(file))
            .stderr(Stdio::piped());

        let mut child = command
            .spawn()
            .map_err(|e| AppError::Engine(format!("failed to start '{}': {e}", plan.program)))?;

        let stderr = child.stderr.take().ok_or_else(|| {
            AppError::Engine(format!("failed to capture stderr from '{}'", plan.program))
        })?;
        let stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut stderr = stderr.take(64 * 1024);
            let _ = stderr.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).to_string()
        });

        let wait_result = match plan.timeout_secs {
            Some(secs) => match tokio::time::timeout(Duration::from_secs(secs), child.wait()).await
            {
                Ok(result) => result,
                Err(_) => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                    let _ = stderr_task.await;
                    let _ = std::fs::remove_file(&output_path);
                    return Err(AppError::Engine(format!(
                        "'{}' timed out after {secs}s",
                        plan.program
                    )));
                }
            },
            None => child.wait().await,
        };

        let status = wait_result
            .map_err(|e| AppError::Engine(format!("failed to wait for '{}': {e}", plan.program)))?;
        let stderr_text = stderr_task.await.unwrap_or_default();
        let stderr_text = stderr_text.trim();

        if !status.success() {
            let _ = std::fs::remove_file(&output_path);
            let detail = if stderr_text.is_empty() {
                format!("exited with status {status}")
            } else {
                format!("exited with status {status}: {stderr_text}")
            };
            return Err(AppError::Engine(format!(
                "'{}' failed: {detail}",
                plan.program
            )));
        }

        let size = std::fs::metadata(&output_path)?.len();
        if size == 0 {
            let _ = std::fs::remove_file(&output_path);
            return Err(AppError::Engine(format!(
                "'{}' produced an empty '{}'",
                plan.program, plan.name
            )));
        }

        if !tools.iter().any(|t: &String| t.starts_with(&plan.program)) {
            if let Some(version) = tool_version(&plan.program).await {
                tools.push(version);
            }
        }

        artifacts.push(Artifact {
            name: plan.name,
            kind: plan.kind,
            path: output_path,
        });
    }

    Ok(DumpOutput { artifacts, tools })
}

/// Return the first line of `<tool> --version`, when the tool supports it.
pub async fn tool_version(program: &str) -> Option<String> {
    let output = Command::new(program).arg("--version").output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let first = text.lines().next()?.trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

/// Ensure a required tool exists, returning a clear, actionable error.
pub fn require_tool(program: &str) -> AppResult<()> {
    which::which(program).map(|_| ()).map_err(|_| {
        AppError::Engine(format!(
            "required tool '{program}' was not found on PATH. Install it before backing up."
        ))
    })
}

/// Run a lightweight connectivity probe for the source, returning a short
/// server description on success.
pub async fn probe(source: &Source, secret: &str) -> AppResult<String> {
    let result = match source.engine {
        crate::models::EngineKind::Postgres => postgres::probe(source, secret).await,
        crate::models::EngineKind::Mysql => mysql::probe(source, secret).await,
        crate::models::EngineKind::Sqlite => sqlite::probe(source),
    };
    result.map_err(|err| with_connection_hint(source, running_in_container(), err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::EngineKind;

    fn hint(host: Option<&str>, message: &str) -> Option<&'static str> {
        loopback_connection_hint(EngineKind::Mysql, host, true, message)
    }

    #[test]
    fn loopback_failures_explain_container_networking() {
        for host in [
            None,
            Some(""),
            Some("localhost"),
            Some("127.0.0.1"),
            Some("[::1]"),
        ] {
            let hint = hint(host, "mysqldump: Got error: 2002: Can't connect to server")
                .unwrap_or_else(|| panic!("no hint for {host:?}"));
            assert!(hint.contains("host.docker.internal"), "{hint}");
        }
    }

    #[test]
    fn hints_only_apply_to_connection_failures() {
        assert!(hint(Some("localhost"), "Access denied for user 'root'").is_none());
        assert!(hint(Some("db.internal"), "Can't connect to server").is_none());
        assert!(loopback_connection_hint(
            EngineKind::Mysql,
            Some("localhost"),
            false,
            "Can't connect to server"
        )
        .is_none());
        assert!(loopback_connection_hint(
            EngineKind::Sqlite,
            None,
            true,
            "Can't connect to server"
        )
        .is_none());
    }

    #[test]
    fn postgres_connection_errors_are_recognised() {
        assert!(hint(
            Some("localhost"),
            "pg_dump: error: connection to server at \"localhost\", port 5432 failed: Connection refused"
        )
        .is_some());
        assert!(hint(
            Some("127.0.0.1"),
            "could not translate host name \"localhost\" to address: Name or service not known"
        )
        .is_some());
    }

    #[test]
    fn engine_errors_gain_the_hint_but_other_errors_do_not() {
        let source = Source {
            id: uuid::Uuid::new_v4(),
            name: "shop".into(),
            engine: EngineKind::Mysql,
            host: Some("localhost".into()),
            port: Some(3306),
            database: "shop".into(),
            username: None,
            options: crate::models::SourceOptions::default(),
            backup_dir: None,
            keystone: None,
            keystone_target_id: None,
            keystone_bucket: None,
            schedule: None,
            next_backup_at: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let err = with_connection_hint(
            &source,
            true,
            AppError::Engine("'mysqldump' failed: Can't connect to server".into()),
        );
        assert!(err.to_string().contains("host.docker.internal"), "{err}");

        let unchanged = with_connection_hint(&source, true, AppError::NotFound("version".into()));
        assert_eq!(unchanged.to_string(), "not found: version");
    }
}
