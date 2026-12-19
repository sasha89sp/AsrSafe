//! Вспомогательные функции моста полного бэкапа:
//! список активных аккаунтов WebDAV, обновление меток UI, список локальных копий
//! и сохранение настроек бэкапа / режима `read-only` одновременно в SQLite и `settings.json`.

use std::sync::Arc;

use asrsafe_core::{BackupSchedule, CloudProviderKind};
use asrsafe_infra::full_backup::{list_local_backups, save_settings_json_atomic};
use asrsafe_platform::PlatformPaths;

use crate::workers::AppContext;
use crate::MainWindow;

pub fn enabled_webdav_clouds(ctx: &AppContext) -> Vec<(String, String)> {
    ctx.store
        .lock()
        .ok()
        .and_then(|st| st.list_clouds().ok())
        .map(|list| {
            list.into_iter()
                .filter(|c| c.kind == CloudProviderKind::WebDav && c.enabled)
                .map(|c| (c.id.to_string(), c.name))
                .collect()
        })
        .unwrap_or_default()
}

pub fn refresh_backup_webdav_label(ui: &MainWindow, ctx: &AppContext, selected_id: Option<&str>) {
    let list = enabled_webdav_clouds(ctx);
    let label = if list.is_empty() {
        "Нет аккаунта WebDAV".to_string()
    } else if let Some(sel) = selected_id {
        list.iter()
            .find(|(id, _)| id == sel)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| format!("Авто ({})", list[0].1))
    } else {
        format!("Авто ({})", list[0].1)
    };
    ui.set_backup_webdav_label(label.into());
}

pub fn refresh_backup_list_ui(ui: &MainWindow, paths: &PlatformPaths) {
    let list = list_local_backups(&paths.backups_dir);
    let summary = if list.is_empty() {
        "Локальных полных бэкапов пока нет.".to_string()
    } else {
        list.iter()
            .take(5)
            .map(|b| {
                format!(
                    "• {} (v{}, файлов: {})",
                    b.name, b.app_version, b.file_count
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    ui.set_backup_list_text(summary.into());
}

pub fn save_backup_prefs(win: &MainWindow, ctx: &AppContext) {
    let sched = match win.get_backup_schedule_idx() {
        1 => BackupSchedule::Daily,
        2 => BackupSchedule::Weekly,
        _ => BackupSchedule::Off,
    };
    let msg = if let Ok(store) = ctx.store.lock() {
        match store.load_settings(&ctx.device_id) {
            Ok(mut ver) => {
                let mut next = ver.value.clone();
                next.backup_schedule = sched;
                next.backup_include_secrets = win.get_backup_include_secrets();
                next.backup_include_binary = win.get_backup_include_binary();
                next.backup_include_github_source = win.get_backup_include_source();
                next.backup_upload_webdav = win.get_backup_upload_webdav();
                next.read_only_mode = win.get_read_only_mode();
                ver.update(next, &ctx.device_id);
                if store.save_settings(&ver).is_ok() {
                    let _ = save_settings_json_atomic(
                        &ctx.paths.data_dir.join("settings.json"),
                        &ver.value,
                    );
                    win.set_revision_counter(ver.revision_counter as i32);
                    format!("Параметры бэкапа сохранены (rev #{})", ver.revision_counter)
                } else {
                    "Ошибка сохранения параметров бэкапа".to_string()
                }
            }
            Err(e) => format!("Ошибка чтения настроек: {e}"),
        }
    } else {
        "SQLite занята".to_string()
    };
    win.set_toast_text(msg.into());
}

pub fn cycle_webdav_account(win: &MainWindow, ctx: &Arc<AppContext>) {
    let list = enabled_webdav_clouds(ctx);
    if list.is_empty() {
        refresh_backup_webdav_label(win, ctx, None);
        win.set_toast_text("Добавьте активный WebDAV на вкладке «Задачи и Облака»".into());
        return;
    }
    let next_id: Option<String> = if let Ok(store) = ctx.store.lock() {
        if let Ok(mut ver) = store.load_settings(&ctx.device_id) {
            let cur_id = ver.value.backup_webdav_cloud_id.as_deref();
            let next = match cur_id {
                None => Some(list[0].0.clone()),
                Some(cid) => list
                    .iter()
                    .position(|(id, _)| id == cid)
                    .and_then(|idx| list.get(idx + 1).map(|(id, _)| id.clone())),
            };
            let mut next_s = ver.value.clone();
            next_s.backup_webdav_cloud_id = next.clone();
            ver.update(next_s, &ctx.device_id);
            if store.save_settings(&ver).is_ok() {
                let _ = save_settings_json_atomic(
                    &ctx.paths.data_dir.join("settings.json"),
                    &ver.value,
                );
                win.set_revision_counter(ver.revision_counter as i32);
            }
            next
        } else {
            None
        }
    } else {
        None
    };
    refresh_backup_webdav_label(win, ctx, next_id.as_deref());
    win.set_toast_text("Аккаунт WebDAV для бэкапа обновлён".into());
}
