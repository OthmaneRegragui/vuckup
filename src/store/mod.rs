//! SQLite-backed metadata store. The type is declared here alongside the
//! schema; CRUD lives in `sources`, `versions`, and `stats`.

pub mod secrets;

mod keystone_targets;
mod rows;
mod settings;
mod sources;
mod stats;
mod versions;

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppResult;

const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS sources (
    id             TEXT PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE,
    engine         TEXT NOT NULL,
    host           TEXT,
    port           INTEGER,
    database_name  TEXT NOT NULL,
    username       TEXT,
    options_json   TEXT NOT NULL DEFAULT '{}',
    backup_dir     TEXT,
    keystone_json  TEXT,
    keystone_target_id TEXT,
    keystone_bucket TEXT,
    schedule_json  TEXT,
    next_backup_at TEXT,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS versions (
    id             TEXT PRIMARY KEY,
    source_id      TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    source_name    TEXT NOT NULL,
    label          TEXT,
    status         TEXT NOT NULL,
    dir            TEXT NOT NULL,
    size_bytes     INTEGER NOT NULL DEFAULT 0,
    artifact_count INTEGER NOT NULL DEFAULT 0,
    checksum       TEXT,
    manifest_json  TEXT,
    remote_json    TEXT,
    error          TEXT,
    created_at     TEXT NOT NULL,
    completed_at   TEXT
);

CREATE INDEX IF NOT EXISTS idx_versions_source_created
    ON versions(source_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_versions_created
    ON versions(created_at DESC);

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS keystone_targets (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    base_url        TEXT NOT NULL,
    upload_manifest INTEGER NOT NULL DEFAULT 1,
    is_default      INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);
"#;

/// SQLite-backed metadata store for sources and versions.
///
/// A single connection guarded by a mutex is enough for a local backup tool:
/// operations are short, and heavy dump work never holds the lock.
pub struct MetadataStore {
    conn: Mutex<Connection>,
}

impl MetadataStore {
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        migrate_source_columns(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Add columns introduced after the first release. `CREATE TABLE IF NOT
/// EXISTS` does not alter existing tables, so older databases need this.
fn migrate_source_columns(conn: &Connection) -> AppResult<()> {
    let columns = table_columns(conn, "sources")?;
    if !columns.iter().any(|c| c == "keystone_target_id") {
        conn.execute("ALTER TABLE sources ADD COLUMN keystone_target_id TEXT", [])?;
    }
    if !columns.iter().any(|c| c == "keystone_bucket") {
        // The bucket used to live on the Keystone server, then per-source
        // folders existed. Copy the old value onto every source before the old
        // columns disappear.
        conn.execute("ALTER TABLE sources ADD COLUMN keystone_bucket TEXT", [])?;
        backfill_source_buckets(conn)?;
    }
    if !columns.iter().any(|c| c == "schedule_json") {
        conn.execute("ALTER TABLE sources ADD COLUMN schedule_json TEXT", [])?;
    }
    if !columns.iter().any(|c| c == "next_backup_at") {
        conn.execute("ALTER TABLE sources ADD COLUMN next_backup_at TEXT", [])?;
    }
    if columns.iter().any(|c| c == "keystone_folder") {
        conn.execute("ALTER TABLE sources DROP COLUMN keystone_folder", [])?;
    }
    if table_columns(conn, "keystone_targets")?
        .iter()
        .any(|c| c == "bucket")
    {
        conn.execute("ALTER TABLE keystone_targets DROP COLUMN bucket", [])?;
    }
    Ok(())
}

/// Give existing sources the bucket they were uploading to before buckets
/// moved from servers onto sources. Explicit per-source config wins over the
/// deployment default.
fn backfill_source_buckets(conn: &Connection) -> AppResult<()> {
    let targets_have_bucket = table_columns(conn, "keystone_targets")?
        .iter()
        .any(|c| c == "bucket");
    if targets_have_bucket {
        conn.execute(
            "UPDATE sources SET keystone_bucket = (
                 SELECT bucket FROM keystone_targets
                 WHERE keystone_targets.id = sources.keystone_target_id)
             WHERE keystone_bucket IS NULL AND keystone_target_id IS NOT NULL",
            [],
        )?;
    }

    let legacy_inline: Vec<(String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, keystone_json FROM sources
             WHERE keystone_bucket IS NULL AND keystone_json IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, json) in legacy_inline {
        let Ok(config) = serde_json::from_str::<serde_json::Value>(&json) else {
            continue;
        };
        let Some(bucket) = config.get("bucket").and_then(|value| value.as_str()) else {
            continue;
        };
        if !bucket.trim().is_empty() {
            conn.execute(
                "UPDATE sources SET keystone_bucket = ?1 WHERE id = ?2",
                params![bucket.trim(), id],
            )?;
        }
    }

    if targets_have_bucket {
        conn.execute(
            "UPDATE sources SET keystone_bucket = (
                 SELECT bucket FROM keystone_targets WHERE is_default = 1 LIMIT 1)
             WHERE keystone_bucket IS NULL",
            [],
        )?;
    }

    // Before named servers existed the default lived in `settings`.
    let legacy_default = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'keystone_defaults'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    if let Some(raw) = legacy_default {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(bucket) = value
                .get("bucket")
                .and_then(|value| value.as_str())
                .filter(|bucket| !bucket.trim().is_empty())
            {
                conn.execute(
                    "UPDATE sources SET keystone_bucket = ?1 WHERE keystone_bucket IS NULL",
                    params![bucket.trim()],
                )?;
            }
        }
    }
    Ok(())
}

fn table_columns(conn: &Connection, table: &str) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut columns = Vec::new();
    for row in rows {
        columns.push(row?);
    }
    Ok(columns)
}

