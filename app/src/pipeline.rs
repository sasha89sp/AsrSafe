//! Реальный фоновый конвейер резервного копирования AsrSafe:
//! сканирование → проверка RotationGuard (>50%) → упаковка ZIP64+TAR+AES-256 →
//! USB с `sync_all()`/SHA-256 → `.asrbox.lock` → загрузка через `CloudTransport` →
//! `index.zip` / `README_RESTORE.txt` / `manifest.txt` → одноразовое питание Windows.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use slint::Weak;
use uuid::Uuid;

use asrsafe_core::{
    plan_batches, BackupTask, CloudProviderKind, ExcludeRules, PackMode, ResolvedPathStatus,
    RotationDecision, RotationGuard,
};
use asrsafe_infra::archiver::{
    pack_streaming_batch, scan_directory, write_encrypted_index, write_manifest,
    write_restore_readme, BackupIndex, IndexEntry, INDEX_ZIP_NAME, MANIFEST_NAME,
    README_RESTORE_NAME,
};
use asrsafe_infra::db::lock::{CloudLockFile, DEFAULT_LOCK_TIMEOUT_SECS, LOCK_FILE_NAME};
use asrsafe_infra::usb::{verify_usb_marker, write_verified_to_usb};
use asrsafe_infra::CachedIndexRow;
use asrsafe_platform::PowerAction;

use crate::cloud_actions::build_cloud_transport;
use crate::workers::AppContext;
use crate::MainWindow;

fn push_queue_ui(
    weak: &Weak<MainWindow>,
    stage: String,
    progress: f32,
    batch: String,
    speed: String,
    done: String,
) {
    let w = weak.clone();
    let pct_label = format!("{}%", (progress.clamp(0.0, 1.0) * 100.0).round() as u32);
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_queue_stage_text(stage.into());
            ui.set_queue_progress(progress.clamp(0.0, 1.0));
            ui.set_queue_progress_label(pct_label.into());
            ui.set_queue_current_batch(batch.into());
            ui.set_queue_speed_text(speed.into());
            ui.set_queue_done_text(done.into());
        }
    });
}

fn push_toast(weak: &Weak<MainWindow>, msg: String) {
    let w = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_toast_text(msg.into());
        }
    });
}

