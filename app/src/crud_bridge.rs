//! Связка CRUD для хранилища секретов (`vault.enc`), облачных аккаунтов,
//! задач резервного копирования и версионных настроек (`revision_counter: u64`).

use std::sync::{Arc, Mutex};

use slint::ComponentHandle;
use uuid::Uuid;

use asrsafe_core::{
    BackupStrategy, BackupTask, CloudAccount, CloudProviderKind, NetworkRoute, PackMode,
    PortablePath, UsbFallbackRule,
};
use asrsafe_infra::SecretsVault;

use crate::workers::AppContext;
use crate::MainWindow;

#[derive(Default)]
pub struct CrudSelectionState {
    pub active_cloud_id: Option<Uuid>,
    pub active_task_id: Option<Uuid>,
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

fn pack_mode_from_idx(idx: i32) -> PackMode {
    match idx {
        0 => PackMode::Direct,
        1 => PackMode::EncryptSingle,
        _ => PackMode::EncryptAndSplit,
    }
}

fn pack_mode_to_idx(mode: PackMode) -> i32 {
    match mode {
        PackMode::Direct => 0,
        PackMode::EncryptSingle => 1,
        PackMode::EncryptAndSplit => 2,
    }
}

pub fn refresh_crud_views(
    ui: &MainWindow,
    ctx: &Arc<AppContext>,
    sel: &mut CrudSelectionState,
) {
    let Ok(store) = ctx.store.lock() else {
        return;
    };
    let clouds = store.list_clouds().unwrap_or_default();
    let tasks = store.list_tasks().unwrap_or_default();

    ui.set_clouds_summary(format!("{}", clouds.len()).into());
    if let Some(active) = clouds
        .iter()
        .find(|c| Some(c.id) == sel.active_cloud_id)
        .or_else(|| clouds.first())
    {
        sel.active_cloud_id = Some(active.id);
        ui.set_active_cloud_label(format!("{} ({:?})", active.name, active.kind).into());
        ui.set_cloud_name_input(active.name.clone().into());
        ui.set_cloud_kind_idx(cloud_kind_to_idx(active.kind));
        ui.set_cloud_url_input(active.endpoint_url.clone().into());
    } else {
        sel.active_cloud_id = None;
        ui.set_active_cloud_label("Не выбрано".into());
    }

    ui.set_tasks_summary(format!("{}", tasks.len()).into());
    if let Some(active) = tasks
        .iter()
        .find(|t| Some(t.id) == sel.active_task_id)
        .or_else(|| tasks.first())
    {
        sel.active_task_id = Some(active.id);
        ui.set_active_task_label(
            format!("{} • {}", active.name, active.source.fallback_display).into(),
        );
        ui.set_task_name_input(active.name.clone().into());
        ui.set_task_source_input(active.source.fallback_display.clone().into());
        ui.set_task_pack_idx(pack_mode_to_idx(active.pack_mode));
    } else {
        sel.active_task_id = None;
        ui.set_active_task_label("Не выбрана".into());
    }
}

pub fn bind_crud(
    ui: &MainWindow,
    ctx: Arc<AppContext>,
    sel: Arc<Mutex<CrudSelectionState>>,
) {
    if let Ok(mut guard) = sel.lock() {
        refresh_crud_views(ui, &ctx, &mut guard);
    }

    // Открыть или создать vault.enc под мастер-паролем
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        ui.on_unlock_vault(move |pwd_shared| {
            let pwd = pwd_shared.to_string();
            let Some(win) = weak.upgrade() else {
                return;
            };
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

    {
        let weak = ui.as_weak();
        ui.on_cycle_cloud_kind(move || {
            if let Some(win) = weak.upgrade() {
                win.set_cloud_kind_idx((win.get_cloud_kind_idx() + 1) % 5);
            }
        });
    }

    // Сохранить облачный аккаунт (SQLite) + секрет (vault.enc)
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_save_cloud(move || {
            let Some(win) = weak.upgrade() else {
                return;
            };
            let name = win.get_cloud_name_input().trim().to_string();
            if name.is_empty() {
                win.set_toast_text("Укажите имя облачного хранилища".into());
                return;
            }
            let kind = cloud_kind_from_idx(win.get_cloud_kind_idx());
            let url = win.get_cloud_url_input().trim().to_string();
            let secret = win.get_cloud_secret_input().to_string();
            let id = s
                .lock()
                .ok()
                .and_then(|g| g.active_cloud_id)
                .unwrap_or_else(Uuid::new_v4);
            let account = CloudAccount {
                id,
                name: name.clone(),
                kind,
                endpoint_url: url,
                root_folder: "/AsrSafe".to_string(),
                quota_total_bytes: 0,
                quota_used_bytes: 0,
                route: NetworkRoute::Direct,
                enabled: true,
            };
            if let Ok(store) = c.store.lock() {
                if let Err(err) = store.upsert_cloud(&account) {
                    win.set_toast_text(format!("Ошибка сохранения облака: {err}").into());
                    return;
                }
            }
            if !secret.is_empty() {
                if let Ok(mut vault) = c.vault.lock() {
                    vault.set(format!("cloud.{id}.secret"), secret.clone());
                    if kind == CloudProviderKind::TeraBox {
                        vault.set("terabox.ndus", secret);
                    }
                    if let Some(pwd) = c.master_password.lock().ok().and_then(|p| p.clone()) {
                        let _ = vault.save_encrypted(&c.paths.vault_path, &pwd);
                    }
                }
                win.set_cloud_secret_input("".into());
            }
            if let Ok(mut guard) = s.lock() {
                guard.active_cloud_id = Some(id);
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text(format!("Облако «{name}» сохранено").into());
        });
    }

    // Следующее / удаление облака
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_next_cloud(move || {
            let Some(win) = weak.upgrade() else { return };
            let list = c
                .store
                .lock()
                .ok()
                .and_then(|st| st.list_clouds().ok())
                .unwrap_or_default();
            if list.is_empty() {
                return;
            }
            if let Ok(mut guard) = s.lock() {
                let pos = list
                    .iter()
                    .position(|x| Some(x.id) == guard.active_cloud_id)
                    .map(|i| (i + 1) % list.len())
                    .unwrap_or(0);
                guard.active_cloud_id = Some(list[pos].id);
                refresh_crud_views(&win, &c, &mut guard);
            }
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
            if let Ok(mut guard) = s.lock() {
                guard.active_cloud_id = None;
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text("Облако удалено из SQLite".into());
        });
    }

    // Режим архива, сохранение, переключение и удаление задач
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
            let cloud_id = s
                .lock()
                .ok()
                .and_then(|g| g.active_cloud_id)
                .unwrap_or_else(Uuid::new_v4);
            let id = s
                .lock()
                .ok()
                .and_then(|g| g.active_task_id)
                .unwrap_or_else(Uuid::new_v4);
            let env = c.paths.anchor_env();
            let task = BackupTask {
                id,
                name: name.clone(),
                source: PortablePath::encode(&src_raw, &env),
                target_cloud_id: cloud_id,
                usb_matcher: Some(Default::default()),
                usb_fallback: UsbFallbackRule::UploadDirectToCloud,
                pack_mode: pack_mode_from_idx(win.get_task_pack_idx()),
                strategy: BackupStrategy::Incremental,
                split_size_mb: 3800,
                excludes: BackupTask::default_excludes(),
                rotation_guard_pct: 50,
                upload_limit_mb_s: None,
                enabled: true,
            };
            if let Ok(store) = c.store.lock() {
                if let Err(err) = store.upsert_task(&task) {
                    win.set_toast_text(format!("Ошибка сохранения задачи: {err}").into());
                    return;
                }
            }
            if let Ok(mut guard) = s.lock() {
                guard.active_task_id = Some(id);
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text(format!("Задача «{name}» сохранена").into());
        });
    }
    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let s = Arc::clone(&sel);
        ui.on_next_task(move || {
            let Some(win) = weak.upgrade() else { return };
            let list = c
                .store
                .lock()
                .ok()
                .and_then(|st| st.list_tasks().ok())
                .unwrap_or_default();
            if list.is_empty() {
                return;
            }
            if let Ok(mut guard) = s.lock() {
                let pos = list
                    .iter()
                    .position(|x| Some(x.id) == guard.active_task_id)
                    .map(|i| (i + 1) % list.len())
                    .unwrap_or(0);
                guard.active_task_id = Some(list[pos].id);
                refresh_crud_views(&win, &c, &mut guard);
            }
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
            if let Ok(mut guard) = s.lock() {
                guard.active_task_id = None;
                refresh_crud_views(&win, &c, &mut guard);
            }
            win.set_toast_text("Задача удалена из SQLite".into());
        });
    }
}
