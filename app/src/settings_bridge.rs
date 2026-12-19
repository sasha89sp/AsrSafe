//! Загрузка и сохранение системных настроек (`AppSettings` + `revision_counter`),
//! проверка `.asrbox.lock` и нативный диалог выбора `.conf` AmneziaWG.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use slint::ComponentHandle;

use asrsafe_core::StatusBarPosition;
use asrsafe_infra::db::lock::LOCK_FILE_NAME;
use asrsafe_platform::PlatformPaths;

use crate::workers::AppContext;
use crate::MainWindow;

/// Короткий путь для карточки здоровья в боковом меню (без обрезки `C:\Users\...\Downloa...`).
pub fn short_data_dir_label(paths: &PlatformPaths) -> String {
    let caps = asrsafe_platform::capabilities();
    if caps.is_windows {
        "Portable • .\\UserData\\".to_string()
    } else if let Some(name) = paths.data_dir.file_name().and_then(|s| s.to_str()) {
        format!("Данные • {name}/")
    } else {
        "Локальные данные".to_string()
    }
}

pub fn load_and_bind_settings(ui: &MainWindow, ctx: Arc<AppContext>) {
    ui.set_data_dir_short(short_data_dir_label(&ctx.paths).into());

    if let Ok(store) = ctx.store.lock() {
        if let Ok(ver) = store.load_settings(&ctx.device_id) {
            ctx.minimize_to_tray
                .store(ver.value.minimize_to_tray, Ordering::Relaxed);
            ui.set_revision_counter(ver.revision_counter as i32);
            ui.set_minimize_to_tray(ver.value.minimize_to_tray);
            ui.set_pause_fullscreen_games(ver.value.pause_in_fullscreen_games);
            ui.set_wake_lock_enabled(ver.value.wake_lock_enabled);
            ui.set_delayed_start_input(ver.value.delayed_start_minutes.to_string().into());
            ui.set_global_limit_input(ver.value.upload_limit_mb_s.unwrap_or(0).to_string().into());
            ui.set_show_bottom_nav(ver.value.android_show_bottom_nav);
            ui.set_android_wifi_only(ver.value.android_wifi_only);
            ui.set_android_charging_only(ver.value.android_charging_only);
            ui.set_status_bar_pos(match ver.value.android_status_bar {
                StatusBarPosition::Bottom => 0,
                StatusBarPosition::Top => 1,
                StatusBarPosition::Hidden => 2,
            });
        }
    }

    // Сохранение Windows-настроек с увеличением revision_counter в SQLite
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_save_windows_settings(move || {
            let Some(win) = weak.upgrade() else { return };
            let min_tray = win.get_minimize_to_tray();
            let pause_fs = win.get_pause_fullscreen_games();
            let wake_en = win.get_wake_lock_enabled();
            let delay_min = win
                .get_delayed_start_input()
                .trim()
                .parse::<u8>()
                .unwrap_or(0);
            let limit_raw = win
                .get_global_limit_input()
                .trim()
                .parse::<u32>()
                .unwrap_or(0);

            c.minimize_to_tray.store(min_tray, Ordering::Relaxed);
            let msg = if let Ok(store) = c.store.lock() {
                match store.load_settings(&c.device_id) {
                    Ok(mut ver) => {
                        let mut next = ver.value.clone();
                        next.minimize_to_tray = min_tray;
                        next.pause_in_fullscreen_games = pause_fs;
                        next.wake_lock_enabled = wake_en;
                        next.delayed_start_minutes = delay_min;
                        next.upload_limit_mb_s = (limit_raw > 0).then_some(limit_raw);
                        ver.update(next, &c.device_id);
                        match store.save_settings(&ver) {
                            Ok(()) => {
                                let _ = asrsafe_infra::full_backup::save_settings_json_atomic(
                                    &c.paths.data_dir.join("settings.json"),
                                    &ver.value,
                                );
                                win.set_revision_counter(ver.revision_counter as i32);
                                format!("Настройки сохранены (rev #{})", ver.revision_counter)
                            }
                            Err(e) => format!("Ошибка записи настроек: {e}"),
                        }
                    }
                    Err(e) => format!("Ошибка чтения настроек: {e}"),
                }
            } else {
                "SQLite занята".to_string()
            };
            win.set_toast_text(msg.into());
        });
    }

    // Проверка локального файла блокировки .asrbox.lock
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_check_lock_status(move || {
            let Some(win) = weak.upgrade() else { return };
            let lock_path = c.paths.tmp_chunks_dir.join(LOCK_FILE_NAME);
            let status = if lock_path.is_file() {
                format!("Обнаружен локальный {LOCK_FILE_NAME} — возможно, очередь выполняется.")
            } else {
                format!("Локально: свободно ({LOCK_FILE_NAME} отсутствует).")
            };
            win.set_lock_status_text(status.clone().into());
            win.set_toast_text(status.into());
        });
    }

    // Нативный выбор .conf для AmneziaWG
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_browse_awg_conf(move || {
            let runtime = Arc::clone(&c.runtime);
            let w = weak.clone();
            runtime.spawn(async move {
                let picked = tokio::task::spawn_blocking(|| {
                    asrsafe_platform::pick_file_dialog(
                        "Выберите конфиг AmneziaWG (.conf)",
                        "AmneziaWG (*.conf)|*.conf|Все файлы (*.*)|*.*",
                    )
                })
                .await
                .ok()
                .flatten();
                if let Some(path) = picked {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w.upgrade() {
                            win.set_awg_conf_input(path.into());
                        }
                    });
                }
            });
        });
    }
}
