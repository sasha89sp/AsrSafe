//! Чистое бизнес-ядро AsrSafe: модели, версионное слияние, переносимые пути,
//! state-машины, диагностика, планировщик архивов и парсер AmneziaWG.
//!
//! Модуль не зависит от ОС, файловой системы, сети или Slint UI.

pub mod amneziawg_conf;
pub mod archive_plan;
pub mod backup_source;
pub mod diagnostics;
pub mod events;
pub mod models;
pub mod phone;
pub mod portability;
pub mod qa;
pub mod revision;
pub mod state_machine;

pub use amneziawg_conf::{AmneziaWgConfig, AwgError};
pub use archive_plan::{
    plan_batches, planned_batch_name, ExcludeRules, FileCandidate, PlannedBatch,
};
pub use backup_source::{BackupSource, BackupSourceError, MemoryBackupSource, SourceEntry};
pub use diagnostics::{
    redact_secrets, DiagnosticSummary, HumanErrorItem, LogCategory, LogEntry, LogLevel, SlowOp,
};
pub use events::{AppEvent, HealthState, StartupReport, StartupStep, StartupStepEntry};
pub use models::{
    AppSettings, BackupSchedule, BackupStrategy, BackupTask, CloudAccount, CloudProviderKind,
    NetworkRoute, PackMode, ProxyProtocol, SidebarMode, StatusBarPosition, ThemeMode,
    UsbFallbackRule, UsbTargetMatcher,
};
pub use phone::{
    BackupCapability, PhoneBackupPreset, PhoneBackupTask, PhoneCategory, PhoneDelta, PhoneDevice,
    PhoneFileRecord, PhonePackageRecord, PhoneSyncState, PhoneTransportKind,
};
pub use portability::{AnchorEnv, PathAnchor, PortablePath, ResolvedPathStatus};
pub use qa::{
    compute_qa_counters, generate_qa_markdown_report, parse_user_guide_markdown, GuideSection,
    QaCheckItem, QaCounters, QaStatus,
};
pub use revision::{merge_by_revision, Versioned};
pub use state_machine::{
    CloudLockStatus, QueueAction, QueueState, QueueStateMachine, RotationDecision, RotationGuard,
};
