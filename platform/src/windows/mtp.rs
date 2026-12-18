//! Нативный Windows Portable Devices (WPD / MTP) адаптер (`platform/src/windows/mtp.rs`).
//!
//! Работает без прав администратора, без Root и без включения «Отладки по USB».
//! Использует строго read-only доступ (`GENERIC_READ` / `STGM_READ`) и проверяет
//! блокировку экрана / режим «Только зарядка» (отсутствие доступных хранилищ).

use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Devices::PortableDevices::{
    IEnumPortableDeviceObjectIDs, IPortableDevice, IPortableDeviceContent,
    IPortableDeviceKeyCollection, IPortableDeviceManager, IPortableDeviceProperties,
    IPortableDeviceResources, IPortableDeviceValues, PortableDevice, PortableDeviceKeyCollection,
    PortableDeviceManager, PortableDeviceValues, WPD_CLIENT_DESIRED_ACCESS, WPD_CLIENT_NAME,
    WPD_CONTENT_TYPE_FOLDER, WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_DEVICE_OBJECT_ID,
    WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_DATE_MODIFIED, WPD_OBJECT_NAME, WPD_OBJECT_SIZE,
    WPD_RESOURCE_DEFAULT,
};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IStream, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, STGM_READ,
};

use asrsafe_core::{
    BackupCapability, BackupSource, BackupSourceError, PhoneDevice, PhoneTransportKind, SourceEntry,
};

const MAX_ENUM_BATCH: u32 = 32;
const MAX_TREE_DEPTH: usize = 16;

struct ComGuard {
    uninit: bool,
}

impl ComGuard {
    fn init_mta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // S_OK (0) или S_FALSE (1) требуют парного CoUninitialize.
        Self { uninit: hr.is_ok() }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn pwstr_to_string(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        let s = ptr.to_string().unwrap_or_default();
        CoTaskMemFree(Some(ptr.0 as *const _));
        s
    }
}

fn ole_date_to_unix(ole_days: f64) -> i64 {
    // COM DATE epoch: 1899-12-30; Unix epoch offset = 25569 days.
    if !ole_days.is_finite() || ole_days < 25569.0 {
        return 0;
    }
    ((ole_days - 25569.0) * 86_400.0) as i64
}

fn create_manager() -> Result<IPortableDeviceManager, BackupSourceError> {
    unsafe {
        CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| BackupSourceError::Io(format!("Не удалось создать WPD manager: {e}")))
    }
}

fn read_friendly_name(mgr: &IPortableDeviceManager, id_wide: &[u16]) -> String {
    let mut len: u32 = 0;
    let id = PCWSTR(id_wide.as_ptr());
    if unsafe { mgr.GetDeviceFriendlyName(id, PWSTR::null(), &mut len) }.is_err() || len == 0 {
        return "Android (MTP)".to_string();
    }
    let mut buf = vec![0u16; len as usize];
    if unsafe { mgr.GetDeviceFriendlyName(id, PWSTR(buf.as_mut_ptr()), &mut len) }.is_err() {
        return "Android (MTP)".to_string();
    }
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

fn read_manufacturer(mgr: &IPortableDeviceManager, id_wide: &[u16]) -> String {
    let mut len: u32 = 0;
    let id = PCWSTR(id_wide.as_ptr());
    if unsafe { mgr.GetDeviceManufacturer(id, PWSTR::null(), &mut len) }.is_err() || len == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize];
    if unsafe { mgr.GetDeviceManufacturer(id, PWSTR(buf.as_mut_ptr()), &mut len) }.is_err() {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

/// Перечисляет все подключённые по USB (MTP / WPD) переносимые устройства Android.
pub fn list_mtp_devices() -> Result<Vec<PhoneDevice>, BackupSourceError> {
    let _com = ComGuard::init_mta();
    let mgr = create_manager()?;
    unsafe {
        mgr.RefreshDeviceList()
            .map_err(|e| BackupSourceError::Io(format!("RefreshDeviceList: {e}")))?;
        let mut count: u32 = 0;
        mgr.GetDevices(std::ptr::null_mut(), &mut count)
            .map_err(|e| BackupSourceError::Io(format!("GetDevices count: {e}")))?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut raw_ids = vec![PWSTR::null(); count as usize];
        mgr.GetDevices(raw_ids.as_mut_ptr(), &mut count)
            .map_err(|e| BackupSourceError::Io(format!("GetDevices list: {e}")))?;
        raw_ids.truncate(count as usize);

        let now = Utc::now().timestamp();
        let mut out = Vec::with_capacity(raw_ids.len());
        for raw_id in raw_ids {
            let dev_id = pwstr_to_string(raw_id);
            if dev_id.is_empty() {
                continue;
            }
            let id_w = to_wide_null(&dev_id);
            let model = read_friendly_name(&mgr, &id_w);
            let manufacturer = read_manufacturer(&mgr, &id_w);
            out.push(PhoneDevice {
                serial: dev_id.clone(),
                device_id: dev_id,
                model,
                manufacturer,
                android_sdk: 0,
                transport: PhoneTransportKind::MtpUsb,
                has_root: false,
                read_only: true,
                last_seen_unix: now,
            });
        }
        Ok(out)
    }
}

/// Потоковый reader поверх COM `IStream` (инициализирован в `COINIT_MULTITHREADED`).
struct MtpStreamReader {
    stream: IStream,
    _com: ComGuard,
}

// Безопасно в модели COM MTA (COINIT_MULTITHREADED), открывается read-only (STGM_READ).
unsafe impl Send for MtpStreamReader {}

impl Read for MtpStreamReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut read_bytes: u32 = 0;
        let hr = unsafe {
            self.stream.Read(
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                Some(&mut read_bytes),
            )
        };
        if hr.is_err() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("MTP read error: {hr:?}"),
            ));
        }
        Ok(read_bytes as usize)
    }
}

