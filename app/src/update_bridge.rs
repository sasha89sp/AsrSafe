//! Мост двухшагового безопасного самообновления через GitHub Releases:
//! тихая проверка при старте (+2.5с), ручная проверка, канал пререлизов,
//! потоковая загрузка с обязательным `checksums.txt` и применение только по клику.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::{ComponentHandle, Weak};

use asrsafe_infra::updater::{
    check_github_release_with_channel, download_verified_update, is_prerelease_version,
    normalize_github_repo, ReleaseAsset, UpdateCheckResult,
};
use asrsafe_infra::updater_apply::{apply_downloaded_update, ApplyOutcome};

use crate::backup_bridge::run_full_backup_blocking;
use crate::workers::{app_version, AppContext};
use crate::MainWindow;

#[derive(Debug, Default)]
pub struct UpdateState {
    pub latest_version: Option<String>,
    pub pending_asset: Option<ReleaseAsset>,
    pub pending_checksums: Option<ReleaseAsset>,
    pub downloaded_path: Option<PathBuf>,
}

pub fn load_update_settings_to_ui(ui: &MainWindow, ctx: &AppContext) {
    let current = app_version();
    let default_pre = is_prerelease_version(current);
    if let Ok(store) = ctx.store.lock() {
        if let Ok(ver) = store.load_settings(&ctx.device_id) {
            ui.set_update_repo_input(ver.value.update_repo.clone().into());
            ui.set_update_include_pre(ver.value.update_include_prereleases || default_pre);
            return;
        }
    }
    ui.set_update_repo_input("sasha89sp/AsrSafe".into());
    ui.set_update_include_pre(default_pre);
}

/// Тихая фоновая проверка через ~2.5 с после запуска (не блокирует старт).
pub fn spawn_startup_update_check(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let state = Arc::new(Mutex::new(UpdateState::default()));
    spawn_startup_update_check_with_state(weak, ctx, state);
}

pub fn spawn_startup_update_check_with_state(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    state: Arc<Mutex<UpdateState>>,
) {
    let runtime = Arc::clone(&ctx.runtime);
    runtime.spawn(async move {
        tokio::time::sleep(Duration::from_millis(2500)).await;
        perform_update_check(weak, ctx, state, true).await;
    });
}

async fn perform_update_check(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    state: Arc<Mutex<UpdateState>>,
    silent: bool,
) {
    let current = app_version().to_string();
    let (repo_raw, inc_pre) = ctx
        .store
        .lock()
        .ok()
        .and_then(|s| s.load_settings(&ctx.device_id).ok())
        .map(|v| {
            (
                v.value.update_repo,
                v.value.update_include_prereleases || is_prerelease_version(&current),
            )
        })
        .unwrap_or_else(|| ("sasha89sp/AsrSafe".into(), is_prerelease_version(&current)));

    let proxy_cfg = ctx.proxy.lock().ok().and_then(|p| p.clone());
    let res = check_github_release_with_channel(
        &repo_raw,
        &current,
        inc_pre,
        std::env::consts::OS,
        std::env::consts::ARCH,
        proxy_cfg.as_ref(),
    )
    .await;

    let (status, toast, can_download) = match res {
        Ok(UpdateCheckResult::Disabled) => (
            "Автопроверка обновлений отключена (укажите owner/repo).".to_string(),
            None,
            false,
        ),
        Ok(UpdateCheckResult::UpToDate { current_version }) => {
            let msg = format!("Установлена актуальная версия: v{current_version}");
            (msg, None, false)
        }
        Ok(UpdateCheckResult::UpdateAvailable {
            latest_version,
            prerelease,
            asset,
            checksums_asset,
            ..
        }) => {
            let ch = if prerelease { " (пререлиз)" } else { "" };
            let ready = asset.is_some() && checksums_asset.is_some();
            let note = if ready {
                format!(
                    "Доступно обновление {latest_version}{ch}. Нажмите «Скачать обновление»."
                )
            } else if asset.is_some() {
                format!(
                    "Найдена {latest_version}{ch}, но в релизе нет checksums.txt (отмена загрузки)."
                )
            } else {
                format!(
                    "Найдена {latest_version}{ch}, но пакет для вашей ОС/архитектуры отсутствует."
                )
            };
            if let Ok(mut g) = state.lock() {
                g.latest_version = Some(latest_version.clone());
                g.pending_asset = asset;
                g.pending_checksums = checksums_asset;
                g.downloaded_path = None;
            }
            (
                note,
                Some(format!("Доступно обновление AsrSafe {latest_version}{ch}")),
                ready,
            )
        }
        Err(err) => {
            tracing::warn!(
                target: "asrsafe::updater",
                error = %err,
                "Проверка обновлений не удалась"
            );
            let msg = if silent {
                String::new()
            } else {
                format!("Не удалось проверить обновления: {err}")
            };
            (msg, None, false)
        }
    };

    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            if !status.is_empty() {
                ui.set_update_status(status.into());
            }
            if !silent || can_download {
                ui.set_update_can_download(can_download);
                ui.set_update_ready_to_apply(false);
            }
            if let Some(t) = toast {
                ui.set_toast_text(t.into());
            }
        }
    });
}

