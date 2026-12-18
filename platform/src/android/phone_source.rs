//! Локальный read-only источник данных на самом Android-устройстве (`AndroidPhoneSource`).
//!
//! Читает:
//! - экспорты Kotlin-моста `AsrSafeDeviceExporter.kt` (`device_bridge/exports/`:
//!   `contacts.vcf`, `sms_and_calls.json`, `packages.json`),
//! - общедоступные каталоги `/sdcard/{DCIM,Pictures,Movies,Documents,Download,Android/media,...}`
//!   и `/sdcard/Android/obb/` (при наличии разрешения).
//!
//! Никогда не удаляет и не изменяет файлы пользователя.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use asrsafe_core::{
    BackupCapability, BackupSource, BackupSourceError, PhoneCategory, PhoneTransportKind,
    SourceEntry,
};

use crate::common::DeviceHealthState;

pub const BRIDGE_DIR_NAME: &str = "device_bridge";
pub const EXPORTS_DIR_NAME: &str = "exports";
pub const STATUS_FILE_NAME: &str = "status.json";
pub const REQUEST_FLAG_NAME: &str = ".export_request";

fn bridge_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(BRIDGE_DIR_NAME)
}

/// Читает `status.json`, подготовленный `AsrSafeDeviceExporter.kt`.
pub fn read_device_health(data_dir: &Path) -> Result<DeviceHealthState, String> {
    let path = bridge_dir(data_dir).join(STATUS_FILE_NAME);
    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Снимок Android ещё не создан ({}): {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("Ошибка чтения status.json: {e}"))
}

/// Подает сигнал Kotlin-сервису `AsrSafeForegroundService` выполнить read-only экспорт.
pub fn request_kotlin_export(data_dir: &Path) -> Result<(), String> {
    let dir = bridge_dir(data_dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join(REQUEST_FLAG_NAME), b"1").map_err(|e| e.to_string())
}

fn is_cache_segment(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower.split('/').any(|seg| {
        matches!(
            seg,
            "cache"
                | "caches"
                | "thumbnails"
                | ".thumbnails"
                | "stickers_cache"
                | "telegram cache"
                | "tmp"
        )
    })
}

