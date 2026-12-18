//! Схема и миграции SQLite с жёсткой блокировкой запуска старой версии
//! приложения поверх более новой схемы БД.

use rusqlite::{params, Connection};

use super::DbError;

pub const APP_SCHEMA_VERSION: u32 = 1;

pub fn apply_migrations(conn: &Connection) -> Result<u32, DbError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_meta (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )?;

    let current: u32 = conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'schema_version'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);

    if current > APP_SCHEMA_VERSION {
        return Err(DbError::DowngradeBlocked {
            db_version: current,
            app_version: APP_SCHEMA_VERSION,
        });
    }

    if current < 1 {
        migrate_v1(conn)?;
        conn.execute(
            "INSERT INTO schema_meta (key, value) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![APP_SCHEMA_VERSION.to_string()],
        )?;
    }

    Ok(APP_SCHEMA_VERSION)
}

fn migrate_v1(conn: &Connection) -> Result<(), DbError> {
    conn.execute_batch(
        "BEGIN;
         CREATE TABLE IF NOT EXISTS settings (
             id               INTEGER PRIMARY KEY CHECK (id = 1),
             revision_counter INTEGER NOT NULL,
             device_id        TEXT NOT NULL,
             payload_json     TEXT NOT NULL,
             updated_at       TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS cloud_accounts (
             id           TEXT PRIMARY KEY,
             name         TEXT NOT NULL,
             kind         TEXT NOT NULL,
             payload_json TEXT NOT NULL,
             updated_at   TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS backup_tasks (
             id           TEXT PRIMARY KEY,
             name         TEXT NOT NULL,
             payload_json TEXT NOT NULL,
             updated_at   TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS queue_checkpoints (
             task_id           TEXT PRIMARY KEY,
             batch_index       INTEGER NOT NULL,
             completed_batches INTEGER NOT NULL,
             total_batches     INTEGER NOT NULL,
             upload_id         TEXT,
             updated_at        TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS file_index_cache (
             task_id       TEXT NOT NULL,
             relative_path TEXT NOT NULL,
             size_bytes    INTEGER NOT NULL,
             mtime_unix    INTEGER NOT NULL,
             batch_name    TEXT NOT NULL,
             sha256        TEXT NOT NULL,
             PRIMARY KEY (task_id, relative_path)
         );
         COMMIT;",
    )?;
    Ok(())
}
