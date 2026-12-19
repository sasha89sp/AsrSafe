//! Мост между `AppContext` и сгенерированным интерфейсом Slint `MainWindow`.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use slint::ComponentHandle;
use uuid::Uuid;

use asrsafe_core::StartupReport;
use asrsafe_infra::updater::EMBEDDED_CHANGELOG;

use crate::cloud_actions::spawn_terabox_recycle_clear;
use crate::crud_bridge::{bind_crud, CrudSelectionState};
use crate::explorer_actions::{
    spawn_explorer_list, spawn_explorer_mkdir, spawn_explorer_search, spawn_safe_restore,
};
use crate::network_bridge::bind_network_and_platform;
use crate::pipeline::spawn_backup_pipeline;
use crate::settings_bridge::load_and_bind_settings;
use crate::workers::{
    format_clean_changelog_preview, spawn_metrics_loop, trigger_archiver_selftest,
    trigger_log_viewer_refresh, trigger_network_selftest, trigger_redacted_log_export,
    trigger_sqlite_selftest, trigger_update_check, trigger_userdata_backup_before_update,
    AppContext,
};
use crate::MainWindow;

fn refresh_logs_from_ui(ui: &MainWindow, ctx: Arc<AppContext>) {
    let weak = ui.as_weak();
    let lvl = ui.get_log_filter_idx();
    let cat = ui.get_log_cat_idx();
    let q = ui.get_log_search_input().to_string();
    trigger_log_viewer_refresh(weak, ctx, lvl, cat, q);
}

pub fn bind_ui(ui: &MainWindow, ctx: Arc<AppContext>, startup_report: &StartupReport) {
    let caps = asrsafe_platform::capabilities();
    ui.set_os_name(caps.os_name.into());
    ui.set_is_windows(caps.is_windows);
    ui.set_is_android(caps.is_android);
    ui.set_data_dir(ctx.paths.data_dir.to_string_lossy().to_string().into());
    ui.set_startup_log(startup_report.format_log().into());
    ui.set_changelog_preview(format_clean_changelog_preview(EMBEDDED_CHANGELOG).into());

    load_and_bind_settings(ui, Arc::clone(&ctx));
    refresh_usb_status(ui);

    let sel = Arc::new(Mutex::new(CrudSelectionState::default()));
    bind_crud(ui, Arc::clone(&ctx), Arc::clone(&sel));

    // Автозагрузка живого журнала при старте
    refresh_logs_from_ui(ui, Arc::clone(&ctx));

    bind_diag_and_logs(ui, Arc::clone(&ctx));
    bind_queue_and_explorer(ui, Arc::clone(&ctx), sel);
    bind_network_and_platform(ui, Arc::clone(&ctx));

    crate::phone_backup::bind_phone_ui(ui, Arc::clone(&ctx));
    spawn_metrics_loop(ui.as_weak(), ctx);
}

