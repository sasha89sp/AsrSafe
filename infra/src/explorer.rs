//! Проводник облака и безопасное восстановление:
//! - Поиск файла внутри 200 ГБ по зашифрованному `index.zip`.
//! - Восстановление по умолчанию в новую папку (`*_Restored_YYYY-MM-DD`).
//! - Перезапись оригинала только при явном подтверждении пользователя.
//! - Сверка контрольных сумм SHA-256 по `manifest.txt`.
//! - Поддержка опции «Учитывать удаления из INC».

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::archiver::{
    safe_restore_destination, sha256_file, unpack_batch, BackupIndex, IndexEntry,
};

#[derive(Debug, Error)]
pub enum ExplorerError {
    #[error("Ошибка ввода-вывода восстановления: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка архиватора: {0}")]
    Archive(#[from] super::archiver::ArchiverError),
    #[error("Требуется явное подтверждение перезаписи существующих файлов")]
    OverwriteNotConfirmed,
    #[error("Несовпадение SHA-256 для пакета {archive}: ожидалось {expected}, получено {actual}")]
    ManifestMismatch {
        archive: String,
        expected: String,
        actual: String,
    },
    #[error("Пакет {0} не найден в manifest.txt")]
    MissingInManifest(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreTargetMode {
    NewFolder,
    OverwriteOriginal { confirmed: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOptions {
    pub target_mode: RestoreTargetMode,
    pub apply_inc_deletions: bool,
    pub verify_manifest_sha256: bool,
}

impl Default for RestoreOptions {
    fn default() -> Self {
        Self {
            target_mode: RestoreTargetMode::NewFolder,
            apply_inc_deletions: true,
            verify_manifest_sha256: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RestoreResult {
    pub destination_dir: PathBuf,
    pub extracted_files: Vec<String>,
    pub deleted_by_inc: Vec<String>,
}

/// Разбирает `manifest.txt` формата `<sha256>  <size_bytes>  <archive_name>`.
pub fn parse_manifest(content: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() >= 3 {
            map.insert(parts[2].to_string(), parts[0].to_lowercase());
        }
    }
    map
}

/// Ищет файл в индексе и возвращает уникальные имена нужных пакетов (чтобы не качать все 200 ГБ).
pub fn find_batches_for_query(index: &BackupIndex, query: &str) -> Vec<IndexEntry> {
    index.search(query).into_iter().cloned().collect()
}

/// Безопасно восстанавливает выбранный пакет в новую папку либо поверх оригинала (при подтверждении).
pub fn restore_batch_safely(
    archive_path: &Path,
    archive_name: &str,
    base_dest_dir: &Path,
    manifest_content: Option<&str>,
    password: Option<&str>,
    inc_deleted_files: &[String],
    options: &RestoreOptions,
) -> Result<RestoreResult, ExplorerError> {
    let destination_dir = match options.target_mode {
        RestoreTargetMode::NewFolder => {
            let label = archive_name.trim_end_matches(".zip");
            safe_restore_destination(base_dest_dir, label)
        }
        RestoreTargetMode::OverwriteOriginal { confirmed } => {
            if !confirmed {
                return Err(ExplorerError::OverwriteNotConfirmed);
            }
            base_dest_dir.to_path_buf()
        }
    };

    if options.verify_manifest_sha256 {
        if let Some(raw_manifest) = manifest_content {
            let manifest = parse_manifest(raw_manifest);
            let Some(expected) = manifest.get(archive_name) else {
                return Err(ExplorerError::MissingInManifest(archive_name.to_string()));
            };
            let (actual, _) = sha256_file(archive_path)?;
            if actual != *expected {
                return Err(ExplorerError::ManifestMismatch {
                    archive: archive_name.to_string(),
                    expected: expected.clone(),
                    actual,
                });
            }
        }
    }

    let extracted_files = unpack_batch(archive_path, &destination_dir, password)?;
    let mut deleted_by_inc = Vec::new();

    if options.apply_inc_deletions {
        for rel in inc_deleted_files {
            let rel_path = Path::new(rel);
            if rel_path.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::RootDir
                )
            }) {
                continue;
            }
            let target = destination_dir.join(rel_path);
            if target.is_file() && fs::remove_file(&target).is_ok() {
                deleted_by_inc.push(rel.clone());
            }
        }
    }

    Ok(RestoreResult {
        destination_dir,
        extracted_files,
        deleted_by_inc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archiver::pack_streaming_batch;

    #[test]
    fn manifest_parse_and_safe_restore_guard() {
        let test_dir = format!("asrsafe_restore_test_{}", uuid::Uuid::new_v4());
        let root = std::env::temp_dir().join(test_dir);
        let src = root.join("src");
        let dest = root.join("dest");
        fs::create_dir_all(&src).expect("mkdir src");
        fs::write(src.join("keep.txt"), b"keep").expect("write keep");
        fs::write(src.join("old.txt"), b"old").expect("write old");

        let zip_path = root.join("Batch_001.zip");
        let packed = pack_streaming_batch(
            &src,
            &["keep.txt".into(), "old.txt".into()],
            &zip_path,
            Some("RestoreKey"),
            false,
        )
        .expect("pack");

        let manifest = format!(
            "# AsrSafe SHA-256 Manifest\n{}  {}  Batch_001.zip\n",
            packed.archive_sha256, packed.archive_size_bytes
        );

        let blocked = restore_batch_safely(
            &zip_path,
            "Batch_001.zip",
            &dest,
            Some(&manifest),
            Some("RestoreKey"),
            &[],
            &RestoreOptions {
                target_mode: RestoreTargetMode::OverwriteOriginal { confirmed: false },
                ..RestoreOptions::default()
            },
        );
        assert!(matches!(blocked, Err(ExplorerError::OverwriteNotConfirmed)));

        let ok = restore_batch_safely(
            &zip_path,
            "Batch_001.zip",
            &dest,
            Some(&manifest),
            Some("RestoreKey"),
            &["old.txt".into()],
            &RestoreOptions::default(),
        )
        .expect("restore ok");
        assert!(ok.destination_dir.to_string_lossy().contains("_Restored_"));
        assert!(ok.destination_dir.join("keep.txt").exists());
        assert!(!ok.destination_dir.join("old.txt").exists());
        assert_eq!(ok.deleted_by_inc, vec!["old.txt".to_string()]);

        let _ = fs::remove_dir_all(&root);
    }
}
