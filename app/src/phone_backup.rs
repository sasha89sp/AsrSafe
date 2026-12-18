//! Оркестрация бэкапа Android-смартфона (USB-MTP сейчас, расширяемо на ADB и LAN).
//!
//! - Строго read-only к смартфону (никаких удалений на устройстве).
//! - Быстрый инкремент через `PhoneSyncState` в SQLite (`phone_file_index`).
//! - Потоковая упаковка в `ZIP64 + Stored TAR + WinZip AE-2` (`pack_streaming_batch_from_source`).
//! - При обрыве кабеля сохраняет завершённые пакеты и ставит очередь на паузу.

use std::fs;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use chrono::Utc;
use slint::Weak;

use asrsafe_core::{
    BackupSourceError, PhoneBackupPreset, PhoneCategory, PhoneFileRecord, PhoneSyncState,
    SourceEntry,
};
use asrsafe_infra::archiver::{
    write_encrypted_index, write_manifest, write_restore_readme, BackupIndex, IndexEntry,
    INDEX_ZIP_NAME, MANIFEST_NAME, README_RESTORE_NAME,
};
use asrsafe_infra::pack_streaming_batch_from_source;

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

/// Строит `PhoneBackupPreset` из галочек UI Windows.
pub fn build_preset(photos: bool, docs: bool, messengers: bool) -> PhoneBackupPreset {
    let mut categories = Vec::new();
    if photos {
        categories.push(PhoneCategory::PhotosVideo);
    }
    if docs {
        categories.push(PhoneCategory::DocumentsDownloads);
    }
    if messengers {
        categories.push(PhoneCategory::MessengerMedia);
    }
    PhoneBackupPreset {
        name: "Android USB-MTP".to_string(),
        categories,
        custom_paths: Vec::new(),
        skip_cache_dirs: true,
    }
}

fn filter_entries_for_preset(
    entries: &[SourceEntry],
    preset: &PhoneBackupPreset,
) -> Vec<SourceEntry> {
    let roots = preset.resolved_roots();
    entries
        .iter()
        .filter(|e| !e.is_dir)
        .filter(|e| !preset.is_excluded_cache_path(&e.relative_path))
        .filter(|e| {
            if roots.is_empty() {
                return false;
            }
            let norm = e.relative_path.replace('\\', "/").to_ascii_lowercase();
            roots
                .iter()
                .any(|r| norm.starts_with(&r.to_ascii_lowercase()))
        })
        .cloned()
        .collect()
}

fn source_entries_to_records(
    device_id: &str,
    entries: &[SourceEntry],
    batch: &str,
) -> Vec<PhoneFileRecord> {
    entries
        .iter()
        .map(|e| PhoneFileRecord {
            device_id: device_id.to_string(),
            relative_path: e.relative_path.replace('\\', "/"),
            size_bytes: e.size_bytes,
            mtime_unix: e.mtime_unix,
            batch_name: batch.to_string(),
            sha256: String::new(),
            category: e.category_hint,
        })
        .collect()
}

/// Обновляет список подключённых USB-MTP Android-смартфонов и сохраняет их в SQLite.
pub fn spawn_phone_scan(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(asrsafe_platform::list_mtp_devices).await;
        match res {
            Ok(Ok(devices)) => {
                if let Some(first) = devices.first().cloned() {
                    if let Ok(st) = store.lock() {
                        let _ = st.upsert_phone_device(&first);
                    }
                    let label = format!(
                        "{} ({} • read-only)",
                        first.model,
                        first.transport.label_ru()
                    );
                    let id = first.device_id;
                    ui_update(&weak, move |win| {
                        win.set_phone_device_id(id.into());
                        win.set_phone_status_text(label.into());
                        win.set_toast_text("Android-смартфон обнаружен по USB-MTP".into());
                    });
                } else {
                    ui_update(&weak, |win| {
                        win.set_phone_device_id("".into());
                        win.set_phone_status_text(
                            "Смартфон не найден (проверьте кабель и режим MTP)".into(),
                        );
                    });
                }
            }
            Ok(Err(err)) => {
                let msg = err.to_string();
                ui_update(&weak, move |win| {
                    win.set_phone_status_text(msg.clone().into());
                    win.set_toast_text(msg.into());
                });
            }
            Err(err) => {
                let msg = format!("Ошибка потока сканирования MTP: {err}");
                ui_update(&weak, move |win| win.set_phone_status_text(msg.into()));
            }
        }
    });
}

