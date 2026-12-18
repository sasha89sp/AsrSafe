//! Модуль `phone_adb`: безопасная read-only обёртка над USB / Wireless ADB
//! для режима «Максимум» (списки пакетов, split-APK/OBB, диагностика Android 12–15+,
//! опциональный Root-доступ к `/data/data`).
//!
//! Без shell-инъекций: все команды запускаются через `std::process::Command::args`.
//! Не требует новых зависимостей Cargo.

pub mod parser;
pub mod source;

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use chrono::Utc;

use asrsafe_core::{
    BackupSourceError, PhoneDevice, PhonePackageRecord, PhoneTransportKind,
};

pub use parser::{
    build_adb_backup_diagnostics, is_safe_remote_rel_path, is_valid_endpoint,
    is_valid_package_name, parse_adb_devices_l, parse_adb_version, parse_dumpsys_version,
    parse_pm_list_packages, parse_pm_path, parse_root_check, parse_shell_sdk,
    parse_stat_listing, shell_single_quote, AdbBackupDiagnostics, AdbDeviceInfo, AdbDeviceState,
};
pub use source::{AdbBackupSource, AdbSourceOptions};

/// Статус обнаружения бинарника `adb` на ПК.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbBinaryStatus {
    pub path: String,
    pub version: String,
}

/// Абстракция запуска `adb` для контрактного тестирования без реального смартфона.
pub trait AdbRunner: Send + Sync {
    fn run(&self, args: &[String]) -> Result<Vec<u8>, BackupSourceError>;
    fn spawn_stdout(&self, args: &[String]) -> Result<Box<dyn Read + Send>, BackupSourceError>;
}

/// Боевая реализация запуска локального `adb` / `adb.exe` без открытия консольного окна на Windows.
#[derive(Debug, Clone)]
pub struct SystemAdbRunner {
    adb_path: PathBuf,
}

impl SystemAdbRunner {
    pub fn new(adb_path: impl Into<PathBuf>) -> Self {
        Self {
            adb_path: adb_path.into(),
        }
    }

    /// Ищет `adb` рядом с приложением (`tools/adb`), затем в `PATH`.
    pub fn discover() -> Self {
        let exe_name = if cfg!(windows) { "adb.exe" } else { "adb" };
        if let Ok(cur) = std::env::current_exe() {
            if let Some(dir) = cur.parent() {
                let bundled = dir.join("tools").join(exe_name);
                if bundled.is_file() {
                    return Self::new(bundled);
                }
                let sibling = dir.join(exe_name);
                if sibling.is_file() {
                    return Self::new(sibling);
                }
            }
        }
        Self::new(exe_name)
    }

    pub fn adb_path(&self) -> &PathBuf {
        &self.adb_path
    }

    fn base_cmd(&self, args: &[String]) -> Command {
        let mut cmd = Command::new(&self.adb_path);
        cmd.args(args).stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd
    }
}

fn map_adb_stderr(stderr: &str) -> BackupSourceError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("unauthorized") {
        BackupSourceError::AdbUnauthorized
    } else if lower.contains("no devices")
        || lower.contains("device offline")
        || lower.contains("device not found")
        || lower.contains("closed")
    {
        BackupSourceError::Disconnected
    } else if lower.contains("no such file or directory") {
        BackupSourceError::NotFound(stderr.trim().to_string())
    } else if lower.contains("permission denied") {
        BackupSourceError::RootRequired(stderr.trim().to_string())
    } else {
        BackupSourceError::Io(stderr.trim().to_string())
    }
}

impl AdbRunner for SystemAdbRunner {
    fn run(&self, args: &[String]) -> Result<Vec<u8>, BackupSourceError> {
        let output = self
            .base_cmd(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| {
                BackupSourceError::Io(format!(
                    "Не удалось запустить {}: {e} (установите Android Platform-Tools или положите adb рядом с AsrSafe)",
                    self.adb_path.display()
                ))
            })?;

        if !output.status.success() {
            let err_text = String::from_utf8_lossy(&output.stderr);
            let out_text = String::from_utf8_lossy(&output.stdout);
            let combined = if err_text.trim().is_empty() {
                out_text.as_ref()
            } else {
                err_text.as_ref()
            };
            return Err(map_adb_stderr(combined));
        }
        Ok(output.stdout)
    }

