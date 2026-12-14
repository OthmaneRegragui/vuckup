use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Where secrets live. `Auto` prefers the OS keyring and falls back to an
/// encrypted file when no keyring backend is reachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretBackend {
    Auto,
    Keyring,
    File,
}

impl FromStr for SecretBackend {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "keyring" | "os" | "native" => Ok(Self::Keyring),
            "file" | "encrypted-file" => Ok(Self::File),
            other => Err(format!(
                "unknown secret backend '{other}' (expected auto, keyring, or file)"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_secret_backends() {
        assert_eq!(
            SecretBackend::from_str("auto").unwrap(),
            SecretBackend::Auto
        );
        assert_eq!(
            SecretBackend::from_str("keyring").unwrap(),
            SecretBackend::Keyring
        );
        assert_eq!(
            SecretBackend::from_str("file").unwrap(),
            SecretBackend::File
        );
        assert!(SecretBackend::from_str("nope").is_err());
    }
}
