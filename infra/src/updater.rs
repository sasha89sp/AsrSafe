//! Движок проверки обновлений через GitHub Releases API:
//! нормализация `owner/repo`, канал пререлизов, подбор ассета по ОС и архитектуре,
//! обязательный `checksums.txt`, потоковая загрузка в `.part` с SHA-256 и `sync_all()`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::archiver::sha256_file;
use super::network::{build_http_client, ProxyConfig};

pub const EMBEDDED_CHANGELOG: &str = include_str!("../../CHANGELOG.md");
pub const CHECKSUMS_FILE_NAME: &str = "checksums.txt";
pub const MIN_UPDATE_FILE_BYTES: u64 = 1024;

#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("Ошибка сети GitHub Releases: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Ошибка настройки прокси: {0}")]
    Proxy(#[from] super::network::ProxyError),
    #[error("Некорректная версия SemVer: {0}")]
    Semver(#[from] semver::Error),
    #[error("Ошибка ввода-вывода: {0}")]
    Io(#[from] std::io::Error),
    #[error("Ошибка проверки SHA-256: {0}")]
    Archive(#[from] super::archiver::ArchiverError),
    #[error("Некорректный адрес репозитория GitHub: {0}")]
    InvalidRepo(String),
    #[error("В релизе отсутствует файл checksums.txt")]
    MissingChecksumsFile,
    #[error("В checksums.txt не найден хэш SHA-256 для {0}")]
    MissingAssetChecksum(String),
    #[error("Загруженный файл слишком мал ({actual} байт < {min} байт)")]
    FileTooSmall { actual: u64, min: u64 },
    #[error("Контрольная сумма SHA-256 не совпала (ожидалось {expected}, получено {actual})")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("Не удалось применить обновление: {0}")]
    ApplyFailed(String),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UpdateCheckResult {
    Disabled,
    UpToDate {
        current_version: String,
    },
    UpdateAvailable {
        current_version: String,
        latest_version: String,
        release_url: String,
        notes: String,
        prerelease: bool,
        asset: Option<ReleaseAsset>,
        checksums_asset: Option<ReleaseAsset>,
    },
}

/// Нормализует `https://github.com/owner/repo/`, `github.com/owner/repo.git` или `owner/repo`.
/// Пустая строка возвращает `Ok(None)` (отключает автопроверку).
pub fn normalize_github_repo(raw: &str) -> Result<Option<(String, String)>, UpdaterError> {
    let mut s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    for prefix in [
        "https://github.com/",
        "http://github.com/",
        "https://www.github.com/",
        "http://www.github.com/",
        "github.com/",
        "www.github.com/",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest;
            break;
        }
    }
    let s = s
        .trim_matches('/')
        .trim_end_matches(".git")
        .trim_matches('/');
    let mut parts = s.split('/');
    let (Some(owner), Some(repo), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(UpdaterError::InvalidRepo(raw.to_string()));
    };
    let valid = |p: &str| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    };
    if !valid(owner) || !valid(repo) {
        return Err(UpdaterError::InvalidRepo(raw.to_string()));
    }
    Ok(Some((owner.to_string(), repo.to_string())))
}

pub fn is_prerelease_version(raw: &str) -> bool {
    let clean = raw.trim().trim_start_matches('v');
    Version::parse(clean)
        .map(|v| !v.pre.is_empty())
        .unwrap_or_else(|_| clean.contains("-rc") || clean.contains('-'))
}

pub fn compare_versions(current_raw: &str, latest_tag: &str) -> Result<bool, UpdaterError> {
    let cur = Version::parse(current_raw.trim().trim_start_matches('v'))?;
    let latest = Version::parse(latest_tag.trim().trim_start_matches('v'))?;
    Ok(latest > cur)
}

fn pick_best_release(releases: &[ReleaseInfo], include_prereleases: bool) -> Option<&ReleaseInfo> {
    releases
        .iter()
        .filter(|r| !r.draft && (include_prereleases || !r.prerelease))
        .max_by(|a, b| {
            let va = Version::parse(a.tag_name.trim().trim_start_matches('v')).ok();
            let vb = Version::parse(b.tag_name.trim().trim_start_matches('v')).ok();
            va.cmp(&vb)
        })
}

pub async fn check_github_release_with_channel(
    repo_raw: &str,
    current_version: &str,
    include_prereleases: bool,
    os_name: &str,
    arch: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<UpdateCheckResult, UpdaterError> {
    let Some((owner, repo)) = normalize_github_repo(repo_raw)? else {
        return Ok(UpdateCheckResult::Disabled);
    };
    let client = build_http_client(
        Duration::from_secs(20),
        Some(&format!("AsrSafe/{current_version}")),
        proxy,
    )?;

    let url = if include_prereleases {
        format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=15")
    } else {
        format!("https://api.github.com/repos/{owner}/{repo}/releases/latest")
    };

    let req = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?;

    let chosen: Option<ReleaseInfo> = if include_prereleases {
        let list: Vec<ReleaseInfo> = req.json().await?;
        pick_best_release(&list, true).cloned()
    } else {
        Some(req.json::<ReleaseInfo>().await?)
    };

    let Some(release) = chosen else {
        return Ok(UpdateCheckResult::UpToDate {
            current_version: current_version.to_string(),
        });
    };

    if compare_versions(current_version, &release.tag_name)? {
        let asset = select_platform_asset_for_arch(&release.assets, os_name, arch).cloned();
        let checksums_asset = release
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(CHECKSUMS_FILE_NAME))
            .cloned();
        Ok(UpdateCheckResult::UpdateAvailable {
            current_version: current_version.to_string(),
            latest_version: release.tag_name,
            release_url: release.html_url,
            notes: release.body,
            prerelease: release.prerelease,
            asset,
            checksums_asset,
        })
    } else {
        Ok(UpdateCheckResult::UpToDate {
            current_version: current_version.to_string(),
        })
    }
}

pub async fn check_github_release(
    owner: &str,
    repo: &str,
    current_version: &str,
) -> Result<UpdateCheckResult, UpdaterError> {
    let repo_raw = format!("{owner}/{repo}");
    let inc_pre = is_prerelease_version(current_version);
    check_github_release_with_channel(
        &repo_raw,
        current_version,
        inc_pre,
        std::env::consts::OS,
        std::env::consts::ARCH,
        None,
    )
    .await
}

/// Разбирает `checksums.txt` формата `<sha256>  <filename>` или `<sha256> *<filename>`.
pub fn parse_checksums_txt(content: &str, target_file: &str) -> Option<String> {
    let wanted = target_file.trim().to_ascii_lowercase();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name_raw) = parts.next() else {
            continue;
        };
        let name = name_raw.trim_start_matches('*').to_ascii_lowercase();
        if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) && name == wanted {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<(), UpdaterError> {
    let (actual, _) = sha256_file(path)?;
    let expected = expected_hex.trim().to_lowercase();
    if actual != expected {
        return Err(UpdaterError::ChecksumMismatch { expected, actual });
    }
    Ok(())
}

/// Подбирает пакет релиза под текущую ОС и архитектуру.
pub fn select_platform_asset_for_arch<'a>(
    assets: &'a [ReleaseAsset],
    os_name: &str,
    arch: &str,
) -> Option<&'a ReleaseAsset> {
    let os = os_name.to_ascii_lowercase();
    let ar = arch.to_ascii_lowercase();
    let is_arm64 = ar.contains("aarch64") || ar.contains("arm64");

    if os.contains("windows") {
        return assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with(".exe")
                    && n.contains("windows")
                    && (n.contains("x64") || n.contains("x86_64"))
            })
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
            });
    }
    if os.contains("macos") || os.contains("darwin") {
        let arch_tag = if is_arm64 { "arm64" } else { "x64" };
        return assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.contains("macos")
                    && n.contains(arch_tag)
                    && (n.ends_with(".zip") || n.ends_with(".dmg"))
            })
            .or_else(|| {
                assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".dmg"))
            });
    }
    if os.contains("android") {
        return assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".apk"));
    }
    assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".appimage"))
        .or_else(|| {
            assets.iter().find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.contains("linux") && (n.ends_with(".tar.gz") || !n.contains('.'))
            })
        })
}

