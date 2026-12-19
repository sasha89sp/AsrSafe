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
            let dest_dir = paths
                .data_dir
                .join("LastRun")
                .join(format!("lan_inbox_{ts}"));
            let bind_primary: SocketAddr = "0.0.0.0:45822".parse().map_err(|e| format!("{e}"))?;
            let bind_fallback: SocketAddr = "0.0.0.0:0".parse().map_err(|e| format!("{e}"))?;

            let srv = LanReceiverHandle::spawn_single_session(
                bind_primary,
                dest_dir.clone(),
                pin.clone(),
            )
            .or_else(|_| {
                LanReceiverHandle::spawn_single_session(
                    bind_fallback,
                    dest_dir.clone(),
                    pin.clone(),
                )
            })
            .map_err(|e| format!("Не удалось запустить LAN-приёмник: {e}"))?;
            let port = srv.local_addr.port();

            // Отправляем один UDP-маяк для автообнаружения телефоном
            let bcast: SocketAddr = format!("255.255.255.255:{LAN_DISCOVERY_PORT}")
                .parse()
                .map_err(|e| format!("{e}"))?;
            let beacon = LanBeacon::new(device_id, "AsrSafe PC", "Windows", port);
            let _ = send_beacon(&beacon, bcast);

            let wait_msg =
                format!("LAN-приёмник активен (порт {port}) • PIN: {pin} • ожидание телефона...");
            ui_update(&weak_cb, move |win| {
                win.set_lan_status_text(wait_msg.clone().into());
                win.set_toast_text(wait_msg.into());
            });

            let summary = srv
                .wait_result()
                .map_err(|e| format!("LAN-сессия завершена с ошибкой: {e}"))?;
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
        win.set_android_backup_status(
            "Запрос снимка устройства (Kotlin ForegroundService)...".into(),
        );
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
                return Ok(
                    "Нет доступных файлов для отправки (проверьте разрешения Android).".to_string(),
                );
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

