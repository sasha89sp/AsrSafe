//! Проверки свободного места на разделе и безопасное отложенное восстановление SQLite
//! (применяется на старте ДО открытия базы, чтобы не перезаписывать открытый файл на Windows).

use std::path::{Path, PathBuf};

use super::FullBackupError;
use crate::db::SqliteStore;

/// Пути к каталогам и файлам хранилища при операции восстановления бэкапа.
#[derive(Debug, Clone, Copy)]
pub struct RestoreBackupPaths<'a> {
    pub data_dir: &'a Path,
    pub backups_dir: &'a Path,
    pub db_path: &'a Path,
    pub vault_path: &'a Path,
}

/// Проверяет свободное место на разделе (если ОС предоставляет данные через `sysinfo`).
pub fn check_free_disk_space(
    target_dir: &Path,
    required_bytes: u64,
) -> Result<(), FullBackupError> {
    use sysinfo::Disks;
    let disks = Disks::new_with_refreshed_list();
    let probe = std::fs::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    let best = disks
        .list()
        .iter()
        .filter(|d| probe.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len());
    if let Some(disk) = best {
        let avail = disk.available_space();
        if avail < required_bytes {
            return Err(FullBackupError::LowDiskSpace {
                available_mb: avail / (1024 * 1024),
                required_mb: required_bytes / (1024 * 1024),
            });
        }
    }
    Ok(())
}

/// Возвращает путь отложенного восстановления БД (применяется на старте до открытия SQLite).
pub fn pending_db_restore_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.pending_restore", db_path.display()))
}

/// Применяет отложенное восстановление БД на старте, когда файл не удерживается ни одним хендлом.
pub fn apply_pending_db_restore_if_exists(db_path: &Path) -> Result<bool, FullBackupError> {
    let pending = pending_db_restore_path(db_path);
    if !pending.is_file() {
        return Ok(false);
    }
    SqliteStore::verify_sqlite_file_integrity(&pending)
        .map_err(|e| FullBackupError::CorruptBackupDb(e.to_string()))?;
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", db_path.display()));
        if side.is_file() {
            let _ = std::fs::remove_file(&side);
        }
    }
    if db_path.exists() {
        let _ = std::fs::remove_file(db_path);
    }
    std::fs::rename(&pending, db_path)?;
    Ok(true)
}
