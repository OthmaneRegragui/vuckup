//! Secret storage for database passwords and Keystone bot keys.
//!
//! The OS keyring is preferred. When it is unreachable — common on headless
//! servers or minimal containers — vuckup falls back to an AES-256-GCM
//! encrypted file under `<data_dir>/secrets`, keyed either by
//! `VUCKUP_ENCRYPTION_TOKEN` or by a generated `secret.key` (0600).

mod file;
mod keyring;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing::{info, warn};

use crate::config::{SecretBackend, Settings};
use crate::error::{AppError, AppResult};

use file::EncryptedFileStore;
use keyring::keyring_reachable;

pub struct SecretStore {
    service: String,
    backend: SecretBackend,
    keyring_usable: bool,
    warned: AtomicBool,
    fallback: EncryptedFileStore,
}

impl SecretStore {
    pub fn new(settings: &Settings) -> AppResult<Self> {
        let keyring_usable = match settings.secret_backend {
            SecretBackend::File => false,
            SecretBackend::Keyring => true,
            SecretBackend::Auto => keyring_reachable(),
        };
        if settings.secret_backend == SecretBackend::Keyring && !keyring_usable {
            return Err(AppError::Secret(
                "VUCKUP_SECRET_BACKEND=keyring but no OS keyring is reachable".into(),
            ));
        }
        let fallback = EncryptedFileStore::open(
            &settings.secrets_dir(),
            settings.encryption_token.as_deref(),
            &settings.fallback_key_path(),
        )?;
        info!(
            backend = if keyring_usable {
                "keyring"
            } else {
                "encrypted-file"
            },
            "secret store ready"
        );
        Ok(Self {
            service: settings.keyring_service.clone(),
            backend: settings.secret_backend,
            keyring_usable,
            warned: AtomicBool::new(false),
            fallback,
        })
    }

    /// Force the encrypted-file backend. Used by tests.
    pub fn for_tests(data_dir: &Path) -> AppResult<Self> {
        let settings = Settings {
            data_dir: data_dir.to_path_buf(),
            backup_root: data_dir.join("backups"),
            database_path: data_dir.join("vuckup.db"),
            secret_backend: SecretBackend::File,
            ..Settings::default()
        };
        settings.ensure_dirs()?;
        Self::new(&settings)
    }

    pub fn active_backend(&self) -> &'static str {
        if self.keyring_usable {
            "keyring"
        } else {
            "encrypted-file"
        }
    }

    pub fn set(&self, account: &str, value: &str) -> AppResult<()> {
        if value.is_empty() {
            return self.delete(account);
        }
        if self.keyring_usable {
            match self.keyring_set(account, value) {
                Ok(()) => return Ok(()),
                Err(err) if self.backend == SecretBackend::Auto => {
                    self.warn_once(&err);
                }
                Err(err) => return Err(err),
            }
        }
        self.fallback.set(account, value)
    }

    pub fn get(&self, account: &str) -> AppResult<Option<String>> {
        if self.keyring_usable {
            match self.keyring_get(account) {
                Ok(Some(value)) => return Ok(Some(value)),
                Ok(None) => {}
                Err(err) if self.backend == SecretBackend::Auto => {
                    self.warn_once(&err);
                }
                Err(err) => return Err(err),
            }
        }
        self.fallback.get(account)
    }

    pub fn has(&self, account: &str) -> bool {
        matches!(self.get(account), Ok(Some(_)))
    }

    pub fn delete(&self, account: &str) -> AppResult<()> {
        if self.keyring_usable {
            let _ = self.keyring_delete(account);
        }
        self.fallback.delete(account)
    }

    fn warn_once(&self, err: &AppError) {
        if !self.warned.swap(true, Ordering::Relaxed) {
            warn!(
                error = %err,
                "OS keyring unavailable; falling back to the encrypted file secret store"
            );
        }
    }

    fn entry(&self, account: &str) -> AppResult<::keyring::Entry> {
        ::keyring::Entry::new(&self.service, account)
            .map_err(|e| AppError::Secret(format!("keyring unavailable: {e}")))
    }

    fn keyring_set(&self, account: &str, value: &str) -> AppResult<()> {
        self.entry(account)?
            .set_password(value)
            .map_err(|e| AppError::Secret(format!("keyring write failed: {e}")))
    }

    fn keyring_get(&self, account: &str) -> AppResult<Option<String>> {
        match self.entry(account)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(::keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(AppError::Secret(format!("keyring read failed: {e}"))),
        }
    }

    fn keyring_delete(&self, account: &str) -> AppResult<()> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(::keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::Secret(format!("keyring delete failed: {e}"))),
        }
    }
}

/// Account names used by vuckup. Keeping them centralized avoids typos in the
/// code that stores and reads secrets.
pub mod accounts {
    pub fn db_password(source_id: &str) -> String {
        format!("source/{source_id}/db-password")
    }

    pub fn keystone_bot_key(source_id: &str) -> String {
        format!("source/{source_id}/keystone-bot-key")
    }

    /// Saved Keystone server configured from the web UI.
    pub fn keystone_target_bot_key(target_id: &str) -> String {
        format!("keystone/{target_id}/bot-key")
    }

    /// Deployment-wide Keystone bot key configured from the web UI.
    pub fn global_keystone_bot_key() -> String {
        "deployment/keystone-bot-key".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypted_file_store_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::for_tests(dir.path()).unwrap();
        assert_eq!(store.active_backend(), "encrypted-file");

        store.set("source/abc/db-password", "s3cret!").unwrap();
        assert_eq!(
            store.get("source/abc/db-password").unwrap().as_deref(),
            Some("s3cret!")
        );
        assert!(store.has("source/abc/db-password"));

        // Distinct accounts do not collide.
        assert_eq!(store.get("source/abc/keystone-bot-key").unwrap(), None);

        store.delete("source/abc/db-password").unwrap();
        assert_eq!(store.get("source/abc/db-password").unwrap(), None);
    }

    #[test]
    fn encryption_depends_on_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            data_dir: dir.path().to_path_buf(),
            backup_root: dir.path().join("backups"),
            database_path: dir.path().join("vuckup.db"),
            secret_backend: SecretBackend::File,
            encryption_token: Some("token-one".into()),
            ..Settings::default()
        };
        settings.ensure_dirs().unwrap();
        let store = SecretStore::new(&settings).unwrap();
        store.set("account", "value").unwrap();
        assert_eq!(store.get("account").unwrap().as_deref(), Some("value"));

        // A different token cannot decrypt the same file.
        let other = Settings {
            encryption_token: Some("token-two".into()),
            ..settings.clone()
        };
        let other_store = SecretStore::new(&other).unwrap();
        assert!(other_store.get("account").is_err());
    }
}
