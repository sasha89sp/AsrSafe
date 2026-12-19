//! Мост полного портативного бэкапа, защитных копий `pre_upgrade_*`, ротации (5 / 3),
//! расписания, скачивания исходников GitHub, отложенного восстановления БД и WebDAV.

use std::sync::Arc;

use chrono::Utc;
use slint::{ComponentHandle, Weak};

use asrsafe_core::{BackupSchedule, CloudProviderKind};
use asrsafe_infra::full_backup::{
    check_free_disk_space, create_full_backup, create_pre_upgrade_backup, is_scheduled_backup_due,
    is_version_upgrade, list_local_backups, load_settings_json, record_source_archive_in_manifest,
    restore_full_backup, save_settings_json_atomic, upload_backup_dir_to_cloud, FullBackupOptions,
    RestoreBackupPaths,
};
use asrsafe_infra::github_source::download_github_source_zip;
use asrsafe_platform::PlatformPaths;

use crate::backup_helpers::{
    cycle_webdav_account, refresh_backup_list_ui, refresh_backup_webdav_label, save_backup_prefs,
};
use crate::cloud_actions::build_cloud_transport;
use crate::workers::{app_version, AppContext, GITHUB_OWNER, GITHUB_REPO};
use crate::MainWindow;

/// Выполняет `pre_upgrade_<prev>_to_<curr>_<ts>/` ДО запуска миграции SQLite.
pub fn run_pre_upgrade_if_needed(paths: &PlatformPaths) {
    let settings_file = paths.data_dir.join("settings.json");
    let prev_opt = load_settings_json(&settings_file).and_then(|s| s.last_known_app_version);

    let curr = app_version();
    if let Some(prev) = prev_opt {
        if is_version_upgrade(&prev, curr) {
            if let Err(err) = create_pre_upgrade_backup(
                &paths.data_dir,
                &paths.backups_dir,
                &paths.db_path,
                &paths.vault_path,
                &prev,
                curr,
            ) {
                tracing::warn!(
                    target: "asrsafe::backup",
                    error = %err,
                    "Не удалось создать pre_upgrade копию"
                );
            }
        }
    }
}

pub fn load_backup_settings_to_ui(ui: &MainWindow, ctx: &AppContext) {
    let curr = app_version().to_string();
    if let Ok(store) = ctx.store.lock() {
        if let Ok(mut ver) = store.load_settings(&ctx.device_id) {
            let s = &ver.value;
            ui.set_backup_schedule_idx(match s.backup_schedule {
                BackupSchedule::Off => 0,
                BackupSchedule::Daily => 1,
                BackupSchedule::Weekly => 2,
            });
            ui.set_backup_include_secrets(s.backup_include_secrets);
            ui.set_backup_include_binary(s.backup_include_binary);
            ui.set_backup_include_source(s.backup_include_github_source);
            ui.set_backup_upload_webdav(s.backup_upload_webdav);
            ui.set_read_only_mode(s.read_only_mode);
            let selected_id = s.backup_webdav_cloud_id.clone();

            if s.last_known_app_version.as_deref() != Some(curr.as_str()) {
                let mut next = s.clone();
                next.last_known_app_version = Some(curr);
                ver.update(next, &ctx.device_id);
                let _ = store.save_settings(&ver);
                let _ = save_settings_json_atomic(
                    &ctx.paths.data_dir.join("settings.json"),
                    &ver.value,
                );
            }
            drop(store);
            refresh_backup_webdav_label(ui, ctx, selected_id.as_deref());
        }
    }
    refresh_backup_list_ui(ui, &ctx.paths);
}

