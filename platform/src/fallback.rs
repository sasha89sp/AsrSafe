//! Адаптер мягкой деградации для Linux, macOS и iOS.

use std::path::PathBuf;

use crate::common::{PlatformCapabilities, PlatformPaths, PowerAction, UsbDeviceInfo};

pub struct SingleInstanceGuard;

pub fn capabilities() -> PlatformCapabilities {
    let os_name = if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "ios") {
        "iOS"
    } else {
        "Linux"
    };

    PlatformCapabilities {
        os_name,
        is_windows: false,
        is_android: false,
        supports_portable_userdata: false,
        supports_tray: false,
        supports_fullscreen_game_detect: false,
        supports_power_actions: false,
        supports_wake_lock: false,
        supports_startup_crash_dialog: false,
    }
}

pub fn resolve_paths() -> PlatformPaths {
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|_| PathBuf::from("."));
    let data_dir = base.join("AsrSafe");
    let app_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    PlatformPaths::from_data_dir(app_dir, data_dir)
}

pub fn acquire_single_instance(_name: &str) -> Result<SingleInstanceGuard, String> {
    Ok(SingleInstanceGuard)
}

pub fn process_handle_count() -> u64 {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/fd")
            .map(|it| it.count() as u64)
            .unwrap_or(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

pub fn is_fullscreen_game_active() -> bool {
    false
}

pub fn set_wake_lock(_enabled: bool) {}

pub fn execute_power_action(_action: PowerAction) -> Result<(), String> {
    Err("Команда питания доступна только в Windows Portable".to_string())
}

pub fn scan_usb_targets(_marker_file: &str) -> Vec<UsbDeviceInfo> {
    Vec::new()
}

pub fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
    Err("Автозапуск через реестр доступен только в Windows Portable".to_string())
}

pub fn heal_autostart_path_if_enabled() -> Result<bool, String> {
    Ok(false)
}

pub fn spawn_tray<F>(_tooltip: &str, _on_action: F) -> Result<crate::common::TrayHandle, String>
where
    F: Fn(crate::common::TrayAction) + Send + Sync + 'static,
{
    Err("Системный трей Shell_NotifyIconW доступен только в Windows Portable".to_string())
}

pub fn list_mtp_devices() -> Result<Vec<asrsafe_core::PhoneDevice>, asrsafe_core::BackupSourceError>
{
    Ok(Vec::new())
}

pub fn open_mtp_source(
    _device_id: &str,
) -> Result<Box<dyn asrsafe_core::BackupSource>, asrsafe_core::BackupSourceError> {
    Err(asrsafe_core::BackupSourceError::Io(
        "USB MTP (WPD) пока поддерживается только на Windows".to_string(),
    ))
}

pub fn read_device_health() -> Result<crate::common::DeviceHealthState, String> {
    Err("Локальный снимок Android доступен только на Android".to_string())
}

pub fn request_kotlin_export() -> Result<(), String> {
    Err("Экспорт Kotlin доступен только на Android".to_string())
}

pub fn open_android_phone_source(
    _include_obb: bool,
) -> Result<Box<dyn asrsafe_core::BackupSource>, asrsafe_core::BackupSourceError> {
    Err(asrsafe_core::BackupSourceError::Io(
        "Локальный источник Android доступен только на Android".to_string(),
    ))
}

pub fn pick_folder_dialog(_title: &str) -> Option<String> {
    None
}

pub fn pick_file_dialog(_title: &str, _filter: &str) -> Option<String> {
    None
}

pub fn open_folder_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    let _ = std::fs::create_dir_all(path);
    let cmd = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "linux") {
        "xdg-open"
    } else {
        return Err(format!("Путь к папке: {}", path.display()));
    };
    std::process::Command::new(cmd)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Не удалось открыть папку {}: {e}", path.display()))
}

/// Ожидает завершения старого процесса по PID (Linux `/proc`, иначе короткая пауза).
pub fn wait_for_pid_exit(pid: u32, max_wait_ms: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_millis(max_wait_ms as u64);
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        while proc_dir.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = max_wait_ms;
        std::thread::sleep(std::time::Duration::from_millis(450));
    }
}

/// Установка APK поддерживается только на Android.
pub fn request_apk_install(_apk_path: &std::path::Path) -> Result<(), String> {
    Err("Системный установщик APK доступен только на Android".to_string())
}

/// Запрос прав Android доступен только на Android.
pub fn request_android_permissions() -> Result<(), String> {
    Err("Запрос прав Android доступен только на Android".to_string())
}

/// Копирует текст в системный буфер обмена (pbcopy / wl-copy / xclip / xsel).
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };

    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin).args(*args).stdin(Stdio::piped()).spawn() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(status) = child.wait() {
                if status.success() {
                    return Ok(());
                }
            }
        }
    }
    Err("Системная утилита буфера обмена не найдена".to_string())
}
