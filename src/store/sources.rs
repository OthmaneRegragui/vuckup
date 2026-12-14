use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::Source;

use super::rows::row_to_source;
use super::MetadataStore;

impl MetadataStore {
    pub fn insert_source(&self, source: &Source) -> AppResult<()> {
        let options = serde_json::to_string(&source.options)?;
        let keystone = source
            .keystone
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let schedule = source
            .schedule
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let conn = self.lock();
        conn.execute(
            r#"INSERT INTO sources
               (id, name, engine, host, port, database_name, username, options_json,
                backup_dir, keystone_json, keystone_target_id, keystone_bucket,
                schedule_json, next_backup_at, created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"#,
            params![
                source.id.to_string(),
                source.name,
                source.engine.as_str(),
                source.host,
                source.port.map(i64::from),
                source.database,
                source.username,
                options,
                source.backup_dir,
                keystone,
                source.keystone_target_id.map(|id| id.to_string()),
                source.keystone_bucket,
                schedule,
                source.next_backup_at.map(|at| at.to_rfc3339()),
                source.created_at.to_rfc3339(),
                source.updated_at.to_rfc3339(),
            ],
        )
        .map_err(|e| match e {
            rusqlite::Error::SqliteFailure(err, _)
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                AppError::Conflict(format!("source '{}' already exists", source.name))
            }
            other => AppError::from(other),
        })?;
        Ok(())
    }

    pub fn update_source(&self, source: &Source) -> AppResult<()> {
        let options = serde_json::to_string(&source.options)?;
        let keystone = source
            .keystone
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let schedule = source
            .schedule
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let conn = self.lock();
        let changed = conn.execute(
            r#"UPDATE sources SET
                 name = ?1, engine = ?2, host = ?3, port = ?4, database_name = ?5,
                 username = ?6, options_json = ?7, backup_dir = ?8, keystone_json = ?9,
                 keystone_target_id = ?10, keystone_bucket = ?11, schedule_json = ?12,
                 next_backup_at = ?13, updated_at = ?14
               WHERE id = ?15"#,
            params![
                source.name,
                source.engine.as_str(),
                source.host,
                source.port.map(i64::from),
                source.database,
                source.username,
                options,
                source.backup_dir,
                keystone,
                source.keystone_target_id.map(|id| id.to_string()),
                source.keystone_bucket,
                schedule,
                source.next_backup_at.map(|at| at.to_rfc3339()),
                source.updated_at.to_rfc3339(),
                source.id.to_string(),
            ],
        )?;
        if changed == 0 {
            return Err(AppError::NotFound("source not found".into()));
        }
        Ok(())
    }

    pub fn list_sources(&self) -> AppResult<Vec<Source>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM sources ORDER BY name COLLATE NOCASE")?;
        let rows = stmt.query_map([], row_to_source)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn find_source(&self, id: Uuid) -> AppResult<Option<Source>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM sources WHERE id = ?1")?;
        stmt.query_row(params![id.to_string()], row_to_source)
            .optional()?
            .transpose()
    }

    /// Resolve a source by UUID, exact name, or case-insensitive name.
    pub fn resolve_source(&self, needle: &str) -> AppResult<Option<Source>> {
        if let Ok(id) = Uuid::parse_str(needle) {
            if let Some(source) = self.find_source(id)? {
                return Ok(Some(source));
            }
        }
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT * FROM sources WHERE name = ?1 COLLATE NOCASE ORDER BY name LIMIT 1",
        )?;
        stmt.query_row(params![needle], row_to_source)
            .optional()?
            .transpose()
    }

    pub fn delete_source(&self, id: Uuid) -> AppResult<bool> {
        let conn = self.lock();
        let changed = conn.execute("DELETE FROM sources WHERE id = ?1", params![id.to_string()])?;
        Ok(changed > 0)
    }

    /// Sources whose scheduled backup is due at `now`.
    pub fn due_scheduled_sources(&self, now: DateTime<Utc>) -> AppResult<Vec<Source>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT * FROM sources
             WHERE schedule_json IS NOT NULL AND next_backup_at IS NOT NULL
               AND next_backup_at <= ?1
             ORDER BY next_backup_at",
        )?;
        let rows = stmt.query_map(params![now.to_rfc3339()], row_to_source)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Move a due source's next run forward. Returns `false` when another
    /// worker already claimed it (the row is no longer due).
    pub fn claim_scheduled_backup(
        &self,
        id: Uuid,
        next: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> AppResult<bool> {
        let conn = self.lock();
        let changed = conn.execute(
            "UPDATE sources SET next_backup_at = ?1
             WHERE id = ?2 AND schedule_json IS NOT NULL AND next_backup_at IS NOT NULL
               AND next_backup_at <= ?3",
            params![next.to_rfc3339(), id.to_string(), now.to_rfc3339()],
        )?;
        Ok(changed > 0)
    }

    pub fn last_version_times(&self) -> AppResult<std::collections::HashMap<Uuid, DateTime<Utc>>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT source_id, MAX(created_at) FROM versions GROUP BY source_id")?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let ts: String = row.get(1)?;
            Ok((id, ts))
        })?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, ts) = row?;
            if let (Ok(id), Ok(ts)) = (Uuid::parse_str(&id), super::rows::parse_ts(&ts)) {
                out.insert(id, ts);
            }
        }
        Ok(out)
    }
}
