//! Сканер файлов с фильтром исключений, пропуском симлинков,
//! поддержкой длинных путей Windows (`\\?\`) и проверкой стабильности size/mtime.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use walkdir::WalkDir;

use asrsafe_core::{ExcludeRules, FileCandidate};

const LOCK_RETRY_ATTEMPTS: u32 = 3;
const LOCK_RETRY_DELAY_MS: u64 = 120;

/// Преобразует абсолютный путь Windows к extended-length виду (`\\?\...`).
pub fn to_long_path(path: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let s = path.to_string_lossy();
        if s.starts_with(r"\\?\") || !path.is_absolute() {
            path.to_path_buf()
        } else if let Some(unc) = s.strip_prefix(r"\\") {
            PathBuf::from(format!(r"\\?\UNC\{unc}"))
        } else {
            PathBuf::from(format!(r"\\?\{s}"))
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        path.to_path_buf()
    }
}

pub fn scan_directory(root: &Path, excludes: &ExcludeRules) -> Vec<FileCandidate> {
    let long_root = to_long_path(root);
    let mut results = Vec::new();

    for entry in WalkDir::new(&long_root).follow_links(false) {
        let Ok(entry) = entry else {
            continue;
        };
        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&long_root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if excludes.is_excluded(&rel_str) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let mtime_unix = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        results.push(FileCandidate {
            relative_path: rel_str,
            size_bytes: meta.len(),
            mtime_unix,
        });
    }

    results.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    results
}

/// Открывает файл с мягкими повторными попытками при блокировке другим процессом.
pub fn open_with_retry(path: &Path) -> Option<File> {
    let long_path = to_long_path(path);
    for attempt in 0..LOCK_RETRY_ATTEMPTS {
        match File::open(&long_path) {
            Ok(file) => return Some(file),
            Err(err) => {
                if attempt + 1 == LOCK_RETRY_ATTEMPTS {
                    tracing::warn!(
                        target: "asrsafe::archiver::scanner",
                        path = %path.display(),
                        error = %err,
                        "Файл занят или недоступен — пропущен до следующего INC"
                    );
                    return None;
                }
                std::thread::sleep(Duration::from_millis(LOCK_RETRY_DELAY_MS));
            }
        }
    }
    None
}

/// Читает метаданные size и mtime для сверки «до / после чтения».
pub fn file_fingerprint(path: &Path) -> Option<(u64, i64)> {
    let meta = fs::metadata(to_long_path(path)).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some((meta.len(), mtime))
}
