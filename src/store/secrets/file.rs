use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use rand::RngCore;
use tracing::info;

use crate::error::{AppError, AppResult};

/// AES-256-GCM encrypted file store used as a keyring fallback.
pub(super) struct EncryptedFileStore {
    dir: PathBuf,
    key: [u8; 32],
}

impl EncryptedFileStore {
    pub(super) fn open(dir: &Path, token: Option<&str>, key_path: &Path) -> AppResult<Self> {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }

        let key = match token {
            Some(token) if !token.trim().is_empty() => {
                blake3::derive_key("vuckup secret store v1", token.as_bytes())
            }
            _ => load_or_create_key(key_path)?,
        };
        Ok(Self {
            dir: dir.to_path_buf(),
            key,
        })
    }

    fn path_for(&self, account: &str) -> PathBuf {
        let digest = blake3::hash(account.as_bytes()).to_hex().to_string();
        self.dir.join(format!("{digest}.enc"))
    }

    pub(super) fn set(&self, account: &str, value: &str) -> AppResult<()> {
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| AppError::Secret(format!("invalid encryption key: {e}")))?;
        let mut nonce_bytes = [0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, value.as_bytes())
            .map_err(|e| AppError::Secret(format!("encryption failed: {e}")))?;

        let mut out = Vec::with_capacity(12 + ciphertext.len());
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        write_private(&self.path_for(account), &out)
    }

    pub(super) fn get(&self, account: &str) -> AppResult<Option<String>> {
        let path = self.path_for(account);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(AppError::Secret(format!(
                    "failed to read secret file '{}': {e}",
                    path.display()
                )))
            }
        };
        if bytes.len() < 13 {
            return Err(AppError::Secret(format!(
                "secret file '{}' is corrupt",
                path.display()
            )));
        }
        let (nonce_bytes, ciphertext) = bytes.split_at(12);
        let cipher = Aes256Gcm::new_from_slice(&self.key)
            .map_err(|e| AppError::Secret(format!("invalid encryption key: {e}")))?;
        let plaintext = cipher
            .decrypt(Nonce::from_slice(nonce_bytes), ciphertext)
            .map_err(|_| {
                AppError::Secret(format!(
                    "failed to decrypt '{}': wrong encryption token or corrupt file",
                    path.display()
                ))
            })?;
        String::from_utf8(plaintext)
            .map(Some)
            .map_err(|e| AppError::Secret(format!("secret is not valid UTF-8: {e}")))
    }

    pub(super) fn delete(&self, account: &str) -> AppResult<()> {
        match std::fs::remove_file(self.path_for(account)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(AppError::Secret(format!("failed to delete secret: {e}"))),
        }
    }
}

fn load_or_create_key(path: &Path) -> AppResult<[u8; 32]> {
    match std::fs::read(path) {
        Ok(bytes) if bytes.len() == 32 => {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            Ok(key)
        }
        Ok(_) => Err(AppError::Secret(format!(
            "key file '{}' must contain exactly 32 bytes",
            path.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut key = [0u8; 32];
            rand::rngs::OsRng.fill_bytes(&mut key);
            write_private(path, &key)?;
            info!(path = %path.display(), "generated local secret-store key");
            Ok(key)
        }
        Err(e) => Err(AppError::Secret(format!(
            "failed to read key file '{}': {e}",
            path.display()
        ))),
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> AppResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}
