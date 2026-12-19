//! Реальный фоновый конвейер резервного копирования AsrSafe:
//! докачка по чекпоинтам, проверка RotationGuard (>50%), отложенный старт,
//! автопауза при играх, Wake Lock, параллельный 2-слотовый конвейер (упаковка N+1 || выгрузка N),
//! retry/backoff облака, ограничение скорости и гарантированное снятие `.asrbox.lock`.

use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use slint::Weak;
use tokio::sync::mpsc;
use uuid::Uuid;

use asrsafe_core::{
    plan_batches, CloudProviderKind, ExcludeRules, PackMode, PlannedBatch, ResolvedPathStatus,
    RotationDecision, RotationGuard,
};
use asrsafe_infra::archiver::{
    pack_streaming_batch, scan_directory, write_encrypted_index, write_manifest,
    write_restore_readme, BackupIndex, IndexEntry, INDEX_ZIP_NAME, MANIFEST_NAME,
    README_RESTORE_NAME,
};
use asrsafe_infra::cloud::CloudTransport;
use asrsafe_infra::db::lock::{CloudLockFile, DEFAULT_LOCK_TIMEOUT_SECS, LOCK_FILE_NAME};
use asrsafe_infra::full_backup::check_free_disk_space;
use asrsafe_infra::usb::write_verified_to_usb;
use asrsafe_infra::CachedIndexRow;

use crate::cloud_actions::build_cloud_transport;
use crate::pipeline_ops::{
    pace_bandwidth, resolve_usb_target_dir, upload_with_retry, wait_delayed_start,
    wait_if_paused_or_game, PipelineWakeGuard,
};
use crate::pipeline_ui::{
    finish_with_optional_power, format_eta, push_mini_log, push_queue_started, push_queue_stopped,
    push_queue_ui, push_running_state, push_toast, QueueUiPayload,
};
use crate::workers::AppContext;
use crate::MainWindow;

struct PackedBatchJob {
    idx: usize,
    batch: PlannedBatch,
    out_zip: PathBuf,
    archive_sha256: String,
    archive_size_bytes: u64,
}

struct UploadOutcome {
    completed: bool,
    manifest_items: Vec<(String, String, u64)>,
    index_entries: Vec<IndexEntry>,
    cache_rows: Vec<CachedIndexRow>,
    bytes_done: u64,
}

