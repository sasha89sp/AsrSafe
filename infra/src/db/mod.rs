//! Локальное хранилище SQLite в режиме WAL с `integrity_check`,
//! безопасным снимком `VACUUM INTO` и версионными настройками.

pub mod lock;
pub mod migrations;
pub mod phone_repo;
pub mod repo;

pub use repo::{CachedIndexRow, QueueCheckpoint};

use std::path::Path;
use std::time::Duration;

use chrono::Utc;
use rusqlite::{params, Connection};
use thiserror::Error;

use asrsafe_core::{merge_by_revision, AppSettings, Versioned};

#[derive(Debug, Error)]
pub enum DbError {
    #[error("Ошибка SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Ошибка сериализации JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "Запуск заблокирован: база создана более новой версией (схема v{db_version} > v{app_version}). Обновите AsrSafe."
    )]
    DowngradeBlocked { db_version: u32, app_version: u32 },
    #[error("Проверка целостности SQLite не пройдена: {0}")]
    IntegrityFailed(String),
}

pub struct SqliteStore {
    conn: Connection,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self { conn })
    }

    pub fn migrate(&self) -> Result<u32, DbError> {
        migrations::apply_migrations(&self.conn)
    }

    pub fn integrity_check(&self) -> Result<String, DbError> {
        let res: String = self
            .conn
            .query_row("PRAGMA integrity_check;", [], |row| row.get(0))?;
        if res.eq_ignore_ascii_case("ok") {
            Ok(res)
        } else {
            Err(DbError::IntegrityFailed(res))
        }
    }

    /// Проверяет целостность отдельного файла SQLite в режиме только для чтения.
    pub fn verify_sqlite_file_integrity(path: &Path) -> Result<(), DbError> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let res: String = conn.query_row("PRAGMA integrity_check;", [], |row| row.get(0))?;
        if res.eq_ignore_ascii_case("ok") {
            Ok(())
        } else {
            Err(DbError::IntegrityFailed(res))
        }
    }

    /// Создаёт безопасный консистентный снимок БД для отправки в облако.
    pub fn export_snapshot(&self, dest: &Path) -> Result<(), DbError> {
        if dest.exists() {
            let _ = std::fs::remove_file(dest);
        }
        let dest_str = dest.to_string_lossy().to_string();
        self.conn.execute("VACUUM INTO ?1", params![dest_str])?;
        Ok(())
    }

    /// Сбрасывает и усекает WAL-журнал SQLite перед заменой бинарника или восстановлением БД.
    pub fn wal_checkpoint_truncate(&self) -> Result<(), DbError> {
        let mut stmt = self.conn.prepare("PRAGMA wal_checkpoint(TRUNCATE);")?;
        let _ = stmt.query_row([], |row| {
            let _busy: i64 = row.get(0)?;
            let _log: i64 = row.get(1)?;
            let _chk: i64 = row.get(2)?;
            Ok(())
        });
        Ok(())
    }

    pub fn save_settings(&self, settings: &Versioned<AppSettings>) -> Result<(), DbError> {
        let payload = serde_json::to_string(&settings.value)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO settings (id, revision_counter, device_id, payload_json, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               revision_counter = excluded.revision_counter,
               device_id = excluded.device_id,
               payload_json = excluded.payload_json,
               updated_at = excluded.updated_at",
            params![
                settings.revision_counter as i64,
                settings.updated_by_device,
                payload,
                now
            ],
        )?;
        Ok(())
    }

    pub fn load_settings(
        &self,
        default_device_id: &str,
    ) -> Result<Versioned<AppSettings>, DbError> {
        let found = self.conn.query_row(
            "SELECT revision_counter, device_id, payload_json FROM settings WHERE id = 1",
            [],
            |row| {
                let rev: i64 = row.get(0)?;
                let dev: String = row.get(1)?;
                let json: String = row.get(2)?;
                Ok((rev.max(0) as u64, dev, json))
            },
        );
        match found {
            Ok((rev, dev, json)) => {
                let value: AppSettings = serde_json::from_str(&json)?;
                Ok(Versioned {
                    value,
                    revision_counter: rev,
                    updated_by_device: dev,
                })
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                Ok(Versioned::new(AppSettings::default(), default_device_id))
            }
            Err(e) => Err(DbError::Sqlite(e)),
        }
    }

    pub fn merge_and_save_settings(
        &self,
        incoming: &Versioned<AppSettings>,
        default_device_id: &str,
    ) -> Result<Versioned<AppSettings>, DbError> {
        let local = self.load_settings(default_device_id)?;
        let merged = merge_by_revision(&local, incoming);
        self.save_settings(&merged)?;
        Ok(merged)
    }

    pub fn save_checkpoint(
        &self,
        task_id: &str,
        batch_index: usize,
        completed_batches: usize,
        total_batches: usize,
        upload_id: Option<&str>,
    ) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO queue_checkpoints (task_id, batch_index, completed_batches, total_batches, upload_id, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(task_id) DO UPDATE SET
               batch_index = excluded.batch_index,
               completed_batches = excluded.completed_batches,
               total_batches = excluded.total_batches,
               upload_id = excluded.upload_id,
               updated_at = excluded.updated_at",
            params![
                task_id,
                batch_index as i64,
                completed_batches as i64,
                total_batches as i64,
                upload_id,
                now
            ],
        )?;
        Ok(())
    }

    pub fn set_schema_version_for_test(&self, version: u32) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO schema_meta (key, value) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![version.to_string()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wal_migration_integrity_and_revision_merge() {
        let dir = std::env::temp_dir().join(format!("asrsafe_db_test_{}", uuid::Uuid::new_v4()));
        let db_path = dir.join("asrsafe.db");
        let store = SqliteStore::open(&db_path).expect("open wal");
        assert_eq!(
            store.migrate().expect("migrate"),
            migrations::APP_SCHEMA_VERSION
        );
        assert_eq!(store.integrity_check().expect("integrity"), "ok");

        let mut local = store.load_settings("pc-a").expect("load");
        local.update(AppSettings::default(), "pc-a");
        local.revision_counter = 2;
        store.save_settings(&local).expect("save");

        let mut remote = local.clone();
        remote.value.window_width = 540;
        remote.revision_counter = 5;
        remote.updated_by_device = "android-1".to_string();

        let merged = store
            .merge_and_save_settings(&remote, "pc-a")
            .expect("merge");
        assert_eq!(merged.revision_counter, 5);
        assert_eq!(merged.value.window_width, 540);

        let snap = dir.join("snapshot.db");
        store.export_snapshot(&snap).expect("vacuum into");
        assert!(snap.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_downgrade_when_db_schema_is_newer() {
        let store = SqliteStore::open_in_memory().expect("open memory");
        store.migrate().expect("migrate");
        store
            .set_schema_version_for_test(migrations::APP_SCHEMA_VERSION + 2)
            .expect("bump");
        let err = store.migrate().expect_err("must block downgrade");
        assert!(matches!(err, DbError::DowngradeBlocked { .. }));
    }
}
