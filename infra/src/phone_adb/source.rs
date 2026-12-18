//! `AdbBackupSource` — строго read-only реализация `BackupSource` поверх ADB
//! (USB / Wireless ADB, режим «Максимум»: `/sdcard`, `Android/obb`, виртуальные
//! выгрузки `_exports/packages.json`, `_exports/diagnostics.json`, `_exports/apks/`,
//! а также опциональный Root-поток `_root/data_data/<pkg>.tar`).

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use asrsafe_core::{
    BackupCapability, BackupSource, BackupSourceError, PhoneCategory, PhoneDevice,
    PhonePackageRecord, SourceEntry,
};

use super::parser::{
    is_safe_remote_rel_path, is_valid_package_name, parse_stat_listing, shell_single_quote,
    AdbBackupDiagnostics,
};
use super::AdbClient;

const STORAGE_PREFIX: &str = "/sdcard";
const EXPORT_PACKAGES_PATH: &str = "_exports/packages.json";
const EXPORT_DIAG_PATH: &str = "_exports/diagnostics.json";
const EXPORT_APKS_PREFIX: &str = "_exports/apks/";
const ROOT_DATA_PREFIX: &str = "_root/data_data/";

/// Опции чтения через ADB.
#[derive(Debug, Clone, Default)]
pub struct AdbSourceOptions {
    pub include_apks_obb: bool,
    pub include_system_packages: bool,
    pub allow_root_app_data: bool,
    pub root_packages: Vec<String>,
}

/// Read-only адаптер смартфона через ADB, совместимый с `pack_streaming_batch_from_source`.
pub struct AdbBackupSource {
    client: AdbClient,
    device: PhoneDevice,
    diagnostics: AdbBackupDiagnostics,
    capability: BackupCapability,
    options: AdbSourceOptions,
    packages: Vec<PhonePackageRecord>,
    apk_virtual_map: BTreeMap<String, (String, u64)>,
    virtual_json: BTreeMap<String, Vec<u8>>,
}

impl AdbBackupSource {
    /// Открывает read-only источник ADB и подготавливает диагностические метаданные.
    pub fn open(
        client: AdbClient,
        device: PhoneDevice,
        diagnostics: AdbBackupDiagnostics,
        options: AdbSourceOptions,
    ) -> Result<Self, BackupSourceError> {
        let capability = device.capabilities();
        let packages = client
            .list_packages(
                &device.serial,
                &device.device_id,
                options.include_system_packages,
                options.include_apks_obb,
            )
            .unwrap_or_default();

        let mut apk_virtual_map = BTreeMap::new();
        if options.include_apks_obb {
            for pkg in &packages {
                if pkg.is_system {
                    continue;
                }
                for abs_apk in &pkg.apk_paths {
                    if let Some(filename) = abs_apk.rsplit('/').next() {
                        if filename.ends_with(".apk") {
                            let size_cmd = format!("stat -c '%s' {}", shell_single_quote(abs_apk));
                            let size_bytes = client
                                .shell_text(&device.serial, &size_cmd)
                                .ok()
                                .and_then(|s| s.trim().parse::<u64>().ok())
                                .unwrap_or(0);
                            if size_bytes > 0 {
                                let virt =
                                    format!("{EXPORT_APKS_PREFIX}{}/{filename}", pkg.package_name);
                                apk_virtual_map.insert(virt, (abs_apk.clone(), size_bytes));
                            }
                        }
                    }
                }
            }
        }

        let mut virtual_json = BTreeMap::new();
        if let Ok(bytes) = serde_json::to_vec_pretty(&packages) {
            virtual_json.insert(EXPORT_PACKAGES_PATH.to_string(), bytes);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&diagnostics) {
            virtual_json.insert(EXPORT_DIAG_PATH.to_string(), bytes);
        }

        Ok(Self {
            client,
            device,
            diagnostics,
            capability,
            options,
            packages,
            apk_virtual_map,
            virtual_json,
        })
    }

    pub fn device(&self) -> &PhoneDevice {
        &self.device
    }

    pub fn diagnostics(&self) -> &AdbBackupDiagnostics {
        &self.diagnostics
    }

    pub fn packages(&self) -> &[PhonePackageRecord] {
        &self.packages
    }

