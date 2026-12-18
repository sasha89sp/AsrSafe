//! SQLite CRUD-операции для модуля бэкапа Android-смартфонов:
//! `phone_devices`, `phone_file_index` и `phone_packages`.

use chrono::Utc;
use rusqlite::params;

use asrsafe_core::{PhoneCategory, PhoneDevice, PhoneFileRecord, PhonePackageRecord};

use super::{DbError, SqliteStore};

impl SqliteStore {
    pub fn upsert_phone_device(&self, device: &PhoneDevice) -> Result<(), DbError> {
        let payload = serde_json::to_string(device)?;
        let transport = serde_json::to_string(&device.transport)?;
        self.conn.execute(
            "INSERT INTO phone_devices (
                 device_id, serial, model, transport, android_sdk, has_root, payload_json, last_seen_unix
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(device_id) DO UPDATE SET
                 serial = excluded.serial,
                 model = excluded.model,
                 transport = excluded.transport,
                 android_sdk = excluded.android_sdk,
                 has_root = excluded.has_root,
                 payload_json = excluded.payload_json,
                 last_seen_unix = excluded.last_seen_unix",
            params![
                device.device_id,
                device.serial,
                device.model,
                transport,
                device.android_sdk as i64,
                i32::from(device.has_root),
                payload,
                device.last_seen_unix,
            ],
        )?;
        Ok(())
    }

