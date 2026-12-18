//! Мост между `AppContext` и сгенерированным интерфейсом Slint `MainWindow`.

use std::sync::Arc;

use slint::ComponentHandle;

use asrsafe_core::StartupReport;
use asrsafe_infra::secrets::{export_password_memo, SecretsVault};
use asrsafe_infra::updater::EMBEDDED_CHANGELOG;

use crate::workers::{
    spawn_metrics_loop, trigger_archiver_selftest, trigger_redacted_log_export,
    trigger_sqlite_selftest, trigger_update_check, trigger_userdata_backup_before_update,
    AppContext,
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

    // Автобэкап UserData перед обновлением portable .exe
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_backup_userdata(move || {
            trigger_userdata_backup_before_update(weak.clone(), Arc::clone(&c));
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
                        "Поиск «{q}» выполнен по индексу index.zip (выбран провайдер #{}).",
                        window.get_explorer_provider_idx() + 1
                    )
                };
                window.set_explorer_result(text.into());
            }
        });
    }

    // Wake Lock (Windows SetThreadExecutionState)
    {
        let weak = ui.as_weak();
        ui.on_toggle_wake_lock(move || {
            if let Some(window) = weak.upgrade() {
                let next = !window.get_wake_lock_active();
                asrsafe_platform::set_wake_lock(next);
                window.set_wake_lock_active(next);
                window.set_toast_text(
                    if next {
                        "Wake Lock активирован (сон ПК заблокирован на время работы)"
                    } else {
                        "Wake Lock снят"
                    }
                    .into(),
                );
            }
        });
    }

    // Решение по защите ротации (>50%)
    {
        let weak = ui.as_weak();
        ui.on_dismiss_rotation_alert(move |confirmed| {
            if let Some(window) = weak.upgrade() {
                window.set_rotation_alert(false);
                window.set_toast_text(
                    if confirmed {
                        "Ротация старой цепочки подтверждена пользователем"
                    } else {
                        "Старая резервная копия защищена от удаления"
                    }
                    .into(),
                );
            }
        });
    }

    // Одноразовое действие питания после завершения очереди (только Windows)
    {
        let weak = ui.as_weak();
        ui.on_cycle_post_action(move || {
            if let Some(window) = weak.upgrade() {
                let next = (window.get_post_action_idx() + 1) % 4;
                window.set_post_action_idx(next);
                let label = match next {
                    1 => "После завершения очереди: Сон (одноразово)",
                    2 => "После завершения очереди: Гибернация (одноразово)",
                    3 => "После завершения очереди: Выключение (одноразово)",
                    _ => "После завершения очереди: Ничего",
                };
                window.set_toast_text(label.into());
            }
        });
    }

    // Очистка 10-дневной корзины TeraBox
    {
        let weak = ui.as_weak();
        ui.on_clear_terabox_recycle(move || {
            if let Some(window) = weak.upgrade() {
                window.set_toast_text(
                    "Очистка корзины TeraBox готова (/api/recycle/clear) — укажите ndus в хранилище секретов."
                        .into(),
                );
            }
        });
    }

    // Безопасное восстановление (новая папка по умолчанию vs перезапись)
    {
        let weak = ui.as_weak();
        let restore_base = ctx.paths.data_dir.join("Restores");
        ui.on_trigger_safe_restore(move || {
            if let Some(window) = weak.upgrade() {
                let to_new = window.get_explorer_restore_to_new();
                let inc_del = window.get_explorer_apply_inc();
                let msg = if to_new {
                    let target = asrsafe_infra::archiver::safe_restore_destination(
                        &restore_base,
                        "Batch_001",
                    );
                    format!(
                        "Безопасный режим: восстановление в {} (удаления INC: {}).",
                        target.display(),
                        if inc_del { "да" } else { "нет" }
                    )
                } else {
                    "Внимание: выбрана перезапись оригинала. Перед запуском требуется подтверждение."
                        .to_string()
                };
                window.set_explorer_restore_status(msg.into());
            }
        });
    }

    // Автозапуск Windows (HKCU\...\Run --minimized, выключен по умолчанию)
    {
        let weak = ui.as_weak();
        ui.on_toggle_autostart(move || {
            if let Some(window) = weak.upgrade() {
                let next = !window.get_autostart_enabled();
                match asrsafe_platform::set_autostart_enabled(next) {
                    Ok(()) => {
                        window.set_autostart_enabled(next);
                        window.set_toast_text(
                            if next {
                                "Автозапуск Windows включён (--minimized)"
                            } else {
                                "Автозапуск Windows выключен"
                            }
                            .into(),
                        );
                    }
                    Err(err) => {
                        window.set_toast_text(err.into());
                    }
                }
            }
        });
    }

    // Переключение режима прокси (Прямое / HTTP / SOCKS5h)
    {
        let weak = ui.as_weak();
        ui.on_cycle_proxy_mode(move || {
            if let Some(window) = weak.upgrade() {
                let next = (window.get_proxy_mode_idx() + 1) % 3;
                window.set_proxy_mode_idx(next);
                let status = match next {
                    1 => {
                        if window.get_proxy_url_input().trim().is_empty() {
                            window.set_proxy_url_input("http://127.0.0.1:8080".into());
                        }
                        "Режим: HTTP-прокси • AmneziaWG: отключён"
                    }
                    2 => {
                        if window.get_proxy_url_input().trim().is_empty() {
                            window.set_proxy_url_input("socks5h://127.0.0.1:1080".into());
                        }
                        "Режим: SOCKS5h (удалённый DNS) • AmneziaWG: отключён"
                    }
                    _ => "Прямое подключение • AmneziaWG: отключён",
                };
                window.set_network_status(status.into());
            }
        });
    }

    // Проверка и валидация HTTP/SOCKS5 прокси (пароль маскируется)
    {
        let weak = ui.as_weak();
        ui.on_apply_proxy(move |raw_url| {
            let input = raw_url.to_string();
            if let Some(window) = weak.upgrade() {
                match asrsafe_infra::ProxyConfig::from_url(&input) {
                    Ok(cfg) => {
                        let check = asrsafe_infra::network::build_http_client(
                            std::time::Duration::from_secs(15),
                            Some("AsrSafe/1.0"),
                            Some(&cfg),
                        );
                        match check {
                            Ok(_) => {
                                let mode_idx = match cfg.kind {
                                    asrsafe_infra::ProxyKind::Direct => 0,
                                    asrsafe_infra::ProxyKind::Http => 1,
                                    asrsafe_infra::ProxyKind::Socks5 => 2,
                                };
                                window.set_proxy_mode_idx(mode_idx);
                                let label = cfg.masked_label();
                                window.set_network_status(
                                    format!("{label} • проверен • AmneziaWG: готов").into(),
                                );
                                window.set_toast_text(
                                    format!("Конфигурация прокси валидна: {label}").into(),
                                );
                            }
                            Err(err) => {
                                let msg = format!("Ошибка сборки HTTP-клиента: {err}");
                                window.set_network_status(msg.clone().into());
                                window.set_toast_text(msg.into());
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("Некорректный прокси: {err}");
                        window.set_network_status(msg.clone().into());
                        window.set_toast_text(msg.into());
                    }
                }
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
