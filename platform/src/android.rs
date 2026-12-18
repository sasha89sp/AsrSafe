//! Android адаптер (`platform::android`):
//! стандартные каталоги ОС, ограничения фоновой работы и обязательный
//! диалог ошибки запуска с пошаговым журналом старта.

use std::path::PathBuf;

use crate::common::{PlatformCapabilities, PlatformPaths, PowerAction, UsbDeviceInfo};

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
    let base = std::env::var("HOME")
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

pub fn set_wake_lock(_enabled: bool) {
    // На Android Wake Lock связывается с foreground-сервисом на Этапе 3.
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

fn count_proc_fds() -> u64 {
    std::fs::read_dir("/proc/self/fd")
        .map(|it| it.count() as u64)
        .unwrap_or(0)
}
