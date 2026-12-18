//! Реализация `GoogleDriveTransport` (2 режима):
//! 1. OAuth 2.0 (PKCE) — личный Google Диск.
//! 2. Общая папка по ссылке (`folder_id`, `supportsAllDrives=true`).
//!
//! Загрузка через Resumable Upload API v3.

use std::path::Path;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt;

use super::{BoxFuture, CloudError, CloudTransport, QuotaInfo, RemoteEntry};

const DRIVE_API: &str = "https://www.googleapis.com/drive/v3";
const DRIVE_UPLOAD_API: &str = "https://www.googleapis.com/upload/drive/v3/files";
const RESUMABLE_CHUNK_SIZE: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub enum GoogleDriveMode {
    OAuth2 {
        access_token: String,
    },
    SharedFolder {
        folder_id: String,
        access_token: Option<String>,
        api_key: Option<String>,
    },
}

#[derive(Clone)]
pub struct GoogleDriveTransport {
    client: Client,
    mode: GoogleDriveMode,
}

#[derive(Deserialize)]
struct AboutResp {
    #[serde(rename = "storageQuota")]
    storage_quota: Option<StorageQuota>,
}

#[derive(Deserialize)]
struct StorageQuota {
    limit: Option<String>,
    usage: Option<String>,
}

#[derive(Deserialize)]
struct DriveFileItem {
    id: String,
    name: String,
    #[serde(rename = "mimeType")]
    mime_type: String,
    size: Option<String>,
}

#[derive(Deserialize)]
struct DriveListResp {
    #[serde(default)]
    files: Vec<DriveFileItem>,
}

impl GoogleDriveTransport {
    pub fn new(mode: GoogleDriveMode) -> Result<Self, CloudError> {
        Self::new_with_proxy(mode, None)
    }

    pub fn new_with_proxy(
        mode: GoogleDriveMode,
        proxy: Option<&crate::network::ProxyConfig>,
    ) -> Result<Self, CloudError> {
        let client = crate::network::build_http_client(Duration::from_secs(180), None, proxy)?;
        Ok(Self { client, mode })
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.mode {
            GoogleDriveMode::OAuth2 { access_token } => req.bearer_auth(access_token),
            GoogleDriveMode::SharedFolder {
                access_token,
                api_key,
                ..
            } => {
                if let Some(tok) = access_token {
                    req.bearer_auth(tok)
                } else if let Some(key) = api_key {
                    req.query(&[("key", key)])
                } else {
                    req
                }
            }
        }
    }

    fn parent_folder_id(&self, fallback: &str) -> String {
        if !fallback.trim().is_empty() && fallback != "/" {
            return fallback.trim_matches('/').to_string();
        }
        match &self.mode {
            GoogleDriveMode::SharedFolder { folder_id, .. } => folder_id.clone(),
            GoogleDriveMode::OAuth2 { .. } => "root".to_string(),
        }
    }
}

