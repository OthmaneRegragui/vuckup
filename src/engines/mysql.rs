use std::process::Stdio;

use tokio::process::Command;

use super::{execute_plans, tool_version, DumpContext, DumpOutput, PlannedArtifact};
use crate::error::{AppError, AppResult};
use crate::models::{Source, SourceOptions};

pub async fn dump(ctx: &DumpContext<'_>) -> AppResult<DumpOutput> {
    let version = tool_version("mysqldump").await;
    let family = ClientFamily::from_version(version.as_deref());
    let plans = dump_plans(ctx.source, ctx.secret, family)?;
    let mut output = execute_plans(ctx.out_dir, plans).await?;
    if let Some(version) = version {
        if !output.tools.iter().any(|t| t.starts_with("mysqldump")) {
            output.tools.push(version);
        }
    }
    Ok(output)
}

/// TLS policy requested for a MySQL/MariaDB connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    /// Encrypt when the server supports it, without validating the certificate.
    Prefer,
    /// Encrypt and validate the certificate chain and host name.
    Verify,
    /// Do not use TLS.
    Disable,
}

impl TlsMode {
    /// Read the mode from `SourceOptions::mysql_tls`. Absent means `prefer`,
    /// which matches mysqldump's long-standing behaviour.
    pub fn from_options(options: &SourceOptions) -> AppResult<Self> {
        match options.mysql_tls.as_deref().map(str::trim) {
            None | Some("") | Some("prefer") => Ok(Self::Prefer),
            Some("verify") => Ok(Self::Verify),
            Some("disable") => Ok(Self::Disable),
            Some(other) => Err(AppError::BadRequest(format!(
                "unsupported mysql_tls value '{other}' (use prefer, verify, or disable)"
            ))),
        }
    }
}

/// Which client tool set is installed. MariaDB's clients validate the server
/// certificate by default (11.4+), while MySQL's default is `PREFERRED`, so the
/// flags that produce the same policy differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientFamily {
    MariaDb,
    MySql,
}

impl ClientFamily {
    pub fn from_version(version: Option<&str>) -> Self {
        match version {
            Some(version) if version.to_ascii_lowercase().contains("mariadb") => Self::MariaDb,
            _ => Self::MySql,
        }
    }
}

/// Client flags that implement `mode` for the installed client family.
pub fn tls_flags(mode: TlsMode, family: ClientFamily) -> Vec<String> {
    let flag = match (mode, family) {
        (TlsMode::Prefer, ClientFamily::MariaDb) => "--ssl-verify-server-cert=0",
        (TlsMode::Prefer, ClientFamily::MySql) => return Vec::new(),
        (TlsMode::Verify, ClientFamily::MariaDb) => return Vec::new(),
        (TlsMode::Verify, ClientFamily::MySql) => "--ssl-mode=VERIFY_IDENTITY",
        (TlsMode::Disable, ClientFamily::MariaDb) => "--skip-ssl",
        (TlsMode::Disable, ClientFamily::MySql) => "--ssl-mode=DISABLED",
    };
    vec![flag.to_string()]
}

/// Build the `mysqldump` invocation.
///
/// `--routines --triggers --events` exports stored procedures/functions,
/// triggers, and scheduled events in addition to tables and data.
/// `--single-transaction --quick` keeps InnoDB dumps consistent without locking
/// the whole server, and `--hex-blob` makes binary column data safe to replay.
pub fn dump_plans(
    source: &Source,
    secret: &str,
    family: ClientFamily,
) -> AppResult<Vec<PlannedArtifact>> {
    let mut plan = PlannedArtifact::new("mysql.sql", "schema+data", "mysqldump")
        .arg("--single-transaction")
        .arg("--quick")
        .arg("--routines")
        .arg("--triggers")
        .arg("--events")
        .arg("--no-tablespaces")
        .arg("--hex-blob")
        .arg("--default-character-set=utf8mb4")
        .timeout(source.options.timeout_secs);

    for flag in tls_flags(TlsMode::from_options(&source.options)?, family) {
        plan = plan.arg(flag);
    }
    if let Some(host) = source.host.as_deref().filter(|h| !h.is_empty()) {
        plan = plan.arg("--host").arg(host);
    }
    if let Some(port) = source.effective_port() {
        plan = plan.arg("--port").arg(port.to_string());
    }
    if let Some(user) = source.username.as_deref().filter(|u| !u.is_empty()) {
        plan = plan.arg("--user").arg(user);
    }

    plan = plan.arg("--databases").arg(&source.database);
    plan.args.extend(source.options.extra_args.iter().cloned());
    plan.env = connection_env(secret);
    Ok(vec![plan])
}

fn connection_env(secret: &str) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if !secret.is_empty() {
        env.push(("MYSQL_PWD".to_string(), secret.to_string()));
    }
    env
}

