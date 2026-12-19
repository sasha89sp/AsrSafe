//! Колбэки модального окна добавления/редактирования задач резервного копирования.

use std::sync::{Arc, Mutex};

use slint::ComponentHandle;
use uuid::Uuid;

use asrsafe_core::{
    BackupStrategy, BackupTask, CloudAccount, CloudProviderKind, NetworkRoute, PackMode,
    PortablePath, UsbFallbackRule,
};

use crate::crud_bridge::{cloud_kind_label, refresh_crud_views, CrudSelectionState};
use crate::workers::AppContext;
use crate::MainWindow;

pub(crate) fn pack_mode_from_idx(idx: i32) -> PackMode {
    match idx {
        0 => PackMode::Direct,
        1 => PackMode::EncryptSingle,
        _ => PackMode::EncryptAndSplit,
    }
}

pub(crate) fn pack_mode_to_idx(mode: PackMode) -> i32 {
    match mode {
        PackMode::Direct => 0,
        PackMode::EncryptSingle => 1,
        PackMode::EncryptAndSplit => 2,
    }
}

pub(crate) fn pack_label(mode: PackMode, split_mb: u32) -> String {
    match mode {
        PackMode::Direct => "Direct".to_string(),
        PackMode::EncryptSingle => "AES Single".to_string(),
        PackMode::EncryptAndSplit => format!("Split {split_mb}МБ"),
    }
}

fn update_target_cloud_label(ui: &MainWindow, ctx: &Arc<AppContext>, target_id: Option<Uuid>) {
    let label = ctx
        .store
        .lock()
        .ok()
        .and_then(|s| s.list_clouds().ok())
        .and_then(|list| {
            list.into_iter()
                .find(|c| Some(c.id) == target_id)
                .map(|c| format!("{} ({})", c.name, cloud_kind_label(c.kind)))
        })
        .unwrap_or_else(|| "Не выбрано (локально)".to_string());
    ui.set_task_target_cloud_label(label.into());
}

