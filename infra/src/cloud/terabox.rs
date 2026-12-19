//! Реализация `TeraBoxTransport`:
//! - Cookie `ndus`, автоопределение зеркала `base_host`, автоизвлечение `jsToken` из `/main`.
//! - Эндпоинты `/api/quota`, `/api/list`, `/api/create`, `/api/filemetas?dlink=1`,
//!   `/api/filemanager?opera=delete`, `/api/recycle/clear` (очистка 10-дневной корзины).
//! - Лимит 4 ГБ и порядок загрузки:
//!   `precreate` → `locateupload(uploadid)` → `superfile2` → `create`.

use std::io::SeekFrom;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use md5::{Digest, Md5};
use reqwest::Client;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::Mutex;

use super::terabox_protocol::{
    build_multipart_chunk, classify_errno, extract_js_token, map_errno_to_error,
    sanitize_ndus_cookie, FileMetasResp, GenericErrnoResp, ListResp, QuotaResp, TeraBoxErrno,
    TERABOX_CHUNK_SIZE, TERABOX_DEFAULT_HOST, TERABOX_MAX_FILE_BYTES, USER_AGENT,
};
use super::{BoxFuture, CloudError, CloudTransport, QuotaInfo, RemoteEntry};

#[derive(Debug, Default)]
struct TeraBoxSession {
    base_host: String,
    js_token: String,
}

#[derive(Clone)]
pub struct TeraBoxTransport {
    client: Client,
    ndus_cookie: String,
    session: Arc<Mutex<TeraBoxSession>>,
}

async fn read_chunk_full(file: &mut tokio::fs::File, buf: &mut [u8]) -> Result<usize, CloudError> {
    let mut offset = 0;
    while offset < buf.len() {
        let n = file.read(&mut buf[offset..]).await?;
        if n == 0 {
            break;
        }
        offset += n;
    }
    Ok(offset)
}

fn clean_host_url(raw: &str) -> String {
    raw.trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string()
}

impl TeraBoxTransport {
    pub fn new(
        ndus_cookie: impl Into<String>,
        base_host: Option<&str>,
    ) -> Result<Self, CloudError> {
        Self::new_with_proxy(ndus_cookie, base_host, None)
    }

    pub fn new_with_proxy(
        ndus_cookie: impl Into<String>,
        base_host: Option<&str>,
        proxy: Option<&crate::network::ProxyConfig>,
    ) -> Result<Self, CloudError> {
        let client =
            crate::network::build_http_client(Duration::from_secs(180), Some(USER_AGENT), proxy)?;

        let host = base_host
            .map(clean_host_url)
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| TERABOX_DEFAULT_HOST.to_string());

