//! Модели домена резервного копирования Android-смартфонов (read-only по умолчанию).
//!
//! Содержит:
//! - режимы подключения (`PhoneTransportKind`: MTP, ADB USB/Wi-Fi, LAN Wi-Fi, On-Device),
//! - матрицу возможностей `BackupCapability`,
//! - умные пресеты категорий `PhoneCategory` / `PhoneBackupPreset` с фильтрацией кэшей,
//! - состояние инкрементальной синхронизации `PhoneSyncState` (по `device_id + path + size + mtime`),
//! - реестр установленных пакетов `PhonePackageRecord`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::NetworkRoute;

/// Канал доступа к Android-смартфону.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PhoneTransportKind {
    MtpUsb,
    AdbUsb,
    AdbWifi,
    LanWifi,
    OnDevice,
}

impl PhoneTransportKind {
    pub fn label_ru(self) -> &'static str {
        match self {
            Self::MtpUsb => "USB (MTP)",
            Self::AdbUsb => "ADB (USB)",
            Self::AdbWifi => "ADB (Wi-Fi)",
            Self::LanWifi => "Wi-Fi LAN (AsrSafe)",
            Self::OnDevice => "На устройстве (Android)",
        }
    }
}

/// Матрица возможностей конкретного источника и режима доступа.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupCapability {
    pub can_read_media: bool,
    pub can_read_docs: bool,
    pub can_read_messengers: bool,
    pub can_export_contacts_vcf: bool,
    pub can_export_sms_calls: bool,
    pub can_export_apks_obb: bool,
    pub can_read_app_data_root: bool,
    pub requires_unlock_hint: bool,
    pub android_restrictions_note: String,
}

impl BackupCapability {
    /// Строит честную матрицу возможностей с учётом транспорта, Root и версии Android SDK.
    pub fn for_transport(kind: PhoneTransportKind, has_root: bool, android_sdk: u32) -> Self {
        let adb_backup_note = if android_sdk >= 31 {
            "На Android 12–15+ системный adb backup существенно урезан/отключён производителями; доступны файлы, APK/OBB и списки пакетов (для /data/data нужен Root)."
        } else {
            "Доступны файлы, APK/OBB и списки пакетов; для /data/data и защищённых баз требуется Root."
        };
        match kind {
            PhoneTransportKind::MtpUsb => Self {
                can_read_media: true,
                can_read_docs: true,
                can_read_messengers: true,
                can_export_contacts_vcf: false,
                can_export_sms_calls: false,
                can_export_apks_obb: false,
                can_read_app_data_root: false,
                requires_unlock_hint: true,
                android_restrictions_note:
                    "MTP работает без Root и отладки USB, но видит только общедоступную память; контакты, SMS и APK недоступны."
                        .to_string(),
            },
            PhoneTransportKind::AdbUsb | PhoneTransportKind::AdbWifi => Self {
                can_read_media: true,
                can_read_docs: true,
                can_read_messengers: true,
                can_export_contacts_vcf: has_root,
                can_export_sms_calls: has_root,
                can_export_apks_obb: true,
                can_read_app_data_root: has_root,
                requires_unlock_hint: true,
                android_restrictions_note: adb_backup_note.to_string(),
            },
            PhoneTransportKind::LanWifi | PhoneTransportKind::OnDevice => Self {
                can_read_media: true,
                can_read_docs: true,
                can_read_messengers: true,
                can_export_contacts_vcf: true,
                can_export_sms_calls: true,
                can_export_apks_obb: true,
                can_read_app_data_root: has_root,
                requires_unlock_hint: false,
                android_restrictions_note:
                    "Контакты, SMS и журнал звонков доступны только при выданных пользователем разрешениях Android; /data/data требует Root."
                        .to_string(),
            },
        }
    }
}

/// Умные категории резервного копирования Android-смартфона.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PhoneCategory {
    PhotosVideo,
    DocumentsDownloads,
    MessengerMedia,
    ContactsVcf,
    SmsCalls,
    AppsApkObb,
    AppDataRoot,
}

impl PhoneCategory {
    /// Возвращает стандартные относительные пути Android-хранилища для категории.
    pub fn default_paths(self) -> &'static [&'static str] {
        match self {
            Self::PhotosVideo => &["DCIM/", "Pictures/", "Movies/"],
            Self::DocumentsDownloads => &["Documents/", "Download/"],
            Self::MessengerMedia => &[
                "Android/media/org.telegram.messenger/",
                "Android/media/com.whatsapp/",
                "Telegram/",
                "WhatsApp/Media/",
            ],
            Self::ContactsVcf => &["_exports/contacts.vcf"],
            Self::SmsCalls => &["_exports/sms_and_calls.json"],
            Self::AppsApkObb => &["Android/obb/", "_exports/apks/"],
            Self::AppDataRoot => &["_root/data_data/"],
        }
    }

    pub fn requires_root(self) -> bool {
        matches!(self, Self::AppDataRoot)
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            Self::PhotosVideo => "Фото и Видео",
            Self::DocumentsDownloads => "Документы и Загрузки",
            Self::MessengerMedia => "Медиа мессенджеров",
            Self::ContactsVcf => "Контакты (.vcf)",
            Self::SmsCalls => "SMS и журнал звонков",
            Self::AppsApkObb => "Приложения (APK / split-APK / OBB)",
            Self::AppDataRoot => "Данные приложений (/data/data, Root)",
        }
    }
}

