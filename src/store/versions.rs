use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, Manifest, RemoteUpload};

use super::rows::row_to_version;
use super::MetadataStore;

impl MetadataStore {
    pub fn insert_version(&self, version: &BackupVersion) -> AppResult<()> {
        let manifest = version
            .manifest
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let remote = version
            .remote
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let conn = self.lock();
        conn.execute(
            r#"INSERT INTO versions
               (id, source_id, source_name, label, status, dir, size_bytes, artifact_count,
                checksum, manifest_json, remote_json, error, created_at, completed_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)"#,
            params![
                version.id.to_string(),
                version.source_id.to_string(),
                version.source_name,
                version.label,
                version.status.as_str(),
                version.dir,
                version.size_bytes,
                version.artifact_count,
                version.checksum,
                manifest,
                remote,
                version.error,
                version.created_at.to_rfc3339(),
                version.completed_at.map(|t| t.to_rfc3339()),
            ],
        )?;
        Ok(())
    }

    pub fn complete_version(
        &self,
        id: Uuid,
        size_bytes: i64,
        artifact_count: i64,
        checksum: &str,
        manifest: &Manifest,
    ) -> AppResult<()> {
        let manifest_json = serde_json::to_string(manifest)?;
        let conn = self.lock();
        let changed = conn.execute(
            r#"UPDATE versions SET
                 status = 'completed', size_bytes = ?2, artifact_count = ?3,
                 checksum = ?4, manifest_json = ?5, error = NULL, completed_at = ?6
               WHERE id = ?1"#,
            params![
                id.to_string(),
                size_bytes,
                artifact_count,
                checksum,
                manifest_json,
                Utc::now().to_rfc3339(),
            ],
        )?;
        if changed == 0 {
            return Err(AppError::NotFound("version not found".into()));
        }
        Ok(())
    }

    pub fn fail_version(&self, id: Uuid, error: &str) -> AppResult<()> {
        let conn = self.lock();
        conn.execute(
            r#"UPDATE versions SET status = 'failed', error = ?2, completed_at = ?3
               WHERE id = ?1"#,
            params![id.to_string(), error, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn update_version_remote(&self, id: Uuid, remote: &RemoteUpload) -> AppResult<()> {
        let json = serde_json::to_string(remote)?;
        let conn = self.lock();
        conn.execute(
            "UPDATE versions SET remote_json = ?2 WHERE id = ?1",
            params![id.to_string(), json],
        )?;
        Ok(())
    }

    pub fn list_versions(&self, source_id: Uuid, limit: usize) -> AppResult<Vec<BackupVersion>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT * FROM versions WHERE source_id = ?1
             ORDER BY created_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![source_id.to_string(), limit as i64], row_to_version)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn list_recent_versions(&self, limit: usize) -> AppResult<Vec<BackupVersion>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM versions ORDER BY created_at DESC LIMIT ?1")?;
        let rows = stmt.query_map(params![limit as i64], row_to_version)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn find_version(&self, id: Uuid) -> AppResult<Option<BackupVersion>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM versions WHERE id = ?1")?;
        stmt.query_row(params![id.to_string()], row_to_version)
            .optional()?
            .transpose()
    }

    pub fn delete_version(&self, id: Uuid) -> AppResult<bool> {
        let conn = self.lock();
        let changed = conn.execute(
            "DELETE FROM versions WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(changed > 0)
    }

    pub fn pending_versions(&self) -> AppResult<Vec<BackupVersion>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT * FROM versions WHERE status = 'pending' ORDER BY created_at")?;
        let rows = stmt.query_map([], row_to_version)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }
}
