//! Парсеры вывода ADB и валидаторы безопасности аргументов/путей.
//! Все функции чистые (без запуска процессов) и покрыты модульными тестами.

use serde::{Deserialize, Serialize};

use asrsafe_core::{PhoneCategory, PhonePackageRecord, PhoneTransportKind, SourceEntry};

/// Состояние подключения устройства в `adb devices -l`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdbDeviceState {
    Device,
    Unauthorized,
    Offline,
    Bootloader,
    Recovery,
    Unknown,
}

impl AdbDeviceState {
    pub fn from_raw(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "device" => Self::Device,
            "unauthorized" => Self::Unauthorized,
            "offline" => Self::Offline,
            "bootloader" => Self::Bootloader,
            "recovery" => Self::Recovery,
            _ => Self::Unknown,
        }
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            Self::Device => "Авторизован",
            Self::Unauthorized => "Не авторизован (подтвердите на экране)",
            Self::Offline => "Офлайн",
            Self::Bootloader => "Bootloader",
            Self::Recovery => "Recovery",
            Self::Unknown => "Неизвестно",
        }
    }
}

/// Запись об устройстве из `adb devices -l`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdbDeviceInfo {
    pub serial: String,
    pub state: AdbDeviceState,
    pub model: String,
    pub product: String,
    pub device_codename: String,
    pub transport: PhoneTransportKind,
}

/// Диагностика возможностей и честные ограничения `adb backup` / Root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdbBackupDiagnostics {
    pub android_sdk: u32,
    pub adb_backup_restricted: bool,
    pub adb_backup_note: String,
    pub has_root: bool,
    pub adb_root_available: bool,
    pub root_note: String,
}

/// Проверяет, что строка является безопасным идентификатором Android-пакета.
pub fn is_valid_package_name(pkg: &str) -> bool {
    let trimmed = pkg.trim();
    if trimmed.is_empty() || trimmed.len() > 180 || !trimmed.contains('.') {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
}

/// Проверяет, что строка является допустимым адресом Wireless ADB `HOST:PORT`.
pub fn is_valid_endpoint(addr: &str) -> bool {
    let trimmed = addr.trim();
    let Some((host, port_str)) = trimmed.rsplit_once(':') else {
        return false;
    };
    if host.is_empty() || host.len() > 128 {
        return false;
    }
    let port_ok = port_str
        .parse::<u16>()
        .map(|p| p > 0)
        .unwrap_or(false);
    let host_ok = host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b':' || b == b'[' || b == b']');
    port_ok && host_ok
}

/// Проверяет, что относительный путь внутри устройства не содержит `..`, управляющих символов и инъекций.
pub fn is_safe_remote_rel_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    if norm.is_empty() || norm.starts_with('/') || norm.len() > 1024 {
        return false;
    }
    if norm
        .chars()
        .any(|c| c == '\0' || c == '\n' || c == '\r')
    {
        return false;
    }
    norm.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// Безопасное экранирование аргумента для удалённой оболочки Android (`sh -c`).
pub fn shell_single_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Определяет транспорт устройства по формату серийного номера (`IP:PORT` или `_adb-tls-connect`).
pub fn infer_transport_from_serial(serial: &str) -> PhoneTransportKind {
    if serial.contains("_adb-tls-connect") || is_valid_endpoint(serial) {
        PhoneTransportKind::AdbWifi
    } else {
        PhoneTransportKind::AdbUsb
    }
}

/// Разбирает вывод команды `adb devices -l`.
pub fn parse_adb_devices_l(output: &str) -> Vec<AdbDeviceInfo> {
    let mut devices = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with("List of devices")
            || line.starts_with('*')
        {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(serial) = parts.next() else {
            continue;
        };
        let Some(state_raw) = parts.next() else {
            continue;
        };

        let mut model = String::new();
        let mut product = String::new();
        let mut device_codename = String::new();
        for token in parts {
            if let Some(v) = token.strip_prefix("model:") {
                model = v.replace('_', " ");
            } else if let Some(v) = token.strip_prefix("product:") {
                product = v.to_string();
            } else if let Some(v) = token.strip_prefix("device:") {
                device_codename = v.to_string();
            }
        }
        if model.is_empty() {
            model = if !device_codename.is_empty() {
                device_codename.clone()
            } else {
                serial.to_string()
            };
        }

        devices.push(AdbDeviceInfo {
            serial: serial.to_string(),
            state: AdbDeviceState::from_raw(state_raw),
            model,
            product,
            device_codename,
            transport: infer_transport_from_serial(serial),
        });
    }
    devices
}