    fn list_sdcard_dir(&self, rel_dir: &str, category: PhoneCategory) -> Vec<SourceEntry> {
        let trimmed = rel_dir.trim_matches('/');
        if trimmed.is_empty() || !is_safe_remote_rel_path(trimmed) {
            return Vec::new();
        }
        let remote = format!("{STORAGE_PREFIX}/{trimmed}");
        let cmd = format!(
            "if [ -d {p} ]; then find {p} -maxdepth 6 -type f -exec stat -c '%s\\t%Y\\t%n' {{}} + 2>/dev/null; fi",
            p = shell_single_quote(&remote)
        );
        match self.client.shell_text(&self.device.serial, &cmd) {
            Ok(out) => parse_stat_listing(&out, STORAGE_PREFIX, Some(category)),
            Err(_) => Vec::new(),
        }
    }

    fn open_sdcard_stream(&self, rel_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        if !is_safe_remote_rel_path(rel_path) {
            return Err(BackupSourceError::NotFound(rel_path.to_string()));
        }
        let remote = format!("{STORAGE_PREFIX}/{}", rel_path.replace('\\', "/"));
        let cmd = format!("cat {}", shell_single_quote(&remote));
        self.client.runner().spawn_stdout(&[
            String::from("-s"),
            self.device.serial.clone(),
            String::from("exec-out"),
            cmd,
        ])
    }

    fn open_apk_stream(&self, virt_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        let (abs_apk, _) = self
            .apk_virtual_map
            .get(virt_path)
            .ok_or_else(|| BackupSourceError::NotFound(virt_path.to_string()))?;
        let cmd = format!("cat {}", shell_single_quote(abs_apk));
        self.client.runner().spawn_stdout(&[
            String::from("-s"),
            self.device.serial.clone(),
            String::from("exec-out"),
            cmd,
        ])
    }

    fn measure_root_tar_size(&self, pkg: &str) -> Option<u64> {
        let tar_cmd = format!("tar -cf - -C /data/data {} | wc -c", shell_single_quote(pkg));
        let shell_cmd = if self.diagnostics.adb_root_available {
            tar_cmd
        } else {
            format!("su -c {}", shell_single_quote(&tar_cmd))
        };
        self.client
            .shell_text(&self.device.serial, &shell_cmd)
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .filter(|&n| n > 0)
    }

    fn open_root_tar_stream(&self, rel_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        if !self.options.allow_root_app_data || !self.device.has_root {
            return Err(BackupSourceError::RootRequired(rel_path.to_string()));
        }
        let Some(pkg_tar) = rel_path.strip_prefix(ROOT_DATA_PREFIX) else {
            return Err(BackupSourceError::NotFound(rel_path.to_string()));
        };
        let Some(pkg) = pkg_tar.strip_suffix(".tar") else {
            return Err(BackupSourceError::NotFound(rel_path.to_string()));
        };
        if !is_valid_package_name(pkg) {
            return Err(BackupSourceError::NotFound(rel_path.to_string()));
        }

        let tar_cmd = format!("tar -cf - -C /data/data {}", shell_single_quote(pkg));
        let shell_cmd = if self.diagnostics.adb_root_available {
            tar_cmd
        } else {
            format!("su -c {}", shell_single_quote(&tar_cmd))
        };
        self.client.runner().spawn_stdout(&[
            String::from("-s"),
            self.device.serial.clone(),
            String::from("exec-out"),
            shell_cmd,
        ])
    }
}

impl BackupSource for AdbBackupSource {
    fn source_id(&self) -> &str {
        &self.device.device_id
    }

    fn capabilities(&self) -> &BackupCapability {
        &self.capability
    }

