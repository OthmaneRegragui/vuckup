use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::EngineKind;

/// Engine-specific options. Unknown/absent fields default sanely so stored
/// JSON written by older versions still deserializes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceOptions {
    /// PostgreSQL `sslmode` (disable, allow, prefer, require, verify-ca,
    /// verify-full). Ignored by other engines.
    pub sslmode: Option<String>,
    /// MySQL/MariaDB client TLS behaviour: `prefer` (default: encrypt when the
    /// server supports it, but do not verify the certificate), `verify`
    /// (validate the certificate chain and host name), or `disable` (plaintext).
    /// Ignored by other engines.
    pub mysql_tls: Option<String>,
    /// Also export PostgreSQL global objects (roles) via `pg_dumpall
    /// --globals-only`. Role passwords are never exported.
    pub include_globals: bool,
    /// Also produce a binary SQLite snapshot (`snapshot.sqlite`) in addition to
    /// the SQL dump. Always enabled when the `sqlite3` CLI is unavailable.
    pub sqlite_snapshot: bool,
    /// Extra arguments appended to the native dump tool. Use sparingly: vuckup
    /// does not validate them.
    pub extra_args: Vec<String>,
    /// Abort a dump that runs longer than this many seconds.
    pub timeout_secs: Option<u64>,
}

/// A configured database source. Credentials are intentionally absent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub id: Uuid,
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    /// Database name for Postgres/MySQL, or the file path for SQLite.
    pub database: String,
    pub username: Option<String>,
    pub options: SourceOptions,
    /// Optional override for the version directory root. Relative paths are
    /// resolved against the global backup root.
    pub backup_dir: Option<String>,
    pub keystone: Option<super::KeystoneConfig>,
    /// Saved Keystone target from Settings. Takes precedence over the
    /// deployment default, but an inline `keystone` config wins over both.
    pub keystone_target_id: Option<Uuid>,
    /// Bucket this source uploads to on its Keystone server. Chosen per source
    /// so one server can hold several databases in different buckets.
    pub keystone_bucket: Option<String>,
    /// Automatic backup rule. `None` means the source only backs up on demand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<super::Schedule>,
    /// Cached UTC instant of the next scheduled run; derived from `schedule`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_backup_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Source {
    pub fn effective_port(&self) -> Option<u16> {
        self.port.or_else(|| self.engine.default_port())
    }

    /// Human-readable endpoint used in the UI and manifests.
    pub fn endpoint(&self) -> String {
        match self.engine {
            EngineKind::Sqlite => self.database.clone(),
            _ => {
                let host = self.host.as_deref().unwrap_or("localhost");
                let port = self.effective_port().unwrap_or(0);
                format!("{host}:{port}/{}", self.database)
            }
        }
    }
}

/// A source definition supplied by the CLI or API before secrets are stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceDraft {
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    pub username: Option<String>,
    #[serde(default)]
    pub options: SourceOptions,
    pub backup_dir: Option<String>,
    pub keystone: Option<super::KeystoneConfig>,
    #[serde(default)]
    pub keystone_target_id: Option<Uuid>,
    #[serde(default)]
    pub keystone_bucket: Option<String>,
}

impl Source {
    pub fn new(draft: SourceDraft) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name: draft.name,
            engine: draft.engine,
            host: draft.host,
            port: draft.port,
            database: draft.database,
            username: draft.username,
            options: draft.options,
            backup_dir: draft.backup_dir,
            keystone: draft.keystone,
            keystone_target_id: draft.keystone_target_id,
            keystone_bucket: draft.keystone_bucket,
            schedule: None,
            next_backup_at: None,
            created_at: now,
            updated_at: now,
        }
    }
}