fn bind_diag_and_logs(ui: &MainWindow, ctx: Arc<AppContext>) {
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_archiver(move || {
            trigger_archiver_selftest(weak.clone(), Arc::clone(&c));
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_sqlite(move || {
            trigger_sqlite_selftest(weak.clone(), Arc::clone(&c));
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_run_selftest_network(move || {
            trigger_network_selftest(weak.clone(), Arc::clone(&c));
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_refresh_log_viewer(move || {
            if let Some(win) = weak.upgrade() {
                refresh_logs_from_ui(&win, Arc::clone(&c));
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_cycle_log_filter(move || {
            if let Some(win) = weak.upgrade() {
                win.set_log_filter_idx((win.get_log_filter_idx() + 1) % 3);
                refresh_logs_from_ui(&win, Arc::clone(&c));
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_set_log_category(move |cat| {
            if let Some(win) = weak.upgrade() {
                win.set_log_cat_idx(cat);
                refresh_logs_from_ui(&win, Arc::clone(&c));
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_copy_redacted_log(move || {
            trigger_redacted_log_export(weak.clone(), Arc::clone(&c));
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_check_updates(move || {
            trigger_update_check(weak.clone(), Arc::clone(&c));
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_backup_userdata(move || {
            trigger_userdata_backup_before_update(weak.clone(), Arc::clone(&c));
        });
    }
}

fn bind_queue_and_explorer(
    ui: &MainWindow,
    ctx: Arc<AppContext>,
    sel: Arc<Mutex<CrudSelectionState>>,
) {
    {
        let weak = ui.as_weak();
        ui.on_check_usb(move || {
            if let Some(window) = weak.upgrade() {
                refresh_usb_status(&window);
                window.set_toast_text("Проверка подключённых USB-накопителей завершена".into());
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_start_queue(move || {
            let Some(window) = weak.upgrade() else { return };
            let task_id = s.lock().ok().and_then(|g| g.active_task_id).or_else(|| {
                c.store
                    .lock()
                    .ok()
                    .and_then(|st| st.list_tasks().ok())
                    .and_then(|list| list.first().map(|t| t.id))
            });
            let Some(tid) = task_id else {
                window.set_queue_stage_text(
                    "Сначала добавьте задачу на вкладке «Задачи и Облака»".into(),
                );
                return;
            };
            spawn_backup_pipeline(
                weak.clone(),
                Arc::clone(&c),
                tid,
                window.get_post_action_idx(),
            );
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_run_task(move |id_str| {
            let Some(window) = weak.upgrade() else { return };
            let Ok(tid) = Uuid::parse_str(id_str.as_str()) else {
                return;
            };
            if let Ok(mut g) = s.lock() {
                g.active_task_id = Some(tid);
            }
            spawn_backup_pipeline(
                weak.clone(),
                Arc::clone(&c),
                tid,
                window.get_post_action_idx(),
            );
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_toggle_pause_queue(move || {
            let next = !c.pause_flag.load(Ordering::SeqCst);
            c.pause_flag.store(next, Ordering::SeqCst);
            if let Some(win) = weak.upgrade() {
                win.set_queue_paused(next);
                win.set_toast_text(
                    if next {
                        "Запрошена пауза очереди после текущего пакета"
                    } else {
                        "Очередь возобновлена"
                    }
                    .into(),
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_cancel_queue(move || {
            c.cancel_flag.store(true, Ordering::SeqCst);
            c.pause_flag.store(false, Ordering::SeqCst);
            if let Some(window) = weak.upgrade() {
                window.set_queue_stage_text("Запрошена остановка очереди...".into());
                window.set_toast_text("Остановка очереди".into());
            }
        });
    }
    {
        let c = Arc::clone(&ctx);
        ui.on_toggle_queue_mode(move |usb_mode| {
            c.queue_mode_usb.store(usb_mode, Ordering::Relaxed);
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_explorer_provider_changed(move |idx| {
            spawn_explorer_list(weak.clone(), Arc::clone(&c), idx, "/".to_string());
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_explorer_refresh(move || {
            if let Some(win) = weak.upgrade() {
                let p = win.get_explorer_current_path().to_string();
                spawn_explorer_list(
                    weak.clone(),
                    Arc::clone(&c),
                    win.get_explorer_provider_idx(),
                    p,
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_explorer_navigate_up(move || {
            if let Some(win) = weak.upgrade() {
                let cur = win.get_explorer_current_path().to_string();
                let parent = std::path::Path::new(&cur)
                    .parent()
                    .map(|p| p.to_string_lossy().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "/".to_string());
                spawn_explorer_list(
                    weak.clone(),
                    Arc::clone(&c),
                    win.get_explorer_provider_idx(),
                    parent,
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_explorer_open_row(move |path_str, is_dir| {
            let Some(win) = weak.upgrade() else { return };
            let path = path_str.to_string();
            if is_dir {
                spawn_explorer_list(
                    weak.clone(),
                    Arc::clone(&c),
                    win.get_explorer_provider_idx(),
                    path,
                );
            } else {
                if let Ok(mut g) = c.selected_restore_batch.lock() {
                    *g = Some(path.clone());
                }
                let label = std::path::Path::new(&path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&path)
                    .to_string();
                win.set_explorer_selected_batch(label.clone().into());
                win.set_toast_text(format!("Выбран файл для восстановления: {label}").into());
                spawn_explorer_list(
                    weak.clone(),
                    Arc::clone(&c),
                    win.get_explorer_provider_idx(),
                    win.get_explorer_current_path().to_string(),
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_explorer_create_folder(move |name| {
            if let Some(win) = weak.upgrade() {
                spawn_explorer_mkdir(
                    weak.clone(),
                    Arc::clone(&c),
                    win.get_explorer_provider_idx(),
                    win.get_explorer_current_path().to_string(),
                    name.to_string(),
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_search_index(move |query| {
            spawn_explorer_search(weak.clone(), Arc::clone(&c), query.to_string());
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_trigger_safe_restore(move || {
            if let Some(window) = weak.upgrade() {
                spawn_safe_restore(
                    weak.clone(),
                    Arc::clone(&c),
                    window.get_explorer_restore_to_new(),
                    window.get_explorer_apply_inc(),
                );
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_clear_terabox_recycle(move || {
            spawn_terabox_recycle_clear(weak.clone(), Arc::clone(&c));
        });
    }
}

fn refresh_usb_status(ui: &MainWindow) {
    let devices = asrsafe_platform::scan_usb_targets(".asrbox_target");
    if let Some(first) = devices.first() {
        ui.set_usb_connected(true);
        ui.set_usb_status_text(format!("{} ({})", first.volume_label, first.mount_path).into());
    } else {
        ui.set_usb_connected(false);
        ui.set_usb_status_text("Ожидание USB".into());
    }
}
