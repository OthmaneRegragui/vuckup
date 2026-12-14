use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use super::{execute_plans, Artifact, DumpContext, DumpOutput, PlannedArtifact};
use crate::error::{AppError, AppResult};
use crate::models::Source;

pub async fn dump(ctx: &DumpContext<'_>) -> AppResult<DumpOutput> {
    let db_path = Path::new(&ctx.source.database);
    if !db_path.exists() {
        return Err(AppError::Engine(format!(
            "SQLite database '{}' does not exist",
            db_path.display()
        )));
    }

    let mut artifacts = Vec::new();
    let mut tools = Vec::new();

    if which::which("sqlite3").is_ok() {
        let plan = PlannedArtifact::new("sqlite.sql", "schema+data", "sqlite3")
            .arg(ctx.source.database.clone())
            .arg(".dump")
            .timeout(ctx.source.options.timeout_secs);
        let output = execute_plans(ctx.out_dir, vec![plan]).await?;
        artifacts.extend(output.artifacts);
        tools.extend(output.tools);
    }

    // Always produce a binary snapshot when the CLI is missing; also when the
    // operator explicitly asks for one. The SQL dump is the portable artifact,
    // the snapshot is a byte-exact restore source.
    if artifacts.is_empty() || ctx.source.options.sqlite_snapshot {
        let snapshot_path = ctx.out_dir.join("snapshot.sqlite");
        snapshot(db_path, &snapshot_path, ctx.source.options.timeout_secs).await?;
        artifacts.push(Artifact {
            name: "snapshot.sqlite".to_string(),
            kind: "sqlite-snapshot".to_string(),
            path: snapshot_path,
        });
        tools.push(format!("rusqlite (bundled SQLite {})", rusqlite::version()));
    }

    Ok(DumpOutput { artifacts, tools })
}

/// Copy a live SQLite database through the online backup API, which produces a
/// consistent snapshot even when the source has an active writer.
async fn snapshot(source: &Path, destination: &Path, timeout_secs: Option<u64>) -> AppResult<()> {
    let source: PathBuf = source.to_path_buf();
    let destination: PathBuf = destination.to_path_buf();
    if destination.exists() {
        std::fs::remove_file(&destination)?;
    }

    let task = tokio::task::spawn_blocking(move || -> AppResult<()> {
        let src = Connection::open_with_flags(&source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut dst = Connection::open(&destination)?;
        let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
        backup.run_to_completion(5, Duration::from_millis(25), None)?;
        Ok(())
    });

    match timeout_secs {
        Some(secs) => match tokio::time::timeout(Duration::from_secs(secs), task).await {
            Ok(result) => {
                result.map_err(|e| AppError::Internal(format!("snapshot task failed: {e}")))?
            }
            Err(_) => Err(AppError::Engine(format!(
                "SQLite snapshot timed out after {secs}s"
            ))),
        },
        None => task
            .await
            .map_err(|e| AppError::Internal(format!("snapshot task failed: {e}")))?,
    }
}

/// Verify the database opens, passes an integrity check, and report the
/// SQLite version.
pub fn probe(source: &Source) -> AppResult<String> {
    let path = Path::new(&source.database);
    if !path.exists() {
        return Err(AppError::Engine(format!(
            "SQLite database '{}' does not exist",
            path.display()
        )));
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if !integrity.eq_ignore_ascii_case("ok") {
        return Err(AppError::Engine(format!(
            "SQLite integrity check failed: {integrity}"
        )));
    }
    let version: String = conn.query_row("SELECT sqlite_version()", [], |row| row.get(0))?;
    Ok(format!(
        "{} | SQLite {version} | integrity ok",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EngineKind, SourceOptions};
    use chrono::Utc;
    use uuid::Uuid;

    fn create_sample_db(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);
            CREATE TABLE audit (id INTEGER PRIMARY KEY, message TEXT);
            CREATE TRIGGER users_audit AFTER INSERT ON users
            BEGIN
                INSERT INTO audit(message) VALUES ('user ' || NEW.email);
            END;
            INSERT INTO users(id, email) VALUES (1, 'alice@example.com');
            INSERT INTO users(id, email) VALUES (2, 'bob@example.com');
            "#,
        )
        .unwrap();
    }

    fn source_for(path: &Path, snapshot: bool) -> Source {
        let now = Utc::now();
        Source {
            id: Uuid::new_v4(),
            name: "local".into(),
            engine: EngineKind::Sqlite,
            host: None,
            port: None,
            database: path.to_string_lossy().to_string(),
            username: None,
            options: SourceOptions {
                sqlite_snapshot: snapshot,
                ..SourceOptions::default()
            },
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

    #[tokio::test]
    async fn dumps_schema_triggers_and_data() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("app.db");
        create_sample_db(&db);
        let source = source_for(&db, false);

        let out = tmp.path().join("out");
        let result = dump(&DumpContext {
            source: &source,
            secret: "",
            out_dir: &out,
        })
        .await
        .unwrap();

        assert!(!result.artifacts.is_empty());
        let dump_file = result
            .artifacts
            .iter()
            .find(|a| a.name == "sqlite.sql")
            .expect("sqlite.sql artifact");
        let sql = std::fs::read_to_string(&dump_file.path).unwrap();
        assert!(sql.contains("CREATE TABLE users"));
        assert!(sql.contains("CREATE TRIGGER users_audit"));
        assert!(sql.contains("INSERT INTO users"));
        assert!(sql.contains("alice@example.com"));
    }

    #[tokio::test]
    async fn snapshot_is_a_queryable_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("app.db");
        create_sample_db(&db);
        let source = source_for(&db, true);

        let out = tmp.path().join("out");
        let result = dump(&DumpContext {
            source: &source,
            secret: "",
            out_dir: &out,
        })
        .await
        .unwrap();

        let snapshot = result
            .artifacts
            .iter()
            .find(|a| a.name == "snapshot.sqlite")
            .expect("snapshot artifact");
        let conn = Connection::open(&snapshot.path).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn probe_reports_integrity_and_version() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("app.db");
        create_sample_db(&db);
        let source = source_for(&db, false);
        let text = probe(&source).unwrap();
        assert!(text.contains("integrity ok"));
        assert!(text.contains("SQLite"));
    }
}
