//! Потоковый архиватор AsrSafe: ZIP64 + Stored TAR + AES-256 (WinRAR),
//! независимые пакеты, `index.zip`, `README_RESTORE.txt`, `manifest.txt` и Self-Test.

pub mod index_meta;
pub mod scanner;
pub mod zip64_aes;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::Local;
use thiserror::Error;

pub use index_meta::{
    read_encrypted_index, write_encrypted_index, write_manifest, write_restore_readme, BackupIndex,
    IndexEntry, INDEX_ZIP_NAME, MANIFEST_NAME, README_RESTORE_NAME,
};
pub use scanner::{scan_directory, to_long_path};
pub use zip64_aes::{
    pack_streaming_batch, pack_streaming_batch_from_source, sha256_file, unpack_batch,
    PackedFileResult,
};

#[derive(Debug, Error)]
pub enum ArchiverError {
    #[error("Ошибка ввода-вывода архиватора: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка ZIP64: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("Ошибка JSON индекса: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Неверный пароль AES-256")]
    InvalidPassword,
    #[error("Небезопасный путь внутри архива: {0}")]
    UnsafePath(String),
    #[error("Проверка Self-Test архиватора не пройдена: {0}")]
    SelfTestFailed(String),
}

#[derive(Debug, Clone)]
pub struct SelfTestReport {
    pub passed: bool,
    pub duration_ms: u64,
    pub sha256: String,
    pub details: String,
}

/// Возвращает безопасную папку для восстановления по умолчанию (`<name>_Restored_YYYY-MM-DD`).
pub fn safe_restore_destination(base_dir: &Path, archive_label: &str) -> PathBuf {
    let date = Local::now().format("%Y-%m-%d").to_string();
    base_dir.join(format!("{archive_label}_Restored_{date}"))
}

/// Самопроверка архиватора: упаковка → шифрование AES-256 → index.zip → расшифровка → SHA-256.
pub fn run_archiver_self_test() -> Result<SelfTestReport, ArchiverError> {
    let started = Instant::now();
    let root = std::env::temp_dir().join(format!("asrsafe_selftest_{}", uuid::Uuid::new_v4()));
    let src = root.join("src");
    let out = root.join("out");
    let restored = root.join("restored");
    fs::create_dir_all(&src)?;

    let sample_name = "selftest_payload.txt";
    let sample_content = b"AsrSafe ZIP64 + TAR + AES-256 integrity verification payload.";
    fs::write(src.join(sample_name), sample_content)?;

    let password = "AsrSafeSelfTestKey#1";
    let zip_path = out.join("Batch_001.zip");
    let pack = pack_streaming_batch(
        &src,
        &[sample_name.to_string()],
        &zip_path,
        Some(password),
        false,
    )?;

    let index = BackupIndex {
        task_name: "SelfTest".to_string(),
        entries: vec![IndexEntry {
            relative_path: sample_name.to_string(),
            batch_name: "Batch_001.zip".to_string(),
            size_bytes: sample_content.len() as u64,
            mtime_unix: 0,
        }],
    };
    let idx_path = out.join(INDEX_ZIP_NAME);
    write_encrypted_index(&index, &idx_path, Some(password))?;
    let loaded_idx = read_encrypted_index(&idx_path, Some(password))?;
    if loaded_idx.search("selftest").len() != 1 {
        let _ = fs::remove_dir_all(&root);
        return Err(ArchiverError::SelfTestFailed(
            "индекс index.zip не нашёл тестовый файл".to_string(),
        ));
    }

    let extracted = unpack_batch(&zip_path, &restored, Some(password))?;
    let restored_bytes = fs::read(restored.join(sample_name))?;
    let _ = fs::remove_dir_all(&root);

    if extracted.len() != 1 || restored_bytes != sample_content {
        return Err(ArchiverError::SelfTestFailed(
            "содержимое после расшифровки не совпало".to_string(),
        ));
    }

    Ok(SelfTestReport {
        passed: true,
        duration_ms: started.elapsed().as_millis() as u64,
        sha256: pack.archive_sha256,
        details: "ZIP64 + Stored TAR + WinZip AE-2 (AES-256) + index.zip + SHA-256 OK".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_zip64_tar_aes256_roundtrip_and_wrong_password() {
        let report = run_archiver_self_test().expect("self test must pass");
        assert!(report.passed);
        assert_eq!(report.sha256.len(), 64);

        let root = std::env::temp_dir().join(format!("asrsafe_pwd_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::write(root.join("src/a.txt"), b"top-secret").expect("write");
        let zip_path = root.join("Batch_001.zip");
        pack_streaming_batch(
            &root.join("src"),
            &["a.txt".into()],
            &zip_path,
            Some("Right1"),
            false,
        )
        .expect("pack");

        let err = unpack_batch(&zip_path, &root.join("out"), Some("Wrong2"))
            .expect_err("wrong password must fail");
        assert!(matches!(err, ArchiverError::InvalidPassword));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn backup_source_packs_to_zip64_aes256_with_index_and_restores() {
        use asrsafe_core::{BackupSource, MemoryBackupSource, PhoneCategory, PhoneTransportKind};

        let mut src = MemoryBackupSource::new("pixel-test", PhoneTransportKind::MtpUsb, false);
        src.insert_file(
            "DCIM/Camera/IMG_2026.jpg",
            b"fake-photo-stream-payload".to_vec(),
            1_700_000_123,
            Some(PhoneCategory::PhotosVideo),
        );
        src.insert_file(
            "Documents/passport_copy.pdf",
            b"pdf-bytes-secret".to_vec(),
            1_700_000_456,
            Some(PhoneCategory::DocumentsDownloads),
        );

        let entries = src.list_entries().expect("list");
        let root = std::env::temp_dir().join(format!("asrsafe_src_zip_{}", uuid::Uuid::new_v4()));
        let zip_path = root.join("Batch_001.zip");
        let pwd = "PhoneBackupKey!2026";
        let packed = pack_streaming_batch_from_source(&src, &entries, &zip_path, Some(pwd), false)
            .expect("pack from source");
        assert_eq!(packed.packed_files.len(), 2);
        assert!(packed.skipped_files.is_empty());

        let idx = BackupIndex {
            task_name: "Pixel".to_string(),
            entries: entries
                .iter()
                .map(|e| IndexEntry {
                    relative_path: e.relative_path.clone(),
                    batch_name: "Batch_001.zip".to_string(),
                    size_bytes: e.size_bytes,
                    mtime_unix: e.mtime_unix,
                })
                .collect(),
        };
        let idx_path = root.join(INDEX_ZIP_NAME);
        write_encrypted_index(&idx, &idx_path, Some(pwd)).expect("write idx");
        let loaded = read_encrypted_index(&idx_path, Some(pwd)).expect("read idx");
        assert_eq!(loaded.search("IMG_2026").len(), 1);

        let out_dir = root.join("restored");
        let extracted = unpack_batch(&zip_path, &out_dir, Some(pwd)).expect("unpack");
        assert_eq!(extracted.len(), 2);
        assert_eq!(
            fs::read(out_dir.join("DCIM/Camera/IMG_2026.jpg")).expect("read img"),
            b"fake-photo-stream-payload"
        );
        assert_eq!(
            fs::read(out_dir.join("Documents/passport_copy.pdf")).expect("read pdf"),
            b"pdf-bytes-secret"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
