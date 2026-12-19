//! Вспомогательные операции конвейера очереди:
//! санитизация имени папки USB, RAII-гарда `Wake Lock`, пауза при играх,
//! отложенный старт, retry/backoff загрузки в облако и ограничение скорости.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use slint::Weak;

use asrsafe_core::{BackupTask, CloudAccount, CloudProviderKind};
use asrsafe_infra::cloud::CloudTransport;
use asrsafe_infra::usb::verify_usb_marker;
use asrsafe_platform::UsbDeviceInfo;

use crate::pipeline_ui::{push_queue_ui, push_running_state, QueueUiPayload};
use crate::MainWindow;

/// Гарантированно снимает системный Wake Lock при любом выходе из конвейера.
pub struct PipelineWakeGuard {
    active: bool,
}

impl PipelineWakeGuard {
    pub fn acquire(enabled: bool) -> Self {
        if enabled {
            asrsafe_platform::set_wake_lock(true);
        }
        Self { active: enabled }
    }
}

impl Drop for PipelineWakeGuard {
    fn drop(&mut self) {
        if self.active {
            asrsafe_platform::set_wake_lock(false);
        }
    }
}

/// Заменяет запрещённые символы пути Windows/POSIX (`\/:*?"<>|`), чтобы USB-путь не ломался.
pub fn sanitize_path_segment(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "task".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Определяет локальную папку или USB-накопитель для записи архивов.
pub fn resolve_usb_target_dir(
    task: &BackupTask,
    cloud: Option<&CloudAccount>,
    usb_devices: &[UsbDeviceInfo],
) -> Result<Option<PathBuf>, String> {
    if let Some(c) = cloud.filter(|c| c.kind == CloudProviderKind::LocalUsb) {
        let raw = c.root_folder.trim();
        let p = PathBuf::from(raw);
        if raw.is_empty() || (!p.is_dir() && std::fs::create_dir_all(&p).is_err()) {
            return Err(format!("Целевая папка недоступна: {raw}"));
        }
        return Ok(Some(p));
    }
    let safe_folder = sanitize_path_segment(&task.name);
    Ok(usb_devices.first().and_then(|u| {
        let matcher = task.usb_matcher.clone().unwrap_or_default();
        let mount = PathBuf::from(&u.mount_path);
        verify_usb_marker(&mount, &matcher).ok()?;
        Some(mount.join("AsrSafe").join(&safe_folder))
    }))
}

/// Ожидает отложенный старт с возможностью мгновенной отмены.
pub async fn wait_delayed_start(
    weak: &Weak<MainWindow>,
    cancel_flag: &Arc<AtomicBool>,
    delay_minutes: u8,
) -> bool {
    if delay_minutes == 0 {
        return true;
    }
    let total_secs = delay_minutes as u64 * 60;
    for left in (1..=total_secs).rev() {
        if cancel_flag.load(Ordering::SeqCst) {
            return false;
        }
        if left == total_secs || left % 10 == 0 || left <= 5 {
            push_queue_ui(
                weak,
                QueueUiPayload {
                    stage: format!("Отложенный старт через {left} с…"),
                    progress: 0.0,
                    batch: "—".into(),
                    speed: "0.0 МБ/с".into(),
                    eta: format!("{left} с"),
                    done: "0 / 0".into(),
                    slot1: "Ожидание таймера".into(),
                    slot2: "Ожидание".into(),
                    buffer: "Буфер: 0 МБ".into(),
                },
            );
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    true
}

/// Приостанавливает очередь при ручной паузе или активной полноэкранной игре.
pub async fn wait_if_paused_or_game(
    weak: &Weak<MainWindow>,
    pause_flag: &Arc<AtomicBool>,
    cancel_flag: &Arc<AtomicBool>,
    pause_for_games: bool,
) -> bool {
    loop {
        if cancel_flag.load(Ordering::SeqCst) {
            return false;
        }
        let manual = pause_flag.load(Ordering::SeqCst);
        let game = pause_for_games && asrsafe_platform::is_fullscreen_game_active();
        if !manual && !game {
            push_running_state(weak, true, false);
            return true;
        }
        push_running_state(weak, true, true);
        tokio::time::sleep(Duration::from_millis(if game && !manual {
            1500
        } else {
            250
        }))
        .await;
    }
}

/// Загружает файл в облако с 3 попытками и экспоненциальной паузой (500 мс / 1500 мс).
pub async fn upload_with_retry(
    transport: &dyn CloudTransport,
    local_path: &Path,
    remote_path: &str,
) -> Result<(), String> {
    let mut last_err = String::new();
    for attempt in 0..3u32 {
        match transport
            .upload_chunked_resumable(local_path, remote_path)
            .await
        {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = err.to_string();
                if attempt < 2 {
                    let wait_ms = if attempt == 0 { 500 } else { 1500 };
                    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                }
            }
        }
    }
    Err(last_err)
}

/// Ограничивает скорость выгрузки согласно `limit_mb_s` (с потолком паузы 30 с на пакет).
pub async fn pace_bandwidth(bytes: u64, elapsed_s: f64, limit_mb_s: Option<u32>) {
    let Some(limit) = limit_mb_s.filter(|&v| v > 0) else {
        return;
    };
    let limit_bps = limit as f64 * 1024.0 * 1024.0;
    let target_s = bytes as f64 / limit_bps;
    let wait_s = (target_s - elapsed_s).min(30.0);
    if wait_s > 0.05 {
        tokio::time::sleep(Duration::from_secs_f64(wait_s)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_usb_folder_names() {
        assert_eq!(
            sanitize_path_segment("Docs: 2026/Work*? "),
            "Docs_ 2026_Work__"
        );
        assert_eq!(sanitize_path_segment("..."), "task");
        assert_eq!(sanitize_path_segment("Фото"), "Фото");
    }
}
