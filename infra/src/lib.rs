//! Слой инфраструктуры AsrSafe: SQLite WAL, `.asrbox.lock`, шифрование секретов,
//! потоковый архиватор ZIP64 + Stored TAR + AES-256, USB-транспорт, WebDAV,
//! `tracing`, Анализатор узких мест и клиент обновлений GitHub Releases.

pub mod archiver;
pub mod cloud;
pub mod db;
pub mod explorer;
pub mod full_backup;
pub mod github_source;
pub mod logging;
pub mod metrics;
pub mod network;
pub mod phone_adb;
pub mod phone_lan;
pub mod secrets;
pub mod updater;
pub mod updater_apply;
pub mod usb;

pub use archiver::pack_streaming_batch_from_source;
pub use db::{
    lock::CloudLockFile, migrations::APP_SCHEMA_VERSION, CachedIndexRow, DbError, QueueCheckpoint,
    SqliteStore,
};
pub use explorer::{
    find_batches_for_query, parse_manifest, restore_batch_safely, RestoreOptions, RestoreTargetMode,
};
pub use full_backup::{
    create_full_backup, create_pre_upgrade_backup, is_scheduled_backup_due, is_version_upgrade,
    list_local_backups, restore_full_backup, BackupEntryInfo, BackupManifest, FullBackupError,
    FullBackupOptions, RestoreBackupPaths,
};
pub use logging::init_logging;
pub use metrics::{BottleneckAnalyzer, MetricsSnapshot, SLOW_OP_THRESHOLD_MS};
pub use network::{AwgTunnelManager, AwgTunnelState, ProxyConfig, ProxyKind};
pub use phone_adb::{AdbBackupDiagnostics, AdbBackupSource, AdbClient, AdbSourceOptions};
pub use phone_lan::{
    generate_pairing_pin, send_source_over_lan, LanBeacon, LanReceiverHandle, LanTransferSummary,
};
pub use secrets::{export_password_memo, SecretsVault, VaultError};
pub use updater::{
    backup_userdata_dir, normalize_github_repo, select_platform_asset, verify_sha256_file,
    ReleaseAsset, ReleaseInfo, UpdateCheckResult, UpdaterError,
};
pub use updater_apply::{
    apply_downloaded_update, cleanup_old_binaries, wait_for_previous_process_if_requested,
    ApplyOutcome,
};