/// Запускает полный бэкап (проверка места + VACUUM INTO + settings.json + GitHub + WebDAV).
pub async fn run_full_backup_blocking(ctx: Arc<AppContext>) -> Result<String, String> {
    let (settings, rev_info) = {
        let store = ctx.store.lock().map_err(|_| "SQLite занята".to_string())?;
        let ver = store
            .load_settings(&ctx.device_id)
            .map_err(|e| e.to_string())?;
        (ver.value.clone(), ver)
    };

    let ctx_b = Arc::clone(&ctx);
    let settings_b = settings.clone();
    let (backup_dir, mut manifest) = tokio::task::spawn_blocking(move || {
        let min_bytes = if settings_b.backup_include_binary {
            80 * 1024 * 1024
        } else {
            16 * 1024 * 1024
        };
        check_free_disk_space(&ctx_b.paths.backups_dir, min_bytes).map_err(|e| e.to_string())?;
        let store = ctx_b
            .store
            .lock()
            .map_err(|_| "SQLite занята".to_string())?;
        create_full_backup(
            &store,
            &ctx_b.paths.data_dir,
            &ctx_b.paths.backups_dir,
            &ctx_b.paths.vault_path,
            &settings_b,
            &FullBackupOptions {
                app_version: app_version().to_string(),
                include_secrets: settings_b.backup_include_secrets,
                include_binary: settings_b.backup_include_binary,
            },
        )
        .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    let source_note = if settings.backup_include_github_source {
        let proxy_cfg = ctx.proxy.lock().ok().and_then(|p| p.clone());
        let default_repo = format!("{GITHUB_OWNER}/{GITHUB_REPO}");
        match download_github_source_zip(
            &settings.update_repo,
            &default_repo,
            "AsrSafe",
            &backup_dir,
            proxy_cfg.as_ref(),
        )
        .await
        {
            Ok(src) => {
                let _ =
                    record_source_archive_in_manifest(&backup_dir, &mut manifest, &src.file_name);
                format!(
                    "исходники GitHub: OK ({}, {:.1} КБ)",
                    src.branch,
                    src.bytes as f64 / 1024.0
                )
            }
            Err(warn_msg) => warn_msg,
        }
    } else {
        "исходники GitHub: выкл".to_string()
    };

    let webdav_note = if settings.backup_upload_webdav {
        let preferred = settings.backup_webdav_cloud_id.as_deref();
        let cloud_opt = ctx.store.lock().ok().and_then(|st| {
            st.list_clouds().ok().and_then(|list| {
                let enabled: Vec<_> = list
                    .into_iter()
                    .filter(|c| c.kind == CloudProviderKind::WebDav && c.enabled)
                    .collect();
                preferred
                    .and_then(|id| enabled.iter().find(|c| c.id.to_string() == id).cloned())
                    .or_else(|| enabled.into_iter().next())
            })
        });
        match cloud_opt {
            Some(cloud) => {
                let vault_snap = ctx.vault.lock().map(|v| v.clone()).unwrap_or_default();
                let proxy_cfg = ctx.proxy.lock().ok().and_then(|p| p.clone());
                match build_cloud_transport(&cloud, &vault_snap, proxy_cfg.as_ref()) {
                    Ok(transport) => {
                        match upload_backup_dir_to_cloud(
                            transport.as_ref(),
                            &backup_dir,
                            &cloud.root_folder,
                        )
                        .await
                        {
                            Ok(n) => format!("WebDAV: выгружено {n} файлов"),
                            Err(e) => format!("WebDAV: ошибка ({e})"),
                        }
                    }
                    Err(e) => format!("WebDAV: {e}"),
                }
            }
            None => "WebDAV: активный аккаунт не найден".to_string(),
        }
    } else {
        "WebDAV: выкл".to_string()
    };

    if let Ok(store) = ctx.store.lock() {
        let mut next_ver = rev_info;
        let mut next_s = next_ver.value.clone();
        next_s.last_backup_at = Some(Utc::now().to_rfc3339());
        next_ver.update(next_s, &ctx.device_id);
        let _ = store.save_settings(&next_ver);
        let _ =
            save_settings_json_atomic(&ctx.paths.data_dir.join("settings.json"), &next_ver.value);
    }

    let name = backup_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("backup");
    Ok(format!(
        "Бэкап {name} создан • {source_note} • {webdav_note}"
    ))
}

pub fn spawn_scheduled_backup_if_due(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let due = ctx
        .store
        .lock()
        .ok()
        .and_then(|s| s.load_settings(&ctx.device_id).ok())
        .map(|v| {
            is_scheduled_backup_due(
                v.value.backup_schedule,
                v.value.last_backup_at.as_deref(),
                Utc::now(),
            )
        })
        .unwrap_or(false);
    if !due {
        return;
    }
    let runtime = Arc::clone(&ctx.runtime);
    runtime.spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        if let Ok(msg) = run_full_backup_blocking(Arc::clone(&ctx)).await {
            let paths = ctx.paths.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_backup_status_text(msg.clone().into());
                    ui.set_toast_text("Плановый полный бэкап завершён".into());
                    refresh_backup_list_ui(&ui, &paths);
                }
            });
        }
    });
}