/// Пресет категорий для быстрого выбора в UI (APK/OBB и Root выключены по умолчанию).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneBackupPreset {
    pub name: String,
    pub categories: Vec<PhoneCategory>,
    pub custom_paths: Vec<String>,
    pub skip_cache_dirs: bool,
}

impl PhoneBackupPreset {
    pub fn default_safe() -> Self {
        Self {
            name: "Стандартный (безопасный)".to_string(),
            categories: vec![
                PhoneCategory::PhotosVideo,
                PhoneCategory::DocumentsDownloads,
                PhoneCategory::MessengerMedia,
                PhoneCategory::ContactsVcf,
            ],
            custom_paths: Vec::new(),
            skip_cache_dirs: true,
        }
    }

    /// Проверяет, относится ли относительный путь к мусорным кэшам мессенджеров/галереи.
    pub fn is_excluded_cache_path(&self, rel_path: &str) -> bool {
        if !self.skip_cache_dirs {
            return false;
        }
        let lower = rel_path.replace('\\', "/").to_ascii_lowercase();
        lower.split('/').any(|seg| {
            matches!(
                seg,
                "cache"
                    | "caches"
                    | "thumbnails"
                    | ".thumbnails"
                    | "stickers_cache"
                    | "telegram cache"
                    | "tmp"
            )
        })
    }

    /// Возвращает все включённые корневые пути (из выбранных категорий + пользовательские).
    pub fn resolved_roots(&self) -> Vec<String> {
        let mut out = Vec::new();
        for cat in &self.categories {
            for p in cat.default_paths() {
                out.push((*p).to_string());
            }
        }
        for custom in &self.custom_paths {
            let trimmed = custom.trim().replace('\\', "/");
            if !trimmed.is_empty() {
                out.push(trimmed);
            }
        }
        out
    }
}

/// Описание подключённого или ранее сопряжённого Android-смартфона.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneDevice {
    pub device_id: String,
    pub serial: String,
    pub model: String,
    pub manufacturer: String,
    pub android_sdk: u32,
    pub transport: PhoneTransportKind,
    pub has_root: bool,
    pub read_only: bool,
    pub last_seen_unix: i64,
}

impl PhoneDevice {
    pub fn capabilities(&self) -> BackupCapability {
        BackupCapability::for_transport(self.transport, self.has_root, self.android_sdk)
    }
}

/// Задача резервного копирования смартфона, интегрируемая в общую очередь.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneBackupTask {
    pub id: Uuid,
    pub name: String,
    pub device_id: String,
    pub preset: PhoneBackupPreset,
    pub max_mode_adb_root: bool,
    pub dry_run: bool,
    pub read_only: bool,
    pub route: NetworkRoute,
    pub target_cloud_id: Option<Uuid>,
    pub split_size_mb: u32,
}

impl Default for PhoneBackupTask {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "Бэкап Android".to_string(),
            device_id: String::new(),
            preset: PhoneBackupPreset::default_safe(),
            max_mode_adb_root: false,
            dry_run: false,
            read_only: true,
            route: NetworkRoute::Direct,
            target_cloud_id: None,
            split_size_mb: 3800,
        }
    }
}

/// Индексная запись одного файла с телефона (без повторного хеширования 100 ГБ по MTP/ADB).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneFileRecord {
    pub device_id: String,
    pub relative_path: String,
    pub size_bytes: u64,
    pub mtime_unix: i64,
    pub batch_name: String,
    pub sha256: String,
    pub category: Option<PhoneCategory>,
}

/// Разница между прошлым снимком `PhoneSyncState` и текущим состоянием устройства.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhoneDelta {
    pub added: Vec<PhoneFileRecord>,
    pub modified: Vec<PhoneFileRecord>,
    pub unchanged: Vec<String>,
    pub removed: Vec<String>,
}

/// Снимок индекса файлов конкретного смартфона для быстрого инкремента `FULL + INC`.
#[derive(Debug, Clone, Default)]
pub struct PhoneSyncState {
    pub device_id: String,
    entries: BTreeMap<String, PhoneFileRecord>,
}