pub fn select_platform_asset<'a>(
    assets: &'a [ReleaseAsset],
    os_name: &str,
) -> Option<&'a ReleaseAsset> {
    select_platform_asset_for_arch(assets, os_name, "x86_64")
}

/// Шаг 1 безопасного обновления:
/// скачивает `checksums.txt`, проверяет наличие хэша, поточно пишет `.part`,
/// считает SHA-256, проверяет минимальный размер, делает `sync_all()` и атомарный `rename`.
pub async fn download_verified_update<F>(
    asset: &ReleaseAsset,
    checksums_asset: Option<&ReleaseAsset>,
    updates_dir: &Path,
    current_version: &str,
    proxy: Option<&ProxyConfig>,
    mut on_progress: F,
) -> Result<PathBuf, UpdaterError>
where
    F: FnMut(u64, u64) + Send,
{
    let chk_asset = checksums_asset.ok_or(UpdaterError::MissingChecksumsFile)?;
    let client = build_http_client(
        Duration::from_secs(300),
        Some(&format!("AsrSafe/{current_version}")),
        proxy,
    )?;

    let chk_text = client
        .get(&chk_asset.browser_download_url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;

    let expected_sha = parse_checksums_txt(&chk_text, &asset.name)
        .ok_or_else(|| UpdaterError::MissingAssetChecksum(asset.name.clone()))?;

    tokio::fs::create_dir_all(updates_dir).await?;
    let final_path = updates_dir.join(&asset.name);
    let part_path = updates_dir.join(format!("{}.part", asset.name));

    let mut last_err = None;
    for attempt in 0..3u32 {
        if tokio::fs::try_exists(&part_path).await.unwrap_or(false) {
            let _ = tokio::fs::remove_file(&part_path).await;
        }
        match stream_download_and_hash(
            &client,
            &asset.browser_download_url,
            &part_path,
            asset.size,
            &expected_sha,
            &mut on_progress,
        )
        .await
        {
            Ok(()) => {
                if tokio::fs::try_exists(&final_path).await.unwrap_or(false) {
                    let _ = tokio::fs::remove_file(&final_path).await;
                }
                tokio::fs::rename(&part_path, &final_path).await?;
                return Ok(final_path);
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&part_path).await;
                let fatal = matches!(
                    err,
                    UpdaterError::ChecksumMismatch { .. } | UpdaterError::FileTooSmall { .. }
                );
                last_err = Some(err);
                if fatal || attempt == 2 {
                    break;
                }
                let backoff_ms = if attempt == 0 { 500 } else { 1500 };
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            }
        }
    }

    Err(last_err.unwrap_or(UpdaterError::MissingChecksumsFile))
}

