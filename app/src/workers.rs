//! Фоновые воркеры Tokio: периодический сбор метрик `BottleneckAnalyzer`,
//! проверки здоровья Self-Test, проверка обновлений GitHub Releases и
//! безопасный экспорт/просмотр логов без секретов.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::Weak;
use tokio::runtime::Runtime;

use asrsafe_infra::archiver::run_archiver_self_test;
use asrsafe_infra::logging::build_redacted_log_export;
use asrsafe_infra::updater::{check_github_release, UpdateCheckResult};
use asrsafe_infra::{AwgTunnelManager, BottleneckAnalyzer, ProxyConfig, SecretsVault, SqliteStore};
use asrsafe_platform::PlatformPaths;

use crate::MainWindow;

pub const GITHUB_OWNER: &str = "sasha89sp";
pub const GITHUB_REPO: &str = "AsrSafe";

pub struct AppContext {
    pub paths: PlatformPaths,
    pub store: Arc<Mutex<SqliteStore>>,
    pub analyzer: Arc<Mutex<BottleneckAnalyzer>>,
    pub runtime: Arc<Runtime>,
    pub vault: Arc<Mutex<SecretsVault>>,
    pub master_password: Arc<Mutex<Option<String>>>,
    pub proxy: Arc<Mutex<Option<ProxyConfig>>>,
    pub awg_tunnel: Arc<Mutex<Option<AwgTunnelManager>>>,
    pub cancel_flag: Arc<AtomicBool>,
    pub pause_flag: Arc<AtomicBool>,
    pub minimize_to_tray: Arc<AtomicBool>,
    pub queue_mode_usb: Arc<AtomicBool>,
    pub selected_restore_batch: Arc<Mutex<Option<String>>>,
    pub explorer_dir: Arc<Mutex<String>>,
    pub device_id: String,
}

/// Убирает сырой Markdown (`#`, `` ` ``) для аккуратного отображения журнала изменений в UI.
pub fn format_clean_changelog_preview(raw: &str) -> String {
    let lines: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("# CHANGELOG"))
        .map(|l| {
            let trimmed = l.trim_start_matches('#').trim();
            let clean = trimmed.replace('`', "");
            if l.starts_with("## ") {
                format!("Версия {clean}")
            } else if l.starts_with("### ") {
                format!("{clean}:")
            } else {
                clean
            }
        })
        .take(10)
        .collect();
    if lines.is_empty() {
        "История изменений доступна в CHANGELOG.md.".to_string()
    } else {
        lines.join("\n")
    }
}

pub fn spawn_metrics_loop(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let analyzer = Arc::clone(&ctx.analyzer);
    runtime.spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        loop {
            ticker.tick().await;
            let handles = asrsafe_platform::process_handle_count();
            let snap = {
                let Ok(mut an) = analyzer.lock() else {
                    continue;
                };
                an.sample(handles)
            };
            let cpu_level = if snap.cpu_percent < 10.0 {
                0
            } else if snap.cpu_percent < 40.0 {
                1
            } else {
                2
            };
            let cpu = format!("{:.1}%", snap.cpu_percent);
            let ram = format!("{:.1} МБ", snap.ram_mb);
            let hnd = snap.handles.to_string();
            let slow = snap.slow_ops.len().to_string();
            let slow_detail = snap.format_slow_ops();

            let weak_clone = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak_clone.upgrade() {
                    ui.set_cpu_text(cpu.into());
                    ui.set_cpu_level(cpu_level);
                    ui.set_ram_text(ram.into());
                    ui.set_handles_text(hnd.into());
                    ui.set_slow_ops_text(slow.into());
                    ui.set_slow_ops_detail(slow_detail.into());
                }
            });
        }
    });
}