/// Read-only `BackupSource` для Android-смартфона по USB (Windows Portable Devices / MTP).
pub struct MtpBackupSource {
    device_id: String,
    caps: BackupCapability,
    object_ids: Arc<Mutex<HashMap<String, String>>>,
}

impl MtpBackupSource {
    pub fn open(device_id: impl Into<String>) -> Result<Self, BackupSourceError> {
        let id = device_id.into();
        Ok(Self {
            device_id: id,
            caps: BackupCapability::for_transport(PhoneTransportKind::MtpUsb, false, 0),
            object_ids: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn open_device(&self) -> Result<(ComGuard, IPortableDevice), BackupSourceError> {
        let com = ComGuard::init_mta();
        unsafe {
            let client_info: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupSourceError::Io(format!("PortableDeviceValues: {e}")))?;
            let app_name = to_wide_null("AsrSafe");
            let _ = client_info.SetStringValue(&WPD_CLIENT_NAME, PCWSTR(app_name.as_ptr()));
            let _ = client_info.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, GENERIC_READ.0);

            let device: IPortableDevice =
                CoCreateInstance(&PortableDevice, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupSourceError::Io(format!("PortableDevice: {e}")))?;
            let id_w = to_wide_null(&self.device_id);
            device
                .Open(PCWSTR(id_w.as_ptr()), &client_info)
                .map_err(|_| BackupSourceError::DeviceLockedOrChargeOnly)?;
            Ok((com, device))
        }
    }

    fn build_keys(&self) -> Result<IPortableDeviceKeyCollection, BackupSourceError> {
        unsafe {
            let keys: IPortableDeviceKeyCollection =
                CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupSourceError::Io(format!("KeyCollection: {e}")))?;
            let _ = keys.Add(&WPD_OBJECT_NAME);
            let _ = keys.Add(&WPD_OBJECT_CONTENT_TYPE);
            let _ = keys.Add(&WPD_OBJECT_SIZE);
            let _ = keys.Add(&WPD_OBJECT_DATE_MODIFIED);
            Ok(keys)
        }
    }

