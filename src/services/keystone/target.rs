use reqwest::Client;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::models::{KeystoneConfig, Source};
use crate::store::secrets::accounts;
use crate::AppState;

use super::client::KeystoneClient;

/// A source's resolved upload destination: saved/inline configuration plus the
/// bot key that goes with it.
#[derive(Debug, Clone)]
pub struct ResolvedKeystone {
    /// Saved target id, when the destination came from Settings.
    pub target_id: Option<Uuid>,
    pub config: KeystoneConfig,
    /// Bot key may be absent; uploads fail with a clear message when needed.
    pub bot_key: Option<String>,
}

/// Verify that a Keystone URL/key/bucket combination works.
pub async fn test_target(
    http: &Client,
    base_url: &str,
    bot_key: &str,
    bucket: &str,
) -> AppResult<String> {
    let client = KeystoneClient::new(http.clone(), base_url, bot_key);
    let buckets = client.list_buckets().await?;
    if bucket.trim().is_empty() {
        let uploadable = buckets.iter().filter(|b| b.can_upload).count();
        return Ok(format!(
            "connected: bot can see {} bucket(s), {} writable",
            buckets.len(),
            uploadable
        ));
    }
    match buckets.iter().find(|b| b.name == bucket) {
        Some(b) if b.can_upload => Ok(format!("connected: bot can upload to bucket '{}'", b.name)),
        Some(b) => Err(AppError::Keystone(format!(
            "bot can see bucket '{}' but lacks upload permission",
            b.name
        ))),
        None => Err(AppError::Keystone(format!(
            "bot cannot access bucket '{}' (available: {})",
            bucket,
            buckets
                .iter()
                .map(|b| b.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Resolve where a source should upload: inline config, then its saved target,
/// then the deployment default. Falls back through per-source, per-target, and
/// legacy global bot keys.
pub fn resolve_keystone(state: &AppState, source: &Source) -> AppResult<Option<ResolvedKeystone>> {
    let saved = match source.keystone_target_id {
        Some(id) => Some(state.store.find_keystone_target(id)?.ok_or_else(|| {
            AppError::NotFound(format!(
                "Keystone server '{id}' referenced by this source is gone"
            ))
        })?),
        None => None,
    };
    let default = if source.keystone.is_none() && saved.is_none() {
        state.store.default_keystone_target()?
    } else {
        None
    };
    let target = saved.or(default);

    let (config, target_id) = match (&source.keystone, &target) {
        (Some(config), _) => (config.clone(), source.keystone_target_id),
        (None, Some(target)) => (target.as_config(), Some(target.id)),
        (None, None) => return Ok(None),
    };

    let mut bot_key = state
        .secrets
        .get(&accounts::keystone_bot_key(&source.id.to_string()))?;
    if bot_key.is_none() {
        if let Some(id) = target_id {
            bot_key = state
                .secrets
                .get(&accounts::keystone_target_bot_key(&id.to_string()))?;
        }
    }
    if bot_key.is_none() {
        bot_key = state.secrets.get(&accounts::global_keystone_bot_key())?;
    }

    Ok(Some(ResolvedKeystone {
        target_id,
        config,
        bot_key,
    }))
}
