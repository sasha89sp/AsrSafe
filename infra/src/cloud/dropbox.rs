//! Реализация `DropboxTransport` (OAuth 2.0 PKCE):
//! `upload_session`, `list_folder`, `download`, `delete_v2`, `get_space_usage`, `create_folder_v2`.

use std::path::Path;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt;

use super::{BoxFuture, CloudError, CloudTransport, QuotaInfo, RemoteEntry};

const DBX_API: &str = "https://api.dropboxapi.com/2";
const DBX_CONTENT: &str = "https://content.dropboxapi.com/2";
const DBX_CHUNK_SIZE: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub struct DropboxTransport {
    client: Client,
    access_token: String,
}

#[derive(Deserialize)]
struct SpaceUsageResp {
    #[serde(default)]
    used: u64,
    allocation: Option<SpaceAllocation>,
}

#[derive(Deserialize)]
struct SpaceAllocation {
    #[serde(default)]
    allocated: u64,
}

#[derive(Deserialize)]
struct DbxEntry {
    #[serde(rename = ".tag")]
    tag: String,
    name: String,
    #[serde(default)]
    path_display: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct ListFolderResp {
    #[serde(default)]
    entries: Vec<DbxEntry>,
}

#[derive(Deserialize)]
struct UploadSessionStartResp {
    session_id: String,
}

impl DropboxTransport {
    pub fn new(access_token: impl Into<String>) -> Result<Self, CloudError> {
        Self::new_with_proxy(access_token, None)
    }

    pub fn new_with_proxy(
        access_token: impl Into<String>,
        proxy: Option<&crate::network::ProxyConfig>,
    ) -> Result<Self, CloudError> {
        let client = crate::network::build_http_client(Duration::from_secs(180), None, proxy)?;
        Ok(Self {
            client,
            access_token: access_token.into(),
        })
    }

    fn normalize_path(remote_path: &str) -> String {
        let trimmed = remote_path.trim();
        if trimmed.is_empty() || trimmed == "/" {
            String::new()
        } else if trimmed.starts_with('/') {
            trimmed.to_string()
        } else {
            format!("/{trimmed}")
        }
    }
}

impl CloudTransport for DropboxTransport {
    fn check_quota(&self) -> BoxFuture<'_, Result<QuotaInfo, CloudError>> {
        Box::pin(async move {
            let url = format!("{DBX_API}/users/get_space_usage");
            let resp = self
                .client
                .post(url)
                .bearer_auth(&self.access_token)
                .send()
                .await?;
            if resp.status() == StatusCode::UNAUTHORIZED {
                return Err(CloudError::Auth {
                    code: 401,
                    message: "Истёк токен Dropbox OAuth 2.0".to_string(),
                });
            }
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: "Не удалось получить квоту Dropbox".to_string(),
                });
            }
            let body: SpaceUsageResp = resp.json().await?;
            Ok(QuotaInfo {
                used_bytes: body.used,
                total_bytes: body.allocation.map(|a| a.allocated).unwrap_or(0),
            })
        })
    }

    fn list_dir<'a>(
        &'a self,
        remote_dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<RemoteEntry>, CloudError>> {
        Box::pin(async move {
            let url = format!("{DBX_API}/files/list_folder");
            let body = json!({ "path": Self::normalize_path(remote_dir) });
            let resp = self
                .client
                .post(url)
                .bearer_auth(&self.access_token)
                .json(&body)
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Ошибка list_folder Dropbox: {remote_dir}"),
                });
            }
            let parsed: ListFolderResp = resp.json().await?;
            Ok(parsed
                .entries
                .into_iter()
                .map(|e| RemoteEntry {
                    is_dir: e.tag == "folder",
                    name: e.name,
                    path: e.path_display,
                    size_bytes: e.size,
                })
                .collect())
        })
    }

    fn mkdir<'a>(&'a self, remote_dir: &'a str) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let url = format!("{DBX_API}/files/create_folder_v2");
            let body = json!({ "path": Self::normalize_path(remote_dir), "autorename": false });
            let resp = self
                .client
                .post(url)
                .bearer_auth(&self.access_token)
                .json(&body)
                .send()
                .await?;
            if resp.status().is_success() || resp.status() == StatusCode::CONFLICT {
                Ok(())
            } else {
                Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Не удалось создать папку Dropbox: {remote_dir}"),
                })
            }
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
            let mut buf = vec![0u8; DBX_CHUNK_SIZE];

            // 1. start
            let start_n = file.read(&mut buf).await?;
            let start_resp = self
                .client
                .post(format!("{DBX_CONTENT}/files/upload_session/start"))
                .bearer_auth(&self.access_token)
                .header("Content-Type", "application/octet-stream")
                .header("Dropbox-API-Arg", json!({ "close": false }).to_string())
                .body(buf[..start_n].to_vec())
                .send()
                .await?;
            if !start_resp.status().is_success() {
                return Err(CloudError::Api {
                    status: start_resp.status().as_u16(),
                    message: "Ошибка start upload_session Dropbox".to_string(),
                });
            }
            let session: UploadSessionStartResp = start_resp.json().await?;
            let mut offset = start_n as u64;

            // 2. append_v2
            while offset < total {
                let n = file.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                let arg = json!({
                    "cursor": { "session_id": session.session_id, "offset": offset },
                    "close": false
                });
                let app_resp = self
                    .client
                    .post(format!("{DBX_CONTENT}/files/upload_session/append_v2"))
                    .bearer_auth(&self.access_token)
                    .header("Content-Type", "application/octet-stream")
                    .header("Dropbox-API-Arg", arg.to_string())
                    .body(buf[..n].to_vec())
                    .send()
                    .await?;
                if !app_resp.status().is_success() {
                    return Err(CloudError::Api {
                        status: app_resp.status().as_u16(),
                        message: format!("Ошибка append_v2 Dropbox (offset={offset})"),
                    });
                }
                offset += n as u64;
            }

            // 3. finish
            let fin_arg = json!({
                "cursor": { "session_id": session.session_id, "offset": offset },
                "commit": { "path": Self::normalize_path(remote_path), "mode": "overwrite" }
            });
            let fin_resp = self
                .client
                .post(format!("{DBX_CONTENT}/files/upload_session/finish"))
                .bearer_auth(&self.access_token)
                .header("Content-Type", "application/octet-stream")
                .header("Dropbox-API-Arg", fin_arg.to_string())
                .body(Vec::<u8>::new())
                .send()
                .await?;
            if !fin_resp.status().is_success() {
                return Err(CloudError::Api {
                    status: fin_resp.status().as_u16(),
                    message: "Ошибка finish upload_session Dropbox".to_string(),
                });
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
            let arg = json!({ "path": Self::normalize_path(remote_path) });
            let resp = self
                .client
                .post(format!("{DBX_CONTENT}/files/download"))
                .bearer_auth(&self.access_token)
                .header("Dropbox-API-Arg", arg.to_string())
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Ошибка download Dropbox: {remote_path}"),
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
            let url = format!("{DBX_API}/files/delete_v2");
            let body = json!({ "path": Self::normalize_path(remote_path) });
            let resp = self
                .client
                .post(url)
                .bearer_auth(&self.access_token)
                .json(&body)
                .send()
                .await?;
            if resp.status().is_success() || resp.status() == StatusCode::CONFLICT {
                Ok(())
            } else {
                Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: format!("Ошибка delete_v2 Dropbox: {remote_path}"),
                })
            }
        })
    }
}
