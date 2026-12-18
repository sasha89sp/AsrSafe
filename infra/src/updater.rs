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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_and_embedded_changelog_work() {
        assert!(compare_versions("1.0.0", "v1.0.1").expect("semver"));
        assert!(!compare_versions("1.0.0", "v1.0.0").expect("semver"));
        assert!(EMBEDDED_CHANGELOG.contains("AsrSafe"));
    }
}