async fn stream_download_and_hash<F>(
    client: &Client,
    url: &str,
    part_path: &Path,
    expected_total: u64,
    expected_sha: &str,
    on_progress: &mut F,
) -> Result<(), UpdaterError>
where
    F: FnMut(u64, u64),
{
    use tokio::io::AsyncWriteExt;

    let resp = client.get(url).send().await?.error_for_status()?;
    let total = resp.content_length().unwrap_or(expected_total);
    let mut stream = resp.bytes_stream();
    let mut file = tokio::fs::File::create(part_path).await?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;

    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        file.write_all(&bytes).await?;
        hasher.update(&bytes);
        downloaded += bytes.len() as u64;
        on_progress(downloaded, total);
    }
    file.sync_all().await?;
    drop(file);

    if downloaded < MIN_UPDATE_FILE_BYTES {
        return Err(UpdaterError::FileTooSmall {
            actual: downloaded,
            min: MIN_UPDATE_FILE_BYTES,
        });
    }
    let actual_sha = hex::encode(hasher.finalize());
    if actual_sha != expected_sha {
        return Err(UpdaterError::ChecksumMismatch {
            expected: expected_sha.to_string(),
            actual: actual_sha,
        });
    }
    Ok(())
}

/// Автоматическое резервное копирование папки `UserData/` (сохранено для совместимости).
pub fn backup_userdata_dir(
    data_dir: &Path,
    backup_zip_path: &Path,
) -> Result<super::archiver::PackedFileResult, UpdaterError> {
    let excludes = asrsafe_core::ExcludeRules::new(&["*.tmp".into(), "*.part".into()]);
    let candidates = super::archiver::scan_directory(data_dir, &excludes);
    let rel_files: Vec<String> = candidates
        .into_iter()
        .filter(|c| !c.relative_path.starts_with(".tmp_chunks/"))
        .map(|c| c.relative_path)
        .collect();
    let res =
        super::archiver::pack_streaming_batch(data_dir, &rel_files, backup_zip_path, None, true)?;
    Ok(res)
}

#[cfg(test)]
#[path = "updater_tests.rs"]
mod tests;