    fn spawn_stdout(&self, args: &[String]) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        let mut child = self
            .base_cmd(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                BackupSourceError::Io(format!("Не удалось запустить поток ADB: {e}"))
            })?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| BackupSourceError::Io("Не удалось получить stdout от ADB".to_string()))?;
        Ok(Box::new(ChildStdoutReader {
            stdout,
            child: Some(child),
        }))
    }
}

struct ChildStdoutReader {
    stdout: std::process::ChildStdout,
    child: Option<std::process::Child>,
}

impl Read for ChildStdoutReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stdout.read(buf)
    }
}

impl Drop for ChildStdoutReader {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.try_wait();
        }
    }
}

/// Высокоуровневый read-only клиент ADB (USB и Wireless ADB).
#[derive(Clone)]
pub struct AdbClient {
    runner: Arc<dyn AdbRunner>,
    label_path: String,
}

impl AdbClient {
    pub fn discover() -> Self {
        let sys = SystemAdbRunner::discover();
        let label = sys.adb_path().display().to_string();
        Self {
            runner: Arc::new(sys),
            label_path: label,
        }
    }

    pub fn with_runner(runner: Arc<dyn AdbRunner>, label_path: impl Into<String>) -> Self {
        Self {
            runner,
            label_path: label_path.into(),
        }
    }

    pub fn runner(&self) -> Arc<dyn AdbRunner> {
        Arc::clone(&self.runner)
    }

    pub fn check_binary(&self) -> Result<AdbBinaryStatus, BackupSourceError> {
        let raw = self.runner.run(&[String::from("version")])?;
        let text = String::from_utf8_lossy(&raw);
        Ok(AdbBinaryStatus {
            path: self.label_path.clone(),
            version: parse_adb_version(&text),
        })
    }

    pub fn list_devices(&self) -> Result<Vec<AdbDeviceInfo>, BackupSourceError> {
        let raw = self
            .runner
            .run(&[String::from("devices"), String::from("-l")])?;
        Ok(parse_adb_devices_l(&String::from_utf8_lossy(&raw)))
    }

    /// Подключает устройство по Wireless ADB (`HOST:PORT`).
    pub fn connect_wireless(&self, endpoint: &str) -> Result<String, BackupSourceError> {
        let trimmed = endpoint.trim();
        if !is_valid_endpoint(trimmed) {
            return Err(BackupSourceError::Io(format!(
                "Некорректный адрес Wireless ADB: {trimmed} (ожидается IP:ПОРТ)"
            )));
        }
        let raw = self
            .runner
            .run(&[String::from("connect"), trimmed.to_string()])?;
        Ok(String::from_utf8_lossy(&raw).trim().to_string())
    }

