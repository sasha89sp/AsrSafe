//! Движок проверки обновлений через GitHub Releases API, сравнение SemVer,
//! проверка SHA-256 и встроенный `CHANGELOG.md` через `include_str!`.

use std::path::Path;
use std::time::Duration;

use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::archiver::sha256_file;

pub const EMBEDDED_CHANGELOG: &str = include_str!("../../CHANGELOG.md");

#[derive(Debug, Error)]
pub enum UpdaterError {
    #[error("Ошибка сети GitHub Releases: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Некорректная версия SemVer: {0}")]
    Semver(#[from] semver::Error),
    #[error("Ошибка проверки SHA-256: {0}")]
    Archive(#[from] super::archiver::ArchiverError),
    #[error("Контрольная сумма SHA-256 не совпала (ожидалось {expected}, получено {actual})")]
    ChecksumMismatch { expected: String, actual: String },
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckResult {
    UpToDate {
        current_version: String,
    },
    UpdateAvailable {
        current_version: String,
        latest_version: String,
        release_url: String,
        notes: String,
    },
}

pub fn compare_versions(current_raw: &str, latest_tag: &str) -> Result<bool, UpdaterError> {
    let cur = Version::parse(current_raw.trim().trim_start_matches('v'))?;
    let latest = Version::parse(latest_tag.trim().trim_start_matches('v'))?;
    Ok(latest > cur)
}

pub async fn check_github_release(
    owner: &str,
    repo: &str,
    current_version: &str,
) -> Result<UpdateCheckResult, UpdaterError> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()?;

    let release: ReleaseInfo = client
        .get(&url)
        .header("User-Agent", format!("AsrSafe/{current_version}"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    if compare_versions(current_version, &release.tag_name)? {
        Ok(UpdateCheckResult::UpdateAvailable {
            current_version: current_version.to_string(),
            latest_version: release.tag_name,
            release_url: release.html_url,
            notes: release.body,
        })
    } else {
        Ok(UpdateCheckResult::UpToDate {
            current_version: current_version.to_string(),
        })
    }
}

pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<(), UpdaterError> {
    let (actual, _) = sha256_file(path)?;
    let expected = expected_hex.trim().to_lowercase();
    if actual != expected {
        return Err(UpdaterError::ChecksumMismatch { expected, actual });
    }
    Ok(())
}

/// Подбирает пакет релиза под текущую ОС (`.exe` / `.apk` / `.AppImage` / `.dmg`).
pub fn select_platform_asset<'a>(
    assets: &'a [ReleaseAsset],
    os_name: &str,
) -> Option<&'a ReleaseAsset> {
    let os_lower = os_name.to_lowercase();
    let suffix = if os_lower.contains("windows") {
        ".exe"
    } else if os_lower.contains("android") {
        ".apk"
    } else if os_lower.contains("macos") {
        ".dmg"
    } else {
        ".appimage"
    };
    assets
        .iter()
        .find(|a| a.name.to_lowercase().ends_with(suffix))
}

/// Скачивает ассет релиза на диск рядом с текущим `.exe`.
pub async fn download_release_asset(
    url: &str,
    dest_path: &Path,
    current_version: &str,
) -> Result<(), UpdaterError> {
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()?;
    let bytes = client
        .get(url)
        .header("User-Agent", format!("AsrSafe/{current_version}"))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    if let Some(parent) = dest_path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    tokio::fs::write(dest_path, &bytes)
        .await
        .map_err(super::archiver::ArchiverError::Io)?;
    Ok(())
}

/// Автоматическое резервное копирование папки `UserData/` перед самообновлением portable `.exe`.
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

/// Создаёт безопасный временный скрипт самозамены Windows portable `.exe` через rename + перезапуск.
pub fn write_windows_self_replace_script(
    current_exe: &Path,
    new_exe: &Path,
    script_path: &Path,
) -> std::io::Result<()> {
    let pid = std::process::id();
    let cur = current_exe.display();
    let new_p = new_exe.display();
    let backup = format!("{}.prev", current_exe.display());
    let script = format!(
        "@echo off\r\n\
         setlocal\r\n\
         :wait\r\n\
         tasklist /FI \"PID eq {pid}\" 2>NUL | find /I \"{pid}\" >NUL\r\n\
         if not errorlevel 1 (\r\n\
             timeout /t 1 /nobreak >NUL\r\n\
             goto wait\r\n\
         )\r\n\
         if exist \"{backup}\" del /f /q \"{backup}\"\r\n\
         move /y \"{cur}\" \"{backup}\"\r\n\
         move /y \"{new_p}\" \"{cur}\"\r\n\
         start \"\" \"{cur}\"\r\n\
         del /f /q \"%~f0\"\r\n"
    );
    if let Some(parent) = script_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(script_path, script)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_and_embedded_changelog_work() {
        assert!(compare_versions("1.0.0", "v1.0.1").expect("semver"));
        assert!(!compare_versions("1.0.0", "v1.0.0").expect("semver"));
        assert!(EMBEDDED_CHANGELOG.contains("AsrSafe"));
    }

    #[test]
    fn selects_asset_for_each_os() {
        let assets = vec![
            ReleaseAsset {
                name: "AsrSafe-windows-x86_64-portable.exe".into(),
                browser_download_url: "https://example/win.exe".into(),
                size: 100,
            },
            ReleaseAsset {
                name: "AsrSafe-android.apk".into(),
                browser_download_url: "https://example/app.apk".into(),
                size: 100,
            },
            ReleaseAsset {
                name: "AsrSafe-linux.AppImage".into(),
                browser_download_url: "https://example/app.AppImage".into(),
                size: 100,
            },
        ];
        assert_eq!(
            select_platform_asset(&assets, "Windows").map(|a| a.name.as_str()),
            Some("AsrSafe-windows-x86_64-portable.exe")
        );
        assert_eq!(
            select_platform_asset(&assets, "Android").map(|a| a.name.as_str()),
            Some("AsrSafe-android.apk")
        );
        assert_eq!(
            select_platform_asset(&assets, "Linux").map(|a| a.name.as_str()),
            Some("AsrSafe-linux.AppImage")
        );
    }
}