/// Извлекает версию ADB из вывода `adb version`.
pub fn parse_adb_version(output: &str) -> String {
    output
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Разбирает `getprop ro.build.version.sdk`.
pub fn parse_shell_sdk(output: &str) -> u32 {
    output.trim().parse::<u32>().unwrap_or(0)
}

/// Разбирает вывод проверки Root (`su -c id` или `id`).
pub fn parse_root_check(output: &str) -> bool {
    output.contains("uid=0(") || output.contains("uid=0 ")
}

/// Разбирает вывод `pm list packages -f` (`package:/data/app/.../base.apk=com.pkg`).
pub fn parse_pm_list_packages(
    output: &str,
    device_id: &str,
    is_system: bool,
) -> Vec<PhonePackageRecord> {
    let mut pkgs = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some(body) = trimmed.strip_prefix("package:") else {
            continue;
        };
        let Some((apk_path, pkg_name)) = body.rsplit_once('=') else {
            continue;
        };
        let pkg_name = pkg_name.trim();
        if !is_valid_package_name(pkg_name) {
            continue;
        }
        let apk_paths = if apk_path.trim().is_empty() {
            Vec::new()
        } else {
            vec![apk_path.trim().to_string()]
        };
        pkgs.push(PhonePackageRecord {
            device_id: device_id.to_string(),
            package_name: pkg_name.to_string(),
            version_name: String::new(),
            version_code: 0,
            is_system,
            apk_paths,
            has_obb: false,
        });
    }
    pkgs
}

/// Разбирает вывод `pm path <pkg>` (включая split-APK).
pub fn parse_pm_path(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| line.trim().strip_prefix("package:"))
        .map(|p| p.trim().to_string())
        .filter(|p| p.starts_with('/') && p.ends_with(".apk") && !p.contains('\n'))
        .collect()
}

/// Извлекает `versionName` и `versionCode` из `dumpsys package <pkg>`.
pub fn parse_dumpsys_version(output: &str) -> (String, i64) {
    let mut ver_name = String::new();
    let mut ver_code = 0i64;
    for line in output.lines() {
        let trimmed = line.trim();
        if ver_name.is_empty() {
            if let Some(rest) = trimmed.strip_prefix("versionName=") {
                ver_name = rest.split_whitespace().next().unwrap_or("").to_string();
            }
        }
        if ver_code == 0 {
            if let Some(rest) = trimmed.strip_prefix("versionCode=") {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                ver_code = digits.parse::<i64>().unwrap_or(0);
            }
        }
        if !ver_name.is_empty() && ver_code != 0 {
            break;
        }
    }
    (ver_name, ver_code)
}

/// Разбирает вывод `find <dir> -maxdepth 6 -type f -exec stat -c '%s\t%Y\t%n' {} +`
/// (безопасно игнорирует симлинки, поскольку используется `-type f`).
pub fn parse_stat_listing(
    output: &str,
    storage_prefix: &str,
    category: Option<PhoneCategory>,
) -> Vec<SourceEntry> {
    let prefix = storage_prefix.trim_end_matches('/');
    let mut entries = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.splitn(3, '\t');
        let Some(size_s) = parts.next() else {
            continue;
        };
        let Some(mtime_s) = parts.next() else {
            continue;
        };
        let Some(abs_path) = parts.next() else {
            continue;
        };
        let Ok(size_bytes) = size_s.trim().parse::<u64>() else {
            continue;
        };
        let Ok(mtime_unix) = mtime_s.trim().parse::<i64>() else {
            continue;
        };
        let rel = abs_path
            .strip_prefix(prefix)
            .map(|p| p.trim_start_matches('/'))
            .unwrap_or(abs_path.trim_start_matches('/'));
        if !is_safe_remote_rel_path(rel) {
            continue;
        }
        entries.push(SourceEntry {
            relative_path: rel.to_string(),
            size_bytes,
            mtime_unix,
            is_dir: false,
            category_hint: category,
        });
    }
    entries
}

