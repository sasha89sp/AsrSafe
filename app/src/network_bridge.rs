//! Привязка сетевых настроек (HTTP/SOCKS5h прокси, AmneziaWG),
//! Wake Lock, автозапуска, памятки паролей и одноразовых действий питания Windows.

use std::sync::Arc;

use slint::ComponentHandle;

use asrsafe_infra::secrets::export_password_memo;

use crate::workers::AppContext;
use crate::MainWindow;

pub fn bind_network_and_platform(ui: &MainWindow, ctx: Arc<AppContext>) {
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
    bind_proxy_and_awg(ui, ctx);
}

fn bind_proxy_and_awg(ui: &MainWindow, ctx: Arc<AppContext>) {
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
            let runtime = Arc::clone(&c.runtime);
            let awg = Arc::clone(&c.awg_tunnel);
            runtime.spawn(async move {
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
                        if let Ok(mut g) = awg.lock() {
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
            let runtime = Arc::clone(&c.runtime);
            runtime.spawn(async move {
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
}
