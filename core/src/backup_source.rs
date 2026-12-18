//! Абстрактный read-only источник данных `BackupSource`, общий для локальной папки,
//! USB/MTP-смартфона, ADB, Wi-Fi LAN-потока и локального Android-хранилища.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::phone::{BackupCapability, PhoneCategory, PhoneTransportKind};

/// Метаданные одного файла/каталога в источнике резервного копирования.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEntry {
    pub relative_path: String,
    pub size_bytes: u64,
    pub mtime_unix: i64,
    pub is_dir: bool,
    pub category_hint: Option<PhoneCategory>,
}

/// Унифицированные ошибки чтения источника с понятными подсказками для UI.
#[derive(Debug, Error)]
pub enum BackupSourceError {
    #[error("Разблокируйте телефон и выберите режим передачи файлов (MTP) или подтвердите запрос отладки ADB на экране.")]
    DeviceLockedOrChargeOnly,
    #[error("Отладка по USB/Wi-Fi (ADB) не авторизована на экране смартфона.")]
    AdbUnauthorized,
    #[error("Для доступа к {0} требуются права Root / ADB Root.")]
    RootRequired(String),
    #[error("Соединение с устройством прервано во время передачи.")]
    Disconnected,
    #[error("Файл не найден в источнике: {0}")]
    NotFound(String),
    #[error("Ошибка чтения источника: {0}")]
    Io(String),
}

impl From<std::io::Error> for BackupSourceError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// Общий строго read-only интерфейс чтения файлов для потокового архиватора.
pub trait BackupSource: Send {
    fn source_id(&self) -> &str;
    fn capabilities(&self) -> &BackupCapability;
    fn list_entries(&self) -> Result<Vec<SourceEntry>, BackupSourceError>;
    fn open_read(&self, rel_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError>;
}

/// Детерминированный источник в памяти для модульных и интеграционных тестов.
pub struct MemoryBackupSource {
    id: String,
    caps: BackupCapability,
    files: BTreeMap<String, (Vec<u8>, i64, Option<PhoneCategory>)>,
}

impl MemoryBackupSource {
    pub fn new(id: impl Into<String>, kind: PhoneTransportKind, has_root: bool) -> Self {
        Self {
            id: id.into(),
            caps: BackupCapability::for_transport(kind, has_root, 34),
            files: BTreeMap::new(),
        }
    }

    pub fn insert_file(
        &mut self,
        rel_path: impl Into<String>,
        data: Vec<u8>,
        mtime_unix: i64,
        category_hint: Option<PhoneCategory>,
    ) {
        let norm = rel_path.into().replace('\\', "/");
        self.files.insert(norm, (data, mtime_unix, category_hint));
    }
}

impl BackupSource for MemoryBackupSource {
    fn source_id(&self) -> &str {
        &self.id
    }

    fn capabilities(&self) -> &BackupCapability {
        &self.caps
    }

    fn list_entries(&self) -> Result<Vec<SourceEntry>, BackupSourceError> {
        Ok(self
            .files
            .iter()
            .map(|(path, (data, mtime, cat))| SourceEntry {
                relative_path: path.clone(),
                size_bytes: data.len() as u64,
                mtime_unix: *mtime,
                is_dir: false,
                category_hint: *cat,
            })
            .collect())
    }

    fn open_read(&self, rel_path: &str) -> Result<Box<dyn Read + Send>, BackupSourceError> {
        let norm = rel_path.replace('\\', "/");
        let (data, _, _) = self
            .files
            .get(&norm)
            .ok_or_else(|| BackupSourceError::NotFound(norm.clone()))?;
        Ok(Box::new(Cursor::new(data.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_source_lists_and_streams_files_read_only() {
        let mut src = MemoryBackupSource::new("dev-1", PhoneTransportKind::MtpUsb, false);
        src.insert_file(
            "DCIM\\Camera\\photo1.jpg",
            b"jpeg-bytes".to_vec(),
            1700000000,
            Some(PhoneCategory::PhotosVideo),
        );
        let entries = src.list_entries().expect("list");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].relative_path, "DCIM/Camera/photo1.jpg");

        let mut reader = src.open_read("DCIM/Camera/photo1.jpg").expect("open");
        let mut out = Vec::new();
        reader.read_to_end(&mut out).expect("read");
        assert_eq!(out, b"jpeg-bytes");
    }
}