/// Строит отчёт об ограничениях Android 12–15+ и доступности Root.
pub fn build_adb_backup_diagnostics(
    android_sdk: u32,
    has_root: bool,
    adb_root_available: bool,
) -> AdbBackupDiagnostics {
    let restricted = android_sdk >= 31;
    let adb_backup_note = if android_sdk >= 34 {
        "Android 14–15+ (SDK 34+): системный `adb backup` практически отключён; AsrSafe использует безопасное read-only чтение /sdcard, APK/split-APK/OBB и списков пакетов."
    } else if android_sdk >= 31 {
        "Android 12–13 (SDK 31–33): системный `adb backup` сильно урезан производителями и игнорирует многие приложения; для /data/data требуется Root."
    } else if android_sdk == 0 {
        "Версия Android не определена: считаем, что действуют ограничения Android 12–15+."
    } else {
        "Android < 12: базовый доступ к файлам, APK/OBB и спискам пакетов; для /data/data и системных баз всё равно требуется Root."
    };
    let root_note = if adb_root_available {
        "Доступен `adb root` (eng/userdebug или Magisk adb): разрешено read-only чтение /data/data и системных баз при явном включении пользователем."
    } else if has_root {
        "Найден `su` (Root): доступ к /data/data/<pkg> и системным базам возможен только при явном включении флага Root в AsrSafe."
    } else {
        "Root не обнаружен: защищённые разделы /data/data, базы SMS/звонков и контактов недоступны через ADB (используйте локальный режим AsrSafe на самом Android)."
    };
    AdbBackupDiagnostics {
        android_sdk,
        adb_backup_restricted: restricted || android_sdk == 0,
        adb_backup_note: adb_backup_note.to_string(),
        has_root,
        adb_root_available,
        root_note: root_note.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usb_and_wifi_devices_and_unauthorized_state() {
        let sample = "\
List of devices attached
* daemon started successfully
RFCW12345AB\tdevice product:dm3q model:SM_S918B device:dm3q transport_id:1
192.168.1.42:5555\tunauthorized product:husky model:Pixel_8_Pro device:husky transport_id:2
adb-999-xyz._adb-tls-connect._tcp\toffline transport_id:3
";
        let devs = parse_adb_devices_l(sample);
        assert_eq!(devs.len(), 3);
        assert_eq!(devs[0].serial, "RFCW12345AB");
        assert_eq!(devs[0].state, AdbDeviceState::Device);
        assert_eq!(devs[0].model, "SM S918B");
        assert_eq!(devs[0].transport, PhoneTransportKind::AdbUsb);

        assert_eq!(devs[1].state, AdbDeviceState::Unauthorized);
        assert_eq!(devs[1].transport, PhoneTransportKind::AdbWifi);
        assert_eq!(devs[2].state, AdbDeviceState::Offline);
        assert_eq!(devs[2].transport, PhoneTransportKind::AdbWifi);
    }

    #[test]
    fn parses_packages_split_apks_and_stat_entries() {
        let pm = "package:/data/app/~~abc/org.telegram.messenger-1/base.apk=org.telegram.messenger\n\
                  package:/bad;rm -rf /=invalid\n";
        let pkgs = parse_pm_list_packages(pm, "dev-1", false);
        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].package_name, "org.telegram.messenger");

        let splits = parse_pm_path(
            "package:/data/app/tg/base.apk\npackage:/data/app/tg/split_config.arm64_v8a.apk\n",
        );
        assert_eq!(splits.len(), 2);

        let stats = "12345\t1700000100\t/sdcard/DCIM/Camera/IMG_1.jpg\n\
                     99\t1700000200\t/sdcard/../secret/file.db\n";
        let entries = parse_stat_listing(stats, "/sdcard", Some(PhoneCategory::PhotosVideo));
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].relative_path, "DCIM/Camera/IMG_1.jpg");
        assert_eq!(entries[0].size_bytes, 12345);
    }

    #[test]
    fn validates_paths_endpoints_and_diagnostics() {
        assert!(is_safe_remote_rel_path("DCIM/Camera/a b'c.jpg"));
        assert!(!is_safe_remote_rel_path("../etc/passwd"));
        assert!(!is_safe_remote_rel_path("/sdcard/DCIM/a.jpg"));
        assert_eq!(shell_single_quote("a'b"), "'a'\\''b'");
        assert!(is_valid_endpoint("192.168.0.10:5555"));
        assert!(!is_valid_endpoint("192.168.0.10;id:5555"));

        let d14 = build_adb_backup_diagnostics(34, false, false);
        assert!(d14.adb_backup_restricted);
        assert!(d14.adb_backup_note.contains("14–15+"));
        assert!(!d14.has_root);

        let d_root = build_adb_backup_diagnostics(33, true, false);
        assert!(d_root.adb_backup_restricted);
        assert!(d_root.has_root);
        assert!(d_root.root_note.contains("su"));
    }
}