impl CloudTransport for GoogleDriveTransport {
    fn check_quota(&self) -> BoxFuture<'_, Result<QuotaInfo, CloudError>> {
        Box::pin(async move {
            let url = format!("{DRIVE_API}/about?fields=storageQuota");
            let req = self.apply_auth(self.client.get(url));
            let resp = req.send().await?;
            if resp.status() == StatusCode::UNAUTHORIZED {
                return Err(CloudError::Auth {
                    code: 401,
                    message: "Истёк токен Google Drive OAuth 2.0".to_string(),
                });
            }
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: "Не удалось получить квоту Google Drive".to_string(),
                });
            }
            let body: AboutResp = resp.json().await?;
            let quota = body.storage_quota.unwrap_or(StorageQuota {
                limit: Some("0".to_string()),
                usage: Some("0".to_string()),
            });
            Ok(QuotaInfo {
                used_bytes: quota.usage.and_then(|s| s.parse().ok()).unwrap_or(0),
                total_bytes: quota.limit.and_then(|s| s.parse().ok()).unwrap_or(0),
            })
        })
    }

    fn list_dir<'a>(
        &'a self,
        remote_dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<RemoteEntry>, CloudError>> {
        Box::pin(async move {
            let parent_id = self.parent_folder_id(remote_dir);
            let q = format!("'{parent_id}' in parents and trashed = false");
            let url = format!("{DRIVE_API}/files");
            let req = self.apply_auth(self.client.get(url).query(&[
                ("q", q.as_str()),
                ("fields", "files(id,name,mimeType,size)"),
                ("supportsAllDrives", "true"),
                ("includeItemsFromAllDrives", "true"),
            ]));
            let resp = req.send().await?;
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Ошибка листинга Google Drive: {parent_id}"),
                });
            }
            let body: DriveListResp = resp.json().await?;
            Ok(body
                .files
                .into_iter()
                .map(|f| RemoteEntry {
                    is_dir: f.mime_type == "application/vnd.google-apps.folder",
                    name: f.name,
                    path: f.id,
                    size_bytes: f.size.and_then(|s| s.parse().ok()).unwrap_or(0),
                })
                .collect())
        })
    }

    fn mkdir<'a>(&'a self, remote_dir: &'a str) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let name = remote_dir.trim_matches('/');
            let parent_id = match &self.mode {
                GoogleDriveMode::SharedFolder { folder_id, .. } => folder_id.as_str(),
                GoogleDriveMode::OAuth2 { .. } => "root",
            };
            let meta = json!({
                "name": name,
                "mimeType": "application/vnd.google-apps.folder",
                "parents": [parent_id],
            });
            let url = format!("{DRIVE_API}/files?supportsAllDrives=true");
            let resp = self
                .apply_auth(self.client.post(url).json(&meta))
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Не удалось создать папку Google Drive: {name}"),
                });
            }
            Ok(())
        })
    }

    fn upload_chunked_resumable<'a>(
        &'a self,
        local_path: &'a Path,
        remote_path: &'a str,
    ) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let mut file = tokio::fs::File::open(local_path).await?;
            let total = file.metadata().await?.len();
            let file_name = remote_path.rsplit('/').next().unwrap_or(remote_path);
            let parent_id = match &self.mode {
                GoogleDriveMode::SharedFolder { folder_id, .. } => folder_id.as_str(),
                GoogleDriveMode::OAuth2 { .. } => "root",
            };

            let init_url =
                format!("{DRIVE_UPLOAD_API}?uploadType=resumable&supportsAllDrives=true");
            let meta = json!({ "name": file_name, "parents": [parent_id] });
            let init_resp = self
                .apply_auth(
                    self.client
                        .post(init_url)
                        .header("X-Upload-Content-Type", "application/octet-stream")
                        .header("X-Upload-Content-Length", total.to_string())
                        .json(&meta),
                )
                .send()
                .await?;

            if !init_resp.status().is_success() {
                return Err(CloudError::Api {
                    status: init_resp.status().as_u16(),
                    message: "Не удалось открыть resumable-сессию Google Drive".to_string(),
                });
            }

            let session_url = init_resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| CloudError::Parse("Отсутствует заголовок Location".to_string()))?
                .to_string();

            let mut offset = 0u64;
            let mut buf = vec![0u8; RESUMABLE_CHUNK_SIZE];
            while offset < total {
                let n = file.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                let end = offset + n as u64 - 1;
                let range = format!("bytes {offset}-{end}/{total}");
                let resp = self
                    .client
                    .put(&session_url)
                    .header("Content-Range", range)
                    .body(buf[..n].to_vec())
                    .send()
                    .await?;
                let code = resp.status().as_u16();
                if !(resp.status().is_success() || code == 308) {
                    return Err(CloudError::Api {
                        status: code,
                        message: format!("Ошибка загрузки чанка Google Drive ({offset}-{end})"),
                    });
                }
                offset += n as u64;
            }
            Ok(())
        })
    }

    fn download<'a>(
        &'a self,
        remote_path: &'a str,
        local_dest: &'a Path,
    ) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let file_id = remote_path.trim_matches('/');
            let url = format!("{DRIVE_API}/files/{file_id}?alt=media&supportsAllDrives=true");
            let resp = self.apply_auth(self.client.get(url)).send().await?;
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Ошибка скачивания Google Drive: {file_id}"),
                });
            }
            if let Some(parent) = local_dest.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            tokio::fs::write(local_dest, resp.bytes().await?).await?;
            Ok(())
        })
    }

    fn delete<'a>(&'a self, remote_path: &'a str) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let file_id = remote_path.trim_matches('/');
            let url = format!("{DRIVE_API}/files/{file_id}?supportsAllDrives=true");
            let resp = self.apply_auth(self.client.delete(url)).send().await?;
            if resp.status().is_success() || resp.status() == StatusCode::NOT_FOUND {
                Ok(())
            } else {
                Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Ошибка удаления Google Drive: {file_id}"),
                })
            }
        })
    }
}