pub fn bind_updates(ui: &MainWindow, ctx: Arc<AppContext>) {
    load_update_settings_to_ui(ui, &ctx);
    let state = Arc::new(Mutex::new(UpdateState::default()));

    // Тихая фоновая проверка при старте (+2.5 с)
    spawn_startup_update_check_with_state(ui.as_weak(), Arc::clone(&ctx), Arc::clone(&state));

    // Сохранение репозитория и канала пререлизов
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_save_update_settings(move || {
            let Some(win) = weak.upgrade() else { return };
            let raw = win.get_update_repo_input().to_string();
            let normalized = match normalize_github_repo(&raw) {
                Ok(Some((o, r))) => format!("{o}/{r}"),
                Ok(None) => String::new(),
                Err(e) => {
                    win.set_toast_text(e.to_string().into());
                    return;
                }
            };
            let inc_pre = win.get_update_include_pre();
            let msg = if let Ok(store) = c.store.lock() {
                match store.load_settings(&c.device_id) {
                    Ok(mut ver) => {
                        let mut next = ver.value.clone();
                        next.update_repo = normalized.clone();
                        next.update_include_prereleases = inc_pre;
                        ver.update(next, &c.device_id);
                        match store.save_settings(&ver) {
                            Ok(()) => {
                                let _ = asrsafe_infra::full_backup::save_settings_json_atomic(
                                    &c.paths.data_dir.join("settings.json"),
                                    &ver.value,
                                );
                                win.set_revision_counter(ver.revision_counter as i32);
                                win.set_update_repo_input(normalized.into());
                                format!(
                                    "Настройки обновлений сохранены (rev #{})",
                                    ver.revision_counter
                                )
                            }
                            Err(e) => format!("Ошибка сохранения: {e}"),
                        }
                    }
                    Err(e) => format!("Ошибка чтения настроек: {e}"),
                }
            } else {
                "SQLite занята".to_string()
            };
            win.set_toast_text(msg.into());
        });
    }

    // Ручная проверка
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let st = Arc::clone(&state);
        ui.on_check_updates(move || {
            let w = weak.clone();
            let ctx2 = Arc::clone(&c);
            let st2 = Arc::clone(&st);
            c.runtime.spawn(async move {
                perform_update_check(w, ctx2, st2, false).await;
            });
        });
    }

    // Шаг 1: Скачивание и потоковая проверка SHA-256
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let st = Arc::clone(&state);
        ui.on_download_update(move || {
            let Some(win) = weak.upgrade() else { return };
            let (asset_opt, chk_opt) = st
                .lock()
                .map(|g| (g.pending_asset.clone(), g.pending_checksums.clone()))
                .unwrap_or((None, None));
            let Some(asset) = asset_opt else {
                win.set_update_status("Сначала выполните проверку обновлений.".into());
                return;
            };
            win.set_update_status("Скачивание и проверка SHA-256…".into());
            win.set_update_progress(0.0);

            let w = weak.clone();
            let ctx2 = Arc::clone(&c);
            let st2 = Arc::clone(&st);
            let updates_dir = c.paths.updates_dir.clone();
            let current = app_version().to_string();
            c.runtime.spawn(async move {
                let proxy_cfg = ctx2.proxy.lock().ok().and_then(|p| p.clone());
                let w_prog = w.clone();
                let res = download_verified_update(
                    &asset,
                    chk_opt.as_ref(),
                    &updates_dir,
                    &current,
                    proxy_cfg.as_ref(),
                    move |done, total| {
                        let frac = if total > 0 {
                            (done as f32 / total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let w2 = w_prog.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w2.upgrade() {
                                u.set_update_progress(frac);
                            }
                        });
                    },
                )
                .await;

                match res {
                    Ok(path) => {
                        let name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("update")
                            .to_string();
                        if let Ok(mut g) = st2.lock() {
                            g.downloaded_path = Some(path);
                        }
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w.upgrade() {
                                u.set_update_progress(1.0);
                                u.set_update_can_download(false);
                                u.set_update_ready_to_apply(true);
                                u.set_update_status(
                                    format!("SHA-256 подтверждён: {name}. Готово к применению.")
                                        .into(),
                                );
                                u.set_toast_text("Обновление проверено — можно применить".into());
                            }
                        });
                    }
                    Err(err) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(u) = w.upgrade() {
                                u.set_update_progress(0.0);
                                u.set_update_status(format!("Ошибка загрузки: {err}").into());
                                u.set_toast_text("Загрузка обновления отменена".into());
                            }
                        });
                    }
                }
            });
        });
    }

    // Шаг 2: Применить обновление (только по явному клику!)
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let st = Arc::clone(&state);
        ui.on_apply_update(move || {
            let Some(win) = weak.upgrade() else { return };
            let path_opt = st.lock().ok().and_then(|g| g.downloaded_path.clone());
            let Some(downloaded) = path_opt else {
                win.set_update_status("Нет скачанного файла обновления.".into());
                return;
            };
            win.set_update_status("Создание защитного бэкапа и подготовка перезапуска…".into());
            c.cancel_flag.store(true, Ordering::SeqCst);
            c.pause_flag.store(false, Ordering::SeqCst);

            let w = weak.clone();
            let ctx2 = Arc::clone(&c);
            c.runtime.spawn(async move {
                // 1. Полный локальный бэкап перед заменой бинарника
                let _ = run_full_backup_blocking(Arc::clone(&ctx2)).await;

                // 2. Атомарная запись settings.json и сброс WAL SQLite
                let checkpoint_err = tokio::task::spawn_blocking({
                    let ctx3 = Arc::clone(&ctx2);
                    move || {
                        let Ok(store) = ctx3.store.lock() else {
                            return Some("SQLite занята".to_string());
                        };
                        if let Ok(ver) = store.load_settings(&ctx3.device_id) {
                            let _ = asrsafe_infra::full_backup::save_settings_json_atomic(
                                &ctx3.paths.data_dir.join("settings.json"),
                                &ver.value,
                            );
                        }
                        store.wal_checkpoint_truncate().err().map(|e| e.to_string())
                    }
                })
                .await
                .ok()
                .flatten();

                if let Some(err) = checkpoint_err {
                    tracing::warn!(target: "asrsafe::updater", error = %err, "WAL checkpoint");
                }

                // 3. Применение обновления по правилам ОС
                let applied =
                    tokio::task::spawn_blocking(move || apply_downloaded_update(&downloaded))
                        .await;

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        match applied {
                            Ok(Ok(ApplyOutcome::RestartRequired { message })) => {
                                u.set_update_status(message.into());
                                let _ = slint::quit_event_loop();
                            }
                            Ok(Ok(ApplyOutcome::ManualInstallRequired { message, file_path })) => {
                                if cfg!(target_os = "android") {
                                    match asrsafe_platform::request_apk_install(
                                        std::path::Path::new(&file_path),
                                    ) {
                                        Ok(()) => {
                                            u.set_update_status(
                                                "APK передан системному установщику Android."
                                                    .into(),
                                            );
                                            u.set_toast_text("Открыт установщик APK".into());
                                        }
                                        Err(err) => {
                                            u.set_update_status(
                                                format!("{message}\n({err})").into(),
                                            );
                                            u.set_toast_text(
                                                "Требуется ручная установка APK".into(),
                                            );
                                        }
                                    }
                                } else {
                                    u.set_update_status(message.into());
                                    u.set_toast_text("Требуется ручная установка пакета".into());
                                }
                            }
                            Ok(Err(e)) => {
                                u.set_update_status(format!("Ошибка применения: {e}").into());
                                u.set_toast_text("Обновление не применено (выполнен откат)".into());
                            }
                            Err(e) => {
                                u.set_update_status(format!("Сбой потока обновления: {e}").into());
                            }
                        }
                    }
                });
            });
        });
    }

    // Кнопка «Открыть папку обновлений»
    {
        let weak = ui.as_weak();
        let dir = ctx.paths.updates_dir.clone();
        ui.on_open_updates_folder(move || {
            let msg = match asrsafe_platform::open_folder_in_file_manager(&dir) {
                Ok(()) => "Папка обновлений открыта".to_string(),
                Err(e) => e,
            };
            if let Some(win) = weak.upgrade() {
                win.set_toast_text(msg.into());
            }
        });
    }
}
