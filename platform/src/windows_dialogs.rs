//! Нативные Win32 C API диалоги выбора папок и файлов (без запуска PowerShell).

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

fn decode_wide_z(buf: &[u16]) -> Option<String> {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let text = String::from_utf16_lossy(&buf[..len]).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Открывает системный диалог выбора папки Windows мгновенно через Win32 API.
pub fn pick_folder_dialog(title: &str) -> Option<String> {
    const BIF_RETURNONLYFSDIRS: u32 = 0x0000_0001;
    const BIF_NEWDIALOGSTYLE: u32 = 0x0000_0040;

    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut display_name = [0u16; 260];

    unsafe {
        let com_hr = CoInitializeEx(std::ptr::null_mut(), 2);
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
        let mut selected = None;
        if !pidl.is_null() {
            let mut path_buf = [0u16; 1024];
            let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
            CoTaskMemFree(pidl);
            if ok != 0 {
                selected = decode_wide_z(&path_buf);
            }
        }
        if com_hr >= 0 {
            CoUninitialize();
        }
        selected
    }
}

/// Открывает системный диалог выбора файла Windows мгновенно через Win32 API.
pub fn pick_file_dialog(title: &str, filter: &str) -> Option<String> {
    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut filter_wide: Vec<u16> = Vec::new();
    if !filter.trim().is_empty() {
        for part in filter.split('|') {
            filter_wide.extend(part.encode_utf16());
            filter_wide.push(0);
        }
        filter_wide.push(0);
    }

    let mut file_buf = [0u16; 1024];
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;

    unsafe {
        let mut ofn: OpenFileNameW = std::mem::zeroed();
        ofn.l_struct_size = std::mem::size_of::<OpenFileNameW>() as u32;
        ofn.lpstr_title = title_wide.as_ptr();
        ofn.lpstr_filter = if filter_wide.is_empty() {
            std::ptr::null()
        } else {
            filter_wide.as_ptr()
        };
        ofn.lpstr_file = file_buf.as_mut_ptr();
        ofn.n_max_file = file_buf.len() as u32;
        ofn.flags = OFN_NOCHANGEDIR | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;

        if GetOpenFileNameW(&mut ofn) != 0 {
            return decode_wide_z(&file_buf);
        }
    }
    None
}

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(hwnd_new_owner: *mut std::ffi::c_void) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(u_format: u32, h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn CloseClipboard() -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut std::ffi::c_void;
    fn GlobalLock(h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn GlobalUnlock(h_mem: *mut std::ffi::c_void) -> i32;
    fn GlobalFree(h_mem: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
}

/// Копирует UTF-8 текст в буфер обмена Windows (CF_UNICODETEXT) с CRLF.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    const GMEM_MOVEABLE: u32 = 0x0002;
    const CF_UNICODETEXT: u32 = 13;

    let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide: Vec<u16> = normalized.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hmem.is_null() {
            return Err("Не удалось выделить память буфера обмена".to_string());
        }
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            GlobalFree(hmem);
            return Err("Не удалось заблокировать память буфера обмена".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(hmem);

        if OpenClipboard(std::ptr::null_mut()) == 0 {
            GlobalFree(hmem);
            return Err("Буфер обмена занят другим окном".to_string());
        }
        EmptyClipboard();
        let res = SetClipboardData(CF_UNICODETEXT, hmem);
        CloseClipboard();
        if res.is_null() {
            GlobalFree(hmem);
            return Err("Не удалось записать текст в буфер обмена".to_string());
        }
    }
    Ok(())
}