        let clean_ndus = sanitize_ndus_cookie(&ndus_cookie.into());
        Ok(Self {
            client,
            ndus_cookie: clean_ndus,
            session: Arc::new(Mutex::new(TeraBoxSession {
                base_host: host,
                js_token: String::new(),
            })),
        })
    }

    fn cookie_header(&self) -> String {
        format!("ndus={}", self.ndus_cookie)
    }

    pub async fn ensure_session(&self) -> Result<(String, String), CloudError> {
        {
            let guard = self.session.lock().await;
            if !guard.js_token.is_empty() {
                return Ok((guard.base_host.clone(), guard.js_token.clone()));
            }
        }
        self.refresh_session().await
    }

    pub async fn refresh_session(&self) -> Result<(String, String), CloudError> {
        let host = self.session.lock().await.base_host.clone();
        let url = format!("https://{host}/main");
        let resp = self
            .client
            .get(&url)
            .header("Cookie", self.cookie_header())
            .header("Referer", &url)
            .send()
            .await?;

        let final_host = resp.url().host_str().unwrap_or(&host).to_string();
        let html = resp.text().await?;
        let token = extract_js_token(&html).ok_or_else(|| CloudError::Auth {
            code: -6,
            message: "Не удалось извлечь jsToken из /main (проверьте cookie ndus)".to_string(),
        })?;

        let mut guard = self.session.lock().await;
        guard.base_host = final_host.clone();
        guard.js_token = token.clone();
        Ok((final_host, token))
    }

    pub async fn clear_recycle_bin(&self) -> Result<(), CloudError> {
        let (host, js_token) = self.ensure_session().await?;
        let url = format!("https://{host}/api/recycle/clear?app_id=250528&jsToken={js_token}");
        let resp: GenericErrnoResp = self
            .client
            .post(&url)
            .header("Cookie", self.cookie_header())
            .header("Origin", format!("https://{host}"))
            .header("Referer", format!("https://{host}/main"))
            .send()
            .await?
            .json()
            .await?;
        if resp.errno != 0 {
            return Err(map_errno_to_error(resp.errno, "recycle/clear"));
        }
        Ok(())
    }

    async fn compute_block_md5s(local_path: &Path) -> Result<(u64, Vec<String>), CloudError> {
        let mut file = tokio::fs::File::open(local_path).await?;
        let total = file.metadata().await?.len();
        if total > TERABOX_MAX_FILE_BYTES {
            return Err(CloudError::Api {
                status: 413,
                message: "Превышен лимит TeraBox 4 ГБ на один файл".to_string(),
            });
        }
        let mut md5s = Vec::new();
        let mut buf = vec![0u8; TERABOX_CHUNK_SIZE];
        loop {
            let n = read_chunk_full(&mut file, &mut buf).await?;
            if n == 0 {
                break;
            }
            md5s.push(hex::encode(Md5::digest(&buf[..n])));
        }
        Ok((total, md5s))
    }

    async fn locate_upload_host(
        &self,
        host: &str,
        js_token: &str,
        remote_path: &str,
        uploadid: &str,
    ) -> Result<String, CloudError> {
        let enc_path = urlencoding::encode(remote_path);
        let enc_uid = urlencoding::encode(uploadid);
        let url = format!(
            "https://{host}/rest/2.0/pcs/file?method=locateupload&app_id=250528\
             &channel=chunlei&clienttype=0&web=1&path={enc_path}&uploadid={enc_uid}\
             &jsToken={js_token}"
        );
        let resp: GenericErrnoResp = self
            .client
            .get(&url)
            .header("Cookie", self.cookie_header())
            .header("Referer", format!("https://{host}/main"))
            .send()
            .await?
            .json()
            .await?;
        if resp.errno != 0 {
            return Err(map_errno_to_error(resp.errno, "locateupload"));
        }
        let from_host = clean_host_url(&resp.host);
        if !from_host.is_empty() {
            return Ok(from_host);
        }
        if let Some(first) = resp
            .server
            .iter()
            .map(|s| clean_host_url(s))
            .find(|s| !s.is_empty())
        {
            return Ok(first);
        }
        let root_domain = host.strip_prefix("www.").unwrap_or(host);
        Ok(format!("c-jp.{root_domain}"))
    }
}

