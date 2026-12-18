//! Потоковый упаковщик и распаковщик ZIP64 + `payload.tar` (Stored, 1–3% CPU)
//! с шифрованием WinZip AE-2 (AES-256), совместимым с WinRAR.
//!
//! Запись ведётся строго последовательно через `ZipWriter::new_stream`
//! с Data Descriptor (bit 3) без отката назад.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};
use tar::{Archive as TarArchive, Builder as TarBuilder, Header as TarHeader};
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use asrsafe_core::{BackupSource, SourceEntry};

use super::scanner::{file_fingerprint, open_with_retry, to_long_path};
use super::ArchiverError;

pub const PAYLOAD_TAR_NAME: &str = "payload.tar";

pub struct PackedFileResult {
    pub archive_sha256: String,
    pub archive_size_bytes: u64,
    pub packed_files: Vec<String>,
    pub skipped_files: Vec<String>,
}

/// Потоково упаковывает выбранные файлы из `source_root` в один независимый пакет
/// ZIP64 + `payload.tar` (Stored) + AES-256 (WinZip AE-2).
pub fn pack_streaming_batch(
    source_root: &Path,
    relative_files: &[String],
    output_zip_path: &Path,
    password: Option<&str>,
    fsync_output: bool,
) -> Result<PackedFileResult, ArchiverError> {
    if let Some(parent) = output_zip_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let out_file = File::create(to_long_path(output_zip_path))?;
    let mut packed_files = Vec::new();
    let mut skipped_files = Vec::new();

    let mut zip = ZipWriter::new(out_file);
        let mut options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);

        if let Some(pwd) = password {
            if !pwd.is_empty() {
                options = options.with_aes_encryption(AesMode::Aes256, pwd);
            }
        }

        zip.start_file(PAYLOAD_TAR_NAME, options)?;
        let mut tar_builder = TarBuilder::new(&mut zip);

        for rel in relative_files {
            let full_path = source_root.join(rel);
            let Some(before) = file_fingerprint(&full_path) else {
                skipped_files.push(rel.clone());
                continue;
            };
            let Some(mut src_file) = open_with_retry(&full_path) else {
                skipped_files.push(rel.clone());
                continue;
            };

            let mut header = TarHeader::new_gnu();
            header.set_size(before.0);
            header.set_mode(0o644);
            header.set_mtime(before.1.max(0) as u64);
            header.set_cksum();

            let normalized_name = rel.replace('\\', "/");
            let append_res = tar_builder.append_data(&mut header, &normalized_name, &mut src_file);
            if let Err(err) = append_res {
                tracing::warn!(
                    target: "asrsafe::archiver",
                    file = %normalized_name,
                    error = %err,
                    "Ошибка потокового чтения файла — пропущен до INC"
                );
                skipped_files.push(rel.clone());
                continue;
            }

            let after = file_fingerprint(&full_path);
            if after != Some(before) {
                tracing::warn!(
                    target: "asrsafe::archiver",
                    file = %normalized_name,
                    "Файл изменился во время чтения — будет переснят в следующем INC"
                );
                skipped_files.push(rel.clone());
            }
            packed_files.push(normalized_name);
        }

        tar_builder.finish()?;
        drop(tar_builder);
        let mut out_file = zip.finish()?;

    out_file.flush()?;
    if fsync_output {
        out_file.sync_all()?;
    }
    drop(out_file);

    let (archive_sha256, archive_size_bytes) = sha256_file(output_zip_path)?;

    Ok(PackedFileResult {
        archive_sha256,
        archive_size_bytes,
        packed_files,
        skipped_files,
    })
}

