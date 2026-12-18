//! Слой инфраструктуры AsrSafe: SQLite WAL, `.asrbox.lock`, шифрование секретов,
//! потоковый архиватор ZIP64 + Stored TAR + AES-256, USB-транспорт, WebDAV,
//! `tracing`, Анализатор узких мест и клиент обновлений GitHub Releases.

pub mod archiver;
pub mod cloud;
pub mod db;
pub mod logging;
pub mod metrics;
pub mod secrets;
pub mod updater;
pub mod usb;

pub use db::{lock::CloudLockFile, migrations::APP_SCHEMA_VERSION, DbError, SqliteStore};
pub use logging::init_logging;
pub use metrics::{BottleneckAnalyzer, MetricsSnapshot, SLOW_OP_THRESHOLD_MS};
pub use secrets::{export_password_memo, SecretsVault, VaultError};
pub use updater::{verify_sha256_file, ReleaseInfo, UpdateCheckResult, UpdaterError};