    fn list_entries(&self) -> Result<Vec<SourceEntry>, BackupSourceError> {
        let mut entries = Vec::new();
        let now = self.device.last_seen_unix;

        // 1. Стандартные общедоступные каталоги /sdcard (read-only)
        let dirs: &[(&str, PhoneCategory)] = &[
            ("DCIM", PhoneCategory::PhotosVideo),
            ("Pictures", PhoneCategory::PhotosVideo),
            ("Movies", PhoneCategory::PhotosVideo),
            ("Documents", PhoneCategory::DocumentsDownloads),
            ("Download", PhoneCategory::DocumentsDownloads),
            ("Android/media/org.telegram.messenger", PhoneCategory::MessengerMedia),
            ("Android/media/com.whatsapp", PhoneCategory::MessengerMedia),
            ("Telegram", PhoneCategory::MessengerMedia),
            ("WhatsApp/Media", PhoneCategory::MessengerMedia),
        ];
        for (rel, cat) in dirs {
            entries.extend(self.list_sdcard_dir(rel, *cat));
        }

        // 2. Диагностические метаданные и реестр пакетов (всегда read-only, малый объём)
        for (path, bytes) in &self.virtual_json {
            entries.push(SourceEntry {
                relative_path: path.clone(),
                size_bytes: bytes.len() as u64,
                mtime_unix: now,
                is_dir: false,
                category_hint: Some(PhoneCategory::AppsApkObb),
            });
        }

        // 3. OBB и split-APK (только если пользователь явно включил категорию APK/OBB)
        if self.options.include_apks_obb {
            entries.extend(self.list_sdcard_dir("Android/obb", PhoneCategory::AppsApkObb));
            for (virt, (_, size_bytes)) in &self.apk_virtual_map {
                entries.push(SourceEntry {
                    relative_path: virt.clone(),
                    size_bytes: *size_bytes,
                    mtime_unix: now,
                    is_dir: false,
                    category_hint: Some(PhoneCategory::AppsApkObb),
                });
            }
        }

        // 4. Опциональный Root-режим (/data/data/<pkg>.tar)
        if self.options.allow_root_app_data && self.device.has_root {
            let targets: Vec<String> = if self.options.root_packages.is_empty() {
                self.packages
                    .iter()
                    .filter(|p| !p.is_system)
                    .map(|p| p.package_name.clone())
                    .collect()
            } else {
                self.options
                    .root_packages
                    .iter()
                    .filter(|p| is_valid_package_name(p))
                    .cloned()
                    .collect()
            };
            for pkg in targets {
                if let Some(size_bytes) = self.measure_root_tar_size(&pkg) {
                    entries.push(SourceEntry {
                        relative_path: format!("{ROOT_DATA_PREFIX}{pkg}.tar"),
                        size_bytes,
                        mtime_unix: now,
                        is_dir: false,
                        category_hint: Some(PhoneCategory::AppDataRoot),
                    });
                }
            }
        }

        Ok(entries)
    }

