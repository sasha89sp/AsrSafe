//! Android адаптер (`platform::android`):
//! стандартные каталоги ОС, ограничения фоновой работы и обязательный
//! диалог ошибки запуска с пошаговым журналом старта.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::common::{PlatformCapabilities, PlatformPaths, PowerAction, UsbDeviceInfo};

static WAKE_LOCK_ACTIVE: AtomicBool = AtomicBool::new(false);

pub struct SingleInstanceGuard;

pub fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        os_name: "Android",
        is_windows: false,
        is_android: true,
        supports_portable_userdata: false,
        supports_tray: false,
        supports_fullscreen_game_detect: false,
        supports_power_actions: false,
        supports_wake_lock: true,
        supports_startup_crash_dialog: true,
    }
}

pub fn resolve_paths() -> PlatformPaths {
    let base = std::env::var("ASRSAFE_FILES_DIR")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/data/user/0/app.asrsafe/files"));
    let data_dir = base.join("AsrSafe");
    PlatformPaths::from_data_dir(base, data_dir)
}

pub fn acquire_single_instance(_name: &str) -> Result<SingleInstanceGuard, String> {
    Ok(SingleInstanceGuard)
}

pub fn process_handle_count() -> u64 {
    count_proc_fds()
}

pub fn is_fullscreen_game_active() -> bool {
    false
}

/// Управляет состоянием WakeLock на Android и синхронизирует флаг-маркер
/// для `AsrSafeForegroundService` (`PARTIAL_WAKE_LOCK` + notification).
pub fn set_wake_lock(enabled: bool) {
    WAKE_LOCK_ACTIVE.store(enabled, Ordering::SeqCst);
    let paths = resolve_paths();
    let flag_file = paths.data_dir.join(".wake_lock_active");
    if enabled {
        let _ = std::fs::create_dir_all(&paths.data_dir);
        let _ = std::fs::write(&flag_file, b"1");
    } else {
        let _ = std::fs::remove_file(&flag_file);
    }
}

pub fn is_wake_lock_active() -> bool {
    WAKE_LOCK_ACTIVE.load(Ordering::SeqCst)
}

pub fn execute_power_action(_action: PowerAction) -> Result<(), String> {
    Err("Управление питанием ПК недоступно на Android".to_string())
}

pub fn scan_usb_targets(_marker_file: &str) -> Vec<UsbDeviceInfo> {
    Vec::new()
}

pub fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
    Err("Автозапуск Windows недоступен на Android".to_string())
}

pub fn heal_autostart_path_if_enabled() -> Result<bool, String> {
    Ok(false)
}

pub fn spawn_tray<F>(_tooltip: &str, _on_action: F) -> Result<crate::common::TrayHandle, String>
where
    F: Fn(crate::common::TrayAction) + Send + Sync + 'static,
{
    Err("Системный трей Windows недоступен на Android".to_string())
}

pub fn list_mtp_devices() -> Result<Vec<asrsafe_core::PhoneDevice>, asrsafe_core::BackupSourceError>
{
    Ok(Vec::new())
}

pub fn open_mtp_source(
    _device_id: &str,
) -> Result<Box<dyn asrsafe_core::BackupSource>, asrsafe_core::BackupSourceError> {
    Err(asrsafe_core::BackupSourceError::Io(
        "USB MTP (WPD) доступен только на Windows".to_string(),
    ))
}

pub fn read_device_health() -> Result<crate::common::DeviceHealthState, String> {
    let paths = resolve_paths();
    crate::android_phone_source::read_device_health(&paths.data_dir)
}

pub fn request_kotlin_export() -> Result<(), String> {
    let paths = resolve_paths();
    crate::android_phone_source::request_kotlin_export(&paths.data_dir)
}

pub fn open_android_phone_source(
    include_obb: bool,
) -> Result<Box<dyn asrsafe_core::BackupSource>, asrsafe_core::BackupSourceError> {
    let paths = resolve_paths();
    let health = read_device_health().unwrap_or_default();
    let sdcard = PathBuf::from("/sdcard");
    Ok(Box::new(
        crate::android_phone_source::AndroidPhoneSource::new(
            paths.data_dir,
            sdcard,
            include_obb,
            health.has_root,
            health.android_sdk,
        ),
    ))
}

fn count_proc_fds() -> u64 {
    std::fs::read_dir("/proc/self/fd")
        .map(|it| it.count() as u64)
        .unwrap_or(0)
}

pub fn pick_folder_dialog(_title: &str) -> Option<String> {
    None
}

pub fn pick_file_dialog(_title: &str, _filter: &str) -> Option<String> {
    None
}
