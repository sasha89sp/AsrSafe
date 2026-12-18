//! Мост между `AppContext` и сгенерированным интерфейсом Slint `MainWindow`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use slint::ComponentHandle;

use asrsafe_core::StartupReport;
use asrsafe_infra::secrets::export_password_memo;
use asrsafe_infra::updater::EMBEDDED_CHANGELOG;

use crate::cloud_actions::{
    spawn_explorer_search, spawn_safe_restore, spawn_terabox_recycle_clear,
};
use crate::crud_bridge::{bind_crud, CrudSelectionState};
use crate::pipeline::spawn_backup_pipeline;
use crate::workers::{
    spawn_metrics_loop, trigger_archiver_selftest, trigger_log_viewer_refresh,
    trigger_network_selftest, trigger_redacted_log_export, trigger_sqlite_selftest,
    trigger_update_check, trigger_userdata_backup_before_update, AppContext,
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

    // Загрузка сохранённых настроек из SQLite
    if let Ok(store) = ctx.store.lock() {
        if let Ok(ver) = store.load_settings(&ctx.device_id) {
            ui.set_show_bottom_nav(ver.value.android_show_bottom_nav);
            ui.set_android_wifi_only(ver.value.android_wifi_only);
            ui.set_android_charging_only(ver.value.android_charging_only);
            ui.set_status_bar_pos(match ver.value.android_status_bar {
                asrsafe_core::StatusBarPosition::Bottom => 0,
                asrsafe_core::StatusBarPosition::Top => 1,
                asrsafe_core::StatusBarPosition::Hidden => 2,
            });
        }
    }

    refresh_usb_status(ui);

    let sel = Arc::new(Mutex::new(CrudSelectionState::default()));
    bind_crud(ui, Arc::clone(&ctx), Arc::clone(&sel));

    // Self-Test 1: архиватор
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_archiver(move || {
            trigger_archiver_selftest(weak.clone(), Arc::clone(&c));
        });
    }

    // Self-Test 2: SQLite WAL
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_sqlite(move || {
            trigger_sqlite_selftest(weak.clone(), Arc::clone(&c));
        });
    }

    // Self-Test 3: сеть / облако / прокси
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_network(move || {
            trigger_network_selftest(weak.clone(), Arc::clone(&c));
        });
    }

    // Живой просмотрщик логов tracing (с фильтром уровня и маскированием секретов)
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_refresh_log_viewer(move || {
            let filter = weak.upgrade().map(|w| w.get_log_filter_idx()).unwrap_or(0);
            trigger_log_viewer_refresh(weak.clone(), Arc::clone(&c), filter);
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_cycle_log_filter(move || {
            if let Some(win) = weak.upgrade() {
                let next = (win.get_log_filter_idx() + 1) % 3;
                win.set_log_filter_idx(next);
                trigger_log_viewer_refresh(weak.clone(), Arc::clone(&c), next);
            }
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

    // Проверка обновлений GitHub Releases и автобэкап UserData
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_check_updates(move || {
            trigger_update_check(weak.clone(), Arc::clone(&c));
        });
    }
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

    // Экспорт памятки паролей
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let memo_path = ctx.paths.data_dir.join("passwords_memo.txt");
        ui.on_export_memo(move || {
            let msg = if let Ok(vault) = c.vault.lock() {
                match export_password_memo(&memo_path, &vault, false) {
                    Ok(()) => format!("Памятка сохранена: {}", memo_path.display()),
                    Err(err) => format!("Ошибка экспорта памятки: {err}"),
                }
            } else {
                "Не удалось получить доступ к vault.enc".to_string()
            };
            if let Some(window) = weak.upgrade() {
                window.set_toast_text(msg.into());
            }
        });
    }

    // Реальный конвейер резервного копирования и отмена через cancel_flag
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_start_queue(move || {
            let Some(window) = weak.upgrade() else { return };
            let task_id = s
                .lock()
                .ok()
                .and_then(|g| g.active_task_id)
                .or_else(|| {
                    c.store
                        .lock()
                        .ok()
                        .and_then(|st| st.list_tasks().ok())
                        .and_then(|list| list.first().map(|t| t.id))
                });
            let Some(tid) = task_id else {
                window.set_queue_stage_text(
                    "Сначала добавьте задачу на вкладке «Задачи и Облака»".into(),
                );
                return;
            };
            let post_action = window.get_post_action_idx();
            spawn_backup_pipeline(weak.clone(), Arc::clone(&c), tid, post_action);
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_cancel_queue(move || {
            c.cancel_flag.store(true, Ordering::SeqCst);
            if let Some(window) = weak.upgrade() {
                window.set_queue_stage_text("Запрошена остановка очереди...".into());
                window.set_toast_text("Остановка очереди".into());
            }
        });
    }

    // Живой поиск по index.zip и безопасное восстановление
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_search_index(move |query| {
            spawn_explorer_search(weak.clone(), Arc::clone(&c), query.to_string());
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_trigger_safe_restore(move || {
            if let Some(window) = weak.upgrade() {
                spawn_safe_restore(
                    weak.clone(),
                    Arc::clone(&c),
                    window.get_explorer_restore_to_new(),
                    window.get_explorer_apply_inc(),
                );
            }
        });
    }

    // Реальная очистка 10-дневной корзины TeraBox
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_clear_terabox_recycle(move || {
            spawn_terabox_recycle_clear(weak.clone(), Arc::clone(&c));
        });
    }

    // Wake Lock, защита ротации, питание Windows, автозапуск
    {
        let weak = ui.as_weak();
        ui.on_toggle_wake_lock(move || {
            if let Some(window) = weak.upgrade() {
                let next = !window.get_wake_lock_active();
                asrsafe_platform::set_wake_lock(next);
                window.set_wake_lock_active(next);
                window.set_toast_text(
                    if next {
                        "Wake Lock активирован"
                    } else {
                        "Wake Lock снят"
                    }
                    .into(),
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_dismiss_rotation_alert(move |confirmed| {
            if let Some(window) = weak.upgrade() {
                window.set_rotation_alert(false);
                window.set_toast_text(
                    if confirmed {
                        "Ротация старой цепочки подтверждена"
                    } else {
                        "Старая резервная копия защищена от удаления"
                    }
                    .into(),
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cycle_post_action(move || {
            if let Some(window) = weak.upgrade() {
                let next = (window.get_post_action_idx() + 1) % 4;
                window.set_post_action_idx(next);
                let label = match next {
                    1 => "После очереди: Сон (одноразово)",
                    2 => "После очереди: Гибернация (одноразово)",
                    3 => "После очереди: Выключение (одноразово)",
                    _ => "После очереди: Ничего",
                };
                window.set_toast_text(label.into());
            }
        });
    }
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
                    Err(err) => window.set_toast_text(err.into()),
                }
            }
        });
    }

    // Настройка и сохранение HTTP/SOCKS5h прокси в AppContext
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
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_apply_proxy(move |raw_url| {
            let Some(window) = weak.upgrade() else { return };
            match asrsafe_infra::ProxyConfig::from_url(raw_url.as_str()) {
                Ok(cfg) => {
                    let check = asrsafe_infra::network::build_http_client(
                        std::time::Duration::from_secs(15),
                        Some("AsrSafe/1.0"),
                        Some(&cfg),
                    );
                    match check {
                        Ok(_) => {
                            let label = cfg.masked_label();
                            let mode_idx = match cfg.kind {
                                asrsafe_infra::ProxyKind::Direct => 0,
                                asrsafe_infra::ProxyKind::Http => 1,
                                asrsafe_infra::ProxyKind::Socks5 => 2,
                            };
                            if let Ok(mut pg) = c.proxy.lock() {
                                *pg = if cfg.is_enabled() { Some(cfg) } else { None };
                            }
                            window.set_proxy_mode_idx(mode_idx);
                            window.set_network_status(format!("{label} • применён").into());
                            window.set_toast_text(format!("Прокси применён: {label}").into());
                        }
                        Err(err) => window.set_toast_text(format!("Ошибка прокси: {err}").into()),
                    }
                }
                Err(err) => window.set_toast_text(format!("Некорректный прокси: {err}").into()),
            }
        });
    }

    // Изолированный AmneziaWG (парсер .conf + Noise_IKpsk2 рукопожатие + ChaCha20-Poly1305)
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_connect_awg(move |conf_path| {
            let path = conf_path.trim().to_string();
            if path.is_empty() {
                if let Some(w) = weak.upgrade() {
                    w.set_toast_text("Укажите путь к файлу AmneziaWG .conf".into());
                }
                return;
            }
            let weak_cb = weak.clone();
            let ctx_cb = Arc::clone(&c);
            c.runtime.spawn(async move {
                let raw = match tokio::fs::read_to_string(&path).await {
                    Ok(s) => s,
                    Err(e) => {
                        let msg = format!("Не удалось прочитать .conf: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = weak_cb.upgrade() {
                                w.set_network_status(msg.clone().into());
                                w.set_toast_text(msg.into());
                            }
                        });
                        return;
                    }
                };
                let cfg = match asrsafe_core::AmneziaWgConfig::parse(&raw) {
                    Ok(cfg) => cfg,
                    Err(e) => {
                        let msg = format!("Ошибка .conf AmneziaWG: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = weak_cb.upgrade() {
                                w.set_toast_text(msg.into());
                            }
                        });
                        return;
                    }
                };
                let endpoint = cfg.endpoint.clone();
                let mgr = asrsafe_infra::AwgTunnelManager::new(cfg);
                let result = match mgr.connect().await {
                    Ok(_) => {
                        mgr.perform_handshake(std::time::Duration::from_secs(5))
                            .await
                    }
                    Err(e) => Err(e),
                };
                match result {
                    Ok(()) => {
                        if let Ok(mut g) = ctx_cb.awg_tunnel.lock() {
                            *g = Some(mgr);
                        }
                        let msg = format!("AmneziaWG: Noise_IKpsk2 активен ({endpoint})");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = weak_cb.upgrade() {
                                w.set_awg_active(true);
                                w.set_network_status(msg.clone().into());
                                w.set_toast_text(msg.into());
                            }
                        });
                    }
                    Err(e) => {
                        mgr.disconnect().await;
                        let msg = format!("AmneziaWG ошибка рукопожатия: {e}");
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = weak_cb.upgrade() {
                                w.set_awg_active(false);
                                w.set_network_status(msg.clone().into());
                                w.set_toast_text(msg.into());
                            }
                        });
                    }
                }
            });
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_disconnect_awg(move || {
            let mgr = c.awg_tunnel.lock().ok().and_then(|mut g| g.take());
            let weak_cb = weak.clone();
            c.runtime.spawn(async move {
                if let Some(m) = mgr {
                    m.disconnect().await;
                }
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak_cb.upgrade() {
                        w.set_awg_active(false);
                        w.set_network_status("Прямое подключение • AmneziaWG: отключён".into());
                        w.set_toast_text("Туннель AmneziaWG отключён".into());
                    }
                });
            });
        });
    }

    crate::phone_backup::bind_phone_ui(ui, Arc::clone(&ctx));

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
