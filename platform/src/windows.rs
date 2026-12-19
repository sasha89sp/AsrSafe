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
    SHQueryUserNotificationState, QUERY_USER_NOTIFICATION_STATE, QUNS_BUSY, QUNS_PRESENTATION_MODE,
    QUNS_RUNNING_D3D_FULL_SCREEN,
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

const RUN_KEY_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_VALUE_NAME: &str = "AsrSafe";

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Включает или выключает автозапуск AsrSafe в `HKCU\...\Run` со стартом `--minimized`.
/// По умолчанию выключен. При переносе `.exe` обновляет путь автоматически.
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };

    let subkey = to_wide_null(RUN_KEY_PATH);
    let value_name = to_wide_null(RUN_VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();

    unsafe {
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Не удалось открыть ключ автозапуска (код {status})"
            ));
        }

        let result = if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = format!("\"{}\" --minimized", exe.display());
            let data = to_wide_null(&cmd);
            let byte_len = (data.len() * std::mem::size_of::<u16>()) as u32;
            let set_status = RegSetValueExW(
                hkey,
                value_name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr() as *const u8,
                byte_len,
            );
            if set_status == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("Не удалось записать автозапуск (код {set_status})"))
            }
        } else {
            let del_status = RegDeleteValueW(hkey, value_name.as_ptr());
            if del_status == ERROR_SUCCESS || del_status == 2 {
                Ok(())
            } else {
                Err(format!("Не удалось удалить автозапуск (код {del_status})"))
            }
        };

        RegCloseKey(hkey);
        result
    }
}

/// Читает текущую команду автозапуска и при переносе `.exe` чинит путь.
pub fn heal_autostart_path_if_enabled() -> Result<bool, String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    };

    let subkey = to_wide_null(RUN_KEY_PATH);
    let value_name = to_wide_null(RUN_VALUE_NAME);
    let mut hkey: HKEY = std::ptr::null_mut();
    let mut existing = String::new();

    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        ) != ERROR_SUCCESS
        {
            return Ok(false);
        }

        let mut buf_bytes = [0u8; 1024];
        let mut buf_len = buf_bytes.len() as u32;
        let status = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            buf_bytes.as_mut_ptr(),
            &mut buf_len,
        );
        RegCloseKey(hkey);
        if status != ERROR_SUCCESS {
            return Ok(false);
        }

        let u16_slice: Vec<u16> = buf_bytes[..buf_len as usize]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&v| v != 0)
            .collect();
        existing.push_str(&String::from_utf16_lossy(&u16_slice));
    }

    let current_exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let expected = format!("\"{}\" --minimized", current_exe.display());
    if existing != expected {
        set_autostart_enabled(true)?;
        return Ok(true);
    }
    Ok(false)
}

pub fn spawn_tray<F>(tooltip: &str, on_action: F) -> Result<crate::common::TrayHandle, String>
where
    F: Fn(crate::common::TrayAction) + Send + Sync + 'static,
{
    crate::windows_tray::spawn_tray(tooltip, on_action)
}

pub fn list_mtp_devices() -> Result<Vec<asrsafe_core::PhoneDevice>, asrsafe_core::BackupSourceError>
{
    crate::windows_mtp::list_mtp_devices()
}

pub fn open_mtp_source(
    device_id: &str,
) -> Result<Box<dyn asrsafe_core::BackupSource>, asrsafe_core::BackupSourceError> {
    crate::windows_mtp::open_mtp_source(device_id)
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

#[repr(C)]
struct BrowseInfoW {
    hwnd_owner: *mut std::ffi::c_void,
    pidl_root: *const std::ffi::c_void,
    psz_display_name: *mut u16,
    lpsz_title: *const u16,
    ul_flags: u32,
    lpfn: *const std::ffi::c_void,
    lparam: isize,
    i_image: i32,
}

#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: *mut std::ffi::c_void,
    h_instance: *mut std::ffi::c_void,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: *const std::ffi::c_void,
    lp_template_name: *const u16,
    pv_reserved: *mut std::ffi::c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

#[link(name = "shell32")]
extern "system" {
    fn SHBrowseForFolderW(lpbi: *const BrowseInfoW) -> *mut std::ffi::c_void;
    fn SHGetPathFromIDListW(pidl: *const std::ffi::c_void, psz_path: *mut u16) -> i32;
}
#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(pv: *mut std::ffi::c_void);
    fn CoInitializeEx(pv: *mut std::ffi::c_void, dw: u32) -> i32;
    fn CoUninitialize();
}
#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
}

/// Открывает системный диалог выбора папки Windows мгновенно через Win32 API.
pub fn pick_folder_dialog(title: &str) -> Option<String> {
    const BIF_RETURNONLYFSDIRS: u32 = 0x00000001;
    const BIF_NEWDIALOGSTYLE: u32 = 0x00000040;

    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut display_name = [0u16; 260];

    unsafe {
        let _ = CoInitializeEx(std::ptr::null_mut(), 2);
        let bi = BrowseInfoW {
            hwnd_owner: std::ptr::null_mut(),
            pidl_root: std::ptr::null(),
            psz_display_name: display_name.as_mut_ptr(),
            lpsz_title: title_wide.as_ptr(),
            ul_flags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: std::ptr::null(),
            lparam: 0,
            i_image: 0,
        };
        let pidl = SHBrowseForFolderW(&bi);
        if !pidl.is_null() {
            let mut path_buf = [0u16; 1024];
            let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
            CoTaskMemFree(pidl);
            CoUninitialize();
            if ok != 0 {
                let len = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
                let path = String::from_utf16_lossy(&path_buf[..len]).trim().to_string();
                if !path.is_empty() {
                    return Some(path);
                }
            }
            return None;
        }
        CoUninitialize();
    }
    None
}

/// Открывает системный диалог выбора файла Windows мгновенно через Win32 API.
pub fn pick_file_dialog(title: &str, filter: &str) -> Option<String> {
    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut filter_wide: Vec<u16> = Vec::new();
    for part in filter.split('|') {
        filter_wide.extend(part.encode_utf16());
        filter_wide.push(0);
    }
    filter_wide.push(0);

    let mut file_buf = [0u16; 1024];
    const OFN_FILEMUSTEXIST: u32 = 0x00001000;
    const OFN_PATHMUSTEXIST: u32 = 0x00000800;

    unsafe {
        let mut ofn: OpenFileNameW = std::mem::zeroed();
        ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
        ofn.lpsz_title = title_wide.as_ptr();
        ofn.lpstr_filter = filter_wide.as_ptr();
        ofn.lpstr_file = file_buf.as_mut_ptr();
        ofn.n_max_file = file_buf.len() as u32;
        ofn.flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;

        if GetOpenFileNameW(&mut ofn) != 0 {
            let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
            let path = String::from_utf16_lossy(&file_buf[..len]).trim().to_string();
            if !path.is_empty() {
                return Some(path);
            }
        }
    }
    None
}

/// Открывает папку в Проводнике Windows (без консольного окна).
pub fn open_folder_in_file_manager(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::fs::create_dir_all(path);
    Command::new("explorer.exe")
        .arg(path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Не удалось открыть папку: {e}"))
}

/// Ожидает завершения старого процесса по PID через Win32 API (без новых крейтов).
pub fn wait_for_pid_exit(pid: u32, max_wait_ms: u32) {
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
    const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;
    if pid == 0 || pid == std::process::id() {
        return;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            std::thread::sleep(std::time::Duration::from_millis(150));
            return;
        }
        let _ = WaitForSingleObject(handle, max_wait_ms);
        CloseHandle(handle);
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