    fn walk_folder(
        &self,
        content: &IPortableDeviceContent,
        props: &IPortableDeviceProperties,
        keys: &IPortableDeviceKeyCollection,
        parent_id: &str,
        prefix: &str,
        depth: usize,
        out: &mut Vec<SourceEntry>,
        id_map: &mut HashMap<String, String>,
    ) -> Result<(), BackupSourceError> {
        if depth > MAX_TREE_DEPTH {
            return Ok(());
        }
        unsafe {
            let parent_w = to_wide_null(parent_id);
            let enumerator: IEnumPortableDeviceObjectIDs = content
                .EnumObjects(0, PCWSTR(parent_w.as_ptr()), None)
                .map_err(|_| BackupSourceError::Disconnected)?;

            loop {
                let mut batch = [PWSTR::null(); MAX_ENUM_BATCH as usize];
                let mut fetched: u32 = 0;
                let hr = enumerator.Next(&mut batch, &mut fetched);
                if hr.is_err() || fetched == 0 {
                    break;
                }
                for raw in &batch[..fetched as usize] {
                    let obj_id = pwstr_to_string(*raw);
                    if obj_id.is_empty() {
                        continue;
                    }
                    let obj_w = to_wide_null(&obj_id);
                    let Ok(vals) = props.GetValues(PCWSTR(obj_w.as_ptr()), keys) else {
                        continue;
                    };
                    let name = vals
                        .GetStringValue(&WPD_OBJECT_NAME)
                        .map(pwstr_to_string)
                        .unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    let guid = vals.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).ok();
                    let is_dir = guid == Some(WPD_CONTENT_TYPE_FOLDER)
                        || guid == Some(WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT);

                    // Верхнеуровневый functional object (например, «Внутренняя память»)
                    // не добавляем в относительный путь, чтобы пути совпадали с DCIM/, Pictures/.
                    let rel = if depth == 0 && guid == Some(WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT) {
                        String::new()
                    } else if prefix.is_empty() {
                        name
                    } else {
                        format!("{prefix}/{name}")
                    };

                    if is_dir {
                        self.walk_folder(
                            content,
                            props,
                            keys,
                            &obj_id,
                            &rel,
                            depth + 1,
                            out,
                            id_map,
                        )?;
                    } else if !rel.is_empty() {
                        let size_bytes = vals
                            .GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE)
                            .unwrap_or(0);
                        let mtime_unix = vals
                            .GetFloatValue(&WPD_OBJECT_DATE_MODIFIED)
                            .map(|d| ole_date_to_unix(f64::from(d)))
                            .unwrap_or(0);
                        id_map.insert(rel.clone(), obj_id);
                        out.push(SourceEntry {
                            relative_path: rel,
                            size_bytes,
                            mtime_unix,
                            is_dir: false,
                            category_hint: None,
                        });
                    }
                }
            }
        }
        Ok(())
    }
}

impl BackupSource for MtpBackupSource {
    fn source_id(&self) -> &str {
        &self.device_id
    }

    fn capabilities(&self) -> &BackupCapability {
        &self.caps
    }

    fn list_entries(&self) -> Result<Vec<SourceEntry>, BackupSourceError> {
        let (_com, device) = self.open_device()?;
        let content = unsafe {
            device
                .Content()
                .map_err(|_| BackupSourceError::DeviceLockedOrChargeOnly)?
        };
        let props = unsafe {
            content
                .Properties()
                .map_err(|e| BackupSourceError::Io(format!("Properties: {e}")))?
        };
        let keys = self.build_keys()?;
        let root_id = pwstr_lossless_id(WPD_DEVICE_OBJECT_ID);

        let mut entries = Vec::new();
        let mut id_map = HashMap::new();
        self.walk_folder(
            &content,
            &props,
            &keys,
            &root_id,
            "",
            0,
            &mut entries,
            &mut id_map,
        )?;
        if entries.is_empty() && id_map.is_empty() {
            return Err(BackupSourceError::DeviceLockedOrChargeOnly);
        }
        if let Ok(mut guard) = self.object_ids.lock() {
            *guard = id_map;
        }
        Ok(entries)
    }

    fn open_read(&self, rel_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        let norm = rel_path.replace('\\', "/");
        let obj_id = self
            .object_ids
            .lock()
            .ok()
            .and_then(|m| m.get(&norm).cloned())
            .ok_or_else(|| BackupSourceError::NotFound(norm))?;

        let (com, device) = self.open_device()?;
        unsafe {
            let content = device
                .Content()
                .map_err(|_| BackupSourceError::Disconnected)?;
            let resources: IPortableDeviceResources = content
                .Transfer()
                .map_err(|e| BackupSourceError::Io(format!("Transfer: {e}")))?;
            let obj_w = to_wide_null(&obj_id);
            let mut opt_buf: u32 = 0;
            let mut stream: Option<IStream> = None;
            resources
                .GetStream(
                    PCWSTR(obj_w.as_ptr()),
                    &WPD_RESOURCE_DEFAULT,
                    STGM_READ.0,
                    &mut opt_buf,
                    &mut stream,
                )
                .map_err(|_| BackupSourceError::Disconnected)?;
            let stream = stream.ok_or(BackupSourceError::Disconnected)?;
            Ok(Box::new(MtpStreamReader { stream, _com: com }))
        }
    }
}

fn pwstr_lossless_id(id: PCWSTR) -> String {
    unsafe { id.to_string().unwrap_or_else(|_| "DEVICE".to_string()) }
}

pub fn open_mtp_source(device_id: &str) -> Result<Box<dyn BackupSource>, BackupSourceError> {
    Ok(Box::new(MtpBackupSource::open(device_id)?))
}
