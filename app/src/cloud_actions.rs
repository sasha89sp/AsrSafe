//! Сборка активного `CloudTransport` с учётом `vault.enc` и HTTP/SOCKS5h прокси,
//! а также фоновые действия Проводника (`index.zip` / безопасное восстановление)
//! и очистка 10-дневной корзины TeraBox.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use slint::Weak;

use asrsafe_core::{CloudAccount, CloudProviderKind};
use asrsafe_infra::archiver::{read_encrypted_index, INDEX_ZIP_NAME, MANIFEST_NAME};
use asrsafe_infra::cloud::dropbox::DropboxTransport;
use asrsafe_infra::cloud::gdrive::{GoogleDriveMode, GoogleDriveTransport};
use asrsafe_infra::cloud::terabox::TeraBoxTransport;
use asrsafe_infra::cloud::webdav::WebDavTransport;
use asrsafe_infra::cloud::CloudTransport;
use asrsafe_infra::explorer::{
    find_batches_for_query, restore_batch_safely, RestoreOptions, RestoreTargetMode,
};
use asrsafe_infra::{ProxyConfig, SecretsVault};

use crate::workers::AppContext;
use crate::MainWindow;

pub fn build_cloud_transport(
    cloud: &CloudAccount,
    vault: &SecretsVault,
    proxy: Option<&ProxyConfig>,
) -> Result<Box<dyn CloudTransport>, String> {
    let id = cloud.id.to_string();
    let secret = vault
        .get(&format!("cloud.{id}.secret"))
        .or_else(|| vault.get("terabox.ndus"))
        .unwrap_or("")
        .to_string();

    match cloud.kind {
        CloudProviderKind::WebDav => {
            let user = vault
                .get(&format!("cloud.{id}.user"))
                .unwrap_or("")
                .to_string();
            let pass = vault
                .get(&format!("cloud.{id}.pass"))
                .unwrap_or(secret.as_str())
                .to_string();
            let t = WebDavTransport::new_with_proxy(&cloud.endpoint_url, user, pass, proxy)
                .map_err(|e| e.to_string())?;
            Ok(Box::new(t))
        }
        CloudProviderKind::TeraBox => {
            if secret.is_empty() {
                return Err("Не задан cookie ndus для TeraBox в хранилище секретов".to_string());
            }
            let host =
                (!cloud.endpoint_url.trim().is_empty()).then_some(cloud.endpoint_url.as_str());
            let t =
                TeraBoxTransport::new_with_proxy(secret, host, proxy).map_err(|e| e.to_string())?;
            Ok(Box::new(t))
        }
        CloudProviderKind::GoogleDrive => {
            if secret.is_empty() {
                return Err("Не задан OAuth-токен или folder_id для Google Drive".to_string());
            }
            let mode = if let Some(fid) = secret.strip_prefix("folder:") {
                GoogleDriveMode::SharedFolder {
                    folder_id: fid.trim().to_string(),
                    access_token: None,
                    api_key: None,
                }
            } else {
                GoogleDriveMode::OAuth2 {
                    access_token: secret,
                }
            };
            let t = GoogleDriveTransport::new_with_proxy(mode, proxy).map_err(|e| e.to_string())?;
            Ok(Box::new(t))
        }
        CloudProviderKind::Dropbox => {
            if secret.is_empty() {
                return Err("Не задан OAuth-токен Dropbox в хранилище секретов".to_string());
            }
            let t = DropboxTransport::new_with_proxy(secret, proxy).map_err(|e| e.to_string())?;
            Ok(Box::new(t))
        }
        CloudProviderKind::LocalUsb => {
            Err("LocalUsb использует локальный USB-транспорт, а не облачный HTTP".to_string())
        }
    }
}