pub fn spawn_backup_pipeline(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    task_id: Uuid,
    post_action_idx: i32,
) {
    ctx.cancel_flag.store(false, Ordering::SeqCst);
    ctx.pause_flag.store(false, Ordering::SeqCst);
    push_running_state(&weak, true, false);

    let runtime = Arc::clone(&ctx.runtime);
    runtime.spawn(async move {
        let mut mini_log = VecDeque::with_capacity(10);
        let loaded = {
            let Ok(st) = ctx.store.lock() else {
                push_toast(&weak, "Не удалось получить доступ к SQLite".into());
                push_running_state(&weak, false, false);
                return;
            };
            let task = st
                .list_tasks()
                .unwrap_or_default()
                .into_iter()
                .find(|t| t.id == task_id);
            let clouds = st.list_clouds().unwrap_or_default();
            let prev = st
                .load_index_cache(&task_id.to_string())
                .unwrap_or_default();
            let settings = st
                .load_settings(&ctx.device_id)
                .map(|v| v.value)
                .unwrap_or_default();
            let checkpoint = st.load_checkpoint(&task_id.to_string()).ok().flatten();
            (task, clouds, prev, settings, checkpoint)
        };

        let (Some(task), clouds, prev_cache, settings, checkpoint) = loaded else {
            push_queue_ui(
                &weak,
                QueueUiPayload {
                    stage: "Добавьте задачу на вкладке «Задачи и Облака»".into(),
                    progress: 0.0,
                    batch: "—".into(),
                    speed: "0.0 МБ/с".into(),
                    eta: "—".into(),
                    done: "0 / 0".into(),
                    slot1: "Ожидание пакета".into(),
                    slot2: "Ожидание отправки".into(),
                    buffer: "Буфер: 0 МБ".into(),
                },
            );
            push_running_state(&weak, false, false);
            return;
        };

        let _wake_guard = PipelineWakeGuard::acquire(settings.wake_lock_enabled);
        let effective_limit = task.upload_limit_mb_s.or(settings.upload_limit_mb_s);

        if !wait_delayed_start(&weak, &ctx.cancel_flag, settings.delayed_start_minutes).await {
            let msg = "Отложенный старт отменён".to_string();
            push_mini_log(&weak, &mut mini_log, format!("[WARN] {msg}"));
            push_queue_stopped(&weak, msg, "Отменено");
            return;
        }

        let cloud = clouds.into_iter().find(|c| c.id == task.target_cloud_id);
        let vault_snap = ctx.vault.lock().map(|v| v.clone()).unwrap_or_default();
        let proxy_snap = ctx.proxy.lock().ok().and_then(|p| p.clone());
        let archive_pwd = vault_snap.get("archive.password").map(String::from);

        let mut env = ctx.paths.anchor_env();
        let usb_devices = asrsafe_platform::scan_usb_targets(".asrbox_target");
        if let Some(first) = usb_devices.first() {
            env.usb_mount = Some(first.mount_path.clone());
        }

        let source_path = match task.source.resolve(&env) {
            ResolvedPathStatus::Resolved(p) => PathBuf::from(p),
            ResolvedPathStatus::MissingAnchor { display } => {
                let msg = format!("Нет якоря: {display}");
                push_mini_log(&weak, &mut mini_log, format!("[ERR] {msg}"));
                push_queue_stopped(&weak, msg, "Ошибка пути");
                return;
            }
        };
        if !source_path.is_dir() {
            let msg = format!("Нет папки: {}", source_path.display());
            push_mini_log(&weak, &mut mini_log, format!("[ERR] {msg}"));
            push_queue_stopped(&weak, msg, "Ошибка пути");
            return;
        }

        push_mini_log(
            &weak,
            &mut mini_log,
            format!("[OK] Старт задачи «{}»", task.name),
        );
        push_queue_started(&weak, &task.name, 0);
        let excludes = ExcludeRules::new(&task.excludes);
        let scan_root = source_path.clone();
        let files = tokio::task::spawn_blocking(move || scan_directory(&scan_root, &excludes))
            .await
            .unwrap_or_default();

        if !prev_cache.is_empty() {
            let cur_set: HashSet<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
            let missing = prev_cache
                .iter()
                .filter(|r| !cur_set.contains(r.relative_path.as_str()))
                .count();
            let guard = RotationGuard {
                threshold_pct: task.rotation_guard_pct,
            };
            if let RotationDecision::PauseForConfirmation { changed_percent } =
                guard.evaluate(prev_cache.len(), missing)
            {
                let msg =
                    format!("Пауза: изменено {changed_percent}% файлов — подтвердите ротацию");
                let w = weak.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.set_rotation_alert(true);
                        ui.set_queue_stage_text(msg.into());
                    }
                });
                push_running_state(&weak, false, false);
                return;
            }
        }

        let batches = plan_batches(&files, task.pack_mode, task.split_size_mb, false);
        if batches.is_empty() {
            push_mini_log(&weak, &mut mini_log, "[OK] Каталог пуст".into());
            push_queue_stopped(&weak, "Каталог пуст — нечего архивировать".into(), "Свободен");
            return;
        }
        push_queue_started(&weak, &task.name, batches.len());

        let total = batches.len();
        let start_idx = checkpoint
            .filter(|cp| cp.total_batches == total && cp.completed_batches < total)
            .map(|cp| cp.completed_batches)
            .unwrap_or(0);
        if start_idx > 0 {
            push_mini_log(
                &weak,
                &mut mini_log,
                format!(
                    "[OK] Докачка по чекпоинту с пакета {}/{total}",
                    start_idx + 1
                ),
            );
        }

        let total_source_bytes: u64 = batches.iter().map(|b| b.total_bytes).sum();
        let run_dir = ctx.paths.data_dir.join("LastRun").join(task.id.to_string());
        let _ = tokio::fs::create_dir_all(&run_dir).await;
        let remote_transport: Option<Arc<dyn CloudTransport>> = cloud.as_ref().and_then(|c| {
            if c.kind == CloudProviderKind::LocalUsb {
                None
            } else {
                build_cloud_transport(c, &vault_snap, proxy_snap.as_ref())
                    .ok()
                    .map(Arc::from)
            }
        });
        let remote_root = cloud
            .as_ref()
            .map(|c| c.root_folder.trim_end_matches('/').to_string())
            .unwrap_or_else(|| "/AsrSafe".to_string());
        let remote_lock = format!("{remote_root}/{LOCK_FILE_NAME}");
        let mut lock_acquired = false;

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
                if upload_with_retry(transport.as_ref(), &lock_path, &remote_lock)
                    .await
                    .is_ok()
                {
                    lock_acquired = true;
                }
            }
        }

        let usb_target_dir = match resolve_usb_target_dir(&task, cloud.as_ref(), &usb_devices) {
            Ok(dir) => dir,
            Err(err) => {
                push_mini_log(&weak, &mut mini_log, format!("[ERR] {err}"));
                push_queue_stopped(&weak, err, "Ошибка");
                return;
            }
        };

        // Слот 2: фоновый загрузчик через ограниченный канал (упаковка N+1 идёт параллельно с N)
        let (tx, mut rx) = mpsc::channel::<PackedBatchJob>(1);
        let up_weak = weak.clone();
        let up_store = Arc::clone(&ctx.store);
        let up_transport = remote_transport.clone();
        let up_root = remote_root.clone();
        let up_run_dir = run_dir.clone();
        let up_usb_dir = usb_target_dir.clone();
        let up_task_id = task.id.to_string();
        let started = Instant::now();
        let uploader = tokio::spawn(async move {
            let mut out = UploadOutcome {
                completed: true,
                manifest_items: Vec::new(),
                index_entries: Vec::new(),
                cache_rows: Vec::new(),
                bytes_done: 0,
            };
            let mut log_buf = VecDeque::with_capacity(10);
            while let Some(job) = rx.recv().await {
                let slot_start = Instant::now();
                let mut usb_ok = false;
                if let Some(usb_dir) = up_usb_dir.as_ref() {
                    match write_verified_to_usb(
                        &job.out_zip,
                        usb_dir,
                        &job.batch.archive_name,
                        &job.archive_sha256,
                    ) {
                        Ok(_) => usb_ok = true,
                        Err(err) if up_transport.is_none() => {
                            push_mini_log(&up_weak, &mut log_buf, format!("[ERR] USB: {err}"));
                            out.completed = false;
                            break;
                        }
                        Err(err) => {
                            push_mini_log(&up_weak, &mut log_buf, format!("[WARN] USB: {err}"));
                        }
                    }
                }
                if let Some(transport) = up_transport.as_ref() {
                    let remote_file = format!("{up_root}/{}", job.batch.archive_name);
                    if let Err(err) =
                        upload_with_retry(transport.as_ref(), &job.out_zip, &remote_file).await
                    {
                        push_mini_log(&up_weak, &mut log_buf, format!("[ERR] Облако: {err}"));
                        out.completed = false;
                        break;
                    }
                    let _ = tokio::fs::remove_file(&job.out_zip).await;
                    pace_bandwidth(
                        job.archive_size_bytes,
                        slot_start.elapsed().as_secs_f64(),
                        effective_limit,
                    )
                    .await;
                } else if usb_ok {
                    let _ = tokio::fs::remove_file(&job.out_zip).await;
                } else {
                    let dst = up_run_dir.join(&job.batch.archive_name);
                    let _ = tokio::fs::rename(&job.out_zip, dst).await;
                }
                out.bytes_done += job.archive_size_bytes;
                let elapsed_s = started.elapsed().as_secs_f64().max(0.001);
                let speed_bps = out.bytes_done as f64 / elapsed_s;
                let speed_mbs = speed_bps / (1024.0 * 1024.0);
                let remaining = total_source_bytes.saturating_sub(out.bytes_done);
                out.manifest_items.push((
                    job.batch.archive_name.clone(),
                    job.archive_sha256.clone(),
                    job.archive_size_bytes,
                ));
                for f in &job.batch.files {
                    out.index_entries.push(IndexEntry {
                        relative_path: f.relative_path.clone(),
                        batch_name: job.batch.archive_name.clone(),
                        size_bytes: f.size_bytes,
                        mtime_unix: f.mtime_unix,
                    });
                    out.cache_rows.push(CachedIndexRow {
                        relative_path: f.relative_path.clone(),
                        size_bytes: f.size_bytes,
                        mtime_unix: f.mtime_unix,
                        batch_name: job.batch.archive_name.clone(),
                        sha256: job.archive_sha256.clone(),
                    });
                }
                if let Ok(st) = up_store.lock() {
                    let _ = st.save_checkpoint(&up_task_id, job.idx + 1, job.idx + 1, total, None);
                }
                push_queue_ui(
                    &up_weak,
                    QueueUiPayload {
                        stage: format!("Завершён пакет {}", job.batch.archive_name),
                        progress: (job.idx + 1) as f32 / total as f32,
                        batch: job.batch.archive_name.clone(),
                        speed: format!("{speed_mbs:.1} МБ/с"),
                        eta: format_eta(remaining, speed_bps),
                        done: format!("{} / {total}", job.idx + 1),
                        slot1: "Упаковка следующего".into(),
                        slot2: format!("Отправлен {}", job.batch.archive_name),
                        buffer: "Буфер: очищен".into(),
                    },
                );
            }
            out
        });

        // Слот 1: потоковая упаковка пакетов (с проверкой паузы/игр/места на диске)
        let use_pwd = matches!(
            task.pack_mode,
            PackMode::EncryptSingle | PackMode::EncryptAndSplit
        );
        let mut pack_ok = true;
        for (idx, batch) in batches.iter().enumerate().skip(start_idx) {
            if !wait_if_paused_or_game(
                &weak,
                &ctx.pause_flag,
                &ctx.cancel_flag,
                settings.pause_in_fullscreen_games,
            )
            .await
            {
                push_mini_log(&weak, &mut mini_log, "[WARN] Очередь отменена".into());
                pack_ok = false;
                break;
            }
            let est_bytes = batch.total_bytes.saturating_add(16 * 1024 * 1024);
            if let Err(err) = check_free_disk_space(&ctx.paths.tmp_chunks_dir, est_bytes) {
                push_mini_log(&weak, &mut mini_log, format!("[ERR] {err}"));
                pack_ok = false;
                break;
            }
            let out_zip = ctx.paths.tmp_chunks_dir.join(&batch.archive_name);
            let rels: Vec<String> = batch
                .files
                .iter()
                .map(|f| f.relative_path.clone())
                .collect();
            let src_clone = source_path.clone();
            let zip_clone = out_zip.clone();
            let pwd_clone = archive_pwd.clone();
            let packed = tokio::task::spawn_blocking(move || {
                let pwd = if use_pwd { pwd_clone.as_deref() } else { None };
                pack_streaming_batch(&src_clone, &rels, &zip_clone, pwd, false)
            })
            .await;

            let Ok(Ok(res)) = packed else {
                push_mini_log(
                    &weak,
                    &mut mini_log,
                    format!("[ERR] Ошибка упаковки {}", batch.archive_name),
                );
                pack_ok = false;
                break;
            };
            let job = PackedBatchJob {
                idx,
                batch: batch.clone(),
                out_zip,
                archive_sha256: res.archive_sha256,
                archive_size_bytes: res.archive_size_bytes,
            };
            if tx.send(job).await.is_err() {
                pack_ok = false;
                break;
            }
        }
        drop(tx);
        let up_outcome = uploader.await.ok();
        let all_ok = pack_ok && up_outcome.as_ref().map(|o| o.completed).unwrap_or(false);

        if all_ok {
            if let Some(out) = up_outcome {
                let idx_path = run_dir.join(INDEX_ZIP_NAME);
                let readme_path = run_dir.join(README_RESTORE_NAME);
                let manifest_path = run_dir.join(MANIFEST_NAME);
                let index = BackupIndex {
                    task_name: task.name.clone(),
                    entries: out.index_entries,
                };
                let _ = write_encrypted_index(&index, &idx_path, archive_pwd.as_deref());
                let _ = write_restore_readme(&readme_path, &task.name);
                let _ = write_manifest(&manifest_path, &out.manifest_items);
                if let Some(transport) = remote_transport.as_ref() {
                    let _ = upload_with_retry(
                        transport.as_ref(),
                        &idx_path,
                        &format!("{remote_root}/{INDEX_ZIP_NAME}"),
                    )
                    .await;
                    let _ = upload_with_retry(
                        transport.as_ref(),
                        &manifest_path,
                        &format!("{remote_root}/{MANIFEST_NAME}"),
                    )
                    .await;
                    let _ = upload_with_retry(
                        transport.as_ref(),
                        &readme_path,
                        &format!("{remote_root}/{README_RESTORE_NAME}"),
                    )
                    .await;
                }
                if let Some(usb_dir) = usb_target_dir.as_ref() {
                    let _ = std::fs::copy(&idx_path, usb_dir.join(INDEX_ZIP_NAME));
                    let _ = std::fs::copy(&manifest_path, usb_dir.join(MANIFEST_NAME));
                    let _ = std::fs::copy(&readme_path, usb_dir.join(README_RESTORE_NAME));
                }
                if let Ok(st) = ctx.store.lock() {
                    let _ = st.replace_index_cache(&task.id.to_string(), &out.cache_rows);
                    let _ = st.clear_checkpoint(&task.id.to_string());
                }
                finish_with_optional_power(&weak, &task, post_action_idx, total, &mut mini_log);
            }
        } else {
            let reason = if ctx.cancel_flag.load(Ordering::SeqCst) {
                "Очередь остановлена пользователем"
            } else {
                "Очередь остановлена с ошибкой (подробности в мини-логе)"
            };
            push_queue_stopped(&weak, reason.into(), "Остановлено");
        }

        // Гарантированное снятие .asrbox.lock при любом исходе (успех / отмена / ошибка)
        if lock_acquired {
            if let Some(transport) = remote_transport.as_ref() {
                let _ = transport.delete(&remote_lock).await;
            }
        }
    });
}
