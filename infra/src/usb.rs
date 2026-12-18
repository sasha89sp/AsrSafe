//! Локальный USB-транспорт для цепочки «Флешка USB → Облако» (3-2-1 без двойного шифрования).
//! Проверяет наличие маркера `.asrbox_target`, выполняет `sync_all()` Flush и сверяет SHA-256.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

use asrsafe_core::UsbTargetMatcher;

use super::archiver::sha256_file;

#[derive(Debug, Error)]
pub enum UsbError {
    #[error("Ошибка ввода-вывода USB: {0}")]
    Io(#[from] std::io::Error),
    #[error("На флешке отсутствует маркер безопасности: {0}")]
    MissingMarker(String),
    #[error("Несовпадение контрольной суммы SHA-256 после записи на USB")]
    ChecksumMismatch,
    #[error("Ошибка проверки SHA-256: {0}")]
    Archive(#[from] super::archiver::ArchiverError),
}

#[derive(Debug, Clone)]
pub struct UsbWriteResult {
    pub destination: PathBuf,
    pub bytes_written: u64,
    pub sha256: String,
}

/// Проверяет, что смонтированный путь действительно принадлежит целевой флешке.
pub fn verify_usb_marker(
    mount_path: &Path,
    matcher: &UsbTargetMatcher,
) -> Result<PathBuf, UsbError> {
    let marker_path = mount_path.join(&matcher.marker_file);
    if !marker_path.is_file() {
        return Err(UsbError::MissingMarker(marker_path.display().to_string()));
    }
    Ok(marker_path)
}

/// Копирует готовый пакет на USB с принудительным `sync_all()` Flush и сверкой SHA-256.
pub fn write_verified_to_usb(
    src_file: &Path,
    usb_target_dir: &Path,
    file_name: &str,
    expected_sha256: &str,
) -> Result<UsbWriteResult, UsbError> {
    fs::create_dir_all(usb_target_dir)?;
    let final_path = usb_target_dir.join(file_name);
    let tmp_path = usb_target_dir.join(format!("{file_name}.part"));

    let mut reader = File::open(src_file)?;
    let mut writer = File::create(&tmp_path)?;
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        total += n as u64;
    }
    writer.flush()?;
    writer.sync_all()?;
    drop(writer);

    let (actual_sha256, _) = sha256_file(&tmp_path)?;
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(&tmp_path);
        return Err(UsbError::ChecksumMismatch);
    }

    fs::rename(&tmp_path, &final_path)?;
    Ok(UsbWriteResult {
        destination: final_path,
        bytes_written: total,
        sha256: actual_sha256,
    })
}

/// Удаляет сиротские недописанные файлы `*.part` / `*.tmp` из `UserData/.tmp_chunks/`.
pub fn cleanup_orphan_chunks(tmp_chunks_dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(tmp_chunks_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        if (ext == "part" || ext == "tmp") && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_marker_and_verified_copy_work() {
        let dir = std::env::temp_dir().join(format!("asrsafe_usb_test_{}", uuid::Uuid::new_v4()));
        let usb = dir.join("usb");
        let src = dir.join("Batch_001.zip");
        fs::create_dir_all(&usb).expect("mkdir usb");
        fs::write(usb.join(".asrbox_target"), "BACKUP_USB").expect("marker");
        fs::write(&src, b"backup-payload").expect("write src");

        let matcher = UsbTargetMatcher::default();
        verify_usb_marker(&usb, &matcher).expect("marker ok");

        let (sha, _) = sha256_file(&src).expect("sha");
        let res = write_verified_to_usb(&src, &usb, "Batch_001.zip", &sha).expect("copy ok");
        assert_eq!(res.sha256, sha);
        assert!(res.destination.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
