use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::KeystoneTarget;

#[derive(Debug, Serialize)]
pub struct KeystoneTargetDto {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub upload_manifest: bool,
    pub is_default: bool,
    pub has_bot_key: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct SettingsDto {
    /// The deployment default, kept as a single object for older clients.
    pub keystone: Option<KeystoneTargetDto>,
    pub keystone_targets: Vec<KeystoneTargetDto>,
    pub login_enabled: bool,
    pub token_enabled: bool,
}

#[derive(Debug, Deserialize)]
pub struct KeystoneTargetRequest {
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub upload_manifest: Option<bool>,
    /// `None` keeps the stored key, `Some("")` clears it, anything else
    /// replaces it.
    #[serde(default)]
    pub bot_key: Option<String>,
    #[serde(default)]
    pub is_default: Option<bool>,
}

/// Legacy single-target payload, mapped onto the default saved target.
#[derive(Debug, Deserialize)]
pub struct UpdateKeystoneDefaultsRequest {
    pub base_url: String,
    #[serde(default)]
    pub upload_manifest: Option<bool>,
    #[serde(default)]
    pub bot_key: Option<String>,
}

/// Optional overrides for testing a target before it is saved. Missing or
/// blank fields fall back to the identified saved target.
#[derive(Debug, Default, Deserialize)]
pub struct TestKeystoneRequest {
    #[serde(default)]
    pub target_id: Option<Uuid>,
    #[serde(default)]
    pub base_url: Option<String>,
    /// When set, the test also checks that the bot can upload to this bucket.
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub bot_key: Option<String>,
}

pub fn keystone_target_dto(target: &KeystoneTarget, has_bot_key: bool) -> KeystoneTargetDto {
    KeystoneTargetDto {
        id: target.id.to_string(),
        name: target.name.clone(),
        base_url: target.base_url.clone(),
        upload_manifest: target.upload_manifest,
        is_default: target.is_default,
        has_bot_key,
        created_at: target.created_at,
        updated_at: target.updated_at,
    }
}
