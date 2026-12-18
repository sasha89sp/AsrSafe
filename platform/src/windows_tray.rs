//! Нативный системный трей Windows (`Shell_NotifyIconW`).
//! Использует скрытое message-only окно (`HWND_MESSAGE`) в отдельном потоке,
//! контекстное меню («Показать окно», «Статус очереди», «Выход») и чистое
//! удаление иконки при завершении программы (`NIM_DELETE`).

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, LoadIconW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HWND_MESSAGE, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, MF_SEPARATOR,
    MF_STRING, MSG, SM_CXSMICON, SM_CYSMICON, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

use crate::common::{TrayAction, TrayHandle};

const WM_TRAY_ICON: u32 = WM_APP + 42;
const TRAY_ICON_ID: u32 = 1001;
const CMD_SHOW: usize = 1;
const CMD_QUEUE: usize = 2;
const CMD_QUIT: usize = 3;

type TrayCallback = Arc<dyn Fn(TrayAction) + Send + Sync>;

static TRAY_CALLBACK: Mutex<Option<TrayCallback>> = Mutex::new(None);

fn wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn emit_action(action: TrayAction) {
    let cb = TRAY_CALLBACK.lock().ok().and_then(|g| g.clone());
    if let Some(callback) = cb {
        callback(action);
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let show_lbl = wide_null("Показать AsrSafe");
    let queue_lbl = wide_null("Активная очередь");
    let quit_lbl = wide_null("Выход");

    AppendMenuW(menu, MF_STRING, CMD_SHOW, show_lbl.as_ptr());
    AppendMenuW(menu, MF_STRING, CMD_QUEUE, queue_lbl.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, CMD_QUIT, quit_lbl.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let selected = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    ) as usize;
    DestroyMenu(menu);

    match selected {
        CMD_SHOW => emit_action(TrayAction::ShowWindow),
        CMD_QUEUE => emit_action(TrayAction::QueueStatus),
        CMD_QUIT => emit_action(TrayAction::Quit),
        _ => {}
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY_ICON => {
            let event = (lparam & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                emit_action(TrayAction::ShowWindow);
            } else if event == WM_RBUTTONUP {
                show_context_menu(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Запускает системный трей Windows в отдельном потоке и возвращает `TrayHandle`.
pub fn spawn_tray<F>(tooltip: &str, on_action: F) -> Result<TrayHandle, String>
where
    F: Fn(TrayAction) + Send + Sync + 'static,
{
    if let Ok(mut guard) = TRAY_CALLBACK.lock() {
        *guard = Some(Arc::new(on_action));
    }

    let tip = tooltip.to_string();
    let (tx, rx) = mpsc::channel::<Result<isize, String>>();

    let join = thread::Builder::new()
        .name("asrsafe-tray".to_string())
        .spawn(move || unsafe {
            let class_name = wide_null("AsrSafeTrayMsgWindow");
            let hinstance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(tray_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class_name.as_ptr(),
            };
            RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                std::ptr::null_mut(),
                hinstance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                let _ = tx.send(Err("Не удалось создать окно системного трея".to_string()));
                return;
            }

            let cx = GetSystemMetrics(SM_CXSMICON).max(16);
            let cy = GetSystemMetrics(SM_CYSMICON).max(16);
            // winres встраивает assets/icons/asrsafe.ico под resource ID = 1.
            let embedded_icon = LoadImageW(
                hinstance,
                1usize as *const u16,
                IMAGE_ICON,
                cx,
                cy,
                LR_DEFAULTCOLOR,
            );
            let owns_icon = !embedded_icon.is_null();
            let hicon = if owns_icon {
                embedded_icon
            } else {
                LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
            };

            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_ICON_ID;
            nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
            nid.uCallbackMessage = WM_TRAY_ICON;
            nid.hIcon = hicon;
            let wide_tip = wide_null(&tip);
            let len = wide_tip.len().min(nid.szTip.len());
            nid.szTip[..len].copy_from_slice(&wide_tip[..len]);

            if Shell_NotifyIconW(NIM_ADD, &nid) == 0 {
                if owns_icon {
                    DestroyIcon(hicon);
                }
                DestroyWindow(hwnd);
                let _ = tx.send(Err("Shell_NotifyIconW(NIM_ADD) вернул ошибку".to_string()));
                return;
            }

            let _ = tx.send(Ok(hwnd as isize));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            Shell_NotifyIconW(NIM_DELETE, &nid);
            if owns_icon {
                DestroyIcon(hicon);
            }
        })
        .map_err(|e| format!("Не удалось запустить поток трея: {e}"))?;

    let hwnd_raw = rx
        .recv()
        .map_err(|_| "Поток трея завершился до инициализации".to_string())??;

    Ok(TrayHandle::new(Box::new(move || {
        if let Ok(mut guard) = TRAY_CALLBACK.lock() {
            *guard = None;
        }
        unsafe {
            PostMessageW(hwnd_raw as HWND, WM_CLOSE, 0, 0);
        }
        let _ = join.join();
    })))
}
