//! Доменные модели задач, облаков, сетевых маршрутов и настроек AsrSafe.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::portability::PortablePath;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloudProviderKind {
    WebDav,
    TeraBox,
    GoogleDrive,
    Dropbox,
    LocalUsb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackMode {
    Direct,
    EncryptSingle,
    EncryptAndSplit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackupStrategy {
    Incremental,
    FullSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsbFallbackRule {
    WaitForUsb,
    UploadDirectToCloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SidebarMode {
    IconsAndText,
    IconsOnly,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusBarPosition {
    Top,
    Bottom,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BackupSchedule {
    #[default]
    Off,
    Daily,
    Weekly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NetworkRoute {
    Direct,
    Proxy {
        protocol: ProxyProtocol,
        host: String,
        port: u16,
    },
    AmneziaWg {
        config_id: Uuid,
        label: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyProtocol {
    Http,
    Socks5,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbTargetMatcher {
    pub volume_label: String,
    pub serial_number: String,
    pub marker_file: String,
}

impl Default for UsbTargetMatcher {
    fn default() -> Self {
        Self {
            volume_label: "BACKUP_USB".to_string(),
            serial_number: String::new(),
            marker_file: ".asrbox_target".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudAccount {
    pub id: Uuid,
    pub name: String,
    pub kind: CloudProviderKind,
    pub endpoint_url: String,
    pub root_folder: String,
    pub quota_total_bytes: u64,
    pub quota_used_bytes: u64,
    pub route: NetworkRoute,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupTask {
    pub id: Uuid,
    pub name: String,
    pub source: PortablePath,
    pub target_cloud_id: Uuid,
    pub usb_matcher: Option<UsbTargetMatcher>,
    pub usb_fallback: UsbFallbackRule,
    pub pack_mode: PackMode,
    pub strategy: BackupStrategy,
    pub split_size_mb: u32,
    pub excludes: Vec<String>,
    pub rotation_guard_pct: u8,
    pub upload_limit_mb_s: Option<u32>,
    pub enabled: bool,
}

impl BackupTask {
    pub fn default_excludes() -> Vec<String> {
        vec![
            "*.tmp".to_string(),
            "Thumbs.db".to_string(),
            "desktop.ini".to_string(),
            "Cache".to_string(),
        ]
    }
}

fn default_update_repo() -> String {
    "sasha89sp/AsrSafe".to_string()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub language: String,
    pub theme: ThemeMode,
    pub accent_hex: String,
    pub sidebar_mode: SidebarMode,
    pub minimize_to_tray: bool,
    pub pause_in_fullscreen_games: bool,
    pub wake_lock_enabled: bool,
    pub delayed_start_minutes: u8,
    pub upload_limit_mb_s: Option<u32>,
    pub android_wifi_only: bool,
    pub android_charging_only: bool,
    pub android_show_bottom_nav: bool,
    pub android_status_bar: StatusBarPosition,
    pub window_width: u32,
    pub window_height: u32,
    #[serde(default = "default_update_repo")]
    pub update_repo: String,
    #[serde(default)]
    pub update_include_prereleases: bool,
    #[serde(default)]
    pub backup_schedule: BackupSchedule,
    #[serde(default)]
    pub last_backup_at: Option<String>,
    #[serde(default = "default_true")]
    pub backup_include_secrets: bool,
    #[serde(default)]
    pub backup_include_binary: bool,
    #[serde(default = "default_true")]
    pub backup_include_github_source: bool,
    #[serde(default)]
    pub backup_upload_webdav: bool,
    #[serde(default)]
    pub backup_webdav_cloud_id: Option<String>,
    #[serde(default)]
    pub last_known_app_version: Option<String>,
    #[serde(default)]
    pub read_only_mode: bool,
    #[serde(default)]
    pub extra: std::collections::BTreeMap<String, String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: "ru".to_string(),
            theme: ThemeMode::Dark,
            accent_hex: "#2dd4bf".to_string(),
            sidebar_mode: SidebarMode::IconsAndText,
            minimize_to_tray: true,
            pause_in_fullscreen_games: true,
            wake_lock_enabled: true,
            delayed_start_minutes: 2,
            upload_limit_mb_s: Some(25),
            android_wifi_only: true,
            android_charging_only: false,
            android_show_bottom_nav: true,
            android_status_bar: StatusBarPosition::Bottom,
            window_width: 1140,
            window_height: 750,
            update_repo: default_update_repo(),
            update_include_prereleases: false,
            backup_schedule: BackupSchedule::Off,
            last_backup_at: None,
            backup_include_secrets: true,
            backup_include_binary: false,
            backup_include_github_source: true,
            backup_upload_webdav: false,
            backup_webdav_cloud_id: None,
            last_known_app_version: None,
            read_only_mode: false,
            extra: std::collections::BTreeMap::new(),
        }
    }
}
