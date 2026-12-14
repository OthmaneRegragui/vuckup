use std::io::{IsTerminal, Read};
use std::sync::Arc;

use uuid::Uuid;

use crate::config::Settings;
use crate::error::{AppError, AppResult};
use crate::models::{BackupVersion, Source};
use crate::AppState;

pub(super) async fn load_state() -> AppResult<Arc<AppState>> {
    let settings = Settings::load()?;
    AppState::new(settings).await
}

pub(super) fn resolve_source(state: &AppState, needle: &str) -> AppResult<Source> {
    state
        .store
        .resolve_source(needle)?
        .ok_or_else(|| AppError::NotFound(format!("source '{needle}' not found")))
}

pub(super) fn load_version(state: &AppState, needle: &str) -> AppResult<BackupVersion> {
    let id =
        Uuid::parse_str(needle).map_err(|_| AppError::BadRequest("invalid version id".into()))?;
    state
        .store
        .find_version(id)?
        .ok_or_else(|| AppError::NotFound(format!("version '{needle}' not found")))
}

pub(super) fn validate_name(name: &str) -> AppResult<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 100 {
        return Err(AppError::BadRequest(
            "source name must be 1..=100 characters".into(),
        ));
    }
    Ok(())
}

/// Resolve a secret from (in order) an inline value, stdin, an env var, or an
/// interactive prompt when a terminal is attached.
pub(super) fn read_secret(
    inline: Option<String>,
    from_stdin: bool,
    env_name: Option<&str>,
    prompt: &str,
) -> AppResult<Option<String>> {
    if let Some(value) = inline {
        return Ok(Some(value));
    }
    if from_stdin {
        let mut buffer = String::new();
        std::io::stdin().read_to_string(&mut buffer)?;
        let value = buffer.trim_end_matches(['\r', '\n']).to_string();
        return Ok(if value.is_empty() { None } else { Some(value) });
    }
    if let Some(name) = env_name {
        if let Ok(value) = std::env::var(name) {
            if !value.trim().is_empty() {
                return Ok(Some(value));
            }
        }
    }
    if std::io::stdin().is_terminal() {
        let value = rpassword::prompt_password(prompt)
            .map_err(|e| AppError::Internal(format!("failed to read password: {e}")))?;
        return Ok(if value.is_empty() { None } else { Some(value) });
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_source_names() {
        assert!(validate_name("").is_err());
        assert!(validate_name("   ").is_err());
        assert!(validate_name(&"x".repeat(101)).is_err());
        assert!(validate_name("prod").is_ok());
    }
}
