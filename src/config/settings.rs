use std::net::IpAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

use super::secrets::SecretBackend;
use super::server::ServerConfig;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub data_dir: PathBuf,
    pub backup_root: PathBuf,
    pub database_path: PathBuf,
    pub server: ServerConfig,
    /// When set, every `/api/*` route except `/api/health` requires
    /// `Authorization: Bearer <token>`.
    pub api_token: Option<String>,
    /// When set, the web UI shows a login page and API/UI access can use the
    /// resulting session cookie. Independent of `api_token`.
    pub admin_password: Option<String>,
    pub keyring_service: String,
    pub secret_backend: SecretBackend,
    /// Master key for the encrypted-file secret fallback. When absent, a random
    /// key file is generated under `<data_dir>/secret.key` with 0600 perms.
    pub encryption_token: Option<String>,
    /// Default number of versions to keep when pruning without an explicit
    /// `--keep`.
    pub version_keep: Option<usize>,
}

impl Settings {
    pub fn load() -> AppResult<Self> {
        let data_dir = env_path("VUCKUP_DATA_DIR").unwrap_or_else(|| PathBuf::from("./data"));
        let backup_root =
            env_path("VUCKUP_BACKUP_ROOT").unwrap_or_else(|| data_dir.join("backups"));
        let database_path =
            env_path("VUCKUP_DATABASE_PATH").unwrap_or_else(|| data_dir.join("vuckup.db"));

        let host = std::env::var("VUCKUP_SERVER_HOST")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                v.trim()
                    .parse::<IpAddr>()
                    .map_err(|e| AppError::BadRequest(format!("invalid VUCKUP_SERVER_HOST: {e}")))
            })
            .transpose()?
            .unwrap_or_else(|| ServerConfig::default().host);

        let port = std::env::var("VUCKUP_SERVER_PORT")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                v.trim()
                    .parse::<u16>()
                    .map_err(|e| AppError::BadRequest(format!("invalid VUCKUP_SERVER_PORT: {e}")))
            })
            .transpose()?
            .unwrap_or_else(|| ServerConfig::default().port);

        let secret_backend = std::env::var("VUCKUP_SECRET_BACKEND")
            .ok()
            .unwrap_or_default()
            .parse()
            .map_err(AppError::BadRequest)?;

        let api_token = non_empty_env("VUCKUP_API_TOKEN");
        let admin_password = non_empty_env("VUCKUP_ADMIN_PASSWORD");
        if let Some(password) = admin_password.as_deref() {
            if password.chars().count() < 8 {
                return Err(AppError::BadRequest(
                    "VUCKUP_ADMIN_PASSWORD must be at least 8 characters".into(),
                ));
            }
        }

        let version_keep = std::env::var("VUCKUP_VERSION_KEEP")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                v.trim()
                    .parse::<usize>()
                    .map_err(|e| AppError::BadRequest(format!("invalid VUCKUP_VERSION_KEEP: {e}")))
            })
            .transpose()?;

        Ok(Self {
            data_dir,
            backup_root,
            database_path,
            server: ServerConfig { host, port },
            api_token,
            admin_password,
            keyring_service: non_empty_env("VUCKUP_KEYRING_SERVICE")
                .unwrap_or_else(|| "vuckup".to_string()),
            secret_backend,
            encryption_token: non_empty_env("VUCKUP_ENCRYPTION_TOKEN"),
            version_keep,
        })
    }

    /// Create the data, backup, and secret directories with owner-only
    /// permissions (where the platform supports it).
    pub fn ensure_dirs(&self) -> AppResult<()> {
        for dir in [
            &self.data_dir,
            &self.backup_root,
            &self.data_dir.join("secrets"),
        ] {
            std::fs::create_dir_all(dir).map_err(|e| {
                AppError::Internal(format!("failed to create '{}': {e}", dir.display()))
            })?;
            restrict_permissions(dir);
        }
        if let Some(parent) = self.database_path.parent() {
            std::fs::create_dir_all(parent)?;
            restrict_permissions(parent);
        }
        Ok(())
    }

    pub fn secrets_dir(&self) -> PathBuf {
        self.data_dir.join("secrets")
    }

    pub fn fallback_key_path(&self) -> PathBuf {
        self.data_dir.join("secret.key")
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("./data"),
            backup_root: PathBuf::from("./data/backups"),
            database_path: PathBuf::from("./data/vuckup.db"),
            server: ServerConfig::default(),
            api_token: None,
            admin_password: None,
            keyring_service: "vuckup".to_string(),
            secret_backend: SecretBackend::Auto,
            encryption_token: None,
            version_keep: None,
        }
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(unix)]
fn restrict_permissions(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &std::path::Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let settings = Settings::default();
        assert_eq!(settings.server.port, 8080);
        assert!(settings.backup_root.ends_with("backups"));
        assert!(!settings.secrets_dir().as_os_str().is_empty());
    }
}
