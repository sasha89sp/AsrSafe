//! Фоновые действия режима «Максимум (ADB / Wireless ADB / опциональный Root)».
//! Вынесено из `phone_backup.rs` для соблюдения лимита <500 строк на файл.

use std::collections::HashSet;
use std::fs;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use chrono::Utc;
use slint::Weak;

use asrsafe_core::{
    BackupSource, BackupSourceError, PhoneBackupPreset, PhoneCategory, PhoneFileRecord,
    PhoneSyncState, SourceEntry,
};
use asrsafe_infra::archiver::{
    write_encrypted_index, write_manifest, write_restore_readme, BackupIndex, IndexEntry,
    INDEX_ZIP_NAME, MANIFEST_NAME, README_RESTORE_NAME,
};
use asrsafe_infra::phone_adb::{AdbClient, AdbDeviceState};
use asrsafe_infra::{pack_streaming_batch_from_source, AdbBackupSource, AdbSourceOptions};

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

fn filter_adb_entries(entries: &[SourceEntry], preset: &PhoneBackupPreset) -> Vec<SourceEntry> {
    let roots = preset.resolved_roots();
    entries
        .iter()
        .filter(|e| !e.is_dir)
        .filter(|e| !preset.is_excluded_cache_path(&e.relative_path))
        .filter(|e| {
            let norm = e.relative_path.replace('\\', "/");
            // Малые диагностические манифесты ADB включаются всегда в режиме «Максимум»
            if norm == "_exports/packages.json" || norm == "_exports/diagnostics.json" {
                return true;
            }
            if roots.is_empty() {
                return false;
            }
            let lower = norm.to_ascii_lowercase();
            roots
                .iter()
                .any(|r| lower.starts_with(&r.to_ascii_lowercase()))
        })
        .cloned()
        .collect()
}

fn open_adb_source_for_serial(
    serial_or_id: &str,
    opts: AdbSourceOptions,
) -> Result<AdbBackupSource, BackupSourceError> {
    let trimmed = serial_or_id.trim();
    if trimmed.is_empty() || (!trimmed.starts_with("adb:") && trimmed.contains("\\\\?\\")) {
        return Err(BackupSourceError::Io(
            "Выбрано MTP-устройство — нажмите «Обновить ADB».".to_string(),
        ));
    }
    let serial = trimmed.strip_prefix("adb:").unwrap_or(trimmed);
    let client = AdbClient::discover();
    let devices = client.list_devices()?;
    let info = devices
        .into_iter()
        .find(|d| d.serial == serial)
        .ok_or(BackupSourceError::Disconnected)?;
    let (dev, diag) = client.inspect_device(&info)?;
    AdbBackupSource::open(client, dev, diag, opts)
}

/// Подключает устройство по Wireless ADB (`IP:PORT`) и сразу запускает сканирование.
pub fn spawn_adb_connect_wireless(weak: Weak<MainWindow>, ctx: Arc<AppContext>, addr: String) {
    let trimmed = addr.trim().to_string();
    if trimmed.is_empty() {
        ui_update(&weak, |win| {
            win.set_phone_status_text("Введите адрес Wireless ADB в формате IP:ПОРТ".into());
        });
        return;
    }

    ui_update(&weak, |win| {
        win.set_phone_status_text("Подключение Wireless ADB...".into());
    });

    let ctx_next = Arc::clone(&ctx);
    ctx.runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(move || {
            let client = AdbClient::discover();
            client.connect_wireless(&trimmed)
        })
        .await;

        match res {
            Ok(Ok(msg)) => {
                ui_update(&weak, move |win| {
                    win.set_phone_status_text(msg.clone().into());
                    win.set_toast_text(msg.into());
                });
                spawn_adb_scan(weak, ctx_next);
            }
            Ok(Err(err)) => {
                let msg = err.to_string();
                ui_update(&weak, move |win| {
                    win.set_phone_status_text(msg.clone().into());
                    win.set_toast_text(msg.into());
                });
            }
            Err(err) => {
                let msg = format!("Ошибка потока Wireless ADB: {err}");
                ui_update(&weak, move |win| win.set_phone_status_text(msg.into()));
            }
        }
    });
}

