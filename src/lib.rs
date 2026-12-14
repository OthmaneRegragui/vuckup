pub mod api;
pub mod cli;
pub mod config;
pub mod engines;
pub mod error;
pub mod models;
pub mod services;
pub mod store;

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::config::Settings;
use crate::error::{AppError, AppResult};
use crate::store::secrets::{accounts, SecretStore};
use crate::store::MetadataStore;

/// Opaque browser sessions created by the admin-password login flow. Held in
/// memory: a server restart simply asks the operator to sign in again.
pub struct SessionStore {
    sessions: std::sync::Mutex<std::collections::HashMap<String, Instant>>,
    ttl: Duration,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self {
            sessions: std::sync::Mutex::new(std::collections::HashMap::new()),
            ttl: Duration::from_secs(7 * 24 * 60 * 60),
        }
    }
}

impl SessionStore {
    pub fn create(&self) -> String {
        use rand::RngCore;
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        sessions.retain(|_, expires| *expires > now);
        sessions.insert(token.clone(), now + self.ttl);
        token
    }

    pub fn is_valid(&self, token: &str) -> bool {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        match sessions.get(token) {
            Some(expires) if *expires > now => true,
            Some(_) => {
                sessions.remove(token);
                false
            }
            None => false,
        }
    }

    pub fn revoke(&self, token: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(token);
    }
}

/// Shared application state for the CLI and HTTP server.
pub struct AppState {
    pub settings: Settings,
    pub store: Arc<MetadataStore>,
    pub secrets: Arc<SecretStore>,
    pub http: reqwest::Client,
    pub sessions: SessionStore,
    /// Serializes backup runs so scheduled/API/CLI work does not overlap.
    pub backup_lock: Mutex<()>,
}

impl AppState {
    pub async fn new(settings: Settings) -> AppResult<Arc<Self>> {
        settings.ensure_dirs()?;
        let store = Arc::new(MetadataStore::open(&settings.database_path)?);
        let secrets = Arc::new(SecretStore::new(&settings)?);
        if let Some(target) = store.migrate_legacy_keystone_defaults()? {
            let legacy = accounts::global_keystone_bot_key();
            if let Some(key) = secrets.get(&legacy)? {
                secrets.set(
                    &accounts::keystone_target_bot_key(&target.id.to_string()),
                    &key,
                )?;
                secrets.delete(&legacy)?;
            }
        }
        let http = reqwest::Client::builder()
            .user_agent(format!("vuckup/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|e| AppError::Internal(format!("failed to build HTTP client: {e}")))?;

        Ok(Arc::new(Self {
            settings,
            store,
            secrets,
            http,
            sessions: SessionStore::default(),
            backup_lock: Mutex::new(()),
        }))
    }

    pub fn auth_required(&self) -> bool {
        self.settings.api_token.is_some() || self.settings.admin_password.is_some()
    }

    pub fn login_enabled(&self) -> bool {
        self.settings.admin_password.is_some()
    }

    /// Mark versions left `pending` by a crashed process as failed.
    ///
    /// This is deliberately *not* run on every CLI invocation: a short-lived
    /// command (for example a `versions` listing) could otherwise mark a
    /// backup that a running `serve` process is still executing as failed. The
    /// server, `init`, and the explicit `repair` command call it instead.
    pub fn recover_interrupted(&self) -> AppResult<usize> {
        let recovered = crate::store::recover_interrupted_versions(&self.store)?;
        if recovered > 0 {
            tracing::warn!(count = recovered, "marked interrupted backups as failed");
        }
        Ok(recovered)
    }
}
