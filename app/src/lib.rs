//! Общая библиотека запуска AsrSafe для Desktop (`main.rs`) и Android (`android_main`).
//!
//! - Перехват паник в `logs/crash.log`.
//! - Single Instance через Named Mutex на Windows.
//! - Нативный системный трей Windows (`Shell_NotifyIconW`) + настраиваемое сворачивание по «X».
//! - Пошаговый журнал запуска (5 шагов) и диалог ошибки старта (Android / desktop).
//! - Точка входа `android_main` для `cdylib` (`backend-android-activity-06`).

mod backup_bridge;
mod backup_helpers;
mod cloud_actions;
mod crud_bridge;
mod explorer_actions;
mod network_bridge;
mod phone_adb_actions;
mod phone_backup;
mod phone_lan_actions;
mod pipeline;
mod pipeline_ops;
mod pipeline_ui;
mod qa_bridge;
mod settings_bridge;
mod task_crud;
mod ui_bridge;
mod update_bridge;
mod workers;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use slint::ComponentHandle;

use asrsafe_core::{StartupReport, StartupStep};
use asrsafe_infra::usb::cleanup_orphan_chunks;
use asrsafe_infra::{init_logging, BottleneckAnalyzer, SecretsVault, SqliteStore};
use asrsafe_platform::TrayAction;

use crate::workers::AppContext;

slint::include_modules!();

fn show_startup_error_dialog(report: &StartupReport, error_msg: &str) {
    let caps = asrsafe_platform::capabilities();
    if let Ok(ui) = MainWindow::new() {
        let log_text = report.format_log();
        ui.set_os_name(caps.os_name.into());
        ui.set_is_windows(caps.is_windows);
        ui.set_is_android(caps.is_android);
        ui.set_startup_log(log_text.clone().into());
        ui.set_startup_error_message(error_msg.into());
        ui.set_startup_error_open(true);

        let weak = ui.as_weak();
        let saved_log = log_text;
        ui.on_copy_redacted_log(move || {
            let paths = asrsafe_platform::resolve_paths();
            let target = paths.logs_dir.join("startup_crash_log.txt");
            let _ = std::fs::create_dir_all(&paths.logs_dir);
            let msg = match std::fs::write(&target, &saved_log) {
                Ok(()) => format!("Журнал сбоя сохранён: {}", target.display()),
                Err(e) => format!("Не удалось сохранить журнал сбоя: {e}"),
            };
            if let Some(w) = weak.upgrade() {
                w.set_toast_text(msg.into());
            }
        });
        let _ = ui.run();
    }
}