/// Verify connectivity with the `mysql` client, or a no-data `mysqldump`.
pub async fn probe(source: &Source, secret: &str) -> AppResult<String> {
    let env = connection_env(secret);
    let mode = TlsMode::from_options(&source.options)?;

    if which::which("mysql").is_ok() {
        let family = ClientFamily::from_version(tool_version("mysql").await.as_deref());
        let mut command = Command::new("mysql");
        command.arg("--batch").arg("--skip-column-names");
        command.args(connection_args(source, family, mode));
        command
            .arg("--database")
            .arg(&source.database)
            .arg("--execute")
            .arg("SELECT CONCAT(DATABASE(), ' | ', VERSION());");
        let output = command
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|e| AppError::Engine(format!("failed to run mysql: {e}")))?;
        if !output.status.success() {
            return Err(AppError::Engine(format!(
                "MySQL connection failed: {}",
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

    if which::which("mysqldump").is_ok() {
        let family = ClientFamily::from_version(tool_version("mysqldump").await.as_deref());
        let mut command = Command::new("mysqldump");
        command.arg("--no-data").arg("--skip-comments");
        command.args(connection_args(source, family, mode));
        command.arg("--databases").arg(&source.database);
        let output = command
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| AppError::Engine(format!("failed to run mysqldump: {e}")))?;
        if !output.status.success() {
            return Err(AppError::Engine(format!(
                "MySQL connection failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        return Ok(
            "connected (verified with mysqldump; install mysql for a version banner)".into(),
        );
    }

    Err(AppError::Engine(
        "neither 'mysql' nor 'mysqldump' is on PATH; install the MySQL/MariaDB client tools".into(),
    ))
}

fn connection_args(source: &Source, family: ClientFamily, mode: TlsMode) -> Vec<String> {
    let mut args = tls_flags(mode, family);
    if let Some(host) = source.host.as_deref().filter(|h| !h.is_empty()) {
        args.push("--host".to_string());
        args.push(host.to_string());
    }
    if let Some(port) = source.effective_port() {
        args.push("--port".to_string());
        args.push(port.to_string());
    }
    if let Some(user) = source.username.as_deref().filter(|u| !u.is_empty()) {
        args.push("--user".to_string());
        args.push(user.to_string());
    }
    args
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
            name: "shop".into(),
            engine: EngineKind::Mysql,
            host: Some("mysql.internal".into()),
            port: Some(3307),
            database: "shop".into(),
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
    fn plan_exports_schema_objects_and_uses_env_password() {
        let plans = dump_plans(&source(), "hunter2", ClientFamily::MariaDb).expect("plans");
        assert_eq!(plans.len(), 1);
        let plan = &plans[0];
        assert_eq!(plan.program, "mysqldump");
        for expected in [
            "--routines",
            "--triggers",
            "--events",
            "--single-transaction",
            "--hex-blob",
        ] {
            assert!(
                plan.args.iter().any(|a| a == expected),
                "missing {expected}"
            );
        }
        assert!(plan.args.iter().any(|a| a == "--databases"));
        assert!(plan.args.iter().any(|a| a == "shop"));
        assert!(plan.args.iter().any(|a| a == "--host"));
        assert!(plan.args.iter().any(|a| a == "mysql.internal"));
        assert!(plan.args.iter().any(|a| a == "3307"));
        assert!(!plan.args.iter().any(|a| a.contains("hunter2")));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "MYSQL_PWD" && v == "hunter2"));
    }

    fn with_tls(mode: &str) -> Source {
        let mut source = source();
        source.options.mysql_tls = Some(mode.into());
        source
    }

    #[test]
    fn client_family_is_detected_from_the_version_banner() {
        assert_eq!(
            ClientFamily::from_version(Some("mysqldump from 11.8.9-MariaDB, client 10.20")),
            ClientFamily::MariaDb
        );
        assert_eq!(
            ClientFamily::from_version(Some("mysqldump  Ver 8.4.11 for Linux on x86_64 (MySQL)")),
            ClientFamily::MySql
        );
        assert_eq!(ClientFamily::from_version(None), ClientFamily::MySql);
    }

    #[test]
    fn default_tls_policy_encrypts_without_verifying() {
        // MariaDB verifies server certificates by default; a self-signed server
        // common in local setups would otherwise fail every dump.
        let plan = &dump_plans(&source(), "pw", ClientFamily::MariaDb).expect("plans")[0];
        assert!(plan.args.iter().any(|a| a == "--ssl-verify-server-cert=0"));
        assert!(!plan.args.iter().any(|a| a == "--skip-ssl"));

        let plan = &dump_plans(&source(), "pw", ClientFamily::MySql).expect("plans")[0];
        assert!(!plan.args.iter().any(|a| a.starts_with("--ssl")));
    }

    #[test]
    fn tls_policy_maps_to_family_flags() {
        assert_eq!(
            tls_flags(TlsMode::Verify, ClientFamily::MySql),
            vec!["--ssl-mode=VERIFY_IDENTITY"]
        );
        assert!(tls_flags(TlsMode::Verify, ClientFamily::MariaDb).is_empty());
        assert_eq!(
            tls_flags(TlsMode::Disable, ClientFamily::MariaDb),
            vec!["--skip-ssl"]
        );
        assert_eq!(
            tls_flags(TlsMode::Disable, ClientFamily::MySql),
            vec!["--ssl-mode=DISABLED"]
        );

        let plan =
            &dump_plans(&with_tls("disable"), "pw", ClientFamily::MariaDb).expect("plans")[0];
        assert_eq!(
            plan.args
                .iter()
                .filter(|a| a.starts_with("--ssl") || a.starts_with("--skip-ssl"))
                .count(),
            1
        );
    }

    #[test]
    fn unknown_tls_policy_is_rejected() {
        let Err(err) = dump_plans(&with_tls("nope"), "pw", ClientFamily::MariaDb) else {
            panic!("an unknown mysql_tls value must be rejected");
        };
        assert!(
            err.to_string()
                .contains("unsupported mysql_tls value 'nope'"),
            "{err}"
        );
    }
}
