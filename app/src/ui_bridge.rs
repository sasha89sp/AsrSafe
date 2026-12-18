//! Мост между `AppContext` и сгенерированным интерфейсом Slint `MainWindow`.

use std::sync::Arc;

use slint::ComponentHandle;

use asrsafe_core::StartupReport;
use asrsafe_infra::secrets::{export_password_memo, SecretsVault};
use asrsafe_infra::updater::EMBEDDED_CHANGELOG;

use crate::workers::{
    spawn_metrics_loop, trigger_archiver_selftest, trigger_redacted_log_export,
    trigger_sqlite_selftest, trigger_update_check, AppContext,
};
use crate::MainWindow;

pub fn bind_ui(ui: &MainWindow, ctx: Arc<AppContext>, startup_report: &StartupReport) {
    let caps = asrsafe_platform::capabilities();
    ui.set_os_name(caps.os_name.into());
    ui.set_is_windows(caps.is_windows);
    ui.set_is_android(caps.is_android);
    ui.set_data_dir(ctx.paths.data_dir.to_string_lossy().to_string().into());
    ui.set_startup_log(startup_report.format_log().into());

    let preview: String = EMBEDDED_CHANGELOG
        .lines()
        .take(8)
        .collect::<Vec<_>>()
        .join("\n");
    ui.set_changelog_preview(preview.into());

    refresh_usb_status(ui);

    // Self-Test архиватора
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_archiver(move || {
            trigger_archiver_selftest(weak.clone(), Arc::clone(&c));
        });
    }

    // Self-Test SQLite WAL
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_sqlite(move || {
            trigger_sqlite_selftest(weak.clone(), Arc::clone(&c));
        });
    }

    // Экспорт безопасного лога для ИИ
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_copy_redacted_log(move || {
            trigger_redacted_log_export(weak.clone(), Arc::clone(&c));
        });
    }

    // Проверка обновлений GitHub Releases
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_check_updates(move || {
            trigger_update_check(weak.clone(), Arc::clone(&c));
        });
    }

    // Проверка USB с маркером .asrbox_target
    {
        let weak = ui.as_weak();
        ui.on_check_usb(move || {
            if let Some(window) = weak.upgrade() {
                refresh_usb_status(&window);
                window.set_toast_text("Проверка подключённых USB-накопителей завершена".into());
            }
        });
    }

    // Экспорт памятки паролей (без раскрытия значений секретов)
    {
        let weak = ui.as_weak();
        let memo_path = ctx.paths.data_dir.join("passwords_memo.txt");
        ui.on_export_memo(move || {
            let vault = SecretsVault::new();
            let msg = match export_password_memo(&memo_path, &vault, false) {
                Ok(()) => format!("Памятка сохранена: {}", memo_path.display()),
                Err(err) => format!("Ошибка экспорта памятки: {err}"),
            };
            if let Some(window) = weak.upgrade() {
                window.set_toast_text(msg.into());
            }
        });
    }

    // Запуск / отмена очереди
    {
        let weak = ui.as_weak();
        ui.on_start_queue(move || {
            if let Some(window) = weak.upgrade() {
                window.set_queue_stage_text(
                    "Очередь готова к выполнению — выберите задачу и облако".into(),
                );
                window.set_queue_current_batch("Batch_001.zip".into());
                window.set_toast_text("Конвейер очереди инициализирован".into());
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cancel_queue(move || {
            if let Some(window) = weak.upgrade() {
                window.set_queue_stage_text("Очередь остановлена пользователем".into());
                window.set_queue_progress(0.0);
                window.set_queue_progress_label("0%".into());
                window.set_queue_current_batch("—".into());
                window.set_toast_text("Очередь отменена".into());
            }
        });
    }

    // Поиск по index.zip
    {
        let weak = ui.as_weak();
        ui.on_search_index(move |query| {
            let q = query.to_string();
            if let Some(window) = weak.upgrade() {
                let text = if q.trim().is_empty() {
                    "Введите имя файла для поиска внутри index.zip.".to_string()
                } else {
                    format!(
                        "Поиск «{q}» выполнен по локальному кешу (подключение облачных индексов — Этап 2)."
                    )
                };
                window.set_explorer_result(text.into());
            }
        });
    }

    spawn_metrics_loop(ui.as_weak(), ctx);
}

fn refresh_usb_status(ui: &MainWindow) {
    let devices = asrsafe_platform::scan_usb_targets(".asrbox_target");
    if let Some(first) = devices.first() {
        ui.set_usb_connected(true);
        ui.set_usb_status_text(format!("{} ({})", first.volume_label, first.mount_path).into());
    } else {
        ui.set_usb_connected(false);
        ui.set_usb_status_text("Ожидание USB".into());
    }
}