impl CloudTransport for TeraBoxTransport {
    fn check_quota(&self) -> BoxFuture<'_, Result<QuotaInfo, CloudError>> {
        Box::pin(async move {
            let (host, js_token) = self.ensure_session().await?;
            let url = format!(
                "https://{host}/api/quota?checkexpire=1&checkfree=1\
                 &app_id=250528&jsToken={js_token}"
            );
            let resp: QuotaResp = self
                .client
                .get(&url)
                .header("Cookie", self.cookie_header())
                .header("Referer", format!("https://{host}/main"))
                .send()
                .await?
                .json()
                .await?;
            if resp.errno != 0 {
                return Err(map_errno_to_error(resp.errno, "quota"));
            }
            Ok(QuotaInfo {
                used_bytes: resp.used,
                total_bytes: resp.total,
            })
        })
    }

    fn list_dir<'a>(
        &'a self,
        remote_dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<RemoteEntry>, CloudError>> {
        Box::pin(async move {
            let (host, js_token) = self.ensure_session().await?;
            let dir_enc = urlencoding::encode(remote_dir);
            let url = format!(
                "https://{host}/api/list?app_id=250528&dir={dir_enc}\
                 &num=1000&order=name&jsToken={js_token}"
            );
            let resp: ListResp = self
                .client
                .get(&url)
                .header("Cookie", self.cookie_header())
                .header("Referer", format!("https://{host}/main"))
                .send()
                .await?
                .json()
                .await?;
            if resp.errno != 0 {
                return Err(map_errno_to_error(resp.errno, "list"));
            }
            Ok(resp
                .list
                .into_iter()
                .map(|it| RemoteEntry {
                    name: it.server_filename,
                    path: it.path,
                    is_dir: it.isdir == 1,
                    size_bytes: it.size,
                })
                .collect())
        })
    }

    fn mkdir<'a>(&'a self, remote_dir: &'a str) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let (host, js_token) = self.ensure_session().await?;
            let url =
                format!("https://{host}/api/create?a=commit&app_id=250528&jsToken={js_token}");
            let body = format!(
                "path={}&isdir=1&block_list=%5B%5D",
                urlencoding::encode(remote_dir)
            );
            let resp: GenericErrnoResp = self
                .client
                .post(&url)
                .header("Cookie", self.cookie_header())
                .header("Origin", format!("https://{host}"))
                .header("Referer", format!("https://{host}/main"))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body)
                .send()
                .await?
                .json()
                .await?;
            if resp.errno != 0 && classify_errno(resp.errno) != TeraBoxErrno::AlreadyExists {
                return Err(map_errno_to_error(resp.errno, "mkdir"));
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
            let (host, js_token) = self.ensure_session().await?;
            let (total_size, block_md5s) = Self::compute_block_md5s(local_path).await?;
            let block_list_json =
                serde_json::to_string(&block_md5s).map_err(|e| CloudError::Parse(e.to_string()))?;

            let pre_url =
                format!("https://{host}/api/precreate?app_id=250528&jsToken={js_token}");
            let pre_body = format!(
                "path={}&size={total_size}&isdir=0&autoinit=1&rtype=1&block_list={}",
                urlencoding::encode(remote_path),
                urlencoding::encode(&block_list_json)
            );
            let pre: GenericErrnoResp = self
                .client
                .post(&pre_url)
                .header("Cookie", self.cookie_header())
                .header("Origin", format!("https://{host}"))
                .header("Referer", format!("https://{host}/main"))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(pre_body)
                .send()
                .await?
                .json()
                .await?;
            if pre.errno != 0 {
                return Err(map_errno_to_error(pre.errno, "precreate"));
            }
            if pre.return_type == 2 && pre.uploadid.is_empty() {
                return Ok(());
            }
            if pre.uploadid.is_empty() {
                return Err(CloudError::Parse(
                    "TeraBox precreate вернул пустой uploadid".to_string(),
                ));
            }

            let upload_host = self
                .locate_upload_host(&host, &js_token, remote_path, &pre.uploadid)
                .await?;

            let mut file = tokio::fs::File::open(local_path).await?;
            let mut buf = vec![0u8; TERABOX_CHUNK_SIZE];
            let enc_path = urlencoding::encode(remote_path);
            let enc_uid = urlencoding::encode(&pre.uploadid);
            for (partseq, expected_md5) in block_md5s.iter().enumerate() {
                let offset = (partseq * TERABOX_CHUNK_SIZE) as u64;
                file.seek(SeekFrom::Start(offset)).await?;
                let n = read_chunk_full(&mut file, &mut buf).await?;
                let chunk = &buf[..n];
                if &hex::encode(Md5::digest(chunk)) != expected_md5 {
                    return Err(CloudError::Parse(format!("MD5 чанка #{partseq} не совпал")));
                }
                let boundary = format!("----AsrSafeTB{partseq}");
                let up_url = format!(
                    "https://{upload_host}/rest/2.0/pcs/superfile2?method=upload\
                     &app_id=250528&channel=chunlei&clienttype=0&web=1&type=tmpfile\
                     &path={enc_path}&uploadid={enc_uid}&partseq={partseq}"
                );
                let resp = self
                    .client
                    .post(&up_url)
                    .header("Cookie", self.cookie_header())
                    .header("Origin", format!("https://{host}"))
                    .header("Referer", format!("https://{host}/main"))
                    .header(
                        "Content-Type",
                        format!("multipart/form-data; boundary={boundary}"),
                    )
                    .body(build_multipart_chunk(&boundary, chunk))
                    .send()
                    .await?;
                let status = resp.status();
                if !status.is_success() {
                    let body_txt = resp.text().await.unwrap_or_default();
                    let snippet: String = body_txt.chars().take(180).collect();
                    return Err(CloudError::Api {
                        status: status.as_u16(),
                        message: format!(
                            "Ошибка superfile2 на чанке #{partseq} ({upload_host}): {snippet}"
                        ),
                    });
                }
            }

            let create_url =
                format!("https://{host}/api/create?app_id=250528&jsToken={js_token}");
            let create_body = format!(
                "path={}&size={total_size}&isdir=0&rtype=1&uploadid={}&block_list={}",
                urlencoding::encode(remote_path),
                urlencoding::encode(&pre.uploadid),
                urlencoding::encode(&block_list_json)
            );
            let fin: GenericErrnoResp = self
                .client
                .post(&create_url)
                .header("Cookie", self.cookie_header())
                .header("Origin", format!("https://{host}"))
                .header("Referer", format!("https://{host}/main"))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(create_body)
                .send()
                .await?
                .json()
                .await?;
            if fin.errno != 0 {
                return Err(map_errno_to_error(fin.errno, "create"));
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
            let (host, js_token) = self.ensure_session().await?;
            let target_json = json!([remote_path]).to_string();
            let meta_url = format!(
                "https://{host}/api/filemetas?dlink=1&app_id=250528&target={}&jsToken={js_token}",
                urlencoding::encode(&target_json)
            );
            let metas: FileMetasResp = self
                .client
                .get(&meta_url)
                .header("Cookie", self.cookie_header())
                .header("Referer", format!("https://{host}/main"))
                .send()
                .await?
                .json()
                .await?;
            if metas.errno != 0 {
                return Err(map_errno_to_error(metas.errno, "filemetas"));
            }
            let dlink = metas
                .info
                .first()
                .map(|i| i.dlink.as_str())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| CloudError::Parse("Пустая ссылка dlink от TeraBox".to_string()))?;

            let resp = self
                .client
                .get(dlink)
                .header("Cookie", self.cookie_header())
                .header("Referer", format!("https://{host}/main"))
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(CloudError::Api {
                    status: resp.status().as_u16(),
                    message: "Не удалось скачать файл по dlink".to_string(),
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
            let (host, js_token) = self.ensure_session().await?;
            let filelist = json!([remote_path]).to_string();
            let fl_enc = urlencoding::encode(&filelist);
            let url = format!(
                "https://{host}/api/filemanager?opera=delete&async=0\
                 &onnest=fail&app_id=250528&jsToken={js_token}"
            );
            let body = format!("filelist={fl_enc}");
            let resp: GenericErrnoResp = self
                .client
                .post(&url)
                .header("Cookie", self.cookie_header())
                .header("Origin", format!("https://{host}"))
                .header("Referer", format!("https://{host}/main"))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(body)
                .send()
                .await?
                .json()
                .await?;
            if resp.errno != 0 {
                return Err(map_errno_to_error(resp.errno, "filemanager/delete"));
            }
            Ok(())
        })
    }
}
