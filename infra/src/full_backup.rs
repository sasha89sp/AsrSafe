//! Полный портативный бэкап данных, настроек, секретов, бинарника и исходников GitHub:
//! структура `full_backup_YYYYMMDD_HHMMSS/`, защитный `pre_upgrade_*`, ротация (5 / 3),
//! расписание, безопасное восстановление и выгрузка в WebDAV.

use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use asrsafe_core::{AppSettings, BackupSchedule, Versioned};

use super::cloud::CloudTransport;
use super::db::SqliteStore;

pub const FULL_BACKUP_PREFIX: &str = "full_backup_";
pub const PRE_UPGRADE_PREFIX: &str = "pre_upgrade_";
pub const KEEP_FULL_BACKUPS: usize = 5;
pub const KEEP_PRE_UPGRADE_BACKUPS: usize = 3;

#[derive(Debug, Error)]
pub enum FullBackupError {
    #[error("Ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка SQLite: {0}")]
    Db(#[from] super::db::DbError),
    #[error("Ошибка JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Восстановление запрещено в режиме только для чтения (read-only).")]
    ReadOnlyForbidden,
    #[error("Некорректный каталог бэкапа: отсутствуют app_data.db и settings.json.")]
    InvalidBackupDir,
    #[error("Повреждённый файл базы данных в бэкапе ({0}). Восстановление отменено.")]
    CorruptBackupDb(String),
    #[error("Недостаточно свободного места (доступно {available_mb} МБ, нужно {required_mb} МБ).")]
    LowDiskSpace { available_mb: u64, required_mb: u64 },
}

#[path = "full_backup_disk.rs"]
mod disk;

pub use disk::{
    apply_pending_db_restore_if_exists, check_free_disk_space, pending_db_restore_path,
    RestoreBackupPaths,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub created_at_utc: String,
    pub timestamp: String,
    pub app_version: String,
    pub files: Vec<String>,
    pub includes_secrets: bool,
    #[serde(default)]
    pub includes_binary: bool,
    #[serde(default)]
    pub includes_github_source: bool,
}

#[derive(Debug, Clone)]
pub struct FullBackupOptions {
    pub app_version: String,
    pub include_secrets: bool,
    pub include_binary: bool,
}

#[derive(Debug, Clone)]
pub struct FullBackupOutcome {
    pub dir: PathBuf,
    pub manifest: BackupManifest,
    pub source_note: String,
    pub webdav_note: String,
}

#[derive(Debug, Clone)]
pub struct BackupEntryInfo {
    pub name: String,
    pub path: PathBuf,
    pub app_version: String,
    pub created_at_utc: String,
    pub file_count: usize,
}

/// Атомарно записывает JSON-файл через `.tmp` + `sync_all()` + `rename`.
pub fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("data")
    ));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    std::fs::rename(&tmp, path)
}

/// Атомарно сохраняет `AppSettings` в `settings.json`.
pub fn save_settings_json_atomic(
    path: &Path,
    settings: &AppSettings,
) -> Result<(), FullBackupError> {
    let bytes = serde_json::to_vec_pretty(settings)?;
    write_atomic_bytes(path, &bytes)?;
    Ok(())
}

/// Безопасно читает `settings.json`, если файл существует и валиден.
pub fn load_settings_json(path: &Path) -> Option<AppSettings> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Определяет, является ли `current` более новой версией, чем `prev`.
pub fn is_version_upgrade(prev_raw: &str, current_raw: &str) -> bool {
    let p = prev_raw.trim().trim_start_matches('v');
    let c = current_raw.trim().trim_start_matches('v');
    if p.is_empty() || p == c {
        return false;
    }
    match (Version::parse(p), Version::parse(c)) {
        (Ok(vp), Ok(vc)) => vc > vp,
        _ => false,
    }
}

/// Проверяет, пришло ли время планового полного бэкапа.
pub fn is_scheduled_backup_due(
    schedule: BackupSchedule,
    last_backup_at: Option<&str>,
    now: DateTime<Utc>,
) -> bool {
    let interval = match schedule {
        BackupSchedule::Off => return false,
        BackupSchedule::Daily => ChronoDuration::hours(24),
        BackupSchedule::Weekly => ChronoDuration::days(7),
    };
    let Some(raw) = last_backup_at.filter(|s| !s.trim().is_empty()) else {
        return true;
    };
    match DateTime::parse_from_rfc3339(raw) {
        Ok(dt) => now.signed_duration_since(dt.with_timezone(&Utc)) >= interval,
        Err(_) => true,
    }
}

