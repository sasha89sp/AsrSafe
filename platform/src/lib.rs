//! Единственный ОС-зависимый слой `platform`.
//! Переключает реализации через `#[cfg(target_os = ...)]` и предоставляет
//! общий перехватчик паник с записью в `UserData/logs/crash.log`.

pub mod common;

#[cfg(target_os = "windows")]
mod windows_dialogs;

#[cfg(target_os = "windows")]
mod windows_tray;

#[cfg(target_os = "windows")]
#[path = "windows/mtp.rs"]
mod windows_mtp;

#[cfg(target_os = "android")]
#[path = "android/phone_source.rs"]
mod android_phone_source;

#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(
    not(any(target_os = "windows", target_os = "android")),
    path = "fallback.rs"
)]
mod impl_os;

use std::io::Write;
use std::path::PathBuf;

use chrono::Utc;

pub use common::{
    DeviceHealthState, PlatformCapabilities, PlatformPaths, PowerAction, TrayAction, TrayHandle,
    UsbDeviceInfo,
};
pub use impl_os::{
    acquire_single_instance, capabilities, copy_text_to_clipboard, execute_power_action,
    heal_autostart_path_if_enabled, is_fullscreen_game_active, list_mtp_devices,
    open_android_phone_source, open_folder_in_file_manager, open_mtp_source, pick_file_dialog,
    pick_folder_dialog, process_handle_count, read_device_health, request_android_permissions,
    request_apk_install, request_kotlin_export, resolve_paths, scan_usb_targets,
    set_autostart_enabled, set_wake_lock, spawn_tray, wait_for_pid_exit, SingleInstanceGuard,
};

/// Устанавливает глобальный `panic_hook`, который записывает стек и сообщение паники
/// в `crash.log` (работает в release благодаря `panic = "unwind"`).
pub fn install_panic_hook(crash_log_path: PathBuf) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(parent) = crash_log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let timestamp = Utc::now().to_rfc3339();
        let entry = format!("[{timestamp}] PANIC: {info}\n");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&crash_log_path)
        {
            let _ = file.write_all(entry.as_bytes());
        }
        default_hook(info);
    }));
}
