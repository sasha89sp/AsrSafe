//! Автоматическое скачивание архива исходного кода из GitHub (`main.zip` → `master.zip`).
//! Сначала пробует прямое подключение, затем активный прокси (connect 10с, общий 90с).
//! Пишет атомарно в `<backup_dir>/<app>_source.zip.tmp` → `rename`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use futures_util::StreamExt;
use reqwest::{Client, Proxy};

use super::network::ProxyConfig;
use super::updater::normalize_github_repo;

pub const SOURCE_CONNECT_TIMEOUT_SECS: u64 = 10;
pub const SOURCE_TOTAL_TIMEOUT_SECS: u64 = 90;

#[derive(Debug, Clone)]
pub struct SourceArchiveResult {
    pub file_name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub branch: String,
}

fn build_source_client(proxy: Option<&ProxyConfig>) -> Result<Client, String> {
    let mut builder = Client::builder()
        .connect_timeout(Duration::from_secs(SOURCE_CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(SOURCE_TOTAL_TIMEOUT_SECS))
        .user_agent("AsrSafe-SourceBackup/1.0");
    if let Some(cfg) = proxy {
        if let Some(url) = cfg.proxy_url().map_err(|e| e.to_string())? {
            let mut req_proxy = Proxy::all(&url).map_err(|e| e.to_string())?;
            if let (Some(u), Some(p)) = (&cfg.username, &cfg.password) {
                if !u.is_empty() {
                    req_proxy = req_proxy.basic_auth(u, p);
                }
            }
            builder = builder.proxy(req_proxy);
        }
    }
    builder.build().map_err(|e| e.to_string())
}

async fn try_download_branch(
    client: &Client,
    owner: &str,
    repo: &str,
    branch: &str,
    tmp_path: &Path,
) -> Result<u64, String> {
    let url = format!("https://github.com/{owner}/{repo}/archive/refs/heads/{branch}.zip");
    let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
    if resp.status() != reqwest::StatusCode::OK {
        return Err(format!("HTTP {} для ветки {branch}", resp.status()));
    }
    let mut stream = resp.bytes_stream();
    let mut file = tokio::fs::File::create(tmp_path)
        .await
        .map_err(|e| e.to_string())?;
    let mut total: u64 = 0;
    let mut head = Vec::with_capacity(4);
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.map_err(|e| e.to_string())?;
        if head.len() < 4 {
            let take = (4 - head.len()).min(bytes.len());
            head.extend_from_slice(&bytes[..take]);
        }
        file.write_all(&bytes).await.map_err(|e| e.to_string())?;
        total += bytes.len() as u64;
    }
    file.sync_all().await.map_err(|e| e.to_string())?;
    drop(file);

    if total == 0 {
        return Err(format!("Пустой архив для ветки {branch}"));
    }
    if head.len() < 4 || head[..4] != [0x50, 0x4b, 0x03, 0x04] {
        return Err(format!("Ответ для ветки {branch} не является ZIP-архивом"));
    }
    Ok(total)
}

/// Скачивает исходники GitHub в `<backup_dir>/<app_prefix>_source.zip`.
/// Возвращает `Err(String)` при неудаче, не нарушая основной бэкап.
pub async fn download_github_source_zip(
    repo_raw: &str,
    default_repo: &str,
    app_prefix: &str,
    backup_dir: &Path,
    proxy: Option<&ProxyConfig>,
) -> Result<SourceArchiveResult, String> {
    let chosen_raw = if repo_raw.trim().is_empty() {
        default_repo
    } else {
        repo_raw
    };
    let (owner, repo) = normalize_github_repo(chosen_raw)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Репозиторий GitHub не задан".to_string())?;

    let file_name = format!("{app_prefix}_source.zip");
    let final_path = backup_dir.join(&file_name);
    let tmp_path = backup_dir.join(format!("{file_name}.tmp"));

    let mut clients: Vec<(&str, Option<&ProxyConfig>)> = vec![("direct", None)];
    if let Some(p) = proxy.filter(|c| c.is_enabled()) {
        clients.push(("proxy", Some(p)));
    }

    let mut last_err = "неизвестная ошибка".to_string();
    for (label, maybe_proxy) in clients {
        let client = match build_source_client(maybe_proxy) {
            Ok(c) => c,
            Err(e) => {
                last_err = format!("{label}: {e}");
                continue;
            }
        };
        for branch in ["main", "master"] {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            match try_download_branch(&client, &owner, &repo, branch, &tmp_path).await {
                Ok(bytes) => {
                    if tokio::fs::try_exists(&final_path).await.unwrap_or(false) {
                        let _ = tokio::fs::remove_file(&final_path).await;
                    }
                    if let Err(e) = tokio::fs::rename(&tmp_path, &final_path).await {
                        let _ = tokio::fs::remove_file(&tmp_path).await;
                        return Err(format!("Не удалось переименовать архив исходников: {e}"));
                    }
                    return Ok(SourceArchiveResult {
                        file_name,
                        path: final_path,
                        bytes,
                        branch: branch.to_string(),
                    });
                }
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    last_err = format!("{label}/{branch}: {e}");
                    tracing::warn!(
                        target: "asrsafe::source_backup",
                        attempt = %label,
                        branch = %branch,
                        error = %e,
                        "Попытка скачивания исходников GitHub не удалась"
                    );
                }
            }
        }
    }

    Err(format!("исходники GitHub: не скачаны ({last_err})"))
}
