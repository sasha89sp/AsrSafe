//! Реализация `WebDavTransport` (Яндекс.Диск, Облако Mail.ru, собственный WebDAV URL)
//! поверх `reqwest` с pure-Rust TLS (`rustls-tls`).

use std::path::Path;
use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::{Client, Method, StatusCode};

use super::{BoxFuture, CloudError, CloudTransport, QuotaInfo, RemoteEntry};

#[derive(Clone)]
pub struct WebDavTransport {
    client: Client,
    base_url: String,
    username: String,
    password: String,
}

impl WebDavTransport {
    pub fn new(
        base_url: impl Into<String>,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Result<Self, CloudError> {
        Self::new_with_proxy(base_url, username, password, None)
    }

    pub fn new_with_proxy(
        base_url: impl Into<String>,
        username: impl Into<String>,
        password: impl Into<String>,
        proxy: Option<&crate::network::ProxyConfig>,
    ) -> Result<Self, CloudError> {
        let client = crate::network::build_http_client(Duration::from_secs(120), None, proxy)?;

        Ok(Self {
            client,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            username: username.into(),
            password: password.into(),
        })
    }

    fn full_url(&self, remote_path: &str) -> String {
        let clean = remote_path.trim_start_matches('/');
        if clean.is_empty() {
            format!("{}/", self.base_url)
        } else {
            let encoded = clean
                .split('/')
                .map(|seg| urlencoding::encode(seg).into_owned())
                .collect::<Vec<_>>()
                .join("/");
            format!("{}/{}", self.base_url, encoded)
        }
    }
}

impl CloudTransport for WebDavTransport {
    fn check_quota(&self) -> BoxFuture<'_, Result<QuotaInfo, CloudError>> {
        Box::pin(async move {
            let method = Method::from_bytes(b"PROPFIND")
                .map_err(|e| CloudError::Parse(e.to_string()))?;
            let body = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:quota-used-bytes/><d:quota-available-bytes/></d:prop></d:propfind>"#;
            let resp = self
                .client
                .request(method, self.full_url("/"))
                .basic_auth(&self.username, Some(&self.password))
                .header("Depth", "0")
                .header("Content-Type", "application/xml")
                .body(body)
                .send()
                .await?;

            let status = resp.status();
            if status == StatusCode::UNAUTHORIZED {
                return Err(CloudError::Auth {
                    code: 401,
                    message: "Неверный логин или пароль WebDAV".to_string(),
                });
            }
            if !status.is_success() && status != StatusCode::MULTI_STATUS {
                return Err(CloudError::Api {
                    status: status.as_u16(),
                    message: "Не удалось получить квоту WebDAV".to_string(),
                });
            }
            let xml = resp.text().await?;
            Ok(parse_quota_xml(&xml))
        })
    }

    fn list_dir<'a>(
        &'a self,
        remote_dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<RemoteEntry>, CloudError>> {
        Box::pin(async move {
            let method = Method::from_bytes(b"PROPFIND")
                .map_err(|e| CloudError::Parse(e.to_string()))?;
            let resp = self
                .client
                .request(method, self.full_url(remote_dir))
                .basic_auth(&self.username, Some(&self.password))
                .header("Depth", "1")
                .send()
                .await?;

            let status = resp.status();
            if status == StatusCode::UNAUTHORIZED {
                return Err(CloudError::Auth {
                    code: 401,
                    message: "Неверный логин или пароль WebDAV".to_string(),
                });
            }
            if !status.is_success() && status != StatusCode::MULTI_STATUS {
                return Err(CloudError::Api {
                    status: status.as_u16(),
                    message: format!("Ошибка листинга WebDAV: {remote_dir}"),
                });
            }
            let xml = resp.text().await?;
            Ok(parse_propfind_entries(&xml, remote_dir))
        })
    }

    fn mkdir<'a>(&'a self, remote_dir: &'a str) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let method =
                Method::from_bytes(b"MKCOL").map_err(|e| CloudError::Parse(e.to_string()))?;
            let resp = self
                .client
                .request(method, self.full_url(remote_dir))
                .basic_auth(&self.username, Some(&self.password))
                .send()
                .await?;

            let status = resp.status();
            if status.is_success() || status == StatusCode::METHOD_NOT_ALLOWED {
                Ok(())
            } else {
                Err(CloudError::Api {
                    status: status.as_u16(),
                    message: format!("Не удалось создать папку WebDAV: {remote_dir}"),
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
            let bytes = tokio::fs::read(local_path).await?;
            let resp = self
                .client
                .put(self.full_url(remote_path))
                .basic_auth(&self.username, Some(&self.password))
                .body(bytes)
                .send()
                .await?;

            let status = resp.status();
            if status.is_success() {
                Ok(())
            } else {
                Err(CloudError::Api {
                    status: status.as_u16(),
                    message: format!("Ошибка загрузки WebDAV: {remote_path}"),
                })
            }
        })
    }