pub fn trigger_archiver_selftest(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    runtime.spawn(async move {
        let result = tokio::task::spawn_blocking(run_archiver_self_test).await;
        let msg = match result {
            Ok(Ok(report)) => format!(
                "[PASS] Архиватор ({} мс): {} | SHA-256: {}...",
                report.duration_ms,
                report.details,
                &report.sha256[..12.min(report.sha256.len())]
            ),
            Ok(Err(err)) => format!("[FAIL] Ошибка архиватора: {err}"),
            Err(err) => format!("[FAIL] Поток Self-Test прерван: {err}"),
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_selftest_output(msg.into());
            }
        });
    });
}

pub fn trigger_sqlite_selftest(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let store = Arc::clone(&ctx.store);
    runtime.spawn(async move {
        let msg = tokio::task::spawn_blocking(move || {
            let Ok(guard) = store.lock() else {
                return "[FAIL] Не удалось получить блокировку SQLite".to_string();
            };
            match guard.integrity_check() {
                Ok(res) => format!("[PASS] SQLite WAL PRAGMA integrity_check: {res}"),
                Err(err) => format!("[FAIL] SQLite integrity_check: {err}"),
            }
        })
        .await
        .unwrap_or_else(|e| format!("[FAIL] Поток SQLite прерван: {e}"));

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_selftest_output(msg.into());
            }
        });
    });
}

pub fn trigger_redacted_log_export(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let logs_dir = ctx.paths.logs_dir.clone();
    let export_path = ctx.paths.logs_dir.join("ai_diag_redacted.txt");
    runtime.spawn(async move {
        let text = build_redacted_log_export(&logs_dir, 120);
        let status = match tokio::fs::write(&export_path, text).await {
            Ok(()) => format!(
                "Безопасный лог без секретов сохранён: {}",
                export_path.display()
            ),
            Err(err) => format!("Не удалось сохранить лог: {err}"),
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_toast_text(status.into());
            }
        });
    });
}

pub fn trigger_update_check(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let current = env!("CARGO_PKG_VERSION").to_string();
    runtime.spawn(async move {
        let status = match check_github_release(GITHUB_OWNER, GITHUB_REPO, &current).await {
            Ok(UpdateCheckResult::UpToDate { current_version }) => {
                format!("Актуальная версия: v{current_version} ({GITHUB_OWNER}/{GITHUB_REPO})")
            }
            Ok(UpdateCheckResult::UpdateAvailable { latest_version, .. }) => {
                format!("Доступна версия: {latest_version} (требуется проверка SHA-256)")
            }
            Err(err) => {
                tracing::warn!(
                    target: "asrsafe::updater",
                    error = %err,
                    "Проверка обновлений недоступна"
                );
                format!(
                    "Нет ответа от {GITHUB_OWNER}/{GITHUB_REPO} Releases (проверьте сеть)."
                )
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_update_status(status.into());
            }
        });
    });
}

pub fn trigger_userdata_backup_before_update(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let data_dir = ctx.paths.data_dir.clone();
    let backup_zip = ctx
        .paths
        .data_dir
        .join(".tmp_chunks")
        .join("UserData_pre_update.zip");
    runtime.spawn(async move {
        let res = tokio::task::spawn_blocking(move || {
            asrsafe_infra::updater::backup_userdata_dir(&data_dir, &backup_zip)
        })
        .await;
        let msg = match res {
            Ok(Ok(packed)) => format!(
                "Бэкап UserData создан ({} файлов, SHA-256: {}...)",
                packed.packed_files.len(),
                &packed.archive_sha256[..10.min(packed.archive_sha256.len())]
            ),
            Ok(Err(err)) => format!("Ошибка автобэкапа UserData: {err}"),
            Err(err) => format!("Поток автобэкапа прерван: {err}"),
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_toast_text(msg.into());
            }
        });
    });
}