/// Автономный бэкап Android → Облако (минуя ПК): проверяет защитные пороги,
/// удерживает `PARTIAL_WAKE_LOCK`, упаковывает инкремент в `ZIP64 + Stored TAR + AES-256`
/// и загружает в первое настроенное облако (с учётом `vault.enc` и прокси).
pub fn spawn_android_backup_cloud(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    wifi_only: bool,
    charging_only: bool,
    include_obb: bool,
) {
    use asrsafe_core::{PhoneFileRecord, PhoneSyncState, SourceEntry};
    use asrsafe_infra::archiver::{
        write_encrypted_index, write_manifest, write_restore_readme, BackupIndex, IndexEntry,
        INDEX_ZIP_NAME, MANIFEST_NAME, README_RESTORE_NAME,
    };
    use asrsafe_infra::pack_streaming_batch_from_source;
    use std::collections::HashSet;

    ui_update(&weak, |win| {
        win.set_active_tab(1);
        win.set_queue_stage_text(
            "Android → Облако: проверка батареи, Wi-Fi и облачного аккаунта...".into(),
        );
        win.set_queue_progress(0.05);
        win.set_queue_progress_label("5%".into());
    });

    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    let paths = ctx.paths.clone();
    let vault_snap = ctx.vault.lock().ok().map(|v| v.clone());
    let proxy = ctx.proxy.lock().ok().and_then(|p| p.clone());
    let pwd = vault_snap
        .as_ref()
        .and_then(|v| v.get("archive.password").map(String::from));
    runtime.spawn(async move {

        let cloud_account = store
            .lock()
            .ok()
            .and_then(|s| s.list_clouds().ok())
            .and_then(|list| {
                list.into_iter()
                    .find(|c| c.kind != asrsafe_core::CloudProviderKind::LocalUsb)
            });

        type PackOut = Result<(std::path::PathBuf, String, usize, String), String>;
        let packed_res = tokio::task::spawn_blocking(move || -> PackOut {
            let health = asrsafe_platform::read_device_health().unwrap_or_default();
            health.evaluate_guards(wifi_only, charging_only)?;

            let source = asrsafe_platform::open_android_phone_source(include_obb)
                .map_err(|e| e.to_string())?;
            let dev_key = source.source_id().to_string();
            let all = source.list_entries().map_err(|e| e.to_string())?;
            let prev = store
                .lock()
                .ok()
                .and_then(|s| s.load_phone_file_index(&dev_key).ok())
                .unwrap_or_default();
            let sync = PhoneSyncState::from_records(&dev_key, prev.clone());
            let cur: Vec<PhoneFileRecord> = all
                .iter()
                .map(|e| PhoneFileRecord {
                    device_id: dev_key.clone(),
                    relative_path: e.relative_path.replace('\\', "/"),
                    size_bytes: e.size_bytes,
                    mtime_unix: e.mtime_unix,
                    batch_name: String::new(),
                    sha256: String::new(),
                    category: e.category_hint,
                })
                .collect();
            let delta = sync.compute_delta(&cur);
            let changed: HashSet<String> = delta
                .added
                .iter()
                .chain(delta.modified.iter())
                .map(|r| r.relative_path.clone())
                .collect();
            let pending: Vec<SourceEntry> = all
                .into_iter()
                .filter(|e| changed.contains(&e.relative_path.replace('\\', "/")))
                .collect();
            if pending.is_empty() {
                return Err("Новых или изменённых файлов на телефоне нет.".to_string());
            }

            let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
            let out_dir = paths.data_dir.join("LastRun").join(format!("android_cloud_{ts}"));
            std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
            let batch_name = "Batch_001.zip".to_string();
            let batch_path = out_dir.join(&batch_name);

            asrsafe_platform::set_wake_lock(true);
            let pack = pack_streaming_batch_from_source(
                source.as_ref(),
                &pending,
                &batch_path,
                pwd.as_deref(),
                false,
            );
            asrsafe_platform::set_wake_lock(false);
            let packed = pack.map_err(|e| e.to_string())?;

            let idx = BackupIndex {
                task_name: format!("AndroidCloud_{dev_key}"),
                entries: pending
                    .iter()
                    .map(|e| IndexEntry {
                        relative_path: e.relative_path.clone(),
                        batch_name: batch_name.clone(),
                        size_bytes: e.size_bytes,
                        mtime_unix: e.mtime_unix,
                    })
                    .collect(),
            };
            let _ = write_encrypted_index(&idx, &out_dir.join(INDEX_ZIP_NAME), pwd.as_deref());
            let _ = write_restore_readme(&out_dir.join(README_RESTORE_NAME), "Android LAN Backup");
            let _ = write_manifest(
                &out_dir.join(MANIFEST_NAME),
                &[(batch_name.clone(), packed.archive_sha256.clone(), packed.archive_size_bytes)],
            );

            let packed_set: HashSet<&str> =
                packed.packed_files.iter().map(String::as_str).collect();
            let mut next_index = prev;
            next_index.retain(|r| !packed_set.contains(r.relative_path.as_str()));
            for e in &pending {
                let norm = e.relative_path.replace('\\', "/");
                if packed_set.contains(norm.as_str()) {
                    next_index.push(PhoneFileRecord {
                        device_id: dev_key.clone(),
                        relative_path: norm,
                        size_bytes: e.size_bytes,
                        mtime_unix: e.mtime_unix,
                        batch_name: batch_name.clone(),
                        sha256: String::new(),
                        category: e.category_hint,
                    });
                }
            }
            if let Ok(st) = store.lock() {
                let _ = st.replace_phone_file_index(&dev_key, &next_index);
            }
            Ok((out_dir, batch_name, packed.packed_files.len(), ts))
        })
        .await;

        let msg = match packed_res {
            Ok(Ok((out_dir, batch_name, count, ts))) => {
                if let (Some(cloud), Some(vault)) = (cloud_account, vault_snap.as_ref()) {
                    let transport_res = crate::cloud_actions::build_cloud_transport(
                        &cloud,
                        vault,
                        proxy.as_ref(),
                    );
                    match transport_res {
                        Ok(transport) => {
                            let remote_dir = format!("/AsrSafe/Android_{ts}");
                            let _ = transport.mkdir(&remote_dir).await;
                            let mut upload_err = None;
                            for fname in [
                                batch_name.as_str(),
                                "index.zip",
                                "manifest.txt",
                                "README_RESTORE.txt",
                            ] {
                                let p = out_dir.join(fname);
                                if p.is_file() {
                                    let rpath = format!("{remote_dir}/{fname}");
                                    let up = transport.upload_chunked_resumable(&p, &rpath).await;
                                    if let Err(e) = up {
                                        upload_err = Some(e.to_string());
                                        break;
                                    }
                                }
                            }
                            match upload_err {
                                None => format!(
                                    "Android → Облако ({}) завершено: {count} файлов • {remote_dir}",
                                    cloud.name
                                ),
                                Some(e) => format!(
                                    "Пакет собран ({count} файлов), но загрузка в {} прервана: {e}",
                                    cloud.name
                                ),
                            }
                        }
                        Err(e) => format!(
                            "Пакет собран ({count} файлов), но транспорт облака не готов: {e}"
                        ),
                    }
                } else {
                    format!(
                        "Пакет Android собран ({count} файлов) в {} — добавьте облако и откройте vault.enc для загрузки.",
                        out_dir.display()
                    )
                }
            }
            Ok(Err(e)) => e,
            Err(e) => format!("Поток Android → Облако прерван: {e}"),
        };

        ui_update(&weak, move |win| {
            win.set_queue_progress(1.0);
            win.set_queue_progress_label("100%".into());
            win.set_queue_stage_text(msg.clone().into());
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
        ui.on_android_request_permissions(move || {
            let msg = match asrsafe_platform::request_android_permissions() {
                Ok(()) => "Запрошен системный диалог прав (Контакты / SMS / Звонки).".to_string(),
                Err(e) => e,
            };
            if let Some(win) = weak.upgrade() {
                win.set_android_backup_status(msg.clone().into());
                win.set_toast_text(msg.into());
            }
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
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_android_backup_cloud(move || {
            if let Some(win) = weak.upgrade() {
                spawn_android_backup_cloud(
                    weak.clone(),
                    Arc::clone(&c),
                    win.get_android_wifi_only(),
                    win.get_android_charging_only(),
                    win.get_phone_cat_apks(),
                );
            }
        });
    }
}