impl PhoneSyncState {
    pub fn from_records(device_id: impl Into<String>, records: Vec<PhoneFileRecord>) -> Self {
        let dev = device_id.into();
        let mut entries = BTreeMap::new();
        for rec in records {
            if rec.device_id == dev {
                let norm = rec.relative_path.replace('\\', "/");
                entries.insert(norm, rec);
            }
        }
        Self {
            device_id: dev,
            entries,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Вычисляет инкрементальную дельту по `(relative_path, size_bytes, mtime_unix)`.
    pub fn compute_delta(&self, current: &[PhoneFileRecord]) -> PhoneDelta {
        let mut delta = PhoneDelta::default();
        let mut seen = std::collections::BTreeSet::new();

        for item in current {
            if item.device_id != self.device_id {
                continue;
            }
            let norm = item.relative_path.replace('\\', "/");
            seen.insert(norm.clone());
            match self.entries.get(&norm) {
                None => delta.added.push(item.clone()),
                Some(prev) => {
                    if prev.size_bytes == item.size_bytes && prev.mtime_unix == item.mtime_unix {
                        delta.unchanged.push(norm);
                    } else {
                        delta.modified.push(item.clone());
                    }
                }
            }
        }

        for old_path in self.entries.keys() {
            if !seen.contains(old_path) {
                delta.removed.push(old_path.clone());
            }
        }
        delta
    }
}

/// Запись об установленном пакете Android (для режимов ADB и On-Device).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhonePackageRecord {
    pub device_id: String,
    pub package_name: String,
    pub version_name: String,
    pub version_code: i64,
    pub is_system: bool,
    pub apk_paths: Vec<String>,
    pub has_obb: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(dev: &str, path: &str, size: u64, mtime: i64) -> PhoneFileRecord {
        PhoneFileRecord {
            device_id: dev.to_string(),
            relative_path: path.to_string(),
            size_bytes: size,
            mtime_unix: mtime,
            batch_name: "Batch_001.zip".to_string(),
            sha256: String::new(),
            category: Some(PhoneCategory::PhotosVideo),
        }
    }

    #[test]
    fn computes_incremental_delta_per_device_id() {
        let prev = PhoneSyncState::from_records(
            "pixel-9",
            vec![
                rec("pixel-9", "DCIM/IMG_001.jpg", 1000, 100),
                rec("pixel-9", "DCIM/IMG_002.jpg", 2000, 200),
                rec("pixel-9", "Documents/old.pdf", 500, 50),
                rec("other-phone", "DCIM/foreign.jpg", 777, 10),
            ],
        );
        assert_eq!(prev.len(), 3);

        let current = vec![
            rec("pixel-9", "DCIM/IMG_001.jpg", 1000, 100), // без изменений
            rec("pixel-9", "DCIM/IMG_002.jpg", 2500, 250), // изменён
            rec("pixel-9", "DCIM/IMG_003.jpg", 3000, 300), // новый
            rec("other-phone", "DCIM/ignore.jpg", 10, 10), // чужое устройство
        ];

        let delta = prev.compute_delta(&current);
        assert_eq!(delta.unchanged, vec!["DCIM/IMG_001.jpg"]);
        assert_eq!(delta.modified.len(), 1);
        assert_eq!(delta.modified[0].relative_path, "DCIM/IMG_002.jpg");
        assert_eq!(delta.added.len(), 1);
        assert_eq!(delta.added[0].relative_path, "DCIM/IMG_003.jpg");
        assert_eq!(delta.removed, vec!["Documents/old.pdf"]);
    }

    #[test]
    fn filters_messenger_cache_and_thumbnails() {
        let preset = PhoneBackupPreset::default_safe();
        assert!(preset.is_excluded_cache_path(
            "Android/media/org.telegram.messenger/Telegram/Telegram Cache/tmp.bin"
        ));
        assert!(preset.is_excluded_cache_path("DCIM/.thumbnails/123.jpg"));
        assert!(preset.is_excluded_cache_path("Android/media/com.whatsapp/cache/a.tmp"));
        assert!(!preset.is_excluded_cache_path(
            "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/IMG.jpg"
        ));
    }

    #[test]
    fn capability_matrix_respects_transport_and_root() {
        let mtp = BackupCapability::for_transport(PhoneTransportKind::MtpUsb, false, 34);
        assert!(mtp.can_read_media && mtp.requires_unlock_hint);
        assert!(!mtp.can_export_apks_obb && !mtp.can_read_app_data_root);

        let adb_noroot = BackupCapability::for_transport(PhoneTransportKind::AdbUsb, false, 34);
        assert!(adb_noroot.can_export_apks_obb);
        assert!(!adb_noroot.can_read_app_data_root);
        assert!(adb_noroot.android_restrictions_note.contains("12–15+"));

        let adb_root = BackupCapability::for_transport(PhoneTransportKind::AdbUsb, true, 34);
        assert!(adb_root.can_read_app_data_root && adb_root.can_export_contacts_vcf);

        let on_dev = BackupCapability::for_transport(PhoneTransportKind::OnDevice, false, 34);
        assert!(on_dev.can_export_contacts_vcf && on_dev.can_export_sms_calls);
        assert!(!on_dev.requires_unlock_hint);
    }
}