/// Dry-Run: оценивает число новых/изменённых файлов и объём INC-пакета без записи на диск.
pub fn spawn_phone_dry_run(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    device_id: String,
    preset: PhoneBackupPreset,
) {
    if device_id.trim().is_empty() {
        ui_update(&weak, |win| {
            win.set_phone_status_text(
                "Сначала подключите телефон и нажмите «Обновить USB-MTP»".into(),
            );
        });
        return;
    }

    ui_update(&weak, |win| {
        win.set_phone_status_text("Оценка (Dry-Run): чтение списка файлов телефона...".into());
    });

    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
            let source =
                asrsafe_platform::open_mtp_source(&device_id).map_err(|e| e.to_string())?;
            let all = source.list_entries().map_err(|e| e.to_string())?;
            let filtered = filter_entries_for_preset(&all, &preset);
            let prev = store
                .lock()
                .ok()
                .and_then(|s| s.load_phone_file_index(&device_id).ok())
                .unwrap_or_default();
            let sync = PhoneSyncState::from_records(&device_id, prev);
            let cur_recs = source_entries_to_records(&device_id, &filtered, "");
            let delta = sync.compute_delta(&cur_recs);
            let to_copy: u64 = delta
                .added
                .iter()
                .chain(delta.modified.iter())
                .map(|r| r.size_bytes)
                .sum();
            Ok(format!(
                "Dry-Run: новых {}, измен. {}, без изм. {} • объём к копированию: {:.1} МБ",
                delta.added.len(),
                delta.modified.len(),
                delta.unchanged.len(),
                to_copy as f64 / (1024.0 * 1024.0)
            ))
        })
        .await;

        let msg = match res {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => e,
            Err(e) => format!("Ошибка потока Dry-Run: {e}"),
        };
        ui_update(&weak, move |win| {
            win.set_phone_status_text(msg.clone().into());
            win.set_toast_text(msg.into());
        });
    });
}

