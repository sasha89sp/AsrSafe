//! Переносимое хранилище секретов (`UserData/vault.enc`) под защитой
//! Мастер-пароля: Argon2id KDF + AES-256-GCM AEAD + экспорт памятки паролей.

use std::collections::BTreeMap;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::Argon2;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroize;

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("Ошибка ввода-вывода хранилища секретов: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка сериализации секретов: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Ошибка криптографии (неверный мастер-пароль или повреждён файл)")]
    Crypto,
    #[error("Ошибка формирования ключа Argon2id: {0}")]
    Kdf(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EncryptedEnvelope {
    version: u8,
    salt_b64: String,
    nonce_b64: String,
    ciphertext_b64: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SecretsVault {
    entries: BTreeMap<String, String>,
}

impl SecretsVault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.entries.insert(key.into(), value.into());
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    pub fn remove(&mut self, key: &str) {
        self.entries.remove(key);
    }

    pub fn keys(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    pub fn save_encrypted(&self, path: &Path, master_password: &str) -> Result<(), VaultError> {
        let mut salt = [0u8; 16];
        let mut nonce_bytes = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut salt);
        rand::thread_rng().fill_bytes(&mut nonce_bytes);

        let mut key = derive_key(master_password, &salt)?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| VaultError::Crypto)?;
        key.zeroize();

        let mut plaintext = serde_json::to_vec(self)?;
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext.as_ref())
            .map_err(|_| VaultError::Crypto)?;
        plaintext.zeroize();

        let envelope = EncryptedEnvelope {
            version: 1,
            salt_b64: B64.encode(salt),
            nonce_b64: B64.encode(nonce_bytes),
            ciphertext_b64: B64.encode(ciphertext),
        };

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp_path = path.with_extension("tmp");
        std::fs::write(&tmp_path, serde_json::to_vec_pretty(&envelope)?)?;
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn load_encrypted(path: &Path, master_password: &str) -> Result<Self, VaultError> {
        let raw = std::fs::read(path)?;
        let envelope: EncryptedEnvelope = serde_json::from_slice(&raw)?;
        let salt = B64
            .decode(envelope.salt_b64)
            .map_err(|_| VaultError::Crypto)?;
        let nonce_bytes = B64
            .decode(envelope.nonce_b64)
            .map_err(|_| VaultError::Crypto)?;
        let ciphertext = B64
            .decode(envelope.ciphertext_b64)
            .map_err(|_| VaultError::Crypto)?;

        if nonce_bytes.len() != 12 {
            return Err(VaultError::Crypto);
        }

        let mut key = derive_key(master_password, &salt)?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| VaultError::Crypto)?;
        key.zeroize();

        let mut plaintext = cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
            .map_err(|_| VaultError::Crypto)?;
        let vault: Self = serde_json::from_slice(&plaintext)?;
        plaintext.zeroize();
        Ok(vault)
    }
}

fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; 32], VaultError> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| VaultError::Kdf(e.to_string()))?;
    Ok(key)
}

/// Экспорт памятки паролей (без вывода реальных секретов по умолчанию — только список ключей,
/// либо явный режим для печати/хранения пользователем).
pub fn export_password_memo(
    path: &Path,
    vault: &SecretsVault,
    include_values: bool,
) -> Result<(), VaultError> {
    let mut lines = vec![
        "AsrSafe — Памятка хранилища секретов".to_string(),
        "Храните этот файл в безопасном месте вне публичных облаков.".to_string(),
        String::new(),
    ];
    for key in vault.keys() {
        if include_values {
            let val = vault.get(&key).unwrap_or("");
            lines.push(format!("{key} = {val}"));
        } else {
            lines.push(format!("{key} = <сохранено в vault.enc>"));
        }
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(path, lines.join("\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_roundtrip_and_wrong_password_rejected() {
        let dir = std::env::temp_dir().join(format!("asrsafe_vault_test_{}", uuid::Uuid::new_v4()));
        let path = dir.join("vault.enc");

        let mut vault = SecretsVault::new();
        vault.set("terabox.ndus", "secret_cookie_value");
        vault
            .save_encrypted(&path, "MasterPass2026!")
            .expect("save");

        let loaded = SecretsVault::load_encrypted(&path, "MasterPass2026!").expect("load");
        assert_eq!(loaded.get("terabox.ndus"), Some("secret_cookie_value"));

        assert!(SecretsVault::load_encrypted(&path, "WrongPass").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
