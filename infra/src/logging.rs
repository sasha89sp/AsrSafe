//! Инициализация `tracing` с ежедневной ротацией файлов в `UserData/logs/`
//! и безопасным экспортом логов без секретов.

use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

use asrsafe_core::redact_secrets;

pub fn init_logging(log_dir: &Path) -> Option<WorkerGuard> {
    if std::fs::create_dir_all(log_dir).is_err() {
        return None;
    }

    let file_appender = tracing_appender::rolling::daily(log_dir, "asrsafe.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);

    let default_filter = "info,asrsafe_core=info,asrsafe_infra=info,asrsafe_app=info";
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_filter));

    let file_layer = fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false)
        .with_target(true);

    let _ = tracing_subscriber::registry()
        .with(env_filter)
        .with(file_layer)
        .try_init();

    Some(guard)
}

/// Читает последние `max_lines` строк из последнего файла журнала и скрывает все секреты.
pub fn build_redacted_log_export(log_dir: &Path, max_lines: usize) -> String {
    let Ok(entries) = std::fs::read_dir(log_dir) else {
        return "Каталог логов пуст.".to_string();
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let Some(latest) = files.last() else {
        return "Файлы журналов ещё не созданы.".to_string();
    };
    let Ok(content) = std::fs::read_to_string(latest) else {
        return "Не удалось прочитать файл журнала.".to_string();
    };
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    let tail = lines[start..].join("\n");
    redact_secrets(&tail)
}
