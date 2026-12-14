use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::KeystoneTarget;

use super::rows::parse_ts;
use super::MetadataStore;

fn row_to_target(row: &rusqlite::Row<'_>) -> rusqlite::Result<AppResult<KeystoneTarget>> {
    let id: String = row.get("id")?;
    let name: String = row.get("name")?;
    let created_at: String = row.get("created_at")?;
    let updated_at: String = row.get("updated_at")?;
    Ok((|| {
        Ok(KeystoneTarget {
            id: Uuid::parse_str(&id)
                .map_err(|e| AppError::Internal(format!("invalid Keystone target id: {e}")))?,
            name,
            base_url: row.get("base_url")?,
            upload_manifest: row.get::<_, i64>("upload_manifest")? != 0,
            is_default: row.get::<_, i64>("is_default")? != 0,
            created_at: parse_ts(&created_at)
                .map_err(|e| AppError::Internal(format!("invalid target created_at: {e}")))?,
            updated_at: parse_ts(&updated_at)
                .map_err(|e| AppError::Internal(format!("invalid target updated_at: {e}")))?,
        })
    })())
}

fn map_constraint(err: rusqlite::Error, name: &str) -> AppError {
    match err {
        rusqlite::Error::SqliteFailure(err, _)
            if err.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            AppError::Conflict(format!("a Keystone server named '{name}' already exists"))
        }
        other => AppError::from(other),
    }
}

impl MetadataStore {
    pub fn list_keystone_targets(&self) -> AppResult<Vec<KeystoneTarget>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT * FROM keystone_targets
             ORDER BY is_default DESC, name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([], row_to_target)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn find_keystone_target(&self, id: Uuid) -> AppResult<Option<KeystoneTarget>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT * FROM keystone_targets WHERE id = ?1")?;
        stmt.query_row(params![id.to_string()], row_to_target)
            .optional()?
            .transpose()
    }

    pub fn default_keystone_target(&self) -> AppResult<Option<KeystoneTarget>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT * FROM keystone_targets WHERE is_default = 1 LIMIT 1")?;
        stmt.query_row([], row_to_target).optional()?.transpose()
    }

    pub fn insert_keystone_target(&self, target: &KeystoneTarget) -> AppResult<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        if target.is_default {
            tx.execute("UPDATE keystone_targets SET is_default = 0", [])?;
        }
        tx.execute(
            r#"INSERT INTO keystone_targets
               (id, name, base_url, upload_manifest, is_default,
                created_at, updated_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"#,
            params![
                target.id.to_string(),
                target.name,
                target.base_url,
                i64::from(target.upload_manifest),
                i64::from(target.is_default),
                target.created_at.to_rfc3339(),
                target.updated_at.to_rfc3339(),
            ],
        )
        .map_err(|e| map_constraint(e, &target.name))?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_keystone_target(&self, target: &KeystoneTarget) -> AppResult<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        if target.is_default {
            tx.execute("UPDATE keystone_targets SET is_default = 0", [])?;
        }
        let changed = tx
            .execute(
                r#"UPDATE keystone_targets SET
                     name = ?1, base_url = ?2,
                     upload_manifest = ?3, is_default = ?4, updated_at = ?5
                   WHERE id = ?6"#,
                params![
                    target.name,
                    target.base_url,
                    i64::from(target.upload_manifest),
                    i64::from(target.is_default),
                    target.updated_at.to_rfc3339(),
                    target.id.to_string(),
                ],
            )
            .map_err(|e| map_constraint(e, &target.name))?;
        if changed == 0 {
            return Err(AppError::NotFound("Keystone server not found".into()));
        }
        tx.commit()?;
        Ok(())
    }

    /// Remove a target, its source references, and make sure another target is
    /// promoted if the deleted one was the default.
    pub fn delete_keystone_target(&self, id: Uuid) -> AppResult<bool> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE sources SET keystone_target_id = NULL WHERE keystone_target_id = ?1",
            params![id.to_string()],
        )?;
        let changed = tx.execute(
            "DELETE FROM keystone_targets WHERE id = ?1",
            params![id.to_string()],
        )?;
        if changed > 0 {
            let has_default: i64 = tx.query_row(
                "SELECT COUNT(*) FROM keystone_targets WHERE is_default = 1",
                [],
                |row| row.get(0),
            )?;
            if has_default == 0 {
                if let Some(next) = tx
                    .query_row(
                        "SELECT id FROM keystone_targets ORDER BY name COLLATE NOCASE LIMIT 1",
                        [],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                {
                    tx.execute(
                        "UPDATE keystone_targets SET is_default = 1 WHERE id = ?1",
                        params![next],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    pub fn set_default_keystone_target(&self, id: Option<Uuid>) -> AppResult<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("UPDATE keystone_targets SET is_default = 0", [])?;
        if let Some(id) = id {
            let changed = tx.execute(
                "UPDATE keystone_targets SET is_default = 1, updated_at = ?1 WHERE id = ?2",
                params![Utc::now().to_rfc3339(), id.to_string()],
            )?;
            if changed == 0 {
                return Err(AppError::NotFound("Keystone server not found".into()));
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::KeystoneTarget;

    fn store() -> (tempfile::TempDir, MetadataStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = MetadataStore::open(&dir.path().join("vuckup.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn targets_roundtrip_and_keep_a_single_default() {
        let (_dir, store) = store();
        let mut first = KeystoneTarget::new("Primary", "https://a.example", true);
        first.is_default = true;
        store.insert_keystone_target(&first).unwrap();

        let second = KeystoneTarget::new("Archive", "https://b.example", false);
        store.insert_keystone_target(&second).unwrap();

        let default = store.default_keystone_target().unwrap().unwrap();
        assert_eq!(default.id, first.id);

        store.set_default_keystone_target(Some(second.id)).unwrap();
        let default = store.default_keystone_target().unwrap().unwrap();
        assert_eq!(default.id, second.id);

        assert!(store.delete_keystone_target(second.id).unwrap());
        let default = store.default_keystone_target().unwrap().unwrap();
        assert_eq!(default.id, first.id, "remaining target is promoted");
    }

    #[test]
    fn duplicate_names_are_rejected() {
        let (_dir, store) = store();
        let target = KeystoneTarget::new("Primary", "https://a.example", true);
        store.insert_keystone_target(&target).unwrap();
        let mut duplicate = target.clone();
        duplicate.id = Uuid::new_v4();
        let err = store.insert_keystone_target(&duplicate).unwrap_err();
        assert!(matches!(err, AppError::Conflict(_)), "{err}");
    }
}
