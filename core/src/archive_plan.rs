//! Планировщик независимых пакетов архиватора (`Batch_001.zip .. Batch_NNN.zip`)
//! и фильтр исключений.

use serde::{Deserialize, Serialize};

use crate::models::PackMode;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileCandidate {
    pub relative_path: String,
    pub size_bytes: u64,
    pub mtime_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedBatch {
    pub index: usize,
    pub archive_name: String,
    pub files: Vec<FileCandidate>,
    pub total_bytes: u64,
    pub requires_multipart_split: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ExcludeRules {
    patterns: Vec<String>,
}

impl ExcludeRules {
    pub fn new(patterns: &[String]) -> Self {
        Self {
            patterns: patterns
                .iter()
                .map(|p| p.trim().to_lowercase())
                .filter(|p| !p.is_empty())
                .collect(),
        }
    }

    pub fn is_excluded(&self, relative_path: &str) -> bool {
        let lower = relative_path.replace('\\', "/").to_lowercase();
        let file_name = lower.rsplit('/').next().unwrap_or(&lower);
        for pat in &self.patterns {
            if let Some(ext) = pat.strip_prefix('*') {
                if file_name.ends_with(ext) {
                    return true;
                }
            } else if lower
                .split('/')
                .any(|segment| segment == pat.as_str())
                || file_name == pat.as_str()
            {
                return true;
            }
        }
        false
    }
}

pub fn planned_batch_name(index: usize, is_incremental: bool) -> String {
    if is_incremental {
        format!("INC_{index:02}.zip")
    } else {
        format!("Batch_{index:03}.zip")
    }
}

/// Группирует файлы в независимые завершённые архивы до `split_size_mb`.
/// Многотомная нарезка (.zip.001/.002) помечается только если одиночный файл
/// превышает `split_size_mb`.
pub fn plan_batches(
    files: &[FileCandidate],
    mode: PackMode,
    split_size_mb: u32,
    is_incremental: bool,
) -> Vec<PlannedBatch> {
    if files.is_empty() {
        return Vec::new();
    }

    if mode != PackMode::EncryptAndSplit {
        let total_bytes: u64 = files.iter().map(|f| f.size_bytes).sum();
        return vec![PlannedBatch {
            index: 1,
            archive_name: planned_batch_name(1, is_incremental),
            files: files.to_vec(),
            total_bytes,
            requires_multipart_split: false,
        }];
    }

    let limit_bytes = (split_size_mb.max(1) as u64).saturating_mul(1024 * 1024);
    let mut batches = Vec::new();
    let mut current_files = Vec::new();
    let mut current_bytes = 0u64;

    for file in files {
        if file.size_bytes > limit_bytes {
            if !current_files.is_empty() {
                let idx = batches.len() + 1;
                batches.push(PlannedBatch {
                    index: idx,
                    archive_name: planned_batch_name(idx, is_incremental),
                    files: std::mem::take(&mut current_files),
                    total_bytes: current_bytes,
                    requires_multipart_split: false,
                });
                current_bytes = 0;
            }
            let idx = batches.len() + 1;
            batches.push(PlannedBatch {
                index: idx,
                archive_name: planned_batch_name(idx, is_incremental),
                files: vec![file.clone()],
                total_bytes: file.size_bytes,
                requires_multipart_split: true,
            });
            continue;
        }

        let next_bytes = current_bytes.saturating_add(file.size_bytes);
        if !current_files.is_empty() && next_bytes > limit_bytes {
            let idx = batches.len() + 1;
            batches.push(PlannedBatch {
                index: idx,
                archive_name: planned_batch_name(idx, is_incremental),
                files: std::mem::take(&mut current_files),
                total_bytes: current_bytes,
                requires_multipart_split: false,
            });
            current_bytes = 0;
        }

        current_bytes = current_bytes.saturating_add(file.size_bytes);
        current_files.push(file.clone());
    }

    if !current_files.is_empty() {
        let idx = batches.len() + 1;
        batches.push(PlannedBatch {
            index: idx,
            archive_name: planned_batch_name(idx, is_incremental),
            files: current_files,
            total_bytes: current_bytes,
            requires_multipart_split: false,
        });
    }

    batches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_into_independent_batches_and_marks_oversized_single_file() {
        let mb = 1024 * 1024;
        let files = vec![
            FileCandidate {
                relative_path: "a.bin".into(),
                size_bytes: 600 * mb,
                mtime_unix: 1,
            },
            FileCandidate {
                relative_path: "b.bin".into(),
                size_bytes: 600 * mb,
                mtime_unix: 1,
            },
            FileCandidate {
                relative_path: "huge.iso".into(),
                size_bytes: 2000 * mb,
                mtime_unix: 1,
            },
        ];
        let plan = plan_batches(&files, PackMode::EncryptAndSplit, 1000, false);
        assert_eq!(plan.len(), 3);
        assert_eq!(plan[0].archive_name, "Batch_001.zip");
        assert!(!plan[0].requires_multipart_split);
        assert!(plan[2].requires_multipart_split);
    }

    #[test]
    fn exclude_rules_match_glob_and_dir_names() {
        let rules = ExcludeRules::new(&["*.tmp".into(), "Thumbs.db".into(), "Cache".into()]);
        assert!(rules.is_excluded("logs/session.tmp"));
        assert!(rules.is_excluded("photos/Thumbs.db"));
        assert!(rules.is_excluded("app/Cache/item.dat"));
        assert!(!rules.is_excluded("docs/report.pdf"));
    }
}
