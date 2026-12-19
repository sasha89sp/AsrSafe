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