/// Запускает инкрементальный read-only бэкап Android-смартфона в общую «Активную очередь».
pub fn spawn_phone_backup(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    device_id: String,
    preset: PhoneBackupPreset,
) {
    if device_id.trim().is_empty() {
        ui_update(&weak, |win| {
            win.set_toast_text("Смартфон не выбран — нажмите «Обновить USB-MTP»".into());
        });
        return;
    }

    ctx.cancel_flag.store(false, Ordering::SeqCst);
    ui_update(&weak, |win| {
        win.set_active_tab(1);
        win.set_queue_stage_text("Android USB-MTP: подключение и чтение каталога...".into());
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
            let source = asrsafe_platform::open_mtp_source(&device_id)?;
            let all = source.list_entries()?;
            let filtered = filter_entries_for_preset(&all, &preset);

            let prev = store
                .lock()
                .ok()
                .and_then(|s| s.load_phone_file_index(&device_id).ok())
                .unwrap_or_default();
            let sync = PhoneSyncState::from_records(&device_id, prev.clone());
            let cur_recs = source_entries_to_records(&device_id, &filtered, "");
            let delta = sync.compute_delta(&cur_recs);

            let mut changed_paths = std::collections::HashSet::new();
            for r in delta.added.iter().chain(delta.modified.iter()) {
                changed_paths.insert(r.relative_path.clone());
            }
            let pending: Vec<SourceEntry> = filtered
                .iter()
                .filter(|e| changed_paths.contains(&e.relative_path.replace('\\', "/")))
                .cloned()
                .collect();

            if pending.is_empty() {
                return Ok("Новых или изменённых файлов на телефоне нет.".to_string());
            }
            if cancel.load(Ordering::SeqCst) {
                return Err(BackupSourceError::Disconnected);
            }

            let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
            let out_dir = paths.data_dir.join("LastRun").join(format!("phone_{ts}"));
            fs::create_dir_all(&out_dir).map_err(|e| BackupSourceError::Io(e.to_string()))?;
            let batch_name = "Batch_001.zip".to_string();
            let batch_path = out_dir.join(&batch_name);

            ui_update(&weak_cb, move |win| {
                win.set_queue_stage_text(
                    "Android USB-MTP: потоковая упаковка ZIP64 + AES-256...".into(),
                );
                win.set_queue_current_batch("Batch_001.zip".into());
                win.set_queue_progress(0.45);
                win.set_queue_progress_label("45%".into());
            });

            let packed = pack_streaming_batch_from_source(
                source.as_ref(),
                &pending,
                &batch_path,
                pwd.as_deref(),
                false,
            )
            .map_err(|e| BackupSourceError::Io(e.to_string()))?;

            let idx = BackupIndex {
                task_name: format!("Android_{device_id}"),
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
            let _ = write_restore_readme(&out_dir.join(README_RESTORE_NAME), "Android MTP Backup");
            let _ = write_manifest(
                &out_dir.join(MANIFEST_NAME),
                &[(
                    batch_name.clone(),
                    packed.archive_sha256.clone(),
                    packed.archive_size_bytes,
                )],
            );

            // Сохраняем новый снимок индекса только для успешно упакованных файлов
            let packed_set: std::collections::HashSet<&str> =
                packed.packed_files.iter().map(String::as_str).collect();
            let mut next_index = prev;
            next_index.retain(|r| !packed_set.contains(r.relative_path.as_str()));
            for e in &pending {
                let norm = e.relative_path.replace('\\', "/");
                if packed_set.contains(norm.as_str()) {
                    next_index.push(PhoneFileRecord {
                        device_id: device_id.clone(),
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
                let _ = st.replace_phone_file_index(&device_id, &next_index);
            }

            Ok(format!(
                "Бэкап телефона завершён: {} файлов (пропущено: {}) • {}",
                packed.packed_files.len(),
                packed.skipped_files.len(),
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
                let msg = format!("Пауза бэкапа Android: {err}");
                ui_update(&weak, move |win| {
                    win.set_has_errors(true);
                    win.set_error_headline("Бэкап Android приостановлен".into());
                    win.set_error_detail(msg.clone().into());
                    win.set_queue_stage_text(msg.clone().into());
                    win.set_phone_status_text(msg.into());
                });
            }
            Err(err) => {
                let msg = format!("Поток бэкапа Android прерван: {err}");
                ui_update(&weak, move |win| win.set_queue_stage_text(msg.into()));
            }
        }
    });
}

/// Привязывает обработчики панели «Бэкап Android» (USB-MTP и ADB / Максимум) к `MainWindow`.
pub fn bind_phone_ui(ui: &MainWindow, ctx: Arc<AppContext>) {
    use asrsafe_infra::AdbSourceOptions;
    use slint::ComponentHandle;

    crate::phone_lan_actions::bind_lan_and_android_ui(ui, Arc::clone(&ctx));

    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_phone_scan(move || {
            let adb_mode = weak
                .upgrade()
                .map(|w| w.get_phone_adb_mode())
                .unwrap_or(false);
            if adb_mode {
                crate::phone_adb_actions::spawn_adb_scan(weak.clone(), Arc::clone(&c));
            } else {
                spawn_phone_scan(weak.clone(), Arc::clone(&c));
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_phone_connect_wireless(move || {
            if let Some(win) = weak.upgrade() {
                let addr = win.get_phone_wireless_addr().to_string();
                crate::phone_adb_actions::spawn_adb_connect_wireless(
                    weak.clone(),
                    Arc::clone(&c),
                    addr,
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_phone_dry_run(move || {
            if let Some(win) = weak.upgrade() {
                let dev_id = win.get_phone_device_id().to_string();
                let preset = build_preset(
                    win.get_phone_cat_photos(),
                    win.get_phone_cat_docs(),
                    win.get_phone_cat_messengers(),
                );
                if win.get_phone_adb_mode() {
                    let include_apks = win.get_phone_cat_apks();
                    let allow_root = win.get_phone_allow_root();
                    let adb_preset = crate::phone_adb_actions::extend_preset_for_adb(
                        preset,
                        include_apks,
                        allow_root,
                    );
                    let opts = AdbSourceOptions {
                        include_apks_obb: include_apks,
                        allow_root_app_data: allow_root,
                        ..Default::default()
                    };
                    crate::phone_adb_actions::spawn_adb_dry_run(
                        weak.clone(),
                        Arc::clone(&c),
                        dev_id,
                        adb_preset,
                        opts,
                    );
                } else {
                    spawn_phone_dry_run(weak.clone(), Arc::clone(&c), dev_id, preset);
                }
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_phone_run(move || {
            if let Some(win) = weak.upgrade() {
                let dev_id = win.get_phone_device_id().to_string();
                let preset = build_preset(
                    win.get_phone_cat_photos(),
                    win.get_phone_cat_docs(),
                    win.get_phone_cat_messengers(),
                );
                if win.get_phone_adb_mode() {
                    let include_apks = win.get_phone_cat_apks();
                    let allow_root = win.get_phone_allow_root();
                    let adb_preset = crate::phone_adb_actions::extend_preset_for_adb(
                        preset,
                        include_apks,
                        allow_root,
                    );
                    let opts = AdbSourceOptions {
                        include_apks_obb: include_apks,
                        allow_root_app_data: allow_root,
                        ..Default::default()
                    };
                    crate::phone_adb_actions::spawn_adb_backup(
                        weak.clone(),
                        Arc::clone(&c),
                        dev_id,
                        adb_preset,
                        opts,
                    );
                } else {
                    spawn_phone_backup(weak.clone(), Arc::clone(&c), dev_id, preset);
                }
            }
        });
    }
}
