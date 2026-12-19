//! Модульные тесты `infra/src/full_backup.rs`.

use super::*;

#[test]
fn rotation_keeps_latest_five_full_and_three_pre_upgrade() {
    let dir = std::env::temp_dir().join(format!("asrsafe_rot_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    for i in 1..=7 {
        std::fs::create_dir_all(dir.join(format!("{FULL_BACKUP_PREFIX}2026010{i}_000000")))
            .expect("full");
    }
    for i in 1..=5 {
        std::fs::create_dir_all(dir.join(format!("{PRE_UPGRADE_PREFIX}1.0.{i}_to_1.1.0_00")))
            .expect("pre");
    }
    assert_eq!(rotate_backup_dirs(&dir, FULL_BACKUP_PREFIX, 5), 2);
    assert_eq!(rotate_backup_dirs(&dir, PRE_UPGRADE_PREFIX, 3), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn version_upgrade_and_schedule_checks_work() {
    assert!(is_version_upgrade("1.0.0", "1.0.1"));
    assert!(is_version_upgrade("1.0.0-rc-1", "1.0.0"));
    assert!(!is_version_upgrade("1.0.0", "1.0.0"));
    assert!(!is_version_upgrade("1.1.0", "1.0.0"));

    let now = Utc::now();
    assert!(!is_scheduled_backup_due(BackupSchedule::Off, None, now));
    assert!(is_scheduled_backup_due(BackupSchedule::Daily, None, now));
    let old = (now - ChronoDuration::hours(25)).to_rfc3339();
    assert!(is_scheduled_backup_due(
        BackupSchedule::Daily,
        Some(&old),
        now
    ));
    let fresh = (now - ChronoDuration::hours(2)).to_rfc3339();
    assert!(!is_scheduled_backup_due(
        BackupSchedule::Daily,
        Some(&fresh),
        now
    ));
}

#[test]
fn full_backup_creates_snapshot_and_manifest() {
    let dir = std::env::temp_dir().join(format!("asrsafe_fb_{}", uuid::Uuid::new_v4()));
    let data = dir.join("UserData");
    let backups = data.join("Backups");
    std::fs::create_dir_all(&data).expect("data");
    let vault = data.join("vault.enc");
    std::fs::write(&vault, b"encrypted").expect("vault");

    let store = SqliteStore::open(&data.join("asrsafe.db")).expect("db");
    store.migrate().expect("migrate");
    let settings = AppSettings::default();
    let (bdir, manifest) = create_full_backup(
        &store,
        &data,
        &backups,
        &vault,
        &settings,
        &FullBackupOptions {
            app_version: "1.0.0".into(),
            include_secrets: true,
            include_binary: false,
        },
    )
    .expect("backup");
    assert!(bdir.join("app_data.db").is_file());
    assert!(bdir.join("settings.json").is_file());
    assert!(bdir.join("secrets.enc").is_file());
    assert!(bdir.join("manifest.json").is_file());
    assert!(manifest.includes_secrets);
    let _ = std::fs::remove_dir_all(&dir);
}