pub fn spawn_explorer_search(weak: Weak<MainWindow>, ctx: Arc<AppContext>, query: String) {
    let runtime = Arc::clone(&ctx.runtime);
    let paths = ctx.paths.clone();
    let vault = Arc::clone(&ctx.vault);
    let store = Arc::clone(&ctx.store);
    let proxy = Arc::clone(&ctx.proxy);
    runtime.spawn(async move {
        let q = query.trim().to_string();
        if q.is_empty() {
            return;
        }
        let last_run = paths.data_dir.join("LastRun");
        let pwd = vault
            .lock()
            .ok()
            .and_then(|v| v.get("archive.password").map(String::from));

        let result_text = tokio::task::spawn_blocking(move || {
            let mut hits = Vec::new();
            if let Ok(dirs) = std::fs::read_dir(&last_run) {
                for entry in dirs.flatten() {
                    let idx_file = entry.path().join(INDEX_ZIP_NAME);
                    if idx_file.is_file() {
                        if let Ok(index) = read_encrypted_index(&idx_file, pwd.as_deref()) {
                            for m in find_batches_for_query(&index, &q) {
                                hits.push(format!(
                                    "{} -> {} ({} Б)",
                                    m.relative_path, m.batch_name, m.size_bytes
                                ));
                            }
                        }
                    }
                }
            }
            if hits.is_empty() {
                format!("По запросу «{q}» совпадений в локальных index.zip не найдено.")
            } else {
                hits.truncate(20);
                format!("Найдено ({}):\n{}", hits.len(), hits.join("\n"))
            }
        })
        .await
        .unwrap_or_else(|e| format!("Ошибка поиска по индексу: {e}"));

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_explorer_result(result_text.into());
            }
        });
    });
}

pub fn spawn_safe_restore(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    to_new: bool,
    apply_inc: bool,
) {
    let runtime = Arc::clone(&ctx.runtime);
    let paths = ctx.paths.clone();
    let vault = Arc::clone(&ctx.vault);
    let store = Arc::clone(&ctx.store);
    let proxy = Arc::clone(&ctx.proxy);
    runtime.spawn(async move {
        let last_run = paths.data_dir.join("LastRun");
        let restore_base = paths.data_dir.join("Restores");
        let pwd = vault
            .lock()
            .ok()
            .and_then(|v| v.get("archive.password").map(String::from));

        let msg = tokio::task::spawn_blocking(move || {
            let Some((archive_path, manifest_path)) = find_first_batch_and_manifest(&last_run)
            else {
                return "Нет локальных архивов Batch_*.zip в UserData/LastRun для восстановления."
                    .to_string();
            };
            let name = archive_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Batch_001.zip")
                .to_string();
            let manifest_raw = std::fs::read_to_string(&manifest_path).ok();
            let opts = RestoreOptions {
                target_mode: if to_new {
                    RestoreTargetMode::NewFolder
                } else {
                    RestoreTargetMode::OverwriteOriginal { confirmed: false }
                },
                apply_inc_deletions: apply_inc,
                verify_manifest_sha256: true,
            };
            match restore_batch_safely(
                &archive_path,
                &name,
                &restore_base,
                manifest_raw.as_deref(),
                pwd.as_deref(),
                &[],
                &opts,
            ) {
                Ok(res) => format!(
                    "Восстановлено {} файлов в {}",
                    res.extracted_files.len(),
                    res.destination_dir.display()
                ),
                Err(err) => format!("Восстановление остановлено: {err}"),
            }
        })
        .await
        .unwrap_or_else(|e| format!("Ошибка потока восстановления: {e}"));

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_explorer_restore_status(msg.into());
            }
        });
    });
}

fn find_first_batch_and_manifest(last_run: &Path) -> Option<(PathBuf, PathBuf)> {
    let entries = std::fs::read_dir(last_run).ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest = dir.join(MANIFEST_NAME);
        if let Ok(files) = std::fs::read_dir(&dir) {
            for f in files.flatten() {
                let p = f.path();
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.starts_with("Batch_") && name.ends_with(".zip") {
                        return Some((p, manifest));
                    }
                }
            }
        }
    }
    None
}

pub fn spawn_terabox_recycle_clear(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let vault = Arc::clone(&ctx.vault);
    let proxy = Arc::clone(&ctx.proxy);
    runtime.spawn(async move {
        let ndus = vault
            .lock()
            .ok()
            .and_then(|v| v.get("terabox.ndus").map(String::from));
        let proxy_cfg = proxy.lock().ok().and_then(|p| p.clone());
        let msg = match ndus {
            None => "Откройте vault.enc и укажите cookie ndus для TeraBox.".to_string(),
            Some(cookie) if cookie.trim().is_empty() => "Cookie ndus пустой.".to_string(),
            Some(cookie) => {
                match TeraBoxTransport::new_with_proxy(cookie, None, proxy_cfg.as_ref()) {
                    Ok(t) => match t.clear_recycle_bin().await {
                        Ok(()) => {
                            "Корзина TeraBox успешно очищена (/api/recycle/clear).".to_string()
                        }
                        Err(err) => format!("Не удалось очистить корзину TeraBox: {err}"),
                    },
                    Err(err) => format!("Ошибка создания TeraBoxTransport: {err}"),
                }
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_toast_text(msg.into());
            }
        });
    });
}