/// Обновляет список ADB-устройств, сохраняет профиль и честные ограничения Android 12–15+.
pub fn spawn_adb_scan(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    ui_update(&weak, |win| {
        win.set_phone_status_text("Поиск устройств через ADB (USB / Wi-Fi)...".into());
    });

    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(move || -> Result<(String, String, String), String> {
            let client = AdbClient::discover();
            let _ = client.check_binary().map_err(|e| e.to_string())?;
            let devices = client.list_devices().map_err(|e| e.to_string())?;
            let Some(first) = devices.first() else {
                return Ok((
                    String::new(),
                    "ADB-устройства не найдены (включите отладку по USB или Wireless ADB)"
                        .to_string(),
                    "Проверьте, что установлен Android Platform-Tools (adb) или положите adb.exe рядом с AsrSafe."
                        .to_string(),
                ));
            };
            if first.state == AdbDeviceState::Unauthorized {
                return Err(BackupSourceError::AdbUnauthorized.to_string());
            }
            let (dev, diag) = client.inspect_device(first).map_err(|e| e.to_string())?;
            if let Ok(st) = store.lock() {
                let _ = st.upsert_phone_device(&dev);
            }
            let root_badge = if dev.has_root { " • Root доступен" } else { " • без Root" };
            let status = format!(
                "{} (SDK {} • {}{})",
                dev.model,
                dev.android_sdk,
                dev.transport.label_ru(),
                root_badge
            );
            let note = format!("{} {}", diag.adb_backup_note, diag.root_note);
            Ok((dev.device_id, status, note))
        })
        .await;

        match res {
            Ok(Ok((id, status, note))) => {
                ui_update(&weak, move |win| {
                    win.set_phone_device_id(id.into());
                    win.set_phone_status_text(status.clone().into());
                    win.set_phone_diag_note(note.into());
                    win.set_toast_text(status.into());
                });
            }
            Ok(Err(msg)) => {
                ui_update(&weak, move |win| {
                    win.set_phone_device_id("".into());
                    win.set_phone_status_text(msg.clone().into());
                    win.set_toast_text(msg.into());
                });
            }
            Err(err) => {
                let msg = format!("Ошибка потока сканирования ADB: {err}");
                ui_update(&weak, move |win| win.set_phone_status_text(msg.into()));
            }
        }
    });
}

/// Оценка (`Dry-Run`) объёма инкрементального бэкапа по ADB без записи файлов.
pub fn spawn_adb_dry_run(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    device_id: String,
    preset: PhoneBackupPreset,
    opts: AdbSourceOptions,
) {
    if device_id.trim().is_empty() {
        ui_update(&weak, |win| {
            win.set_phone_status_text("Сначала нажмите «Обновить ADB»".into());
        });
        return;
    }
    ui_update(&weak, |win| {
        win.set_phone_status_text("ADB Dry-Run: опрос /sdcard, пакетов и инкремента...".into());
    });

    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(move || -> Result<(String, String), String> {
            let source = open_adb_source_for_serial(&device_id, opts).map_err(|e| e.to_string())?;
            let entries = source.list_entries().map_err(|e| e.to_string())?;
            let filtered = filter_adb_entries(&entries, &preset);
            let prev = store
                .lock()
                .ok()
                .and_then(|s| s.load_phone_file_index(source.source_id()).ok())
                .unwrap_or_default();
            let sync = PhoneSyncState::from_records(source.source_id(), prev);
            let cur: Vec<PhoneFileRecord> = filtered
                .iter()
                .map(|e| PhoneFileRecord {
                    device_id: source.source_id().to_string(),
                    relative_path: e.relative_path.replace('\\', "/"),
                    size_bytes: e.size_bytes,
                    mtime_unix: e.mtime_unix,
                    batch_name: String::new(),
                    sha256: String::new(),
                    category: e.category_hint,
                })
                .collect();
            let delta = sync.compute_delta(&cur);
            let total_bytes: u64 = delta
                .added
                .iter()
                .chain(delta.modified.iter())
                .map(|r| r.size_bytes)
                .sum();
            let note = format!(
                "{} {}",
                source.diagnostics().adb_backup_note,
                source.diagnostics().root_note
            );
            Ok((
                format!(
                    "ADB Dry-Run: новых {}, измен. {}, без изм. {}, пакетов {} • {:.1} МБ",
                    delta.added.len(),
                    delta.modified.len(),
                    delta.unchanged.len(),
                    source.packages().len(),
                    total_bytes as f64 / (1024.0 * 1024.0)
                ),
                note,
            ))
        })
        .await;

        match res {
            Ok(Ok((msg, note))) => {
                ui_update(&weak, move |win| {
                    win.set_phone_status_text(msg.clone().into());
                    win.set_phone_diag_note(note.into());
                    win.set_toast_text(msg.into());
                });
            }
            Ok(Err(msg)) => {
                ui_update(&weak, move |win| {
                    win.set_phone_status_text(msg.clone().into());
                    win.set_toast_text(msg.into());
                });
            }
            Err(err) => {
                let msg = format!("Ошибка потока ADB Dry-Run: {err}");
                ui_update(&weak, move |win| win.set_phone_status_text(msg.into()));
            }
        }
    });
}