    fn download<'a>(
        &'a self,
        remote_path: &'a str,
        local_dest: &'a Path,
    ) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let resp = self
                .client
                .get(self.full_url(remote_path))
                .basic_auth(&self.username, Some(&self.password))
                .send()
                .await?;

            let status = resp.status();
            if !status.is_success() {
                return Err(CloudError::Api {
                    status: status.as_u16(),
                    message: format!("Ошибка скачивания WebDAV: {remote_path}"),
                });
            }
            if let Some(parent) = local_dest.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
            let bytes = resp.bytes().await?;
            tokio::fs::write(local_dest, &bytes).await?;
            Ok(())
        })
    }

    fn delete<'a>(&'a self, remote_path: &'a str) -> BoxFuture<'a, Result<(), CloudError>> {
        Box::pin(async move {
            let resp = self
                .client
                .delete(self.full_url(remote_path))
                .basic_auth(&self.username, Some(&self.password))
                .send()
                .await?;

            let status = resp.status();
            if status.is_success() || status == StatusCode::NOT_FOUND {
                Ok(())
            } else {
                Err(CloudError::Api {
                    status: status.as_u16(),
                    message: format!("Ошибка удаления WebDAV: {remote_path}"),
                })
            }
        })
    }
}

fn parse_quota_xml(xml: &str) -> QuotaInfo {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut current_tag = String::new();
    let mut used = 0u64;
    let mut available = 0u64;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                current_tag = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
            }
            Ok(Event::Text(e)) => {
                if let Ok(text) = e.unescape() {
                    if let Ok(val) = text.trim().parse::<u64>() {
                        if current_tag == "quota-used-bytes" {
                            used = val;
                        } else if current_tag == "quota-available-bytes" {
                            available = val;
                        }
                    }
                }
            }
            Ok(Event::End(_)) => current_tag.clear(),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    QuotaInfo {
        used_bytes: used,
        total_bytes: used.saturating_add(available),
    }
}

fn parse_propfind_entries(xml: &str, request_dir: &str) -> Vec<RemoteEntry> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut entries = Vec::new();
    let mut current_tag = String::new();
    let mut in_response = false;
    let mut href = String::new();
    let mut is_dir = false;
    let mut size_bytes = 0u64;
    let norm_req = request_dir.trim_matches('/').to_lowercase();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if name == "response" {
                    in_response = true;
                    href.clear();
                    is_dir = false;
                    size_bytes = 0;
                } else if name == "collection" && in_response {
                    is_dir = true;
                }
                current_tag = name;
            }
            Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if name == "collection" && in_response {
                    is_dir = true;
                }
            }
            Ok(Event::Text(e)) if in_response => {
                if let Ok(text) = e.unescape() {
                    let trimmed = text.trim();
                    if current_tag == "href" {
                        href = trimmed.to_string();
                    } else if current_tag == "getcontentlength" {
                        size_bytes = trimmed.parse::<u64>().unwrap_or(0);
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if name == "response" && in_response {
                    in_response = false;
                    let decoded = urlencoding::decode(&href)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| href.clone());
                    let trimmed = decoded.trim_matches('/');
                    if !trimmed.is_empty() && trimmed.to_lowercase() != norm_req {
                        let entry_name = trimmed.rsplit('/').next().unwrap_or(trimmed).to_string();
                        entries.push(RemoteEntry {
                            name: entry_name,
                            path: format!("/{trimmed}"),
                            is_dir,
                            size_bytes,
                        });
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_webdav_quota_and_entries() {
        let quota_xml = r#"<d:multistatus xmlns:d="DAV:"><d:response><d:propstat><d:prop>
            <d:quota-used-bytes>100</d:quota-used-bytes>
            <d:quota-available-bytes>900</d:quota-available-bytes>
        </d:prop></d:propstat></d:response></d:multistatus>"#;
        let q = parse_quota_xml(quota_xml);
        assert_eq!(q.used_bytes, 100);
        assert_eq!(q.total_bytes, 1000);

        let list_xml = r#"<d:multistatus xmlns:d="DAV:">
            <d:response><d:href>/backups/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
            <d:response><d:href>/backups/Batch_001.zip</d:href><d:propstat><d:prop><d:getcontentlength>4096</d:getcontentlength></d:prop></d:propstat></d:response>
        </d:multistatus>"#;
        let items = parse_propfind_entries(list_xml, "/backups");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Batch_001.zip");
        assert_eq!(items[0].size_bytes, 4096);
    }
}
