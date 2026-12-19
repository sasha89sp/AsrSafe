//! Сборка активного `CloudTransport` с учётом `vault.enc` и HTTP/SOCKS5h прокси,
//! а также очистка 10-дневной корзины TeraBox.

use std::sync::Arc;

use slint::Weak;

use asrsafe_core::{CloudAccount, CloudProviderKind};
use asrsafe_infra::cloud::dropbox::DropboxTransport;
use asrsafe_infra::cloud::gdrive::{GoogleDriveMode, GoogleDriveTransport};
use asrsafe_infra::cloud::terabox::TeraBoxTransport;
use asrsafe_infra::cloud::webdav::WebDavTransport;
use asrsafe_infra::cloud::CloudTransport;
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

pub async fn test_cloud_connection(
    kind: CloudProviderKind,
    endpoint_url: &str,
    user: &str,
    secret: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<String, String> {
    match kind {
        CloudProviderKind::TeraBox => {
            let clean = asrsafe_infra::cloud::terabox_protocol::sanitize_ndus_cookie(secret);
            if clean.is_empty() {
                return Err("Укажите cookie ndus в поле секрета".to_string());
            }
            let host = (!endpoint_url.trim().is_empty()).then_some(endpoint_url.trim());
            let transport = TeraBoxTransport::new_with_proxy(clean, host, proxy)
                .map_err(|e| format!("Ошибка клиента TeraBox: {e}"))?;
            let quota = transport
                .check_quota()
                .await
                .map_err(|e| format!("Ошибка авторизации TeraBox: {e}"))?;
            let total_gb = quota.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            let free_gb = quota.total_bytes.saturating_sub(quota.used_bytes) as f64
                / (1024.0 * 1024.0 * 1024.0);
            Ok(format!("TeraBox авторизован • Свободно {:.1} ГБ из {:.1} ГБ", free_gb, total_gb))
        }
        CloudProviderKind::WebDav => {
            let url = endpoint_url.trim();
            if url.is_empty() {
                return Err("Укажите URL сервера WebDAV".to_string());
            }
            let transport = WebDavTransport::new_with_proxy(
                url,
                user.trim().to_string(),
                secret.trim().to_string(),
                proxy,
            )
            .map_err(|e| format!("Ошибка WebDAV: {e}"))?;
            match transport.check_quota().await {
                Ok(q) if q.total_bytes > 0 => {
                    let free_gb = q.total_bytes.saturating_sub(q.used_bytes) as f64 / 1e9;
                    Ok(format!("WebDAV доступен • Свободно {:.1} ГБ", free_gb))
                }
                _ => match transport.list_dir("/").await {
                    Ok(_) => Ok("WebDAV доступен • Каталог открыт".to_string()),
                    Err(e) => Err(format!("Ошибка WebDAV: {e}")),
                },
            }
        }
        CloudProviderKind::LocalUsb => {
            let raw = endpoint_url.trim();
            if raw.is_empty() {
                return Err("Укажите путь к локальной папке или диску".to_string());
            }
            let p = std::path::Path::new(raw);
            if !p.is_dir() && std::fs::create_dir_all(p).is_err() {
                return Err(format!("Папка недоступна для записи: {raw}"));
            }
            Ok(format!("Папка доступна: {raw}"))
        }
        CloudProviderKind::GoogleDrive => {
            if secret.trim().is_empty() {
                return Err("Укажите токен или folder_id Google Drive".to_string());
            }
            let mode = if let Some(fid) = secret.strip_prefix("folder:") {
                GoogleDriveMode::SharedFolder {
                    folder_id: fid.trim().to_string(),
                    access_token: None,
                    api_key: None,
                }
            } else {
                GoogleDriveMode::OAuth2 {
                    access_token: secret.trim().to_string(),
                }
            };
            let t = GoogleDriveTransport::new_with_proxy(mode, proxy)
                .map_err(|e| format!("Ошибка Google Drive: {e}"))?;
            let q = t.check_quota().await.map_err(|e| format!("Google Drive: {e}"))?;
            let free_gb = q.total_bytes.saturating_sub(q.used_bytes) as f64 / 1e9;
            Ok(format!("Google Drive доступен • Свободно {:.1} ГБ", free_gb))
        }
        CloudProviderKind::Dropbox => {
            if secret.trim().is_empty() {
                return Err("Укажите токен Dropbox".to_string());
            }
            let t = DropboxTransport::new_with_proxy(secret.trim().to_string(), proxy)
                .map_err(|e| format!("Ошибка Dropbox: {e}"))?;
            let q = t.check_quota().await.map_err(|e| format!("Dropbox: {e}"))?;
            let free_gb = q.total_bytes.saturating_sub(q.used_bytes) as f64 / 1e9;
            Ok(format!("Dropbox доступен • Свободно {:.1} ГБ", free_gb))
        }
    }
}

pub fn resolve_modal_test_creds(
    ctx: &AppContext,
    cloud_id: Option<uuid::Uuid>,
    mut user: String,
    mut secret: String,
) -> (String, String) {
    if let (Some(id), Ok(vg)) = (cloud_id, ctx.vault.lock()) {
        if secret.trim().is_empty() {
            secret = vg
                .get(&format!("cloud.{id}.secret"))
                .or_else(|| vg.get("terabox.ndus"))
                .unwrap_or("")
                .to_string();
        }
        if user.trim().is_empty() {
            user = vg
                .get(&format!("cloud.{id}.user"))
                .unwrap_or("")
                .to_string();
        }
    }
    (user, secret)
}

pub fn spawn_modal_cloud_test(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    kind: CloudProviderKind,
    endpoint_url: String,
    user: String,
    secret: String,
) {
    if let Some(win) = weak.upgrade() {
        win.set_cloud_is_testing(true);
        win.set_cloud_test_ok(false);
        win.set_cloud_test_status("Проверка подключения…".into());
    }
    let runtime = Arc::clone(&ctx.runtime);
    let proxy = Arc::clone(&ctx.proxy);
    runtime.spawn(async move {
        let proxy_cfg = proxy.lock().ok().and_then(|p| p.clone());
        let result = test_cloud_connection(
            kind,
            &endpoint_url,
            &user,
            &secret,
            proxy_cfg.as_ref(),
        )
        .await;

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(win) = weak.upgrade() {
                win.set_cloud_is_testing(false);
                match result {
                    Ok(msg) => {
                        win.set_cloud_test_ok(true);
                        win.set_cloud_test_status(format!("✓ {msg}").into());
                        win.set_toast_text(format!("✓ {msg}").into());
                    }
                    Err(err) => {
                        win.set_cloud_test_ok(false);
                        win.set_cloud_test_status(format!("✗ {err}").into());
                        win.set_toast_text(format!("✗ {err}").into());
                    }
                }
            }
        });
    });
}