fn mtime_unix(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn walk_dir_limited(
    root: &Path,
    prefix_rel: &str,
    cat: PhoneCategory,
    depth_left: usize,
    out: &mut Vec<SourceEntry>,
) {
    if depth_left == 0 || !root.is_dir() {
        return;
    }
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for item in rd.flatten() {
        let Ok(ft) = item.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let name = item.file_name().to_string_lossy().to_string();
        let rel = if prefix_rel.is_empty() {
            name
        } else {
            format!("{prefix_rel}/{name}")
        };
        if is_cache_segment(&rel) {
            continue;
        }
        if ft.is_dir() {
            walk_dir_limited(&item.path(), &rel, cat, depth_left - 1, out);
        } else if ft.is_file() {
            if let Ok(meta) = item.metadata() {
                out.push(SourceEntry {
                    relative_path: rel,
                    size_bytes: meta.len(),
                    mtime_unix: mtime_unix(&meta),
                    is_dir: false,
                    category_hint: Some(cat),
                });
            }
        }
    }
}

/// Строго read-only `BackupSource` для автономного бэкапа с Android-смартфона.
pub struct AndroidPhoneSource {
    source_id: String,
    data_dir: PathBuf,
    storage_root: PathBuf,
    include_obb: bool,
    caps: BackupCapability,
}

impl AndroidPhoneSource {
    pub fn new(
        data_dir: PathBuf,
        storage_root: PathBuf,
        include_obb: bool,
        has_root: bool,
        sdk: u32,
    ) -> Self {
        Self {
            source_id: format!("android-local-{sdk}"),
            data_dir,
            storage_root,
            include_obb,
            caps: BackupCapability::for_transport(PhoneTransportKind::OnDevice, has_root, sdk),
        }
    }

    fn resolve_safe(&self, rel_path: &str) -> Result<PathBuf, BackupSourceError> {
        let norm = rel_path.replace('\\', "/");
        if norm.is_empty()
            || norm.starts_with('/')
            || norm.contains(':')
            || norm
                .split('/')
                .any(|s| s.is_empty() || s == "." || s == "..")
        {
            return Err(BackupSourceError::NotFound(norm));
        }
        if let Some(rest) = norm.strip_prefix("_exports/") {
            Ok(bridge_dir(&self.data_dir).join(EXPORTS_DIR_NAME).join(rest))
        } else {
            Ok(self.storage_root.join(norm))
        }
    }
}

impl BackupSource for AndroidPhoneSource {
    fn source_id(&self) -> &str {
        &self.source_id
    }

    fn capabilities(&self) -> &BackupCapability {
        &self.caps
    }

    fn list_entries(&self) -> Result<Vec<SourceEntry>, BackupSourceError> {
        let mut out = Vec::new();
        let exports_dir = bridge_dir(&self.data_dir).join(EXPORTS_DIR_NAME);
        if exports_dir.is_dir() {
            walk_dir_limited(
                &exports_dir,
                "_exports",
                PhoneCategory::ContactsVcf,
                2,
                &mut out,
            );
        }

        let roots: &[(&str, PhoneCategory)] = &[
            ("DCIM", PhoneCategory::PhotosVideo),
            ("Pictures", PhoneCategory::PhotosVideo),
            ("Movies", PhoneCategory::PhotosVideo),
            ("Documents", PhoneCategory::DocumentsDownloads),
            ("Download", PhoneCategory::DocumentsDownloads),
            (
                "Android/media/org.telegram.messenger",
                PhoneCategory::MessengerMedia,
            ),
            ("Android/media/com.whatsapp", PhoneCategory::MessengerMedia),
        ];
        for (rel, cat) in roots {
            walk_dir_limited(&self.storage_root.join(rel), rel, *cat, 6, &mut out);
        }
        if self.include_obb {
            walk_dir_limited(
                &self.storage_root.join("Android/obb"),
                "Android/obb",
                PhoneCategory::AppsApkObb,
                4,
                &mut out,
            );
        }
        Ok(out)
    }

    fn open_read(&self, rel_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        let path = self.resolve_safe(rel_path)?;
        if !path.is_file() {
            return Err(BackupSourceError::NotFound(rel_path.to_string()));
        }
        let file = File::open(&path)?;
        Ok(Box::new(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_phone_source_reads_exports_and_skips_caches() {
        let base = std::env::temp_dir().join(format!("asrsafe_android_src_{}", std::process::id()));
        let data_dir = base.join("data");
        let sdcard = base.join("sdcard");
        let exports = bridge_dir(&data_dir).join(EXPORTS_DIR_NAME);
        fs::create_dir_all(&exports).expect("exports");
        fs::create_dir_all(sdcard.join("DCIM/Camera")).expect("dcim");
        fs::create_dir_all(sdcard.join("DCIM/.thumbnails")).expect("thumbs");
        fs::write(exports.join("contacts.vcf"), b"BEGIN:VCARD\nEND:VCARD\n").expect("vcf");
        fs::write(sdcard.join("DCIM/Camera/a.jpg"), b"img").expect("img");
        fs::write(sdcard.join("DCIM/.thumbnails/t.jpg"), b"skip").expect("thumb");

        let src = AndroidPhoneSource::new(data_dir.clone(), sdcard, false, false, 34);
        let entries = src.list_entries().expect("list");
        assert!(entries
            .iter()
            .any(|e| e.relative_path == "_exports/contacts.vcf"));
        assert!(entries
            .iter()
            .any(|e| e.relative_path == "DCIM/Camera/a.jpg"));
        assert!(!entries
            .iter()
            .any(|e| e.relative_path.contains(".thumbnails")));

        let mut buf = Vec::new();
        src.open_read("_exports/contacts.vcf")
            .expect("open")
            .read_to_end(&mut buf)
            .expect("read");
        assert!(buf.starts_with(b"BEGIN:VCARD"));
        assert!(src.open_read("../secret").is_err());

        let _ = fs::remove_dir_all(&base);
    }
}
