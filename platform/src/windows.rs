//! Windows Portable адаптер (`platform::windows`):
//! - Папка данных строго `UserData/` рядом с `.exe`.
//! - Single Instance через Named Mutex.
//! - Счётчик дескрипторов процесса (`GetProcessHandleCount`).
//! - Детектор полноэкранных игр (`SHQueryUserNotificationState`).
//! - Wake Lock (`SetThreadExecutionState`).
//! - Одноразовый сон / гибернация / выключение ПК (`SetSuspendState`).

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::process::Command;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::System::Power::{
    SetSuspendState, SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED,
    ES_SYSTEM_REQUIRED,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetProcessHandleCount,
};
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUERY_USER_NOTIFICATION_STATE, QUNS_BUSY,
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};

use crate::common::{PlatformCapabilities, PlatformPaths, PowerAction, UsbDeviceInfo};

pub struct SingleInstanceGuard {
    handle: HANDLE,
}

unsafe impl Send for SingleInstanceGuard {}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

pub fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        os_name: "Windows",
        is_windows: true,
        is_android: false,
        supports_portable_userdata: true,
        supports_tray: true,
        supports_fullscreen_game_detect: true,
        supports_power_actions: true,
        supports_wake_lock: true,
        supports_startup_crash_dialog: false,
    }
}

pub fn resolve_paths() -> PlatformPaths {
    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let app_dir = exe_path
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let data_dir = app_dir.join("UserData");
    PlatformPaths::from_data_dir(app_dir, data_dir)
}

pub fn acquire_single_instance(name: &str) -> Result<SingleInstanceGuard, String> {
    let wide: Vec<u16> = OsStr::new(name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 1, wide.as_ptr());
        if handle.is_null() {
            return Err("Не удалось создать Named Mutex".to_string());
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            return Err("Экземпляр AsrSafe уже запущен".to_string());
        }
        Ok(SingleInstanceGuard { handle })
    }
}

pub fn process_handle_count() -> u64 {
    let mut count: u32 = 0;
    unsafe {
        if GetProcessHandleCount(GetCurrentProcess(), &mut count) != 0 {
            count as u64
        } else {
            0
        }
    }
}

pub fn is_fullscreen_game_active() -> bool {
    let mut state: QUERY_USER_NOTIFICATION_STATE = 0;
    unsafe {
        if SHQueryUserNotificationState(&mut state) >= 0 {
            return state == QUNS_RUNNING_D3D_FULL_SCREEN
                || state == QUNS_BUSY
                || state == QUNS_PRESENTATION_MODE;
        }
    }
    false
}

pub fn set_wake_lock(enabled: bool) {
    unsafe {
        if enabled {
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        } else {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

pub fn execute_power_action(action: PowerAction) -> Result<(), String> {
    match action {
        PowerAction::None => Ok(()),
        PowerAction::Sleep => {
            let ok = unsafe { SetSuspendState(0, 0, 0) };
            if ok != 0 {
                Ok(())
            } else {
                Err("Windows отклонила перевод в спящий режим".to_string())
            }
        }
        PowerAction::Hibernate => {
            let ok = unsafe { SetSuspendState(1, 0, 0) };
            if ok != 0 {
                Ok(())
            } else {
                Err("Windows отклонила переход в гибернацию".to_string())
            }
        }
        PowerAction::Shutdown => Command::new("shutdown")
            .args(["/s", "/t", "0"])
            .status()
            .map(|_| ())
            .map_err(|e| format!("Не удалось вызвать shutdown: {e}")),
    }
}

pub fn scan_usb_targets(marker_file: &str) -> Vec<UsbDeviceInfo> {
    let mut found = Vec::new();
    for letter in b'D'..=b'Z' {
        let drive = format!("{}:\\", letter as char);
        let root = PathBuf::from(&drive);
        if root.exists() {
            let has_marker = root.join(marker_file).is_file();
            if has_marker {
                found.push(UsbDeviceInfo {
                    mount_path: drive,
                    volume_label: format!("DRIVE_{}", letter as char),
                    has_marker: true,
                });
            }
        }
    }
    found
}