pub fn spawn_cloud_card_test(weak: Weak<MainWindow>, ctx: Arc<AppContext>, cloud_id: uuid::Uuid) {
    if let Some(win) = weak.upgrade() {
        win.set_toast_text("Тестирование подключения к хранилищу…".into());
    }
    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    let vault = Arc::clone(&ctx.vault);
    let proxy = Arc::clone(&ctx.proxy);
    runtime.spawn(async move {
        let acc = store
            .lock()
            .ok()
            .and_then(|st| st.list_clouds().ok())
            .and_then(|l| l.into_iter().find(|c| c.id == cloud_id));
        let Some(cloud) = acc else {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(win) = weak.upgrade() {
                    win.set_toast_text("Хранилище не найдено".into());
                }
            });
            return;
        };

        let v_guard = vault.lock().ok();
        let user = v_guard
            .as_ref()
            .and_then(|v| v.get(&format!("cloud.{cloud_id}.user")).map(String::from))
            .unwrap_or_default();
        let secret = v_guard
            .as_ref()
            .and_then(|v| {
                v.get(&format!("cloud.{cloud_id}.secret"))
                    .or_else(|| v.get("terabox.ndus"))
                    .map(String::from)
            })
            .unwrap_or_default();
        drop(v_guard);

        let proxy_cfg = proxy.lock().ok().and_then(|p| p.clone());
        let name = cloud.name.clone();
        let result = test_cloud_connection(
            cloud.kind,
            &cloud.endpoint_url,
            &user,
            &secret,
            proxy_cfg.as_ref(),
        )
        .await;

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(win) = weak.upgrade() {
                match result {
                    Ok(msg) => {
                        win.set_toast_text(format!("✓ {name}: {msg}").into());
                    }
                    Err(err) => {
                        win.set_toast_text(format!("✗ {name}: {err}").into());
                    }
                }
            }
        });
    });
}
