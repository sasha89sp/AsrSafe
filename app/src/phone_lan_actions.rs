//! Фоновая оркестрация Wi-Fi LAN-моста (приёмник Windows с 6-значным PIN)
//! и автономного бэкапа на самом Android-устройстве (Kotlin-экспорт + защитные
//! пороги батареи/Wi-Fi/зарядки/перегрева + отправка на ПК по Wi-Fi LAN).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use slint::Weak;

use asrsafe_infra::phone_lan::{
    generate_pairing_pin, is_valid_pin, parse_manual_endpoint, send_beacon, send_source_over_lan,
    LanBeacon, LanReceiverHandle, LAN_DISCOVERY_PORT,
};

use crate::workers::AppContext;
use crate::MainWindow;

fn ui_update<F: FnOnce(&MainWindow) + Send + 'static>(weak: &Weak<MainWindow>, f: F) {
    let w = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(win) = w.upgrade() {
            f(&win);
        }
    });
}

/// Запускает зашифрованный приёмник Wi-Fi LAN на ПК с одноразовым 6-значным PIN
/// и отправляет короткий UDP-маяк обнаружения в локальную сеть.
pub fn spawn_lan_receiver(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let paths = ctx.paths.clone();
    let device_id = ctx.device_id.clone();

    ctx.runtime.spawn(async move {
        let weak_cb = weak.clone();
        let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let pin = generate_pairing_pin();
            let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
            let dest_dir = paths.data_dir.join("LastRun").join(format!("lan_inbox_{ts}"));
            let bind_primary: SocketAddr = "0.0.0.0:45822".parse().map_err(|e| format!("{e}"))?;
            let bind_fallback: SocketAddr = "0.0.0.0:0".parse().map_err(|e| format!("{e}"))?;

            let srv = LanReceiverHandle::spawn_single_session(bind_primary, dest_dir.clone(), pin.clone())
                .or_else(|_| LanReceiverHandle::spawn_single_session(bind_fallback, dest_dir.clone(), pin.clone()))
                .map_err(|e| format!("Не удалось запустить LAN-приёмник: {e}"))?;
            let port = srv.local_addr.port();

            // Отправляем один UDP-маяк для автообнаружения телефоном
            let bcast: SocketAddr = format!("255.255.255.255:{LAN_DISCOVERY_PORT}")
                .parse()
                .map_err(|e| format!("{e}"))?;
            let beacon = LanBeacon::new(device_id, "AsrSafe PC", "Windows", port);
            let _ = send_beacon(&beacon, bcast);

            let wait_msg = format!(
                "LAN-приёмник активен (порт {port}) • PIN: {pin} • ожидание телефона..."
            );
            ui_update(&weak_cb, move |win| {
                win.set_lan_status_text(wait_msg.clone().into());
                win.set_toast_text(wait_msg.into());
            });

            let summary = srv.wait_result().map_err(|e| format!("LAN-сессия завершена с ошибкой: {e}"))?;
            Ok(format!(
                "LAN-приём завершён: принято {}, уже было {}, {:.1} МБ • {}",
                summary.files_received,
                summary.files_already_present,
                summary.bytes_transferred as f64 / (1024.0 * 1024.0),
                dest_dir.display()
            ))
        })
        .await;

        let msg = match res {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => e,
            Err(e) => format!("Поток LAN-приёмника прерван: {e}"),
        };
        ui_update(&weak, move |win| {
            win.set_lan_status_text(msg.clone().into());
            win.set_toast_text(msg.into());
        });
    });
}