    fn open_read(&self, rel_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        let norm = rel_path.replace('\\', "/");
        if let Some(bytes) = self.virtual_json.get(&norm) {
            return Ok(Box::new(Cursor::new(bytes.clone())));
        }
        if norm.starts_with(EXPORT_APKS_PREFIX) {
            return self.open_apk_stream(&norm);
        }
        if norm.starts_with(ROOT_DATA_PREFIX) {
            return self.open_root_tar_stream(&norm);
        }
        self.open_sdcard_stream(&norm)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::archiver::pack_streaming_batch_from_source;
    use crate::phone_adb::AdbRunner;

    struct MockAdbRunner {
        has_root: bool,
        sdk: u32,
        unauthorized: bool,
    }

    impl AdbRunner for MockAdbRunner {
        fn run(&self, args: &[String]) -> Result<Vec<u8>, BackupSourceError> {
            let joined = args.join(" ");
            if joined == "version" {
                return Ok(b"Android Debug Bridge version 1.0.41\n".to_vec());
            }
            if joined == "devices -l" {
                let state = if self.unauthorized { "unauthorized" } else { "device" };
                return Ok(format!(
                    "List of devices attached\nMOCK123\t{state} model:Pixel_9_Pro device:komodo\n"
                )
                .into_bytes());
            }
            if self.unauthorized {
                return Err(BackupSourceError::AdbUnauthorized);
            }
            if joined.contains("ro.build.version.sdk") {
                return Ok(format!("{}\n", self.sdk).into_bytes());
            }
            if joined.contains("ro.product.manufacturer") {
                return Ok(b"Google\n".to_vec());
            }
            if joined.contains("ro.product.model") {
                return Ok(b"Pixel 9 Pro\n".to_vec());
            }
            if joined.ends_with(" su -c id") {
                return if self.has_root {
                    Ok(b"uid=0(root) gid=0(root)\n".to_vec())
                } else {
                    Err(BackupSourceError::RootRequired("no su".to_string()))
                };
            }
            if joined.ends_with(" id") {
                return Ok(b"uid=2000(shell) gid=2000(shell)\n".to_vec());
            }
            if joined.contains("pm list packages -f -3") {
                return Ok(b"package:/data/app/tg/base.apk=org.telegram.messenger\n".to_vec());
            }
            if joined.contains("pm path org.telegram.messenger") {
                return Ok(b"package:/data/app/tg/base.apk\npackage:/data/app/tg/split_arm64.apk\n".to_vec());
            }
            if joined.contains("dumpsys package") {
                return Ok(b"  versionCode=5100 minSdk=23\n  versionName=11.4.2\n".to_vec());
            }
            if joined.contains("stat -c '%s' '/data/app/tg/base.apk'") {
                return Ok(b"14\n".to_vec());
            }
            if joined.contains("stat -c '%s' '/data/app/tg/split_arm64.apk'") {
                return Ok(b"15\n".to_vec());
            }
            if joined.contains("wc -c") {
                return Ok(b"15\n".to_vec());
            }
            if joined.contains("/sdcard/DCIM") {
                return Ok(b"11\t1700000001\t/sdcard/DCIM/photo.jpg\n".to_vec());
            }
            if joined.contains("Android/obb") {
                return Ok(b"org.telegram.messenger\n".to_vec());
            }
            Ok(Vec::new())
        }

        fn spawn_stdout(&self, args: &[String]) -> Result<Box<dyn Read + Send>, BackupSourceError> {
            let joined = args.join(" ");
            if joined.contains("photo.jpg") {
                return Ok(Box::new(Cursor::new(b"jpeg-stream".to_vec())));
            }
            if joined.contains("base.apk") {
                return Ok(Box::new(Cursor::new(b"apk-base-bytes".to_vec())));
            }
            if joined.contains("split_arm64.apk") {
                return Ok(Box::new(Cursor::new(b"apk-split-bytes".to_vec())));
            }
            if joined.contains("tar -cf -") {
                return Ok(Box::new(Cursor::new(b"root-tar-stream".to_vec())));
            }
            Err(BackupSourceError::NotFound(joined))
        }
    }

    #[test]
    fn unauthorized_device_maps_to_clear_error() {
        let client = AdbClient::with_runner(
            Arc::new(MockAdbRunner { has_root: false, sdk: 34, unauthorized: true }),
            "adb",
        );
        let devs = client.list_devices().expect("list");
        let err = client.inspect_device(&devs[0]).expect_err("must reject unauthorized");
        assert!(matches!(err, BackupSourceError::AdbUnauthorized));
    }

    #[test]
    fn adb_source_enforces_root_guard_and_packs_to_zip64() {
        let client = AdbClient::with_runner(
            Arc::new(MockAdbRunner { has_root: false, sdk: 34, unauthorized: false }),
            "adb",
        );
        let devs = client.list_devices().expect("list");
        let (dev, diag) = client.inspect_device(&devs[0]).expect("inspect");
        assert!(diag.adb_backup_restricted);
        assert!(!dev.has_root);

        let src = AdbBackupSource::open(
            client,
            dev,
            diag,
            AdbSourceOptions {
                include_apks_obb: true,
                allow_root_app_data: true,
                ..Default::default()
            },
        )
        .expect("open");

        let entries = src.list_entries().expect("entries");
        assert!(entries.iter().any(|e| e.relative_path == "DCIM/photo.jpg"));
        assert!(entries.iter().any(|e| e.relative_path == EXPORT_PACKAGES_PATH));
        assert!(entries.iter().any(|e| e.relative_path.ends_with("split_arm64.apk")));
        // Без Root раздел /data/data не должен попадать в список и обязан вернуть RootRequired
        assert!(!entries.iter().any(|e| e.relative_path.starts_with(ROOT_DATA_PREFIX)));
        let root_err = src.open_read("_root/data_data/org.telegram.messenger.tar");
        assert!(matches!(root_err, Err(BackupSourceError::RootRequired(_))));

        let tmp = std::env::temp_dir().join(format!("asrsafe_adb_test_{}.zip", uuid::Uuid::new_v4()));
        let res = pack_streaming_batch_from_source(&src, &entries, &tmp, Some("pw123"), false)
            .expect("pack zip64");
        assert!(res.packed_files.len() >= 4);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn adb_source_exposes_root_tar_only_when_root_present() {
        let client = AdbClient::with_runner(
            Arc::new(MockAdbRunner { has_root: true, sdk: 33, unauthorized: false }),
            "adb",
        );
        let devs = client.list_devices().expect("list");
        let (dev, diag) = client.inspect_device(&devs[0]).expect("inspect");
        assert!(dev.has_root);

        let src = AdbBackupSource::open(
            client,
            dev,
            diag,
            AdbSourceOptions {
                allow_root_app_data: true,
                ..Default::default()
            },
        )
        .expect("open");
        let mut reader = src
            .open_read("_root/data_data/org.telegram.messenger.tar")
            .expect("root stream");
        let mut buf = Vec::new();
        reader.read_to_end(&mut buf).expect("read");
        assert_eq!(buf, b"root-tar-stream");
    }
}