/// 3-я проверка Self-Test: сеть / прокси / квота первого активного облака.
pub fn trigger_network_selftest(weak: Weak<MainWindow>, ctx: Arc<AppContext>) {
    let runtime = Arc::clone(&ctx.runtime);
    let proxy = Arc::clone(&ctx.proxy);
    let store = Arc::clone(&ctx.store);
    let vault = Arc::clone(&ctx.vault);
    runtime.spawn(async move {
        let started = std::time::Instant::now();
        let proxy_cfg = proxy.lock().ok().and_then(|p| p.clone());
        let first_cloud = store
            .lock()
            .ok()
            .and_then(|s| s.list_clouds().ok())
            .and_then(|list| {
                list.into_iter()
                    .find(|c| c.kind != asrsafe_core::CloudProviderKind::LocalUsb)
            });
        let vault_snap = vault.lock().map(|v| v.clone()).unwrap_or_default();

        let msg = if let Some(cloud) = first_cloud {
            match crate::cloud_actions::build_cloud_transport(
                &cloud,
                &vault_snap,
                proxy_cfg.as_ref(),
            ) {
                Ok(transport) => match transport.check_quota().await {
                    Ok(q) => format!(
                        "[PASS] Облако «{}» ({} мс): занято {:.1} МБ / {:.1} МБ",
                        cloud.name,
                        started.elapsed().as_millis(),
                        q.used_bytes as f64 / (1024.0 * 1024.0),
                        q.total_bytes as f64 / (1024.0 * 1024.0),
                    ),
                    Err(err) => format!("[FAIL] Облако «{}»: {err}", cloud.name),
                },
                Err(err) => format!("[FAIL] Настройка облака «{}»: {err}", cloud.name),
            }
        } else {
            match asrsafe_infra::network::build_http_client(
                Duration::from_secs(10),
                Some("AsrSafe/1.0"),
                proxy_cfg.as_ref(),
            ) {
                Ok(_) => {
                    let route = proxy_cfg
                        .as_ref()
                        .map(ProxyConfig::masked_label)
                        .unwrap_or_else(|| "Прямое подключение".to_string());
                    format!(
                        "[PASS] Сеть готова ({} мс, {route}). Добавьте облако для теста квоты.",
                        started.elapsed().as_millis()
                    )
                }
                Err(err) => format!("[FAIL] Ошибка сборки сетевого клиента: {err}"),
            }
        };

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_selftest_output(msg.into());
            }
        });
    });
}

fn line_matches_category(line_lower: &str, cat_idx: i32) -> bool {
    match cat_idx {
        1 => [
            "network", "proxy", "awg", "cloud", "updater", "terabox", "webdav", "gdrive", "dropbox",
        ]
        .iter()
        .any(|k| line_lower.contains(k)),
        2 => ["sqlite", "::db", "lock", "migration"]
            .iter()
            .any(|k| line_lower.contains(k)),
        3 => ["archiver", "usb", "backup", "queue", "bottleneck"]
            .iter()
            .any(|k| line_lower.contains(k)),
        4 => ["phone", "mtp", "adb", "lan"]
            .iter()
            .any(|k| line_lower.contains(k)),
        _ => true,
    }
}

/// Читает хвост `UserData/logs/asrsafe.log*` с маскированием секретов и фильтрами.
pub fn trigger_log_viewer_refresh(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    level_filter_idx: i32,
    cat_idx: i32,
    search: String,
) {
    let runtime = Arc::clone(&ctx.runtime);
    let logs_dir = ctx.paths.logs_dir.clone();
    let q = search.trim().to_ascii_lowercase();
    runtime.spawn(async move {
        let raw = build_redacted_log_export(&logs_dir, 120);
        let filtered: Vec<&str> = raw
            .lines()
            .filter(|l| match level_filter_idx {
                1 => l.contains("WARN") || l.contains("ERROR"),
                2 => l.contains("ERROR"),
                _ => true,
            })
            .filter(|l| line_matches_category(&l.to_ascii_lowercase(), cat_idx))
            .filter(|l| q.is_empty() || l.to_ascii_lowercase().contains(&q))
            .collect();
        let output = if filtered.is_empty() {
            "Записей по выбранному фильтру пока нет.".to_string()
        } else {
            filtered.join("\n")
        };
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_live_log_text(output.into());
            }
        });
    });
}
