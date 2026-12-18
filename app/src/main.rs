//! Точка входа AsrSafe:
//! - Без консольного окна в Windows release (`windows_subsystem = "windows"`).
//! - Перехват паник в `UserData/logs/crash.log`.
//! - Single Instance через Named Mutex на Windows.
//! - Пошаговый журнал запуска (5 шагов).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ui_bridge;
mod workers;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use slint::ComponentHandle;

use asrsafe_core::{StartupReport, StartupStep};
use asrsafe_infra::usb::cleanup_orphan_chunks;
use asrsafe_infra::{init_logging, BottleneckAnalyzer, SqliteStore};

use crate::workers::AppContext;

slint::include_modules!();

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut report = StartupReport::default();

    // Шаг 1: Пути и перехват паник
    let t1 = Instant::now();
    let paths = asrsafe_platform::resolve_paths();
    asrsafe_platform::install_panic_hook(paths.crash_log_path.clone());
    if let Err(err) = paths.ensure_dirs() {
        report.record_fail(StartupStep::Paths, t1.elapsed().as_millis() as u64, err.to_string());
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
    let _single_instance = match asrsafe_platform::acquire_single_instance("Local\\AsrSafe_SingleInstance_Mutex") {
        Ok(guard) => Some(guard),
        Err(msg) => {
            tracing::warn!(target: "asrsafe::app", "{msg}");
            return Ok(());
        }
    };

    // Автопочинка пути автозапуска Windows при переносе portable .exe
    if let Ok(true) = asrsafe_platform::heal_autostart_path_if_enabled() {
        tracing::info!(target: "asrsafe::app", "Путь автозапуска Windows обновлён после переноса .exe");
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
            report.record_fail(
                StartupStep::SqliteWal,
                t2.elapsed().as_millis() as u64,
                err.to_string(),
            );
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
            report.record_fail(
                StartupStep::Migrations,
                t3.elapsed().as_millis() as u64,
                err.to_string(),
            );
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

    // Tokio runtime
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let ctx = Arc::new(AppContext {
        paths,
        store: Arc::new(Mutex::new(store)),
        analyzer: Arc::new(Mutex::new(BottleneckAnalyzer::new())),
        runtime: Arc::new(runtime),
    });

    // Шаг 5: Запуск Slint UI
    let t5 = Instant::now();
    let ui = MainWindow::new()?;
    report.record_ok(
        StartupStep::SlintUi,
        t5.elapsed().as_millis() as u64,
        "Главное окно Slint инициализировано",
    );

    tracing::info!(target: "asrsafe::app", "AsrSafe запущен успешно:\n{}", report.format_log());
    ui_bridge::bind_ui(&ui, ctx, &report);
    ui.run()?;

    Ok(())
}