pub fn bind_task_modal_callbacks(
    ui: &MainWindow,
    ctx: Arc<AppContext>,
    sel: Arc<Mutex<CrudSelectionState>>,
) {
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_open_new_task(move || {
            let Some(win) = weak.upgrade() else { return };
            let default_cloud = c
                .store
                .lock()
                .ok()
                .and_then(|st| st.list_clouds().ok())
                .and_then(|l| l.first().map(|x| x.id));
            if let Ok(mut g) = s.lock() {
                g.editing_new_task = true;
                g.active_task_id = None;
                g.task_target_cloud_id = default_cloud;
            }
            update_target_cloud_label(&win, &c, default_cloud);
            win.set_task_modal_is_new(true);
            win.set_task_name_input("".into());
            win.set_task_source_input("".into());
            win.set_task_pack_idx(2);
            win.set_task_strategy_idx(0);
            win.set_task_split_mb_input("3800".into());
            win.set_task_rotation_pct_input("50".into());
            win.set_task_limit_mb_input("0".into());
            win.set_task_usb_fallback(true);
            win.set_task_modal_open(true);
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_edit_task(move |id_str| {
            let Some(win) = weak.upgrade() else { return };
            let Ok(id) = Uuid::parse_str(id_str.as_str()) else {
                return;
            };
            let found = c
                .store
                .lock()
                .ok()
                .and_then(|st| st.list_tasks().ok())
                .and_then(|l| l.into_iter().find(|t| t.id == id));
            let Some(t) = found else { return };
            if let Ok(mut g) = s.lock() {
                g.editing_new_task = false;
                g.active_task_id = Some(id);
                g.task_target_cloud_id = Some(t.target_cloud_id);
            }
            update_target_cloud_label(&win, &c, Some(t.target_cloud_id));
            win.set_task_modal_is_new(false);
            win.set_task_name_input(t.name.into());
            win.set_task_source_input(t.source.fallback_display.into());
            win.set_task_pack_idx(pack_mode_to_idx(t.pack_mode));
            win.set_task_strategy_idx(match t.strategy {
                BackupStrategy::Incremental => 0,
                BackupStrategy::FullSnapshot => 1,
            });
            win.set_task_split_mb_input(t.split_size_mb.to_string().into());
            win.set_task_rotation_pct_input(t.rotation_guard_pct.to_string().into());
            win.set_task_limit_mb_input(t.upload_limit_mb_s.unwrap_or(0).to_string().into());
            win.set_task_usb_fallback(t.usb_fallback == UsbFallbackRule::WaitForUsb);
            win.set_task_modal_open(true);
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_browse_task_source(move || {
            let runtime = Arc::clone(&c.runtime);
            let w = weak.clone();
            runtime.spawn(async move {
                let picked = tokio::task::spawn_blocking(|| {
                    asrsafe_platform::pick_folder_dialog("Выберите папку для бэкапа")
                })
                .await
                .ok()
                .flatten();
                if let Some(path) = picked {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w.upgrade() {
                            win.set_task_source_input(path.into());
                        }
                    });
                }
            });
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_browse_task_target(move || {
            let runtime = Arc::clone(&c.runtime);
            let w = weak.clone();
            let c_task = Arc::clone(&c);
            let s_task = Arc::clone(&s);
            runtime.spawn(async move {
                let picked = tokio::task::spawn_blocking(|| {
                    asrsafe_platform::pick_folder_dialog("Выберите папку или USB для бэкапа")
                })
                .await
                .ok()
                .flatten();
                if let Some(path) = picked {
                    let target_id = if let Ok(store) = c_task.store.lock() {
                        let clouds = store.list_clouds().unwrap_or_default();
                        if let Some(existing) = clouds.iter().find(|cl| {
                            cl.kind == CloudProviderKind::LocalUsb
                                && (cl.root_folder == path || cl.endpoint_url == path)
                        }) {
                            existing.id
                        } else {
                            let folder_name = std::path::Path::new(&path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("Папка");
                            let new_id = Uuid::new_v4();
                            let new_acc = CloudAccount {
                                id: new_id,
                                name: format!("USB ({folder_name})"),
                                kind: CloudProviderKind::LocalUsb,
                                endpoint_url: path.clone(),
                                root_folder: path.clone(),
                                quota_total_bytes: 0,
                                quota_used_bytes: 0,
                                route: NetworkRoute::Direct,
                                enabled: true,
                            };
                            let _ = store.upsert_cloud(&new_acc);
                            new_id
                        }
                    } else {
                        Uuid::nil()
                    };

                    let c_ui = Arc::clone(&c_task);
                    let s_ui = Arc::clone(&s_task);
                    let p = path.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w.upgrade() {
                            if let Ok(mut g) = s_ui.lock() {
                                g.task_target_cloud_id = Some(target_id);
                                refresh_crud_views(&win, &c_ui, &mut g);
                            }
                            update_target_cloud_label(&win, &c_ui, Some(target_id));
                            win.set_toast_text(format!("Целевое хранилище: {p}").into());
                        }
                    });
                }
            });
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_cycle_task_target_cloud(move || {
            let Some(win) = weak.upgrade() else { return };
            let list = c
                .store
                .lock()
                .ok()
                .and_then(|st| st.list_clouds().ok())
                .unwrap_or_default();
            if list.is_empty() {
                update_target_cloud_label(&win, &c, None);
                win.set_toast_text(
                    "Нет добавленных хранилищ. Нажмите «Обзор» для выбора папки/USB или «+ Облако»"
                        .into(),
                );
                return;
            }
            let next = if let Ok(mut g) = s.lock() {
                let pos = list
                    .iter()
                    .position(|x| Some(x.id) == g.task_target_cloud_id)
                    .map(|i| (i + 1) % list.len())
                    .unwrap_or(0);
                let id = list[pos].id;
                g.task_target_cloud_id = Some(id);
                Some(id)
            } else {
                None
            };
            update_target_cloud_label(&win, &c, next);
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cycle_task_pack(move || {
            if let Some(win) = weak.upgrade() {
                win.set_task_pack_idx((win.get_task_pack_idx() + 1) % 3);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cycle_task_strategy(move || {
            if let Some(win) = weak.upgrade() {
                win.set_task_strategy_idx((win.get_task_strategy_idx() + 1) % 2);
            }
        });
    }
    bind_task_save_delete(ui, ctx, sel);
}

fn bind_task_save_delete(
    ui: &MainWindow,
    ctx: Arc<AppContext>,
    sel: Arc<Mutex<CrudSelectionState>>,
) {
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_save_task(move || {
            let Some(win) = weak.upgrade() else { return };
            let name = win.get_task_name_input().trim().to_string();
            let src_raw = win.get_task_source_input().trim().to_string();
            if name.is_empty() || src_raw.is_empty() {
                win.set_toast_text("Заполните название и путь папки задачи".into());
                return;
            }
            let (id, cloud_id) = s
                .lock()
                .ok()
                .map(|g| {
                    let tid = if g.editing_new_task {
                        Uuid::new_v4()
                    } else {
                        g.active_task_id.unwrap_or_else(Uuid::new_v4)
                    };
                    let cid = g.task_target_cloud_id.unwrap_or_else(Uuid::nil);
                    (tid, cid)
                })
                .unwrap_or_else(|| (Uuid::new_v4(), Uuid::nil()));
            let split_mb = win
                .get_task_split_mb_input()
                .trim()
                .parse::<u32>()
                .unwrap_or(3800)
                .clamp(100, 100_000);
            let rotation_pct = win
                .get_task_rotation_pct_input()
                .trim()
                .parse::<u8>()
                .unwrap_or(50)
                .clamp(5, 95);
            let limit_raw = win
                .get_task_limit_mb_input()
                .trim()
                .parse::<u32>()
                .unwrap_or(0);
            let env = c.paths.anchor_env();
            let task = BackupTask {
                id,
                name: name.clone(),
                source: PortablePath::encode(&src_raw, &env),
                target_cloud_id: cloud_id,
                usb_matcher: Some(Default::default()),
                usb_fallback: if win.get_task_usb_fallback() {
                    UsbFallbackRule::WaitForUsb
                } else {
                    UsbFallbackRule::UploadDirectToCloud
                },
                pack_mode: pack_mode_from_idx(win.get_task_pack_idx()),
                strategy: if win.get_task_strategy_idx() == 0 {
                    BackupStrategy::Incremental
                } else {
                    BackupStrategy::FullSnapshot
                },
                split_size_mb: split_mb,
                excludes: BackupTask::default_excludes(),
                rotation_guard_pct: rotation_pct,
                upload_limit_mb_s: (limit_raw > 0).then_some(limit_raw),
                enabled: true,
            };
            if let Ok(store) = c.store.lock() {
                if let Err(err) = store.upsert_task(&task) {
                    win.set_toast_text(format!("Ошибка сохранения задачи: {err}").into());
                    return;
                }
            }
            win.set_task_modal_open(false);
            if let Ok(mut guard) = s.lock() {
                guard.active_task_id = Some(id);
                guard.editing_new_task = false;
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text(format!("Задача «{name}» сохранена").into());
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_delete_task(move || {
            let Some(win) = weak.upgrade() else { return };
            let target = s.lock().ok().and_then(|g| g.active_task_id);
            let Some(id) = target else { return };
            if let Ok(store) = c.store.lock() {
                let _ = store.delete_task(id);
            }
            win.set_task_modal_open(false);
            if let Ok(mut guard) = s.lock() {
                guard.active_task_id = None;
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text("Задача удалена из SQLite".into());
        });
    }
}
