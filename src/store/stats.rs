use std::collections::HashMap;

use uuid::Uuid;

use crate::error::AppResult;

use super::MetadataStore;

impl MetadataStore {
    pub fn source_version_counts(&self) -> AppResult<HashMap<Uuid, i64>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT source_id, COUNT(*) FROM versions GROUP BY source_id")?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let count: i64 = row.get(1)?;
            Ok((id, count))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, count) = row?;
            if let Ok(id) = Uuid::parse_str(&id) {
                out.insert(id, count);
            }
        }
        Ok(out)
    }

    pub fn count_sources(&self) -> AppResult<i64> {
        let conn = self.lock();
        Ok(conn.query_row("SELECT COUNT(*) FROM sources", [], |row| row.get(0))?)
    }

    pub fn count_versions(&self) -> AppResult<i64> {
        let conn = self.lock();
        Ok(conn.query_row("SELECT COUNT(*) FROM versions", [], |row| row.get(0))?)
    }

    pub fn total_backup_bytes(&self) -> AppResult<i64> {
        let conn = self.lock();
        Ok(conn.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM versions WHERE status = 'completed'",
            [],
            |row| row.get(0),
        )?)
    }
}
