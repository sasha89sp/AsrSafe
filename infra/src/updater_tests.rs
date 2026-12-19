//! Модульные тесты `infra/src/updater.rs`.

use super::*;

#[test]
fn normalizes_github_repo_variants() {
    assert_eq!(
        normalize_github_repo("https://github.com/sasha89sp/AsrSafe/").expect("url"),
        Some(("sasha89sp".into(), "AsrSafe".into()))
    );
    assert_eq!(
        normalize_github_repo("github.com/sasha89sp/AsrSafe.git").expect("git"),
        Some(("sasha89sp".into(), "AsrSafe".into()))
    );
    assert_eq!(
        normalize_github_repo("sasha89sp/AsrSafe").expect("short"),
        Some(("sasha89sp".into(), "AsrSafe".into()))
    );
    assert_eq!(normalize_github_repo("   ").expect("empty"), None);
    assert!(normalize_github_repo("invalid/repo/extra").is_err());
}

#[test]
fn parses_checksums_and_prerelease_channels() {
    let hash = "a".repeat(64);
    let txt = format!("{hash}  AsrSafe-windows-x64.exe\n# comment\n");
    assert_eq!(
        parse_checksums_txt(&txt, "AsrSafe-windows-x64.exe"),
        Some(hash)
    );
    assert_eq!(parse_checksums_txt(&txt, "other.exe"), None);
    assert!(is_prerelease_version("v1.0.0-rc-12"));
    assert!(!is_prerelease_version("1.0.0"));
    assert!(compare_versions("1.0.0", "v1.0.1").expect("semver"));
    assert!(!compare_versions("1.0.0", "v1.0.0").expect("semver"));
    assert!(EMBEDDED_CHANGELOG.contains("AsrSafe"));
}

#[test]
fn selects_asset_by_os_and_arch() {
    let mk = |name: &str| ReleaseAsset {
        name: name.into(),
        browser_download_url: format!("https://example/{name}"),
        size: 2048,
    };
    let assets = vec![
        mk("AsrSafe-windows-x64.exe"),
        mk("AsrSafe-macos-arm64.zip"),
        mk("AsrSafe-macos-x64.zip"),
        mk("AsrSafe-android.apk"),
        mk("AsrSafe-linux-x64.tar.gz"),
    ];
    assert_eq!(
        select_platform_asset_for_arch(&assets, "Windows", "x86_64").map(|a| a.name.as_str()),
        Some("AsrSafe-windows-x64.exe")
    );
    assert_eq!(
        select_platform_asset_for_arch(&assets, "macOS", "aarch64").map(|a| a.name.as_str()),
        Some("AsrSafe-macos-arm64.zip")
    );
    assert_eq!(
        select_platform_asset_for_arch(&assets, "macOS", "x86_64").map(|a| a.name.as_str()),
        Some("AsrSafe-macos-x64.zip")
    );
    assert_eq!(
        select_platform_asset_for_arch(&assets, "Android", "aarch64").map(|a| a.name.as_str()),
        Some("AsrSafe-android.apk")
    );
    assert_eq!(
        select_platform_asset_for_arch(&assets, "Linux", "x86_64").map(|a| a.name.as_str()),
        Some("AsrSafe-linux-x64.tar.gz")
    );
}