    pub fn list_phone_devices(&self) -> Result<Vec<PhoneDevice>, DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload_json FROM phone_devices ORDER BY last_seen_unix DESC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }

    pub fn delete_phone_device(&self, device_id: &str) -> Result<(), DbError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM phone_file_index WHERE device_id = ?1",
            params![device_id],
        )?;
        tx.execute(
            "DELETE FROM phone_packages WHERE device_id = ?1",
            params![device_id],
        )?;
        tx.execute(
            "DELETE FROM phone_devices WHERE device_id = ?1",
            params![device_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_phone_file_index(&self, device_id: &str) -> Result<Vec<PhoneFileRecord>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT device_id, relative_path, size_bytes, mtime_unix, batch_name, sha256, category
             FROM phone_file_index
             WHERE device_id = ?1
             ORDER BY relative_path ASC",
        )?;
        let rows = stmt.query_map(params![device_id], |row| {
            let cat_raw: Option<String> = row.get(6)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                cat_raw,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (dev, rel, size, mtime, batch, sha, cat_raw) = row?;
            let category: Option<PhoneCategory> = match cat_raw {
                Some(s) if !s.is_empty() => serde_json::from_str(&s).ok(),
                _ => None,
            };
            out.push(PhoneFileRecord {
                device_id: dev,
                relative_path: rel,
                size_bytes: size,
                mtime_unix: mtime,
                batch_name: batch,
                sha256: sha,
                category,
            });
        }
        Ok(out)
    }

    /// Атомарно заменяет индекс файлов конкретного смартфона (не затрагивая другие устройства).
    pub fn replace_phone_file_index(
        &self,
        device_id: &str,
        records: &[PhoneFileRecord],
    ) -> Result<(), DbError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM phone_file_index WHERE device_id = ?1",
            params![device_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO phone_file_index (
                     device_id, relative_path, size_bytes, mtime_unix, batch_name, sha256, category
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for rec in records {
                let cat_json = match rec.category {
                    Some(cat) => serde_json::to_string(&cat)?,
                    None => String::new(),
                };
                stmt.execute(params![
                    device_id,
                    rec.relative_path.replace('\\', "/"),
                    rec.size_bytes as i64,
                    rec.mtime_unix,
                    rec.batch_name,
                    rec.sha256,
                    cat_json,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_phone_packages(
        &self,
        device_id: &str,
        packages: &[PhonePackageRecord],
    ) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO phone_packages (
                     device_id, package_name, version_name, version_code, is_system, has_obb, payload_json, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(device_id, package_name) DO UPDATE SET
                     version_name = excluded.version_name,
                     version_code = excluded.version_code,
                     is_system = excluded.is_system,
                     has_obb = excluded.has_obb,
                     payload_json = excluded.payload_json,
                     updated_at = excluded.updated_at",
            )?;
            for pkg in packages {
                let payload = serde_json::to_string(pkg)?;
                stmt.execute(params![
                    device_id,
                    pkg.package_name,
                    pkg.version_name,
                    pkg.version_code,
                    i32::from(pkg.is_system),
                    i32::from(pkg.has_obb),
                    payload,
                    now,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_phone_packages(&self, device_id: &str) -> Result<Vec<PhonePackageRecord>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT payload_json FROM phone_packages WHERE device_id = ?1 ORDER BY package_name ASC",
        )?;
        let rows = stmt.query_map(params![device_id], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asrsafe_core::{PhoneSyncState, PhoneTransportKind};

    #[test]
    fn phone_tables_crud_and_incremental_sync_state() {
        let store = SqliteStore::open_in_memory().expect("open mem");
        assert_eq!(store.migrate().expect("migrate v2"), 2);

        let dev = PhoneDevice {
            device_id: "pixel-9-pro".to_string(),
            serial: "ABC123".to_string(),
            model: "Pixel 9 Pro".to_string(),
            manufacturer: "Google".to_string(),
            android_sdk: 35,
            transport: PhoneTransportKind::MtpUsb,
            has_root: false,
            read_only: true,
            last_seen_unix: 1_700_000_000,
        };
        store.upsert_phone_device(&dev).expect("upsert dev");
        assert_eq!(store.list_phone_devices().expect("list").len(), 1);

        let records = vec![
            PhoneFileRecord {
                device_id: "pixel-9-pro".to_string(),
                relative_path: "DCIM/Camera/IMG_1.jpg".to_string(),
                size_bytes: 1024,
                mtime_unix: 500,
                batch_name: "Batch_001.zip".to_string(),
                sha256: "abc".to_string(),
                category: Some(PhoneCategory::PhotosVideo),
            },
            PhoneFileRecord {
                device_id: "pixel-9-pro".to_string(),
                relative_path: "Documents/notes.txt".to_string(),
                size_bytes: 42,
                mtime_unix: 600,
                batch_name: "Batch_001.zip".to_string(),
                sha256: "def".to_string(),
                category: Some(PhoneCategory::DocumentsDownloads),
            },
        ];
        store
            .replace_phone_file_index("pixel-9-pro", &records)
            .expect("replace index");
        let loaded = store
            .load_phone_file_index("pixel-9-pro")
            .expect("load idx");
        assert_eq!(loaded.len(), 2);
        let state = PhoneSyncState::from_records("pixel-9-pro", loaded);
        assert_eq!(state.compute_delta(&records).added.len(), 0);
        assert_eq!(state.compute_delta(&records).unchanged.len(), 2);

        let pkgs = vec![PhonePackageRecord {
            device_id: "pixel-9-pro".to_string(),
            package_name: "org.telegram.messenger".to_string(),
            version_name: "11.4".to_string(),
            version_code: 5100,
            is_system: false,
            apk_paths: vec!["/data/app/tg/base.apk".to_string()],
            has_obb: false,
        }];
        store
            .upsert_phone_packages("pixel-9-pro", &pkgs)
            .expect("upsert pkgs");
        assert_eq!(
            store
                .list_phone_packages("pixel-9-pro")
                .expect("pkgs")
                .len(),
            1
        );

        store.delete_phone_device("pixel-9-pro").expect("del dev");
        assert!(store.list_phone_devices().expect("empty devs").is_empty());
        assert!(store
            .load_phone_file_index("pixel-9-pro")
            .expect("empty idx")
            .is_empty());
        assert!(store
            .list_phone_packages("pixel-9-pro")
            .expect("empty pkgs")
            .is_empty());
    }

    #[test]
    fn migrates_existing_v1_database_without_data_loss() {
        let store = SqliteStore::open_in_memory().expect("open mem");
        super::super::migrations::migrate_v1_for_test(&store.conn).expect("v1");
        store
            .conn
            .execute(
                "INSERT INTO backup_tasks (id, name, payload_json, updated_at) VALUES ('t1', 'Docs', '{}', '2026-01-01T00:00:00Z')",
                [],
            )
            .expect("insert v1 task");
        store.set_schema_version_for_test(1).expect("set v1");

        assert_eq!(store.migrate().expect("upgrade to v2"), 2);
        let task_count: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM backup_tasks", [], |r| r.get(0))
            .expect("count");
        assert_eq!(task_count, 1);
    }
}
