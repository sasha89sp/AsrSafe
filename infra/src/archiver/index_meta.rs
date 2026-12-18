//! Служебные артефакты резервной копии:
//! - Зашифрованный `index.zip` (карта «имя файла → пакет» для поиска внутри 200 ГБ).
//! - `README_RESTORE.txt` (памятка распаковки через WinRAR без секретов).
//! - `manifest.txt` (SHA-256 контрольные суммы всех пакетов).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use super::scanner::to_long_path;
use super::ArchiverError;

pub const INDEX_ZIP_NAME: &str = "index.zip";
pub const INDEX_JSON_ENTRY: &str = "index.json";
pub const README_RESTORE_NAME: &str = "README_RESTORE.txt";
pub const MANIFEST_NAME: &str = "manifest.txt";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexEntry {
    pub relative_path: String,
    pub batch_name: String,
    pub size_bytes: u64,
    pub mtime_unix: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupIndex {
    pub task_name: String,
    pub entries: Vec<IndexEntry>,
}

impl BackupIndex {
    pub fn search(&self, query: &str) -> Vec<&IndexEntry> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        self.entries
            .iter()
            .filter(|e| e.relative_path.to_lowercase().contains(&q))
            .collect()
    }
}

pub fn write_encrypted_index(
    index: &BackupIndex,
    output_path: &Path,
    password: Option<&str>,
) -> Result<(), ArchiverError> {
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec_pretty(index)?;
    let file = File::create(to_long_path(output_path))?;
    let mut zip = ZipWriter::new(file);

    let mut opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    if let Some(pwd) = password {
        if !pwd.is_empty() {
            opts = opts.with_aes_encryption(AesMode::Aes256, pwd);
        }
    }

    zip.start_file(INDEX_JSON_ENTRY, opts)?;
    zip.write_all(&json)?;
    let mut file = zip.finish()?;
    file.flush()?;
    Ok(())
}

pub fn read_encrypted_index(
    index_path: &Path,
    password: Option<&str>,
) -> Result<BackupIndex, ArchiverError> {
    let file = File::open(to_long_path(index_path))?;
    let mut archive = ZipArchive::new(file)?;
    let raw = match password {
        Some(pwd) if !pwd.is_empty() => {
            let mut zf = archive
                .by_index_decrypt(0, pwd.as_bytes())
                .map_err(|_| ArchiverError::InvalidPassword)?;
            let mut buf = Vec::new();
            zf.read_to_end(&mut buf)
                .map_err(|_| ArchiverError::InvalidPassword)?;
            buf
        }
        _ => {
            let mut zf = archive.by_index(0)?;
            let mut buf = Vec::new();
            zf.read_to_end(&mut buf)?;
            buf
        }
    };
    let index: BackupIndex = serde_json::from_slice(&raw)?;
    Ok(index)
}

pub fn write_restore_readme(output_path: &Path, task_name: &str) -> Result<(), ArchiverError> {
    let text = format!(
        "AsrSafe — Памятка по восстановлению резервной копии\n\
         Задача: {task_name}\n\n\
         1. Каждый файл Batch_NNN.zip (или INC_NN.zip) является независимым ZIP64-архивом.\n\
         2. Откройте нужный архив в WinRAR (или 7-Zip) и введите пароль шифрования AES-256.\n\
         3. Внутри находится поток payload.tar — извлеките его содержимое в НОВУЮ папку\n\
            (например, {task_name}_Restored_YYYY-MM-DD), чтобы не перезаписать оригиналы.\n\
         4. Контрольные суммы SHA-256 указаны в файле manifest.txt.\n\
         5. Пароль в этой памятке намеренно НЕ хранится.\n"
    );
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(to_long_path(output_path), text)?;
    Ok(())
}

pub fn write_manifest(
    output_path: &Path,
    items: &[(String, String, u64)],
) -> Result<(), ArchiverError> {
    let mut lines = vec![
        "# AsrSafe SHA-256 Manifest".to_string(),
        "# format: <sha256>  <size_bytes>  <archive_name>".to_string(),
    ];
    for (name, sha256, size) in items {
        lines.push(format!("{sha256}  {size}  {name}"));
    }
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(to_long_path(output_path), lines.join("\n"))?;
    Ok(())
}