/// Mark any version left `pending` by a crash as failed. Called once at
/// startup, before the server begins serving requests.
pub fn recover_interrupted_versions(store: &MetadataStore) -> AppResult<usize> {
    let pending = store.pending_versions()?;
    let count = pending.len();
    for version in pending {
        store.fail_version(
            version.id,
            "interrupted: vuckup stopped before this backup completed",
        )?;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{EngineKind, Frequency, Schedule, Source, SourceDraft, SourceOptions};
    use chrono::{Duration, Utc};
    use uuid::Uuid;

    fn legacy_database(path: &Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            r#"
            CREATE TABLE sources (
                id             TEXT PRIMARY KEY,
                name           TEXT NOT NULL UNIQUE,
                engine         TEXT NOT NULL,
                host           TEXT,
                port           INTEGER,
                database_name  TEXT NOT NULL,
                username       TEXT,
                options_json   TEXT NOT NULL DEFAULT '{}',
                backup_dir     TEXT,
                keystone_json  TEXT,
                keystone_target_id TEXT,
                keystone_folder TEXT,
                created_at     TEXT NOT NULL,
                updated_at     TEXT NOT NULL
            );
            CREATE TABLE keystone_targets (
                id              TEXT PRIMARY KEY,
                name            TEXT NOT NULL UNIQUE,
                base_url        TEXT NOT NULL,
                bucket          TEXT NOT NULL,
                upload_manifest INTEGER NOT NULL DEFAULT 1,
                is_default      INTEGER NOT NULL DEFAULT 0,
                created_at      TEXT NOT NULL,
                updated_at      TEXT NOT NULL
            );
            INSERT INTO keystone_targets VALUES
                ('11111111-1111-1111-1111-111111111111', 'Main',
                 'https://keystone.example', 'prod-bucket', 1, 1,
                 '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');
            INSERT INTO sources VALUES
                ('22222222-2222-2222-2222-222222222222', 'saved-server', 'sqlite',
                 NULL, NULL, '/tmp/a.db', NULL, '{}', 'database1', NULL,
                 '11111111-1111-1111-1111-111111111111', 'legacy-folder',
                 '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');
            INSERT INTO sources VALUES
                ('33333333-3333-3333-3333-333333333333', 'inline-server', 'sqlite',
                 NULL, NULL, '/tmp/b.db', NULL, '{}', NULL,
                 '{"base_url":"https://inline.example","bucket":"inline-bucket","upload_manifest":true}',
                 NULL, NULL,
                 '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');
            INSERT INTO sources VALUES
                ('44444444-4444-4444-4444-444444444444', 'inherits-default', 'sqlite',
                 NULL, NULL, '/tmp/c.db', NULL, '{}', NULL, NULL, NULL, NULL,
                 '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');
            "#,
        )
        .unwrap();
    }

    #[test]
    fn legacy_keystone_columns_move_the_bucket_onto_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vuckup.db");
        legacy_database(&path);

        let store = MetadataStore::open(&path).unwrap();
        let bucket = |id: &str| {
            store
                .find_source(Uuid::parse_str(id).unwrap())
                .unwrap()
                .unwrap()
                .keystone_bucket
        };

        assert_eq!(
            bucket("22222222-2222-2222-2222-222222222222").as_deref(),
            Some("prod-bucket"),
            "saved server's old bucket is copied onto the source"
        );
        assert_eq!(
            bucket("33333333-3333-3333-3333-333333333333").as_deref(),
            Some("inline-bucket"),
            "inline target's old bucket is copied onto the source"
        );
        assert_eq!(
            bucket("44444444-4444-4444-4444-444444444444").as_deref(),
            Some("prod-bucket"),
            "sources without config inherit the old default"
        );

        let conn = Connection::open(&path).unwrap();
        assert!(
            !table_columns(&conn, "sources")
                .unwrap()
                .iter()
                .any(|c| c == "keystone_folder"),
            "the per-source folder column is gone"
        );
        assert!(
            !table_columns(&conn, "keystone_targets")
                .unwrap()
                .iter()
                .any(|c| c == "bucket"),
            "the server bucket column is gone"
        );
    }

    #[test]
    fn due_schedules_are_claimed_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = MetadataStore::open(&dir.path().join("vuckup.db")).unwrap();

        let mut source = Source::new(SourceDraft {
            name: "nightly".into(),
            engine: EngineKind::Sqlite,
            host: None,
            port: None,
            database: "/tmp/nightly.db".into(),
            username: None,
            options: SourceOptions::default(),
            backup_dir: Some("nightly".into()),
            keystone: None,
            keystone_target_id: None,
            keystone_bucket: None,
        });
        let now = Utc::now();
        source.schedule = Some(Schedule {
            frequency: Frequency::Daily,
            weekday: None,
            day: None,
            time: "03:00".into(),
            timezone: "UTC".into(),
        });
        source.next_backup_at = Some(now - Duration::minutes(5));
        store.insert_source(&source).unwrap();

        let due = store.due_scheduled_sources(now).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(
            due[0].schedule.as_ref().unwrap().frequency,
            Frequency::Daily
        );
        assert!(
            store
                .due_scheduled_sources(now + Duration::minutes(1))
                .unwrap()
                .len()
                == 1,
            "still inside the window"
        );

        let next = now + Duration::days(1);
        assert!(store.claim_scheduled_backup(source.id, next, now).unwrap());
        assert!(
            !store.claim_scheduled_backup(source.id, next, now).unwrap(),
            "a second worker cannot claim the same slot"
        );
        assert!(store.due_scheduled_sources(now).unwrap().is_empty());

        let loaded = store.find_source(source.id).unwrap().unwrap();
        assert_eq!(loaded.next_backup_at, Some(next));

        // Disabling the rule removes it from the due query.
        source.schedule = None;
        source.next_backup_at = None;
        store.update_source(&source).unwrap();
        assert!(store
            .due_scheduled_sources(now + Duration::days(2))
            .unwrap()
            .is_empty());
    }
}