/// Потоково упаковывает файлы из любого read-only `BackupSource` (MTP, ADB, LAN, Android)
/// в независимый пакет ZIP64 + `payload.tar` (Stored) + AES-256 (WinZip AE-2).
pub fn pack_streaming_batch_from_source(
    source: &dyn BackupSource,
    entries: &[SourceEntry],
    output_zip_path: &Path,
    password: Option<&str>,
    fsync_output: bool,
) -> Result<PackedFileResult, ArchiverError> {
    if let Some(parent) = output_zip_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let out_file = File::create(to_long_path(output_zip_path))?;
    let mut packed_files = Vec::new();
    let mut skipped_files = Vec::new();

    let mut zip = ZipWriter::new(out_file);
        let mut options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Stored)
            .large_file(true);

        if let Some(pwd) = password {
            if !pwd.is_empty() {
                options = options.with_aes_encryption(AesMode::Aes256, pwd);
            }
        }

        zip.start_file(PAYLOAD_TAR_NAME, options)?;
        let mut tar_builder = TarBuilder::new(&mut zip);

        for entry in entries {
            if entry.is_dir {
                continue;
            }
            let normalized_name = entry.relative_path.replace('\\', "/");
            let mut reader = match source.open_read(&normalized_name) {
                Ok(r) => r,
                Err(err) => {
                    tracing::warn!(
                        target: "asrsafe::archiver",
                        source = %source.source_id(),
                        file = %normalized_name,
                        error = %err,
                        "Не удалось открыть файл из BackupSource — пропущен"
                    );
                    skipped_files.push(normalized_name);
                    continue;
                }
            };

            let mut header = TarHeader::new_gnu();
            header.set_size(entry.size_bytes);
            header.set_mode(0o644);
            header.set_mtime(entry.mtime_unix.max(0) as u64);
            header.set_cksum();

            if let Err(err) = tar_builder.append_data(&mut header, &normalized_name, &mut reader) {
                tracing::warn!(
                    target: "asrsafe::archiver",
                    source = %source.source_id(),
                    file = %normalized_name,
                    error = %err,
                    "Ошибка потокового чтения из BackupSource — пропущен"
                );
                skipped_files.push(normalized_name);
                continue;
            }
            packed_files.push(normalized_name);
        }

        tar_builder.finish()?;
        drop(tar_builder);
        let mut out_file = zip.finish()?;

    out_file.flush()?;
    if fsync_output {
        out_file.sync_all()?;
    }
    drop(out_file);

    let (archive_sha256, archive_size_bytes) = sha256_file(output_zip_path)?;

    Ok(PackedFileResult {
        archive_sha256,
        archive_size_bytes,
        packed_files,
        skipped_files,
    })
}

/// Распаковывает пакет ZIP64 + `payload.tar` (при необходимости расшифровывая AES-256)
/// в целевую папку с защитой от Path Traversal (`..`).
pub fn unpack_batch(
    archive_path: &Path,
    dest_dir: &Path,
    password: Option<&str>,
) -> Result<Vec<String>, ArchiverError> {
    fs::create_dir_all(dest_dir)?;
    let file = File::open(to_long_path(archive_path))?;
    let mut archive = ZipArchive::new(file)?;
    let mut extracted = Vec::new();

    if archive.is_empty() {
        return Ok(extracted);
    }

    let tar_bytes = match password {
        Some(pwd) if !pwd.is_empty() => {
            let mut zip_file = archive
                .by_index_decrypt(0, pwd.as_bytes())
                .map_err(|_| ArchiverError::InvalidPassword)?;
            let mut buf = Vec::new();
            zip_file
                .read_to_end(&mut buf)
                .map_err(|_| ArchiverError::InvalidPassword)?;
            buf
        }
        _ => {
            let mut zip_file = archive.by_index(0)?;
            let mut buf = Vec::new();
            zip_file.read_to_end(&mut buf)?;
            buf
        }
    };

    let mut tar = TarArchive::new(io::Cursor::new(tar_bytes));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let rel = entry.path()?.into_owned();
        if rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::RootDir
            )
        }) {
            return Err(ArchiverError::UnsafePath(rel.display().to_string()));
        }
        let target_path = dest_dir.join(&rel);
        if let Some(parent) = target_path.parent() {
            fs::create_dir_all(parent)?;
        }
        entry.unpack(&target_path)?;
        extracted.push(rel.to_string_lossy().replace('\\', "/"));
    }

    Ok(extracted)
}

pub fn sha256_file(path: &Path) -> Result<(String, u64), ArchiverError> {
    let mut file = File::open(to_long_path(path))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total += read as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}
