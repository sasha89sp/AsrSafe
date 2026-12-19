use std::rc::Rc;
use std::sync::{Arc, Mutex};
use slint::{ComponentHandle, ModelRc, VecModel};
use uuid::Uuid;
use asrsafe_core::{
    BackupStrategy, CloudAccount, CloudProviderKind, NetworkRoute, ProxyProtocol, UsbFallbackRule,
};
use asrsafe_infra::SecretsVault;
use crate::task_crud::pack_label;
use crate::workers::AppContext;
use crate::{CloudCardData, MainWindow, TaskCardData};
#[derive(Default)]
pub struct CrudSelectionState {
    pub active_cloud_id: Option<Uuid>,
    pub active_task_id: Option<Uuid>,
    pub task_target_cloud_id: Option<Uuid>,
    pub editing_new_cloud: bool,
    pub editing_new_task: bool,
}
fn cloud_kind_from_idx(idx: i32) -> CloudProviderKind {
    match idx {
        1 => CloudProviderKind::TeraBox,
        2 => CloudProviderKind::GoogleDrive,
        3 => CloudProviderKind::Dropbox,
        4 => CloudProviderKind::LocalUsb,
        _ => CloudProviderKind::WebDav,
    }
}
fn cloud_kind_to_idx(kind: CloudProviderKind) -> i32 {
    match kind {
        CloudProviderKind::WebDav => 0,
        CloudProviderKind::TeraBox => 1,
        CloudProviderKind::GoogleDrive => 2,
        CloudProviderKind::Dropbox => 3,
        CloudProviderKind::LocalUsb => 4,
    }
}
pub(crate) fn cloud_kind_label(kind: CloudProviderKind) -> &'static str {
    match kind {
        CloudProviderKind::WebDav => "WebDAV",
        CloudProviderKind::TeraBox => "TeraBox",
        CloudProviderKind::GoogleDrive => "GDrive",
        CloudProviderKind::Dropbox => "Dropbox",
        CloudProviderKind::LocalUsb => "USB",
    }
}
fn route_to_idx(route: &NetworkRoute) -> i32 {
    match route {
        NetworkRoute::Direct => 0,
        NetworkRoute::Proxy {
            protocol: ProxyProtocol::Http,
            ..
        } => 1,
        NetworkRoute::Proxy {
            protocol: ProxyProtocol::Socks5,
            ..
        } => 2,
        NetworkRoute::AmneziaWg { .. } => 3,
    }
}
fn route_label(route: &NetworkRoute) -> &'static str {
    match route {
        NetworkRoute::Direct => "Прямое",
        NetworkRoute::Proxy {
            protocol: ProxyProtocol::Http,
            ..
        } => "HTTP",
        NetworkRoute::Proxy {
            protocol: ProxyProtocol::Socks5,
            ..
        } => "SOCKS5h",
        NetworkRoute::AmneziaWg { .. } => "AWG",
    }
}
fn route_from_idx(idx: i32) -> NetworkRoute {
    match idx {
        1 => NetworkRoute::Proxy {
            protocol: ProxyProtocol::Http,
            host: "127.0.0.1".to_string(),
            port: 8080,
        },
        2 => NetworkRoute::Proxy {
            protocol: ProxyProtocol::Socks5,
            host: "127.0.0.1".to_string(),
            port: 1080,
        },
        3 => NetworkRoute::AmneziaWg {
            config_id: Uuid::nil(),
            label: "AWG".to_string(),
        },
        _ => NetworkRoute::Direct,
    }
}
pub fn refresh_crud_views(ui: &MainWindow, ctx: &Arc<AppContext>, sel: &mut CrudSelectionState) {
    let vault_exists = ctx.paths.vault_path.is_file();
    ui.set_vault_exists(vault_exists);
    if !ui.get_vault_unlocked() {
        ui.set_vault_status_text(
            if vault_exists {
                "Закрыто"
            } else {
                "Не создан"
            }
            .into(),
        );
    }
    let Ok(store) = ctx.store.lock() else {
        return;
    };
    let clouds = store.list_clouds().unwrap_or_default();
    let tasks = store.list_tasks().unwrap_or_default();
    ui.set_clouds_summary(format!("{}", clouds.len()).into());
    let cloud_cards: Vec<CloudCardData> = clouds
        .iter()
        .map(|c| CloudCardData {
            id: c.id.to_string().into(),
            name: c.name.clone().into(),
            kind_label: cloud_kind_label(c.kind).into(),
            endpoint: if c.endpoint_url.trim().is_empty() {
                "По умолчанию".into()
            } else {
                c.endpoint_url.clone().into()
            },
            route_label: route_label(&c.route).into(),
            status_text: if c.enabled {
                "Готово".into()
            } else {
                "Пауза".into()
            },
            healthy: c.enabled,
            selected: Some(c.id) == sel.active_cloud_id,
        })
        .collect();
    ui.set_cloud_cards(ModelRc::from(Rc::new(VecModel::from(cloud_cards))));
    ui.set_tasks_summary(format!("{}", tasks.len()).into());
    let task_cards: Vec<TaskCardData> = tasks
        .iter()
        .map(|t| {
            let target_name = clouds
                .iter()
                .find(|c| c.id == t.target_cloud_id)
                .map(|c| c.name.as_str())
                .unwrap_or("Локально / USB");
            let limit = t
                .upload_limit_mb_s
                .map(|v| format!("{v} МБ/с"))
                .unwrap_or_else(|| "макс.".to_string());
            TaskCardData {
                id: t.id.to_string().into(),
                name: t.name.clone().into(),
                source_summary: t.source.fallback_display.clone().into(),
                target_label: target_name.into(),
                strategy_label: match t.strategy {
                    BackupStrategy::Incremental => "INC".into(),
                    BackupStrategy::FullSnapshot => "Full".into(),
                },
                pack_label: pack_label(t.pack_mode, t.split_size_mb).into(),
                meta_text: format!("Ротация {}% • Лимит {limit}", t.rotation_guard_pct).into(),
                last_status: if t.enabled {
                    "Готова".into()
                } else {
                    "Откл.".into()
                },
                usb_fallback: t.usb_fallback == UsbFallbackRule::WaitForUsb,
                selected: Some(t.id) == sel.active_task_id,
            }
        })
        .collect();
    ui.set_task_cards(ModelRc::from(Rc::new(VecModel::from(task_cards))));
}
pub fn bind_crud(ui: &MainWindow, ctx: Arc<AppContext>, sel: Arc<Mutex<CrudSelectionState>>) {
    if let Ok(mut guard) = sel.lock() {
        refresh_crud_views(ui, &ctx, &mut guard);
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_unlock_vault(move |pwd_shared| {
            let pwd = pwd_shared.to_string();
            let Some(win) = weak.upgrade() else { return };
            if pwd.trim().is_empty() {
                win.set_toast_text("Введите непустой мастер-пароль для vault.enc".into());
                return;
            }
            let vault_path = c.paths.vault_path.clone();
            let res = if vault_path.is_file() {
                SecretsVault::load_encrypted(&vault_path, &pwd)
            } else {
                let fresh = SecretsVault::new();
                fresh.save_encrypted(&vault_path, &pwd).map(|()| fresh)
            };
            match res {
                Ok(mut v) => {
                    if v.get("archive.password").is_none() {
                        v.set("archive.password", pwd.clone());
                        let _ = v.save_encrypted(&vault_path, &pwd);
                    }
                    if let Ok(mut vg) = c.vault.lock() {
                        *vg = v;
                    }
                    if let Ok(mut pg) = c.master_password.lock() {
                        *pg = Some(pwd);
                    }
                    win.set_vault_exists(true);
                    win.set_vault_unlocked(true);
                    win.set_vault_status_text("Открыто".into());
                    win.set_master_password_input("".into());
                    win.set_toast_text("Хранилище vault.enc разблокировано".into());
                }
                Err(err) => {
                    win.set_vault_unlocked(false);
                    win.set_vault_status_text("Ошибка пароля".into());
                    win.set_toast_text(format!("vault.enc: {err}").into());
                }
            }
        });
    }
    bind_cloud_modal_callbacks(ui, Arc::clone(&ctx), Arc::clone(&sel));
    crate::task_crud::bind_task_modal_callbacks(ui, ctx, sel);
}
fn reset_cloud_modal(win: &MainWindow, name: &str, kind_idx: i32) {
    win.set_cloud_modal_is_new(true);
    win.set_cloud_name_input(name.into());
    win.set_cloud_kind_idx(kind_idx);
    win.set_cloud_url_input("".into());
    win.set_cloud_user_input("".into());
    win.set_cloud_secret_input("".into());
    win.set_cloud_route_idx(0);
    win.set_cloud_test_ok(false);
    win.set_cloud_test_status("".into());
    win.set_cloud_modal_open(true);
}
fn bind_cloud_modal_callbacks(
    ui: &MainWindow,
    ctx: Arc<AppContext>,
    sel: Arc<Mutex<CrudSelectionState>>,
) {
    {
        let weak = ui.as_weak();
        let s = Arc::clone(&sel);
        ui.on_open_new_cloud(move || {
            let Some(win) = weak.upgrade() else { return };
            if let Ok(mut g) = s.lock() {
                g.editing_new_cloud = true;
                g.active_cloud_id = None;
            }
            reset_cloud_modal(&win, "", 1);
        });
    }
    {
        let weak = ui.as_weak();
        let s = Arc::clone(&sel);
        ui.on_open_new_local_storage(move || {
            let Some(win) = weak.upgrade() else { return };
            if let Ok(mut g) = s.lock() {
                g.editing_new_cloud = true;
                g.active_cloud_id = None;
            }
            reset_cloud_modal(&win, "Папка / Флешка", 4);
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_open_storage_help(move || {
            if let Some(win) = weak.upgrade() {
                win.set_storage_help_open(true);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_browse_cloud_folder(move || {
            let runtime = Arc::clone(&c.runtime);
            let w = weak.clone();
            runtime.spawn(async move {
                let picked = tokio::task::spawn_blocking(|| {
                    asrsafe_platform::pick_folder_dialog("Выберите папку или USB-накопитель")
                })
                .await
                .ok()
                .flatten();
                if let Some(path) = picked {
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(win) = w.upgrade() {
                            win.set_cloud_url_input(path.as_str().into());
                            let cur_name = win.get_cloud_name_input();
                            if cur_name.trim().is_empty() || cur_name == "Папка / Флешка"
                            {
                                let folder_name = std::path::Path::new(&path)
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("USB");
                                win.set_cloud_name_input(format!("USB ({folder_name})").into());
                            }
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
        ui.on_edit_cloud(move |id_str| {
            let Some(win) = weak.upgrade() else { return };
            let Ok(id) = Uuid::parse_str(id_str.as_str()) else {
                return;
            };
            let found = c
                .store
                .lock()
                .ok()
                .and_then(|st| st.list_clouds().ok())
                .and_then(|list| list.into_iter().find(|x| x.id == id));
            let Some(acc) = found else { return };
            let user = c
                .vault
                .lock()
                .ok()
                .and_then(|v| v.get(&format!("cloud.{id}.user")).map(String::from))
                .unwrap_or_default();
            if let Ok(mut g) = s.lock() {
                g.editing_new_cloud = false;
                g.active_cloud_id = Some(id);
            }
            let display_url =
                if acc.kind == CloudProviderKind::LocalUsb && acc.endpoint_url.trim().is_empty() {
                    acc.root_folder
                } else {
                    acc.endpoint_url
                };
            win.set_cloud_modal_is_new(false);
            win.set_cloud_name_input(acc.name.into());
            win.set_cloud_kind_idx(cloud_kind_to_idx(acc.kind));
            win.set_cloud_url_input(display_url.into());
            win.set_cloud_user_input(user.into());
            win.set_cloud_secret_input("".into());
            win.set_cloud_route_idx(route_to_idx(&acc.route));
            win.set_cloud_test_ok(false);
            win.set_cloud_test_status("".into());
            win.set_cloud_modal_open(true);
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cycle_cloud_kind(move || {
            if let Some(win) = weak.upgrade() {
                win.set_cloud_kind_idx((win.get_cloud_kind_idx() + 1) % 5);
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_cycle_cloud_route(move || {
            if let Some(win) = weak.upgrade() {
                win.set_cloud_route_idx((win.get_cloud_route_idx() + 1) % 4);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_test_cloud(move || {
            let Some(win) = weak.upgrade() else { return };
            let kind = cloud_kind_from_idx(win.get_cloud_kind_idx());
            let url = win.get_cloud_url_input().to_string();
            let raw_user = win.get_cloud_user_input().to_string();
            let raw_secret = win.get_cloud_secret_input().to_string();
            let (user, secret) = if win.get_cloud_modal_is_new() {
                (raw_user, raw_secret)
            } else {
                let id = s.lock().ok().and_then(|g| g.active_cloud_id);
                crate::cloud_actions::resolve_modal_test_creds(&c, id, raw_user, raw_secret)
            };
            win.set_cloud_test_ok(false);
            win.set_cloud_test_status("".into());
            crate::cloud_actions::spawn_modal_cloud_test(
                weak.clone(),
                Arc::clone(&c),
                kind,
                url,
                user,
                secret,
            );
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_test_cloud_card(move |id_str| {
            if let Ok(id) = Uuid::parse_str(id_str.as_str()) {
                crate::cloud_actions::spawn_cloud_card_test(weak.clone(), Arc::clone(&c), id);
            }
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_save_cloud(move || {
            let Some(win) = weak.upgrade() else { return };
            let name = win.get_cloud_name_input().trim().to_string();
            if name.is_empty() {
                win.set_toast_text("Укажите название хранилища".into());
                return;
            }
            let kind = cloud_kind_from_idx(win.get_cloud_kind_idx());
            let url = win.get_cloud_url_input().trim().to_string();
            if kind == CloudProviderKind::LocalUsb && url.is_empty() {
                win.set_toast_text("Укажите путь к локальной папке или USB".into());
                return;
            }
            let user = win.get_cloud_user_input().trim().to_string();
            let secret = win.get_cloud_secret_input().to_string();
            let route = route_from_idx(win.get_cloud_route_idx());
            let id = s
                .lock()
                .ok()
                .and_then(|g| {
                    if g.editing_new_cloud {
                        None
                    } else {
                        g.active_cloud_id
                    }
                })
                .unwrap_or_else(Uuid::new_v4);
            let root_folder = if kind == CloudProviderKind::LocalUsb {
                url.clone()
            } else {
                "/AsrSafe".to_string()
            };
            let account = CloudAccount {
                id,
                name: name.clone(),
                kind,
                endpoint_url: url,
                root_folder,
                quota_total_bytes: 0,
                quota_used_bytes: 0,
                route,
                enabled: true,
            };
            if let Ok(store) = c.store.lock() {
                if let Err(err) = store.upsert_cloud(&account) {
                    win.set_toast_text(format!("Ошибка сохранения облака: {err}").into());
                    return;
                }
            }
            if !secret.is_empty() || !user.is_empty() {
                if let Ok(mut vault) = c.vault.lock() {
                    if !user.is_empty() {
                        vault.set(format!("cloud.{id}.user"), user);
                    }
                    if !secret.is_empty() {
                        vault.set(format!("cloud.{id}.secret"), secret.clone());
                        if kind == CloudProviderKind::TeraBox {
                            vault.set("terabox.ndus", secret);
                        }
                    }
                    if let Some(pwd) = c.master_password.lock().ok().and_then(|p| p.clone()) {
                        let _ = vault.save_encrypted(&c.paths.vault_path, &pwd);
                    }
                }
            }
            win.set_cloud_secret_input("".into());
            win.set_cloud_modal_open(false);
            if let Ok(mut guard) = s.lock() {
                guard.active_cloud_id = Some(id);
                guard.editing_new_cloud = false;
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text(format!("Хранилище «{name}» сохранено").into());
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_delete_cloud(move || {
            let Some(win) = weak.upgrade() else { return };
            let target = s.lock().ok().and_then(|g| g.active_cloud_id);
            let Some(id) = target else { return };
            if let Ok(store) = c.store.lock() {
                let _ = store.delete_cloud(id);
            }
            win.set_cloud_modal_open(false);
            if let Ok(mut guard) = s.lock() {
                guard.active_cloud_id = None;
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text("Хранилище удалено из SQLite".into());
        });
    }
}