fn sanitize_tag(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Удаляет самые старые каталоги с указанным префиксом, оставляя последние `keep` штук.
pub fn rotate_backup_dirs(backups_dir: &Path, prefix: &str, keep: usize) -> usize {
    let Ok(read) = std::fs::read_dir(backups_dir) else {
        return 0;
    };
    let mut dirs: Vec<(String, PathBuf)> = read
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if path.is_dir() && name.starts_with(prefix) {
                Some((name, path))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    if dirs.len() <= keep {
        return 0;
    }
    let remove_count = dirs.len() - keep;
    let mut removed = 0;
    for (_, path) in dirs.into_iter().take(remove_count) {
        if std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Создаёт `pre_upgrade_<prev>_to_<curr>_<ts>/` ДО миграции SQLite.
pub fn create_pre_upgrade_backup(
    data_dir: &Path,
    backups_dir: &Path,
    db_path: &Path,
    vault_path: &Path,
    prev_version: &str,
    curr_version: &str,
) -> Result<PathBuf, FullBackupError> {
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
    let dir_name = format!(
        "{PRE_UPGRADE_PREFIX}{}_to_{}_{ts}",
        sanitize_tag(prev_version),
        sanitize_tag(curr_version)
    );
    let dest = backups_dir.join(dir_name);
    std::fs::create_dir_all(&dest)?;

    if db_path.is_file() {
        let _ = std::fs::copy(db_path, dest.join("app_data.db"));
    }
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", db_path.display()));
        if side.is_file() {
            let _ = std::fs::copy(&side, dest.join(format!("app_data.db{suffix}")));
        }
    }
    let settings_src = data_dir.join("settings.json");
    if settings_src.is_file() {
        let _ = std::fs::copy(&settings_src, dest.join("settings.json"));
    }
    if vault_path.is_file() {
        let _ = std::fs::copy(vault_path, dest.join("secrets.enc"));
    }
    rotate_backup_dirs(backups_dir, PRE_UPGRADE_PREFIX, KEEP_PRE_UPGRADE_BACKUPS);
    Ok(dest)
}

/// Создаёт локальный полный бэкап `full_backup_YYYYMMDD_HHMMSS/` (с `VACUUM INTO`).
pub fn create_full_backup(
    store: &SqliteStore,
    data_dir: &Path,
    backups_dir: &Path,
    vault_path: &Path,
    settings: &AppSettings,
    opts: &FullBackupOptions,
) -> Result<(PathBuf, BackupManifest), FullBackupError> {
    let now = Utc::now();
    let ts = now.format("%Y%m%d_%H%M%S").to_string();
    let dir = backups_dir.join(format!("{FULL_BACKUP_PREFIX}{ts}"));
    std::fs::create_dir_all(&dir)?;

    let mut files = Vec::new();

    let db_snap = dir.join("app_data.db");
    store.export_snapshot(&db_snap)?;
    files.push("app_data.db".to_string());

    let settings_json = serde_json::to_vec_pretty(settings)?;
    write_atomic_bytes(&dir.join("settings.json"), &settings_json)?;
    files.push("settings.json".to_string());

    if let Ok(entries) = std::fs::read_dir(data_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if p.is_file()
                && name.ends_with(".json")
                && name != "settings.json"
                && std::fs::copy(&p, dir.join(&name)).is_ok()
            {
                files.push(name);
            }
        }
    }

    let mut includes_secrets = false;
    if opts.include_secrets
        && vault_path.is_file()
        && std::fs::copy(vault_path, dir.join("secrets.enc")).is_ok()
    {
        files.push("secrets.enc".to_string());
        includes_secrets = true;
    }

    let mut includes_binary = false;
    if opts.include_binary {
        if let Ok(exe) = std::env::current_exe() {
            if exe.is_file() {
                let bin_name = exe
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("AsrSafe.bin")
                    .to_string();
                if std::fs::copy(&exe, dir.join(&bin_name)).is_ok() {
                    files.push(bin_name);
                    includes_binary = true;
                }
            }
        }
    }

    let manifest = BackupManifest {
        created_at_utc: now.to_rfc3339(),
        timestamp: ts,
        app_version: opts.app_version.clone(),
        files,
        includes_secrets,
        includes_binary,
        includes_github_source: false,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    write_atomic_bytes(&dir.join("manifest.json"), &manifest_bytes)?;
    rotate_backup_dirs(backups_dir, FULL_BACKUP_PREFIX, KEEP_FULL_BACKUPS);
    Ok((dir, manifest))
}

/// Дополняет `manifest.json` после добавления архива исходного кода из GitHub.
pub fn record_source_archive_in_manifest(
    backup_dir: &Path,
    manifest: &mut BackupManifest,
    source_file_name: &str,
) -> Result<(), FullBackupError> {
    if !manifest.files.iter().any(|f| f == source_file_name) {
        manifest.files.push(source_file_name.to_string());
    }
    manifest.includes_github_source = true;
    let bytes = serde_json::to_vec_pretty(manifest)?;
    write_atomic_bytes(&backup_dir.join("manifest.json"), &bytes)?;
    Ok(())
}

/// Возвращает список локальных `full_backup_*` и `pre_upgrade_*` (сначала самые свежие).
pub fn list_local_backups(backups_dir: &Path) -> Vec<BackupEntryInfo> {
    let Ok(read) = std::fs::read_dir(backups_dir) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !path.is_dir()
            || (!name.starts_with(FULL_BACKUP_PREFIX) && !name.starts_with(PRE_UPGRADE_PREFIX))
        {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        let (app_version, created_at_utc, file_count) = std::fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|s| serde_json::from_str::<BackupManifest>(&s).ok())
            .map(|m| (m.app_version, m.created_at_utc, m.files.len()))
            .unwrap_or_else(|| ("?".to_string(), name.clone(), 0));
        items.push(BackupEntryInfo {
            name,
            path,
            app_version,
            created_at_utc,
            file_count,
        });
    }
    items.sort_by(|a, b| b.name.cmp(&a.name));
    items
}

/// Восстанавливает локальные данные из бэкапа (запрещено в read-only режиме).
/// Возвращает новые `AppSettings`, если в бэкапе был валидный `settings.json`.
pub fn restore_full_backup(
    backup_dir: &Path,
    store: &SqliteStore,
    paths: &RestoreBackupPaths<'_>,
    current_settings: &AppSettings,
    device_id: &str,
    app_version: &str,
) -> Result<Option<AppSettings>, FullBackupError> {
    if current_settings.read_only_mode {
        return Err(FullBackupError::ReadOnlyForbidden);
    }
    let has_db = backup_dir.join("app_data.db").is_file();
    let has_settings = backup_dir.join("settings.json").is_file();
    if !has_db && !has_settings {
        return Err(FullBackupError::InvalidBackupDir);
    }

    // Страховочный бэкап перед перезаписью
    let _ = create_full_backup(
        store,
        paths.data_dir,
        paths.backups_dir,
        paths.vault_path,
        current_settings,
        &FullBackupOptions {
            app_version: app_version.to_string(),
            include_secrets: true,
            include_binary: false,
        },
    )?;

    let mut restored_settings = None;
    if has_settings {
        let raw = std::fs::read_to_string(backup_dir.join("settings.json"))?;
        let parsed: AppSettings = serde_json::from_str(&raw)?;
        let bytes = serde_json::to_vec_pretty(&parsed)?;
        write_atomic_bytes(&paths.data_dir.join("settings.json"), &bytes)?;
        restored_settings = Some(parsed);
    }

    if let Ok(entries) = std::fs::read_dir(backup_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if p.is_file()
                && name.ends_with(".json")
                && name != "settings.json"
                && name != "manifest.json"
            {
                let _ = std::fs::copy(&p, paths.data_dir.join(&name));
            }
        }
    }

    let sec_src = backup_dir.join("secrets.enc");
    if sec_src.is_file() {
        let _ = std::fs::copy(&sec_src, paths.vault_path);
    }

    if has_db {
        let src_db = backup_dir.join("app_data.db");
        let db_size = std::fs::metadata(&src_db).map(|m| m.len()).unwrap_or(0);
        check_free_disk_space(paths.data_dir, db_size.saturating_add(8 * 1024 * 1024))?;
        SqliteStore::verify_sqlite_file_integrity(&src_db)
            .map_err(|e| FullBackupError::CorruptBackupDb(e.to_string()))?;
        store.wal_checkpoint_truncate()?;
        let pending = pending_db_restore_path(paths.db_path);
        let tmp_pending = PathBuf::from(format!("{}.tmp", pending.display()));
        std::fs::copy(&src_db, &tmp_pending)?;
        if pending.exists() {
            let _ = std::fs::remove_file(&pending);
        }
        std::fs::rename(&tmp_pending, &pending)?;
    }

    if let Some(ref s) = restored_settings {
        let mut ver = store
            .load_settings(device_id)
            .unwrap_or_else(|_| Versioned::new(s.clone(), device_id));
        ver.update(s.clone(), device_id);
        let _ = store.save_settings(&ver);
    }

    Ok(restored_settings)
}

/// Загружает все файлы из папки бэкапа (включая `manifest.json` и `*_source.zip`) в WebDAV.
pub async fn upload_backup_dir_to_cloud(
    transport: &dyn CloudTransport,
    backup_dir: &Path,
    remote_root: &str,
) -> Result<usize, String> {
    let folder = backup_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("backup");
    let root = remote_root.trim_matches('/');
    let remote_dir = if root.is_empty() {
        format!("/Backups/{folder}")
    } else {
        format!("/{root}/Backups/{folder}")
    };
    transport
        .mkdir(&remote_dir)
        .await
        .map_err(|e| format!("mkdir {remote_dir}: {e}"))?;

    let mut uploaded = 0usize;
    let entries = std::fs::read_dir(backup_dir).map_err(|e| e.to_string())?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let remote_file = format!("{remote_dir}/{name}");
        transport
            .upload_chunked_resumable(&p, &remote_file)
            .await
            .map_err(|e| format!("upload {name}: {e}"))?;
        uploaded += 1;
    }
    Ok(uploaded)
}

#[cfg(test)]
#[path = "full_backup_tests.rs"]
mod tests;