pub fn bind_backups(ui: &MainWindow, ctx: Arc<AppContext>) {
    load_backup_settings_to_ui(ui, &ctx);
    spawn_scheduled_backup_if_due(ui.as_weak(), Arc::clone(&ctx));

    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_cycle_backup_schedule(move || {
            let Some(win) = weak.upgrade() else { return };
            let next_idx = (win.get_backup_schedule_idx() + 1) % 3;
            win.set_backup_schedule_idx(next_idx);
            save_backup_prefs(&win, &c);
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_cycle_backup_webdav(move || {
            if let Some(win) = weak.upgrade() {
                cycle_webdav_account(&win, &c);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_save_backup_settings(move || {
            if let Some(win) = weak.upgrade() {
                save_backup_prefs(&win, &c);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_backup_userdata(move || {
            let Some(win) = weak.upgrade() else { return };
            win.set_backup_status_text("Выполняется полный бэкап (VACUUM INTO)…".into());
            let w = weak.clone();
            let c2 = Arc::clone(&c);
            c.runtime.spawn(async move {
                let res = run_full_backup_blocking(Arc::clone(&c2)).await;
                let paths = c2.paths.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        match res {
                            Ok(msg) => {
                                u.set_backup_status_text(msg.clone().into());
                                u.set_toast_text("Полный бэкап создан".into());
                            }
                            Err(e) => {
                                u.set_backup_status_text(format!("Ошибка бэкапа: {e}").into());
                                u.set_toast_text("Не удалось создать полный бэкап".into());
                            }
                        }
                        refresh_backup_list_ui(&u, &paths);
                    }
                });
            });
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_restore_latest_backup(move || {
            let Some(win) = weak.upgrade() else { return };
            let backups = list_local_backups(&c.paths.backups_dir);
            let Some(latest) = backups.first() else {
                win.set_backup_status_text("Локальных копий для восстановления не найдено.".into());
                return;
            };
            let target_dir = latest.path.clone();
            let target_name = latest.name.clone();
            win.set_backup_status_text(
                format!("Проверка integrity и подготовка восстановления {target_name}…").into(),
            );
            let w = weak.clone();
            let c2 = Arc::clone(&c);
            let c_label = Arc::clone(&c);
            c.runtime.spawn(async move {
                let res = tokio::task::spawn_blocking(move || {
                    let store = c2.store.lock().map_err(|_| "SQLite занята".to_string())?;
                    let cur_s = store
                        .load_settings(&c2.device_id)
                        .map(|v| v.value)
                        .unwrap_or_default();
                    let paths = RestoreBackupPaths {
                        data_dir: &c2.paths.data_dir,
                        backups_dir: &c2.paths.backups_dir,
                        db_path: &c2.paths.db_path,
                        vault_path: &c2.paths.vault_path,
                    };
                    restore_full_backup(
                        &target_dir,
                        &store,
                        &paths,
                        &cur_s,
                        &c2.device_id,
                        app_version(),
                    )
                    .map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);

                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(u) = w.upgrade() {
                        match res {
                            Ok(Some(restored)) => {
                                u.set_update_repo_input(restored.update_repo.into());
                                u.set_update_include_pre(restored.update_include_prereleases);
                                u.set_backup_include_secrets(restored.backup_include_secrets);
                                u.set_backup_include_binary(restored.backup_include_binary);
                                u.set_backup_include_source(restored.backup_include_github_source);
                                u.set_backup_upload_webdav(restored.backup_upload_webdav);
                                u.set_read_only_mode(restored.read_only_mode);
                                refresh_backup_webdav_label(
                                    &u,
                                    &c_label,
                                    restored.backup_webdav_cloud_id.as_deref(),
                                );
                                u.set_backup_status_text(
                                    format!(
                                        "Восстановление из {target_name} подготовлено. \
                                         Перезапустите AsrSafe для безопасной замены SQLite."
                                    )
                                    .into(),
                                );
                                u.set_toast_text("Бэкап проверен — перезапустите AsrSafe".into());
                            }
                            Ok(None) => {
                                u.set_backup_status_text(
                                    format!(
                                        "База из {target_name} проверена и поставлена в замену. \
                                         Перезапустите AsrSafe."
                                    )
                                    .into(),
                                );
                            }
                            Err(e) => {
                                u.set_backup_status_text(
                                    format!("Ошибка восстановления: {e}").into(),
                                );
                            }
                        }
                    }
                });
            });
        });
    }
    {
        let weak = ui.as_weak();
        let dir = ctx.paths.backups_dir.clone();
        ui.on_open_backups_folder(move || {
            let msg = match asrsafe_platform::open_folder_in_file_manager(&dir) {
                Ok(()) => "Папка бэкапов открыта".to_string(),
                Err(e) => e,
            };
            if let Some(win) = weak.upgrade() {
                win.set_toast_text(msg.into());
            }
        });
    }
}
