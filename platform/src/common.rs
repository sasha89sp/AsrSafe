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
            logs_dir,
            data_dir,
        }
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.logs_dir)?;
        std::fs::create_dir_all(&self.tmp_chunks_dir)?;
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