pub fn spawn_backup_pipeline(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    task_id: Uuid,
    post_action_idx: i32,
) {
    ctx.cancel_flag.store(false, Ordering::SeqCst);
    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    runtime.spawn(async move {
        let loaded = {
            let Ok(store_guard) = store.lock() else {
                push_toast(&weak, "Не удалось получить доступ к SQLite".into());
                return;
            };
            let task = store_guard
                .list_tasks()
                .unwrap_or_default()
                .into_iter()
                .find(|t| t.id == task_id);
            let clouds = store_guard.list_clouds().unwrap_or_default();
            let prev = store_guard
                .load_index_cache(&task_id.to_string())
                .unwrap_or_default();
            (task, clouds, prev)
        };

        let (Some(task), clouds, prev_cache) = loaded else {
            push_queue_ui(
                &weak,
                "Нет сохранённой задачи — добавьте задачу на вкладке «Задачи и Облака»".into(),
                0.0,
                "—".into(),
                "0.0 МБ/с".into(),
                "0 / 0".into(),
            );
            return;
        };

        let cloud = clouds.into_iter().find(|c| c.id == task.target_cloud_id);
        let vault_snapshot = ctx.vault.lock().map(|v| v.clone()).unwrap_or_default();
        let proxy_snapshot = ctx.proxy.lock().ok().and_then(|p| p.clone());
        let archive_pwd = vault_snapshot.get("archive.password").map(String::from);

        let mut env = ctx.paths.anchor_env();
        let usb_devices = asrsafe_platform::scan_usb_targets(".asrbox_target");
        if let Some(first) = usb_devices.first() {
            env.usb_mount = Some(first.mount_path.clone());
        }

        let source_path = match task.source.resolve(&env) {
            ResolvedPathStatus::Resolved(p) => PathBuf::from(p),
            ResolvedPathStatus::MissingAnchor { display } => {
                push_queue_ui(
                    &weak,
                    format!("Не найден переносимый путь источника: {display}"),
                    0.0,
                    "—".into(),
                    "0.0 МБ/с".into(),
                    "0 / 0".into(),
                );
                return;
            }
        };

        if !source_path.is_dir() {
            push_queue_ui(
                &weak,
                format!("Каталог источника не существует: {}", source_path.display()),
                0.0,
                "—".into(),
                "0.0 МБ/с".into(),
                "0 / 0".into(),
            );
            return;
        }

        push_queue_ui(
            &weak,
            "Сканирование каталога источника...".into(),
            0.05,
            "—".into(),
            "0.0 МБ/с".into(),
            "0 / 0".into(),
        );

        let excludes = ExcludeRules::new(&task.excludes);
        let scan_root = source_path.clone();
        let files = tokio::task::spawn_blocking(move || scan_directory(&scan_root, &excludes))
            .await
            .unwrap_or_default();

        if !prev_cache.is_empty() {
            let current_set: HashSet<&str> =
                files.iter().map(|f| f.relative_path.as_str()).collect();
            let missing_count = prev_cache
                .iter()
                .filter(|r| !current_set.contains(r.relative_path.as_str()))
                .count();
            let guard = RotationGuard {
                threshold_pct: task.rotation_guard_pct,
            };
            if let RotationDecision::PauseForConfirmation { changed_percent } =
                guard.evaluate(prev_cache.len(), missing_count)
            {
                let w = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.set_rotation_alert(true);
                        ui.set_queue_stage_text(
                            format!(
                                "Пауза: исчезло/изменено {changed_percent}% файлов — подтвердите ротацию"
                            )
                            .into(),
                        );
                    }
                });
                return;
            }
        }

        let batches = plan_batches(&files, task.pack_mode, task.split_size_mb, false);
        if batches.is_empty() {
            push_queue_ui(
                &weak,
                "Каталог пуст — нет файлов для резервного копирования".into(),
                1.0,
                "—".into(),
                "0.0 МБ/с".into(),
                "0 / 0".into(),
            );
            return;
        }

        let run_dir = ctx.paths.data_dir.join("LastRun").join(task.id.to_string());
        let _ = std::fs::create_dir_all(&run_dir);
        let remote_transport = cloud.as_ref().and_then(|c| {
            if c.kind == CloudProviderKind::LocalUsb {
                None
            } else {
                build_cloud_transport(c, &vault_snapshot, proxy_snapshot.as_ref()).ok()
            }
        });
        let remote_root = cloud
            .as_ref()
            .map(|c| c.root_folder.trim_end_matches('/').to_string())
            .unwrap_or_else(|| "/AsrSafe".to_string());

        if let Some(transport) = remote_transport.as_ref() {
            let lock = CloudLockFile::acquire(
                &ctx.device_id,
                asrsafe_platform::capabilities().os_name,
                DEFAULT_LOCK_TIMEOUT_SECS,
            );
            let lock_path = ctx.paths.tmp_chunks_dir.join(LOCK_FILE_NAME);
            if let Ok(json) = lock.to_json() {
                let _ = tokio::fs::write(&lock_path, json).await;
                let _ = transport.mkdir(&remote_root).await;
                let remote_lock = format!("{remote_root}/{LOCK_FILE_NAME}");
                let _ = transport
                    .upload_chunked_resumable(&lock_path, &remote_lock)
                    .await;
            }
        }

        let usb_target_dir = usb_devices.first().and_then(|u| {
            let matcher = task.usb_matcher.clone().unwrap_or_default();
            let mount = PathBuf::from(&u.mount_path);
            verify_usb_marker(&mount, &matcher).ok()?;
            Some(mount.join("AsrSafe").join(&task.name))
        });

        let total = batches.len();
        let mut manifest_items = Vec::new();
        let mut index_entries = Vec::new();
        let mut cache_rows = Vec::new();
        let started = Instant::now();
        let mut total_bytes_done = 0u64;

        for (idx, batch) in batches.iter().enumerate() {
            if ctx.cancel_flag.load(Ordering::SeqCst) {
                push_queue_ui(
                    &weak,
                    "Очередь остановлена пользователем".into(),
                    0.0,
                    "—".into(),
                    "0.0 МБ/с".into(),
                    format!("{idx} / {total}"),
                );
                return;
            }

            let out_zip = ctx.paths.tmp_chunks_dir.join(&batch.archive_name);
            let rels: Vec<String> = batch.files.iter().map(|f| f.relative_path.clone()).collect();
            let src_clone = source_path.clone();
            let zip_clone = out_zip.clone();
            let pwd_clone = archive_pwd.clone();
            let use_pwd =
                matches!(task.pack_mode, PackMode::EncryptSingle | PackMode::EncryptAndSplit);

            push_queue_ui(
                &weak,
                format!("Упаковка {}...", batch.archive_name),
                idx as f32 / total as f32,
                batch.archive_name.clone(),
                "0.0 МБ/с".into(),
                format!("{idx} / {total}"),
            );

            let packed = tokio::task::spawn_blocking(move || {
                let pwd = if use_pwd { pwd_clone.as_deref() } else { None };
                pack_streaming_batch(&src_clone, &rels, &zip_clone, pwd, false)
            })
            .await;

            let Ok(Ok(res)) = packed else {
                push_queue_ui(
                    &weak,
                    format!("Ошибка упаковки пакета {}", batch.archive_name),
                    idx as f32 / total as f32,
                    batch.archive_name.clone(),
                    "0.0 МБ/с".into(),
                    format!("{idx} / {total}"),
                );
                return;
            };

            total_bytes_done += res.archive_size_bytes;
            let elapsed_s = started.elapsed().as_secs_f64().max(0.001);
            let speed_mbs = (total_bytes_done as f64 / (1024.0 * 1024.0)) / elapsed_s;

            if let Some(usb_dir) = usb_target_dir.as_ref() {
                let _ = write_verified_to_usb(
                    &out_zip,
                    usb_dir,
                    &batch.archive_name,
                    &res.archive_sha256,
                );
            }

            if let Some(transport) = remote_transport.as_ref() {
                let remote_file = format!("{remote_root}/{}", batch.archive_name);
                if let Err(err) = transport.upload_chunked_resumable(&out_zip, &remote_file).await {
                    push_queue_ui(
                        &weak,
                        format!("Ошибка загрузки в облако: {err}"),
                        idx as f32 / total as f32,
                        batch.archive_name.clone(),
                        format!("{speed_mbs:.1} МБ/с"),
                        format!("{idx} / {total}"),
                    );
                    return;
                }
                let _ = tokio::fs::remove_file(&out_zip).await;
            } else {
                let _ = tokio::fs::rename(&out_zip, run_dir.join(&batch.archive_name)).await;
            }

            manifest_items.push((
                batch.archive_name.clone(),
                res.archive_sha256.clone(),
                res.archive_size_bytes,
            ));
            for f in &batch.files {
                index_entries.push(IndexEntry {
                    relative_path: f.relative_path.clone(),
                    batch_name: batch.archive_name.clone(),
                    size_bytes: f.size_bytes,
                    mtime_unix: f.mtime_unix,
                });
                cache_rows.push(CachedIndexRow {
                    relative_path: f.relative_path.clone(),
                    size_bytes: f.size_bytes,
                    mtime_unix: f.mtime_unix,
                    batch_name: batch.archive_name.clone(),
                    sha256: res.archive_sha256.clone(),
                });
            }

            if let Ok(store) = ctx.store.lock() {
                let _ = store.save_checkpoint(&task.id.to_string(), idx + 1, idx + 1, total, None);
            }
            push_queue_ui(
                &weak,
                format!("Готов пакет {}", batch.archive_name),
                (idx + 1) as f32 / total as f32,
                batch.archive_name.clone(),
                format!("{speed_mbs:.1} МБ/с"),
                format!("{} / {total}", idx + 1),
            );
        }

        let idx_path = run_dir.join(INDEX_ZIP_NAME);
        let readme_path = run_dir.join(README_RESTORE_NAME);
        let manifest_path = run_dir.join(MANIFEST_NAME);
        let index = BackupIndex {
            task_name: task.name.clone(),
            entries: index_entries,
        };
        let _ = write_encrypted_index(&index, &idx_path, archive_pwd.as_deref());
        let _ = write_restore_readme(&readme_path, &task.name);
        let _ = write_manifest(&manifest_path, &manifest_items);

        if let Some(transport) = remote_transport.as_ref() {
            let _ = transport
                .upload_chunked_resumable(&idx_path, &format!("{remote_root}/{INDEX_ZIP_NAME}"))
                .await;
            let _ = transport
                .upload_chunked_resumable(&manifest_path, &format!("{remote_root}/{MANIFEST_NAME}"))
                .await;
            let _ = transport
                .upload_chunked_resumable(
                    &readme_path,
                    &format!("{remote_root}/{README_RESTORE_NAME}"),
                )
                .await;
            let _ = transport
                .delete(&format!("{remote_root}/{LOCK_FILE_NAME}"))
                .await;
        }

        if let Ok(store) = ctx.store.lock() {
            let _ = store.replace_index_cache(&task.id.to_string(), &cache_rows);
            let _ = store.clear_checkpoint(&task.id.to_string());
        }

        finish_with_optional_power(&weak, &task, post_action_idx, total);
    });
}

fn finish_with_optional_power(
    weak: &Weak<MainWindow>,
    task: &BackupTask,
    post_action_idx: i32,
    total: usize,
) {
    let stage = format!("Задача «{}» завершена ({total}/{total})", task.name);
    push_queue_ui(
        weak,
        stage.clone(),
        1.0,
        "—".into(),
        "0.0 МБ/с".into(),
        format!("{total} / {total}"),
    );
    push_toast(weak, stage);

    let action = match post_action_idx {
        1 => PowerAction::Sleep,
        2 => PowerAction::Hibernate,
        3 => PowerAction::Shutdown,
        _ => PowerAction::None,
    };
    if action != PowerAction::None {
        let w = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = w.upgrade() {
                ui.set_post_action_idx(0);
            }
        });
        let _ = asrsafe_platform::execute_power_action(action);
    }
}
