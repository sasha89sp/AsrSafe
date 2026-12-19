//! Общие контракты ОС-зависимого слоя `platform`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use asrsafe_core::AnchorEnv;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformPaths {
    pub app_dir: PathBuf,
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub vault_path: PathBuf,
    pub logs_dir: PathBuf,
    pub tmp_chunks_dir: PathBuf,
    pub updates_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub crash_log_path: PathBuf,
}

impl PlatformPaths {
    pub fn from_data_dir(app_dir: PathBuf, data_dir: PathBuf) -> Self {
        let logs_dir = data_dir.join("logs");
        Self {
            app_dir,
            db_path: data_dir.join("asrsafe.db"),
            vault_path: data_dir.join("vault.enc"),
            crash_log_path: logs_dir.join("crash.log"),
            tmp_chunks_dir: data_dir.join(".tmp_chunks"),
            updates_dir: data_dir.join("Updates"),
            backups_dir: data_dir.join("Backups"),
            logs_dir,
            data_dir,
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.logs_dir)?;
        std::fs::create_dir_all(&self.tmp_chunks_dir)?;
        std::fs::create_dir_all(&self.updates_dir)?;
        std::fs::create_dir_all(&self.backups_dir)?;
        Ok(())
    }

    pub fn anchor_env(&self) -> AnchorEnv {
        let user_profile = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .ok();
        let documents = user_profile.as_ref().map(|home| {
            #[cfg(target_os = "windows")]
            {
                format!("{home}\\Documents")
            }
            #[cfg(not(target_os = "windows"))]
            {
                format!("{home}/Documents")
            }
        });
        let app_data = std::env::var("APPDATA")
            .or_else(|_| std::env::var("XDG_CONFIG_HOME"))
            .ok();

        AnchorEnv {
            app_dir: self.app_dir.to_string_lossy().to_string(),
            user_profile,
            documents,
            app_data,
            usb_mount: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PowerAction {
    None,
    Sleep,
    Hibernate,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    pub os_name: &'static str,
    pub is_windows: bool,
    pub is_android: bool,
    pub supports_portable_userdata: bool,
    pub supports_tray: bool,
    pub supports_fullscreen_game_detect: bool,
    pub supports_power_actions: bool,
    pub supports_wake_lock: bool,
    pub supports_startup_crash_dialog: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbDeviceInfo {
    pub mount_path: String,
    pub volume_label: String,
    pub has_marker: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    QueueStatus,
    Quit,
}

/// Управляет жизненным циклом иконки системного трея.
/// При освобождении (`Drop`) автоматически удаляет иконку и завершает её поток.
pub struct TrayHandle {
    stop_fn: Option<Box<dyn FnOnce() + Send>>,
}

impl TrayHandle {
    pub fn new(stop_fn: Box<dyn FnOnce() + Send>) -> Self {
        Self {
            stop_fn: Some(stop_fn),
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        if let Some(stop) = self.stop_fn.take() {
            stop();
        }
    }
}

/// Снимок состояния Android-устройства из `AsrSafeDeviceExporter.kt` (`status.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceHealthState {
    pub battery_pct: u32,
    pub is_charging: bool,
    pub is_wifi: bool,
    pub temp_c: f32,
    pub android_sdk: u32,
    pub model: String,
    pub manufacturer: String,
    pub perm_media: bool,
    pub perm_contacts: bool,
    pub perm_sms: bool,
    pub perm_call_log: bool,
    pub has_root: bool,
}

impl Default for DeviceHealthState {
    fn default() -> Self {
        Self {
            battery_pct: 100,
            is_charging: false,
            is_wifi: true,
            temp_c: 30.0,
            android_sdk: 0,
            model: "Android".to_string(),
            manufacturer: String::new(),
            perm_media: false,
            perm_contacts: false,
            perm_sms: false,
            perm_call_log: false,
            has_root: false,
        }
    }
}

impl DeviceHealthState {
    /// Защитные пороги Android: батарея <20%, перегрев >=43°C, Wi-Fi-only, только на зарядке.
    pub fn evaluate_guards(&self, wifi_only: bool, charging_only: bool) -> Result<(), String> {
        if self.battery_pct < 20 && !self.is_charging {
            return Err(format!(
                "Пауза: низкий заряд батареи ({}%) — подключите зарядку.",
                self.battery_pct
            ));
        }
        if self.temp_c >= 43.0 {
            return Err(format!(
                "Пауза: перегрев устройства ({:.1}°C ≥ 43°C) — ожидание охлаждения.",
                self.temp_c
            ));
        }
        if wifi_only && !self.is_wifi {
            return Err("Пауза: включён режим «Только Wi-Fi», сеть Wi-Fi недоступна.".to_string());
        }
        if charging_only && !self.is_charging {
            return Err("Пауза: включён режим «На зарядке», устройство не заряжается.".to_string());
        }
        Ok(())
    }

    pub fn summary_ru(&self) -> String {
        let charge = if self.is_charging { "⚡" } else { "" };
        let net = if self.is_wifi {
            "Wi-Fi"
        } else {
            "Мобильная"
        };
        let perms = format!(
            "права: медиа={}, конт={}, SMS={}, звонки={}",
            yes_no(self.perm_media),
            yes_no(self.perm_contacts),
            yes_no(self.perm_sms),
            yes_no(self.perm_call_log),
        );
        format!(
            "{} (SDK {}) • {}{}% • {:.1}°C • {} • {}",
            self.model, self.android_sdk, charge, self.battery_pct, self.temp_c, net, perms
        )
    }
}

fn yes_no(v: bool) -> &'static str {
    if v {
        "✓"
    } else {
        "—"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_guards_pause_on_low_battery_heat_wifi_and_charging() {
        let mut h = DeviceHealthState::default();
        assert!(h.evaluate_guards(true, false).is_ok());

        h.battery_pct = 15;
        h.is_charging = false;
        assert!(h.evaluate_guards(false, false).is_err());

        h.is_charging = true;
        assert!(h.evaluate_guards(false, true).is_ok());

        h.temp_c = 44.5;
        assert!(h.evaluate_guards(false, false).is_err());

        h.temp_c = 32.0;
        h.is_wifi = false;
        assert!(h.evaluate_guards(true, false).is_err());
    }
}