/// Запускает потоковый read-only бэкап Android через ADB в «Активную очередь».
pub fn spawn_adb_backup(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    device_id: String,
    preset: PhoneBackupPreset,
    opts: AdbSourceOptions,
) {
    if device_id.trim().is_empty() {
        ui_update(&weak, |win| {
            win.set_toast_text("Устройство ADB не выбрано — нажмите «Обновить ADB»".into());
        });
        return;
    }

    ctx.cancel_flag.store(false, Ordering::SeqCst);
    ui_update(&weak, |win| {
        win.set_active_tab(1);
        win.set_queue_stage_text("Android ADB: сканирование файлов и пакетов...".into());
        win.set_queue_progress(0.05);
        win.set_queue_progress_label("5%".into());
    });

    let runtime = Arc::clone(&ctx.runtime);
    let cancel = Arc::clone(&ctx.cancel_flag);
    let paths = ctx.paths.clone();
    let store = Arc::clone(&ctx.store);
    let pwd = ctx
        .vault
        .lock()
        .ok()
        .and_then(|v| v.get("archive.password").map(|s| s.to_string()));
    runtime.spawn(async move {
        let weak_cb = weak.clone();

        let res = tokio::task::spawn_blocking(move || -> Result<String, BackupSourceError> {
            let source = open_adb_source_for_serial(&device_id, opts)?;
            let dev_key = source.source_id().to_string();
            if let Ok(st) = store.lock() {
                let _ = st.upsert_phone_device(source.device());
                let _ = st.upsert_phone_packages(&dev_key, source.packages());
            }

            let all = source.list_entries()?;
            let filtered = filter_adb_entries(&all, &preset);
            let prev = store
                .lock()
                .ok()
                .and_then(|s| s.load_phone_file_index(&dev_key).ok())
                .unwrap_or_default();
            let sync = PhoneSyncState::from_records(&dev_key, prev.clone());
            let cur: Vec<PhoneFileRecord> = filtered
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
            let pending: Vec<SourceEntry> = filtered
                .into_iter()
                .filter(|e| changed.contains(&e.relative_path.replace('\\', "/")))
                .collect();

            if pending.is_empty() {
                return Ok("ADB: новых или изменённых файлов нет.".to_string());
            }
            if cancel.load(Ordering::SeqCst) {
                return Err(BackupSourceError::Disconnected);
            }

            let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
            let out_dir = paths
                .data_dir
                .join("LastRun")
                .join(format!("phone_adb_{ts}"));
            fs::create_dir_all(&out_dir).map_err(|e| BackupSourceError::Io(e.to_string()))?;
            let batch_name = "Batch_001.zip".to_string();
            let batch_path = out_dir.join(&batch_name);

            ui_update(&weak_cb, move |win| {
                win.set_queue_stage_text(
                    "Android ADB: потоковая упаковка ZIP64 + AES-256...".into(),
                );
                win.set_queue_current_batch("Batch_001.zip".into());
                win.set_queue_progress(0.45);
                win.set_queue_progress_label("45%".into());
            });

            let packed = pack_streaming_batch_from_source(
                &source,
                &pending,
                &batch_path,
                pwd.as_deref(),
                false,
            )
            .map_err(|e| BackupSourceError::Io(e.to_string()))?;

            let idx = BackupIndex {
                task_name: format!("AndroidADB_{dev_key}"),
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
            let _ = write_restore_readme(&out_dir.join(README_RESTORE_NAME), "Android ADB Backup");
            let _ = write_manifest(
                &out_dir.join(MANIFEST_NAME),
                &[(
                    batch_name.clone(),
                    packed.archive_sha256.clone(),
                    packed.archive_size_bytes,
                )],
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

            let root_info = if source.device().has_root {
                "Root"
            } else {
                "без Root"
            };
            Ok(format!(
                "ADB-бэкап ({root_info}) завершён: {} файлов (пропущено: {}, пакетов: {}) • {}",
                packed.packed_files.len(),
                packed.skipped_files.len(),
                source.packages().len(),
                out_dir.display()
            ))
        })
        .await;

        match res {
            Ok(Ok(summary)) => {
                ui_update(&weak, move |win| {
                    win.set_queue_progress(1.0);
                    win.set_queue_progress_label("100%".into());
                    win.set_queue_stage_text(summary.clone().into());
                    win.set_phone_status_text(summary.clone().into());
                    win.set_toast_text(summary.into());
                });
            }
            Ok(Err(err)) => {
                let msg = format!("Пауза ADB-бэкапа: {err}");
                ui_update(&weak, move |win| {
                    win.set_has_errors(true);
                    win.set_error_headline("ADB-бэкап приостановлен".into());
                    win.set_error_detail(msg.clone().into());
                    win.set_queue_stage_text(msg.clone().into());
                    win.set_phone_status_text(msg.into());
                });
            }
            Err(err) => {
                let msg = format!("Поток ADB-бэкапа прерван: {err}");
                ui_update(&weak, move |win| win.set_queue_stage_text(msg.into()));
            }
        }
    });
}

/// Дополняет `PhoneBackupPreset` категориями режима «Максимум» (APK/OBB и опциональный Root).
pub fn extend_preset_for_adb(
    mut preset: PhoneBackupPreset,
    include_apks: bool,
    allow_root: bool,
) -> PhoneBackupPreset {
    preset.name = "Android ADB (Максимум)".to_string();
    if include_apks {
        preset.categories.push(PhoneCategory::AppsApkObb);
    }
    if allow_root {
        preset.categories.push(PhoneCategory::AppDataRoot);
    }
    preset
}