/// Запрашивает у Kotlin-сервиса свежий read-only снимок состояния устройства и экспортов.
pub fn spawn_android_refresh_device(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    ui_update(&weak, |win| {
        win.set_android_backup_status("Запрос снимка устройства (Kotlin ForegroundService)...".into());
    });

    ctx.runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(|| -> Result<String, String> {
            asrsafe_platform::request_kotlin_export()?;
            std::thread::sleep(Duration::from_millis(350));
            let health = asrsafe_platform::read_device_health()?;
            Ok(health.summary_ru())
        })
        .await;

        let msg = match res {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => e,
            Err(e) => format!("Ошибка опроса Android: {e}"),
        };
        ui_update(&weak, move |win| {
            win.set_android_backup_status(msg.clone().into());
            win.set_toast_text(msg.into());
        });
    });
}

/// Проверяет защитные пороги Android (батарея <20%, >=43°C, Wi-Fi, зарядка) и отправляет
/// файлы с устройства на ПК по зашифрованному Wi-Fi LAN-каналу с удержанием `PARTIAL_WAKE_LOCK`.
pub fn spawn_android_send_lan(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    addr_raw: String,
    pin_raw: String,
    wifi_only: bool,
    charging_only: bool,
    include_obb: bool,
) {
    let addr = match parse_manual_endpoint(&addr_raw) {
        Ok(a) => a,
        Err(msg) => {
            ui_update(&weak, move |win| {
                win.set_android_backup_status(msg.clone().into());
                win.set_toast_text(msg.into());
            });
            return;
        }
    };
    let pin = pin_raw.trim().to_string();
    if !is_valid_pin(&pin) {
        ui_update(&weak, |win| {
            win.set_android_backup_status("Введите 6-значный PIN с экрана AsrSafe на ПК.".into());
        });
        return;
    }

    ui_update(&weak, |win| {
        win.set_android_backup_status("Проверка батареи/Wi-Fi/температуры и отправка...".into());
    });

    ctx.runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let health = asrsafe_platform::read_device_health().unwrap_or_default();
            health.evaluate_guards(wifi_only, charging_only)?;

            let source = asrsafe_platform::open_android_phone_source(include_obb)
                .map_err(|e| e.to_string())?;
            let entries = source.list_entries().map_err(|e| e.to_string())?;
            if entries.is_empty() {
                return Ok("Нет доступных файлов для отправки (проверьте разрешения Android).".to_string());
            }

            asrsafe_platform::set_wake_lock(true);
            let send_res = send_source_over_lan(addr, &pin, source.as_ref(), &entries);
            asrsafe_platform::set_wake_lock(false);

            let summary = send_res.map_err(|e| format!("Сбой LAN-передачи: {e}"))?;
            Ok(format!(
                "Отправлено на ПК: {}, уже было {}, {:.1} МБ",
                summary.files_received,
                summary.files_already_present,
                summary.bytes_transferred as f64 / (1024.0 * 1024.0)
            ))
        })
        .await;

        let msg = match res {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => e,
            Err(e) => format!("Поток LAN-отправки прерван: {e}"),
        };
        ui_update(&weak, move |win| {
            win.set_android_backup_status(msg.clone().into());
            win.set_toast_text(msg.into());
        });
    });
}

/// Привязывает обработчики Wi-Fi LAN (Windows приёмник) и Android On-Device отправки к `MainWindow`.
pub fn bind_lan_and_android_ui(ui: &MainWindow, ctx: Arc<AppContext>) {
    use slint::ComponentHandle;

    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_phone_start_lan_receiver(move || {
            spawn_lan_receiver(weak.clone(), Arc::clone(&c));
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_android_refresh_device(move || {
            spawn_android_refresh_device(weak.clone(), Arc::clone(&c));
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_android_send_lan(move || {
            if let Some(win) = weak.upgrade() {
                let addr = win.get_lan_target_addr().to_string();
                let pin = win.get_lan_pin_input().to_string();
                let wifi_only = win.get_android_wifi_only();
                let charging_only = win.get_android_charging_only();
                let include_obb = win.get_phone_cat_apks();
                spawn_android_send_lan(
                    weak.clone(),
                    Arc::clone(&c),
                    addr,
                    pin,
                    wifi_only,
                    charging_only,
                    include_obb,
                );
            }
        });
    }
}