    /// Сопрягает устройство по Wireless ADB с кодом подтверждения (Android 11+).
    pub fn pair_wireless(&self, endpoint: &str, code: &str) -> Result<String, BackupSourceError> {
        let trimmed = endpoint.trim();
        let pin = code.trim();
        if !is_valid_endpoint(trimmed) {
            return Err(BackupSourceError::Io(format!(
                "Некорректный адрес сопряжения Wireless ADB: {trimmed}"
            )));
        }
        if pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
            return Err(BackupSourceError::Io(
                "Код сопряжения Wireless ADB должен состоять из 6 цифр".to_string(),
            ));
        }
        let raw = self
            .runner
            .run(&[String::from("pair"), trimmed.to_string(), pin.to_string()])?;
        Ok(String::from_utf8_lossy(&raw).trim().to_string())
    }

    pub fn disconnect_wireless(&self, endpoint: &str) -> Result<(), BackupSourceError> {
        let trimmed = endpoint.trim();
        if !is_valid_endpoint(trimmed) {
            return Err(BackupSourceError::Io(format!(
                "Некорректный адрес Wireless ADB: {trimmed}"
            )));
        }
        let _ = self
            .runner
            .run(&[String::from("disconnect"), trimmed.to_string()])?;
        Ok(())
    }

    pub fn shell_text(&self, serial: &str, command: &str) -> Result<String, BackupSourceError> {
        let raw = self.runner.run(&[
            String::from("-s"),
            serial.to_string(),
            String::from("shell"),
            command.to_string(),
        ])?;
        Ok(String::from_utf8_lossy(&raw).to_string())
    }

    /// Собирает профиль `PhoneDevice` и честный отчёт об ограничениях Android 12–15+ / Root.
    pub fn inspect_device(
        &self,
        info: &AdbDeviceInfo,
    ) -> Result<(PhoneDevice, AdbBackupDiagnostics), BackupSourceError> {
        if info.state == AdbDeviceState::Unauthorized {
            return Err(BackupSourceError::AdbUnauthorized);
        }
        if info.state != AdbDeviceState::Device {
            return Err(BackupSourceError::Disconnected);
        }

        let sdk = self
            .shell_text(&info.serial, "getprop ro.build.version.sdk")
            .map(|s| parse_shell_sdk(&s))
            .unwrap_or(0);
        let manufacturer = self
            .shell_text(&info.serial, "getprop ro.product.manufacturer")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let model = self
            .shell_text(&info.serial, "getprop ro.product.model")
            .map(|s| s.trim().to_string())
            .ok()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| info.model.clone());

        let adb_root_available = self
            .shell_text(&info.serial, "id")
            .map(|s| parse_root_check(&s))
            .unwrap_or(false);
        let has_root = adb_root_available
            || self
                .shell_text(&info.serial, "su -c id")
                .map(|s| parse_root_check(&s))
                .unwrap_or(false);

        let diag = build_adb_backup_diagnostics(sdk, has_root, adb_root_available);
        let dev = PhoneDevice {
            device_id: format!("adb:{}", info.serial),
            serial: info.serial.clone(),
            model,
            manufacturer,
            android_sdk: sdk,
            transport: info.transport,
            has_root,
            read_only: true,
            last_seen_unix: Utc::now().timestamp(),
        };
        Ok((dev, diag))
    }

    /// Читает список установленных пакетов (пользовательских + опционально системных),
    /// проверяет наличие OBB и при желании обогащает путями split-APK.
    pub fn list_packages(
        &self,
        serial: &str,
        device_id: &str,
        include_system: bool,
        include_split_apks: bool,
    ) -> Result<Vec<PhonePackageRecord>, BackupSourceError> {
        let user_raw = self.shell_text(serial, "pm list packages -f -3")?;
        let mut pkgs = parse_pm_list_packages(&user_raw, device_id, false);
        if include_system {
            if let Ok(sys_raw) = self.shell_text(serial, "pm list packages -f -s") {
                pkgs.extend(parse_pm_list_packages(&sys_raw, device_id, true));
            }
        }

        let obb_set: std::collections::HashSet<String> = self
            .shell_text(serial, "ls -1 /sdcard/Android/obb 2>/dev/null")
            .map(|raw| {
                raw.lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| is_valid_package_name(l))
                    .collect()
            })
            .unwrap_or_default();

        for pkg in &mut pkgs {
            pkg.has_obb = obb_set.contains(&pkg.package_name);
            if include_split_apks {
                let cmd = format!("pm path {}", pkg.package_name);
                if let Ok(path_raw) = self.shell_text(serial, &cmd) {
                    let splits = parse_pm_path(&path_raw);
                    if !splits.is_empty() {
                        pkg.apk_paths = splits;
                    }
                }
            }
            let dump_cmd = format!("dumpsys package {} | head -n 40", pkg.package_name);
            if let Ok(dump) = self.shell_text(serial, &dump_cmd) {
                let (vname, vcode) = parse_dumpsys_version(&dump);
                pkg.version_name = vname;
                pkg.version_code = vcode;
            }
        }
        Ok(pkgs)
    }

    /// Проверяет, что устройство готово (и возвращает понятную ошибку для UI).
    pub fn ensure_transport_kind(serial: &str) -> PhoneTransportKind {
        parser::infer_transport_from_serial(serial)
    }
}
