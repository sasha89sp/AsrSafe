//! CRUD-операции SQLite для облачных аккаунтов, задач резервного копирования,
//! чекпоинтов очереди и кэша индекса (`file_index_cache`).

use chrono::Utc;
use rusqlite::params;
use uuid::Uuid;

use asrsafe_core::{BackupTask, CloudAccount};

use super::{DbError, SqliteStore};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueCheckpoint {
    pub task_id: String,
    pub batch_index: usize,
    pub completed_batches: usize,
    pub total_batches: usize,
    pub upload_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedIndexRow {
    pub relative_path: String,
    pub size_bytes: u64,
    pub mtime_unix: i64,
    pub batch_name: String,
    pub sha256: String,
}

impl SqliteStore {
    pub fn upsert_cloud(&self, cloud: &CloudAccount) -> Result<(), DbError> {
        let id = cloud.id.to_string();
        let kind = format!("{:?}", cloud.kind);
        let payload = serde_json::to_string(cloud)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO cloud_accounts (id, name, kind, payload_json, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               kind = excluded.kind,
               payload_json = excluded.payload_json,
               updated_at = excluded.updated_at",
            params![id, cloud.name, kind, payload, now],
        )?;
        Ok(())
    }

    pub fn list_clouds(&self) -> Result<Vec<CloudAccount>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload_json FROM cloud_accounts ORDER BY name ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let json = row?;
            out.push(serde_json::from_str::<CloudAccount>(&json)?);
        }
        Ok(out)
    }

    pub fn delete_cloud(&self, id: Uuid) -> Result<bool, DbError> {
        let affected = self.conn.execute(
            "DELETE FROM cloud_accounts WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(affected > 0)
    }

    pub fn upsert_task(&self, task: &BackupTask) -> Result<(), DbError> {
        let id = task.id.to_string();
        let payload = serde_json::to_string(task)?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO backup_tasks (id, name, payload_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               payload_json = excluded.payload_json,
               updated_at = excluded.updated_at",
            params![id, task.name, payload, now],
        )?;
        Ok(())
    }

    pub fn list_tasks(&self) -> Result<Vec<BackupTask>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload_json FROM backup_tasks ORDER BY name ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let json = row?;
            out.push(serde_json::from_str::<BackupTask>(&json)?);
        }
        Ok(out)
    }

    pub fn delete_task(&self, id: Uuid) -> Result<bool, DbError> {
        let id_str = id.to_string();
        self.conn.execute(
            "DELETE FROM queue_checkpoints WHERE task_id = ?1",
            params![&id_str],
        )?;
        self.conn.execute(
            "DELETE FROM file_index_cache WHERE task_id = ?1",
            params![&id_str],
        )?;
        let affected = self
            .conn
            .execute("DELETE FROM backup_tasks WHERE id = ?1", params![id_str])?;
        Ok(affected > 0)
    }

    pub fn load_checkpoint(&self, task_id: &str) -> Result<Option<QueueCheckpoint>, DbError> {
        let row = self.conn.query_row(
            "SELECT task_id, batch_index, completed_batches, total_batches, upload_id
             FROM queue_checkpoints WHERE task_id = ?1",
            params![task_id],
            |r| {
                Ok(QueueCheckpoint {
                    task_id: r.get(0)?,
                    batch_index: r.get::<_, i64>(1)?.max(0) as usize,
                    completed_batches: r.get::<_, i64>(2)?.max(0) as usize,
                    total_batches: r.get::<_, i64>(3)?.max(0) as usize,
                    upload_id: r.get(4)?,
                })
            },
        );
        match row {
            Ok(cp) => Ok(Some(cp)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(err) => Err(DbError::Sqlite(err)),
        }
    }

    pub fn clear_checkpoint(&self, task_id: &str) -> Result<(), DbError> {
        self.conn.execute(
            "DELETE FROM queue_checkpoints WHERE task_id = ?1",
            params![task_id],
        )?;
        Ok(())
    }

    pub fn load_index_cache(&self, task_id: &str) -> Result<Vec<CachedIndexRow>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT relative_path, size_bytes, mtime_unix, batch_name, sha256
             FROM file_index_cache WHERE task_id = ?1 ORDER BY relative_path ASC",
        )?;
        let rows = stmt.query_map(params![task_id], |r| {
            Ok(CachedIndexRow {
                relative_path: r.get(0)?,
                size_bytes: r.get::<_, i64>(1)?.max(0) as u64,
                mtime_unix: r.get(2)?,
                batch_name: r.get(3)?,
                sha256: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn replace_index_cache(
        &self,
        task_id: &str,
        rows: &[CachedIndexRow],
    ) -> Result<(), DbError> {
        self.conn.execute(
            "DELETE FROM file_index_cache WHERE task_id = ?1",
            params![task_id],
        )?;
        let mut stmt = self.conn.prepare(
            "INSERT INTO file_index_cache (task_id, relative_path, size_bytes, mtime_unix, batch_name, sha256)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for r in rows {
            stmt.execute(params![
                task_id,
                r.relative_path,
                r.size_bytes as i64,
                r.mtime_unix,
                r.batch_name,
                r.sha256
            ])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asrsafe_core::{
        BackupStrategy, CloudProviderKind, NetworkRoute, PackMode, PathAnchor, PortablePath,
        UsbFallbackRule,
    };

    #[test]
    fn cloud_task_checkpoint_and_index_cache_crud() {
        let store = SqliteStore::open_in_memory().expect("mem db");
        store.migrate().expect("migrate");

        let cloud = CloudAccount {
            id: Uuid::new_v4(),
            name: "Yandex WebDAV".into(),
            kind: CloudProviderKind::WebDav,
            endpoint_url: "https://webdav.yandex.ru".into(),
            root_folder: "/AsrSafe".into(),
            quota_total_bytes: 1000,
            quota_used_bytes: 100,
            route: NetworkRoute::Direct,
            enabled: true,
        };
        store.upsert_cloud(&cloud).expect("save cloud");
        assert_eq!(store.list_clouds().expect("list").len(), 1);

        let task = BackupTask {
            id: Uuid::new_v4(),
            name: "Work".into(),
            source: PortablePath {
                anchor: PathAnchor::Documents,
                relative_path: "Work".into(),
                fallback_display: "%DOCUMENTS%\\Work".into(),
            },
            target_cloud_id: cloud.id,
            usb_matcher: None,
            usb_fallback: UsbFallbackRule::UploadDirectToCloud,
            pack_mode: PackMode::EncryptAndSplit,
            strategy: BackupStrategy::Incremental,
            split_size_mb: 3800,
            excludes: BackupTask::default_excludes(),
            rotation_guard_pct: 50,
            upload_limit_mb_s: None,
            enabled: true,
        };
        store.upsert_task(&task).expect("save task");
        assert_eq!(store.list_tasks().expect("list tasks").len(), 1);

        let tid = task.id.to_string();
        store
            .save_checkpoint(&tid, 1, 1, 3, Some("up-1"))
            .expect("cp");
        let cp = store
            .load_checkpoint(&tid)
            .expect("load cp")
            .expect("exists");
        assert_eq!(cp.completed_batches, 1);

        store
            .replace_index_cache(
                &tid,
                &[CachedIndexRow {
                    relative_path: "a.txt".into(),
                    size_bytes: 42,
                    mtime_unix: 100,
                    batch_name: "Batch_001.zip".into(),
                    sha256: "abc".into(),
                }],
            )
            .expect("cache");
        assert_eq!(store.load_index_cache(&tid).expect("read cache").len(), 1);

        assert!(store.delete_task(task.id).expect("del task"));
        assert!(store.load_checkpoint(&tid).expect("cp gone").is_none());
        assert!(store.delete_cloud(cloud.id).expect("del cloud"));
    }
}