/// Запускает полный жизненный цикл AsrSafe (используется из `main` и `android_main`).
pub fn run_app() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pid) = asrsafe_infra::updater_apply::parse_wait_pid_arg(&args) {
        asrsafe_platform::wait_for_pid_exit(pid, 15_000);
    }
    asrsafe_infra::cleanup_old_binaries();

    let mut report = StartupReport::default();

    // Шаг 1: Пути и перехват паник
    let t1 = Instant::now();
    let paths = asrsafe_platform::resolve_paths();
    asrsafe_platform::install_panic_hook(paths.crash_log_path.clone());
    if let Err(err) = paths.ensure_dirs() {
        let msg = err.to_string();
        report.record_fail(
            StartupStep::Paths,
            t1.elapsed().as_millis() as u64,
            msg.clone(),
        );
        show_startup_error_dialog(&report, &msg);
        return Err(Box::new(err));
    }
    let _log_guard = init_logging(&paths.logs_dir);
    let orphans = cleanup_orphan_chunks(&paths.tmp_chunks_dir);
    report.record_ok(
        StartupStep::Paths,
        t1.elapsed().as_millis() as u64,
        format!("Каталог данных готов (очищено сиротских томов: {orphans})"),
    );

    // Single Instance guard (Windows Named Mutex)
    let _single_instance =
        match asrsafe_platform::acquire_single_instance("Local\\AsrSafe_SingleInstance_Mutex") {
            Ok(guard) => Some(guard),
            Err(msg) => {
                tracing::warn!(target: "asrsafe::app", "{msg}");
                return Ok(());
            }
        };

    // Автопочинка пути автозапуска Windows при переносе portable .exe
    if let Ok(true) = asrsafe_platform::heal_autostart_path_if_enabled() {
        tracing::info!(
            target: "asrsafe::app",
            "Путь автозапуска Windows обновлён после переноса .exe"
        );
    }

    // Защитный pre_upgrade бэкап и безопасное применение отложенного восстановления ДО открытия БД
    backup_bridge::run_pre_upgrade_if_needed(&paths);
    match asrsafe_infra::full_backup::apply_pending_db_restore_if_exists(&paths.db_path) {
        Ok(true) => tracing::info!(
            target: "asrsafe::backup",
            "Отложенное восстановление SQLite успешно применено до открытия базы"
        ),
        Ok(false) => {}
        Err(err) => tracing::error!(
            target: "asrsafe::backup",
            error = %err,
            "Не удалось применить отложенное восстановление SQLite"
        ),
    }

    // Шаг 2: SQLite WAL
    let t2 = Instant::now();
    let store = match SqliteStore::open(&paths.db_path) {
        Ok(s) => {
            report.record_ok(
                StartupStep::SqliteWal,
                t2.elapsed().as_millis() as u64,
                format!("Открыта база {}", paths.db_path.display()),
            );
            s
        }
        Err(err) => {
            let msg = err.to_string();
            report.record_fail(
                StartupStep::SqliteWal,
                t2.elapsed().as_millis() as u64,
                msg.clone(),
            );
            show_startup_error_dialog(&report, &msg);
            return Err(Box::new(err));
        }
    };

    // Шаг 3: Миграции (с блокировкой отката версии)
    let t3 = Instant::now();
    match store.migrate() {
        Ok(ver) => report.record_ok(
            StartupStep::Migrations,
            t3.elapsed().as_millis() as u64,
            format!("Схема БД актуальна: v{ver}"),
        ),
        Err(err) => {
            let msg = err.to_string();
            report.record_fail(
                StartupStep::Migrations,
                t3.elapsed().as_millis() as u64,
                msg.clone(),
            );
            show_startup_error_dialog(&report, &msg);
            return Err(Box::new(err));
        }
    }

    // Шаг 4: Проверка хранилища секретов
    let t4 = Instant::now();
    let vault_state = if paths.vault_path.exists() {
        "Найден зашифрованный vault.enc (AES-256-GCM + Argon2id)"
    } else {
        "vault.enc будет создан при задании мастер-пароля"
    };
    report.record_ok(
        StartupStep::Secrets,
        t4.elapsed().as_millis() as u64,
        vault_state,
    );

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let device_id = format!(
        "{}-{}",
        asrsafe_platform::capabilities().os_name.to_lowercase(),
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "local".to_string())
    );

    let ctx = Arc::new(AppContext {
        paths,
        store: Arc::new(Mutex::new(store)),
        analyzer: Arc::new(Mutex::new(BottleneckAnalyzer::new())),
        runtime: Arc::new(runtime),
        vault: Arc::new(Mutex::new(SecretsVault::new())),
        master_password: Arc::new(Mutex::new(None)),
        proxy: Arc::new(Mutex::new(None)),
        awg_tunnel: Arc::new(Mutex::new(None)),
        cancel_flag: Arc::new(AtomicBool::new(false)),
        pause_flag: Arc::new(AtomicBool::new(false)),
        minimize_to_tray: Arc::new(AtomicBool::new(true)),
        queue_mode_usb: Arc::new(AtomicBool::new(true)),
        selected_restore_batch: Arc::new(Mutex::new(None)),
        explorer_dir: Arc::new(Mutex::new("/".to_string())),
        device_id,
    });

    // Шаг 5: Запуск Slint UI
    let t5 = Instant::now();
    let ui = MainWindow::new()?;
    report.record_ok(
        StartupStep::SlintUi,
        t5.elapsed().as_millis() as u64,
        "Главное окно Slint инициализировано",
    );

    let tray_title = format!("AsrSafe v{}", crate::workers::app_version());
    let tray_guard = if asrsafe_platform::capabilities().supports_tray {
        let weak = ui.as_weak();
        match asrsafe_platform::spawn_tray(&tray_title, move |action| {
            let w = weak.clone();
            let _ = slint::invoke_from_event_loop(move || match action {
                TrayAction::ShowWindow => {
                    if let Some(win) = w.upgrade() {
                        let _ = win.show();
                    }
                }
                TrayAction::QueueStatus => {
                    if let Some(win) = w.upgrade() {
                        win.set_active_tab(1);
                        let _ = win.show();
                    }
                }
                TrayAction::Quit => {
                    let _ = slint::quit_event_loop();
                }
            });
        }) {
            Ok(handle) => Some(handle),
            Err(err) => {
                tracing::warn!(target: "asrsafe::tray", "{err}");
                None
            }
        }
    } else {
        None
    };

    ui.set_tray_active(tray_guard.is_some());
    tracing::info!(
        target: "asrsafe::app",
        "AsrSafe запущен успешно:\n{}",
        report.format_log()
    );
    let min_tray_flag = Arc::clone(&ctx.minimize_to_tray);
    ui_bridge::bind_ui(&ui, ctx, &report);

    if tray_guard.is_some() {
        ui.window().on_close_requested(move || {
            if min_tray_flag.load(Ordering::Relaxed) {
                slint::CloseRequestResponse::HideWindow
            } else {
                let _ = slint::quit_event_loop();
                slint::CloseRequestResponse::HideWindow
            }
        });
        ui.show()?;
        slint::run_event_loop_until_quit()?;
    } else {
        ui.run()?;
    }
    drop(tray_guard);

    Ok(())
}

/// Точка входа Android (`NativeActivity` через `android-activity 0.6`).
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(app: slint::android::AndroidApp) {
    if let Err(err) = slint::android::init(app) {
        let paths = asrsafe_platform::resolve_paths();
        let _ = std::fs::create_dir_all(&paths.logs_dir);
        let _ = std::fs::write(paths.crash_log_path, format!("android init error: {err}\n"));
        return;
    }
    if let Err(err) = run_app() {
        let paths = asrsafe_platform::resolve_paths();
        let _ = std::fs::create_dir_all(&paths.logs_dir);
        let _ = std::fs::write(paths.crash_log_path, format!("android run error: {err}\n"));
    }
}
