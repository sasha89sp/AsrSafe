//! Единый контракт облачного транспорта `CloudTransport`.

pub mod dropbox;
pub mod gdrive;
pub mod oauth_pkce;
pub mod terabox;
pub mod terabox_protocol;
pub mod webdav;

use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Error)]
pub enum CloudError {
    #[error("Ошибка HTTP-сети: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка авторизации ({code}): {message}")]
    Auth { code: i32, message: String },
    #[error("Сервер отклонил запрос ({status}): {message}")]
    Api { status: u16, message: String },
    #[error("Ошибка разбора ответа провайдера: {0}")]
    Parse(String),
    #[error("Ошибка настройки прокси: {0}")]
    Proxy(String),
}

impl From<crate::network::ProxyError> for CloudError {
    fn from(err: crate::network::ProxyError) -> Self {
        Self::Proxy(err.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaInfo {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

pub trait CloudTransport: Send + Sync {
    fn check_quota(&self) -> BoxFuture<'_, Result<QuotaInfo, CloudError>>;
    fn list_dir<'a>(
        &'a self,
        remote_dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<RemoteEntry>, CloudError>>;
    fn mkdir<'a>(&'a self, remote_dir: &'a str) -> BoxFuture<'a, Result<(), CloudError>>;
    fn upload_chunked_resumable<'a>(
        &'a self,
        local_path: &'a Path,
        remote_path: &'a str,
    ) -> BoxFuture<'a, Result<(), CloudError>>;
    fn download<'a>(
        &'a self,
        remote_path: &'a str,
        local_dest: &'a Path,
    ) -> BoxFuture<'a, Result<(), CloudError>>;
    fn delete<'a>(&'a self, remote_path: &'a str) -> BoxFuture<'a, Result<(), CloudError>>;
}
