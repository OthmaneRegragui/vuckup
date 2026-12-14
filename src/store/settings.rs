use rusqlite::{params, OptionalExtension};

use crate::error::{AppError, AppResult};
use crate::models::{KeystoneDefaults, KeystoneTarget};

use super::MetadataStore;

const KEYSTONE_DEFAULTS: &str = "keystone_defaults";

impl MetadataStore {
    pub fn get_setting(&self, key: &str) -> AppResult<Option<String>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT value FROM settings WHERE key = ?1")?;
        let value = stmt.query_row(params![key], |row| row.get(0)).optional()?;
        Ok(value)
    }

    pub fn set_setting(&self, key: &str, value: Option<&str>) -> AppResult<()> {
        let conn = self.lock();
        match value {
            Some(value) => {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )?;
            }
            None => {
                conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
            }
        }
        Ok(())
    }

    pub fn keystone_defaults(&self) -> AppResult<Option<KeystoneDefaults>> {
        let Some(raw) = self.get_setting(KEYSTONE_DEFAULTS)? else {
            return Ok(None);
        };
        serde_json::from_str::<KeystoneDefaults>(&raw)
            .map(Some)
            .map_err(|e| AppError::Internal(format!("invalid stored Keystone defaults: {e}")))
    }

    pub fn set_keystone_defaults(&self, defaults: Option<&KeystoneDefaults>) -> AppResult<()> {
        let raw = defaults.map(serde_json::to_string).transpose()?;
        self.set_setting(KEYSTONE_DEFAULTS, raw.as_deref())
    }

    /// Convert the pre-targets `keystone_defaults` setting into a named target
    /// so databases created before the multi-server UI keep working. Returns
    /// the migrated target, if any.
    pub fn migrate_legacy_keystone_defaults(&self) -> AppResult<Option<KeystoneTarget>> {
        if !self.list_keystone_targets()?.is_empty() {
            return Ok(None);
        }
        let Some(defaults) = self.keystone_defaults()? else {
            return Ok(None);
        };
        let mut target =
            KeystoneTarget::new("Default", defaults.base_url, defaults.upload_manifest);
        target.is_default = true;
        self.insert_keystone_target(&target)?;
        self.set_setting(KEYSTONE_DEFAULTS, None)?;
        Ok(Some(target))
    }
}
