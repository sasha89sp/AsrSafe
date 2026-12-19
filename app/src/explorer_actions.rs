//! Фоновые действия вкладки «Проводник облака и USB»:
//! список каталогов, создание папок, поиск по `index.zip` и безопасное восстановление.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use slint::{ModelRc, VecModel, Weak};

use asrsafe_core::CloudProviderKind;
use asrsafe_infra::archiver::{read_encrypted_index, INDEX_ZIP_NAME, MANIFEST_NAME};
use asrsafe_infra::explorer::{
    find_batches_for_query, restore_batch_safely, RestoreOptions, RestoreTargetMode,
};

use crate::cloud_actions::build_cloud_transport;
use crate::workers::AppContext;
use crate::{ExplorerRowData, MainWindow};

fn provider_kind_from_explorer_idx(idx: i32) -> CloudProviderKind {
    match idx {
        1 => CloudProviderKind::WebDav,
        2 => CloudProviderKind::GoogleDrive,
        3 => CloudProviderKind::Dropbox,
        4 => CloudProviderKind::LocalUsb,
        _ => CloudProviderKind::TeraBox,
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.2} ГБ", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1} МБ", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} КБ", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} Б")
    }
}

struct RawRow {
    name: String,
    full_path: String,
    is_dir: bool,
    size_label: String,
    date_label: String,
}

fn push_explorer_rows(
    weak: &Weak<MainWindow>,
    current_path: String,
    status: String,
    rows: Vec<RawRow>,
    selected_batch: Option<String>,
) {
    let w = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            let model_rows: Vec<ExplorerRowData> = rows
                .into_iter()
                .map(|r| {
                    let is_sel = selected_batch.as_deref() == Some(r.full_path.as_str());
                    ExplorerRowData {
                        name: r.name.into(),
                        full_path: r.full_path.into(),
                        is_dir: r.is_dir,
                        size_label: r.size_label.into(),
                        date_label: r.date_label.into(),
                        selected: is_sel,
                    }
                })
                .collect();
            ui.set_explorer_current_path(current_path.into());
            ui.set_explorer_listing_status(status.into());
            ui.set_explorer_rows(ModelRc::from(Rc::new(VecModel::from(model_rows))));
        }
    });
}

fn list_local_dir(dir: &Path) -> Vec<RawRow> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        let meta = entry.metadata().ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("?")
            .to_string();
        out.push(RawRow {
            name,
            full_path: p.to_string_lossy().to_string(),
            is_dir,
            size_label: if is_dir {
                "Папка".to_string()
            } else {
                format_bytes(size)
            },
            date_label: "Локально".to_string(),
        });
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    out
}

pub fn spawn_explorer_list(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    provider_idx: i32,
    dir_path: String,
) {
    let runtime = Arc::clone(&ctx.runtime);
    let paths = ctx.paths.clone();
    let store = Arc::clone(&ctx.store);
    let vault = Arc::clone(&ctx.vault);
    let proxy = Arc::clone(&ctx.proxy);
    let selected = ctx
        .selected_restore_batch
        .lock()
        .ok()
        .and_then(|g| g.clone());
    let explorer_dir = Arc::clone(&ctx.explorer_dir);

    runtime.spawn(async move {
        let kind = provider_kind_from_explorer_idx(provider_idx);
        if kind == CloudProviderKind::LocalUsb {
            let local_root = if dir_path == "/" || dir_path.trim().is_empty() {
                store
                    .lock()
                    .ok()
                    .and_then(|s| s.list_clouds().ok())
                    .and_then(|list| {
                        list.into_iter()
                            .find(|c| c.kind == CloudProviderKind::LocalUsb && c.enabled)
                    })
                    .map(|c| PathBuf::from(c.root_folder))
                    .filter(|p| p.is_dir())
                    .unwrap_or_else(|| paths.data_dir.join("LastRun"))
            } else {
                PathBuf::from(&dir_path)
            };
            let _ = std::fs::create_dir_all(&local_root);
            let display = local_root.to_string_lossy().to_string();
            if let Ok(mut g) = explorer_dir.lock() {
                *g = display.clone();
            }
            let lr = local_root.clone();
            let rows = tokio::task::spawn_blocking(move || list_local_dir(&lr))
                .await
                .unwrap_or_default();
            let status = if rows.is_empty() {
                "Локальный каталог пуст. Запустите задачу резервного копирования.".to_string()
            } else {
                format!("Локальных элементов: {}", rows.len())
            };
            push_explorer_rows(&weak, display, status, rows, selected);
            return;
        }

        let cloud = store
            .lock()
            .ok()
            .and_then(|s| s.list_clouds().ok())
            .and_then(|list| list.into_iter().find(|c| c.kind == kind));
        let Some(account) = cloud else {
            let msg = format!("Нет аккаунта {kind:?}. Добавьте его на вкладке «Задачи и Облака».");
            push_explorer_rows(&weak, "/".to_string(), msg, Vec::new(), selected);
            return;
        };
        let vault_snap = vault.lock().map(|v| v.clone()).unwrap_or_default();
        let proxy_cfg = proxy.lock().ok().and_then(|p| p.clone());
        let transport = match build_cloud_transport(&account, &vault_snap, proxy_cfg.as_ref()) {
            Ok(t) => t,
            Err(err) => {
                let msg = format!("Ошибка доступа: {err}");
                push_explorer_rows(&weak, dir_path, msg, Vec::new(), selected);
                return;
            }
        };

        let target = if dir_path.trim().is_empty() {
            "/".to_string()
        } else {
            dir_path
        };
        match transport.list_dir(&target).await {
            Ok(entries) => {
                if let Ok(mut g) = explorer_dir.lock() {
                    *g = target.clone();
                }
                let mut rows: Vec<RawRow> = entries
                    .into_iter()
                    .map(|e| RawRow {
                        name: e.name,
                        full_path: e.path,
                        is_dir: e.is_dir,
                        size_label: if e.is_dir {
                            "Папка".to_string()
                        } else {
                            format_bytes(e.size_bytes)
                        },
                        date_label: format!("{kind:?}"),
                    })
                    .collect();
                rows.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
                let status = format!("Элементов в «{}»: {}", account.name, rows.len());
                push_explorer_rows(&weak, target, status, rows, selected);
            }
            Err(err) => {
                push_explorer_rows(
                    &weak,
                    target,
                    format!("Не удалось загрузить список: {err}"),
                    Vec::new(),
                    selected,
                );
            }
        }
    });
}

pub fn spawn_explorer_mkdir(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    provider_idx: i32,
    parent_dir: String,
    folder_name: String,
) {
    let name = folder_name.trim().to_string();
    if name.is_empty() {
        return;
    }
    let runtime = Arc::clone(&ctx.runtime);
    let paths = ctx.paths.clone();
    let store = Arc::clone(&ctx.store);
    let vault = Arc::clone(&ctx.vault);
    let proxy = Arc::clone(&ctx.proxy);
    let ctx_refresh = Arc::clone(&ctx);

    runtime.spawn(async move {
        let kind = provider_kind_from_explorer_idx(provider_idx);
        let msg = if kind == CloudProviderKind::LocalUsb {
            let base = if parent_dir == "/" || parent_dir.is_empty() {
                paths.data_dir.join("LastRun")
            } else {
                PathBuf::from(&parent_dir)
            };
            match tokio::fs::create_dir_all(base.join(&name)).await {
                Ok(()) => format!("Создана папка «{name}»"),
                Err(e) => format!("Ошибка создания папки: {e}"),
            }
        } else {
            let cloud = store
                .lock()
                .ok()
                .and_then(|s| s.list_clouds().ok())
                .and_then(|l| l.into_iter().find(|c| c.kind == kind));
            match cloud {
                None => "Сначала добавьте облачный аккаунт этого типа.".to_string(),
                Some(acc) => {
                    let vs = vault.lock().map(|v| v.clone()).unwrap_or_default();
                    let pc = proxy.lock().ok().and_then(|p| p.clone());
                    match build_cloud_transport(&acc, &vs, pc.as_ref()) {
                        Ok(t) => {
                            let full = format!("{}/{}", parent_dir.trim_end_matches('/'), name);
                            match t.mkdir(&full).await {
                                Ok(()) => format!("Создана папка в облаке: {full}"),
                                Err(e) => format!("Ошибка mkdir: {e}"),
                            }
                        }
                        Err(e) => format!("Ошибка подключения: {e}"),
                    }
                }
            }
        };
        let w = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = w.upgrade() {
                ui.set_explorer_mkdir_name("".into());
                ui.set_toast_text(msg.into());
            }
        });
        spawn_explorer_list(weak, ctx_refresh, provider_idx, parent_dir);
    });
}

pub fn spawn_explorer_search(weak: Weak<MainWindow>, ctx: Arc<AppContext>, query: String) {
    let runtime = Arc::clone(&ctx.runtime);
    let paths = ctx.paths.clone();
    let vault = Arc::clone(&ctx.vault);
    runtime.spawn(async move {
        let q = query.trim().to_string();
        if q.is_empty() {
            return;
        }
        let last_run = paths.data_dir.join("LastRun");
        let pwd = vault
            .lock()
            .ok()
            .and_then(|v| v.get("archive.password").map(String::from));

        let result_text = tokio::task::spawn_blocking(move || {
            let mut hits = Vec::new();
            if let Ok(dirs) = std::fs::read_dir(&last_run) {
                for entry in dirs.flatten() {
                    let idx_file = entry.path().join(INDEX_ZIP_NAME);
                    if idx_file.is_file() {
                        if let Ok(index) = read_encrypted_index(&idx_file, pwd.as_deref()) {
                            for m in find_batches_for_query(&index, &q) {
                                hits.push(format!(
                                    "{} -> {} ({} Б)",
                                    m.relative_path, m.batch_name, m.size_bytes
                                ));
                            }
                        }
                    }
                }
            }
            if hits.is_empty() {
                format!("По запросу «{q}» совпадений в локальных index.zip не найдено.")
            } else {
                hits.truncate(20);
                format!("Найдено ({}):\n{}", hits.len(), hits.join("\n"))
            }
        })
        .await
        .unwrap_or_else(|e| format!("Ошибка поиска по индексу: {e}"));

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_explorer_result(result_text.into());
            }
        });
    });
}

pub fn spawn_safe_restore(
    weak: Weak<MainWindow>,
    ctx: Arc<AppContext>,
    to_new: bool,
    apply_inc: bool,
) {
    let runtime = Arc::clone(&ctx.runtime);
    let paths = ctx.paths.clone();
    let vault = Arc::clone(&ctx.vault);
    let selected = ctx
        .selected_restore_batch
        .lock()
        .ok()
        .and_then(|g| g.clone());
    runtime.spawn(async move {
        let last_run = paths.data_dir.join("LastRun");
        let restore_base = paths.data_dir.join("Restores");
        let pwd = vault
            .lock()
            .ok()
            .and_then(|v| v.get("archive.password").map(String::from));

        let msg = tokio::task::spawn_blocking(move || {
            let explicit = selected
                .map(PathBuf::from)
                .filter(|p| p.is_file())
                .map(|p| {
                    let manifest = p
                        .parent()
                        .map(|d| d.join(MANIFEST_NAME))
                        .unwrap_or_default();
                    (p, manifest)
                });
            let Some((archive_path, manifest_path)) =
                explicit.or_else(|| find_first_batch_and_manifest(&last_run))
            else {
                return "Нет локальных архивов Batch_*.zip в UserData/LastRun.".to_string();
            };
            let name = archive_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Batch_001.zip")
                .to_string();
            let manifest_raw = std::fs::read_to_string(&manifest_path).ok();
            let opts = RestoreOptions {
                target_mode: if to_new {
                    RestoreTargetMode::NewFolder
                } else {
                    RestoreTargetMode::OverwriteOriginal { confirmed: false }
                },
                apply_inc_deletions: apply_inc,
                verify_manifest_sha256: true,
            };
            match restore_batch_safely(
                &archive_path,
                &name,
                &restore_base,
                manifest_raw.as_deref(),
                pwd.as_deref(),
                &[],
                &opts,
            ) {
                Ok(res) => format!(
                    "Восстановлено {} файлов в {}",
                    res.extracted_files.len(),
                    res.destination_dir.display()
                ),
                Err(err) => format!("Восстановление остановлено: {err}"),
            }
        })
        .await
        .unwrap_or_else(|e| format!("Ошибка потока восстановления: {e}"));

        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_explorer_restore_status(msg.into());
            }
        });
    });
}

fn find_first_batch_and_manifest(last_run: &Path) -> Option<(PathBuf, PathBuf)> {
    let entries = std::fs::read_dir(last_run).ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest = dir.join(MANIFEST_NAME);
        if let Ok(files) = std::fs::read_dir(&dir) {
            for f in files.flatten() {
                let p = f.path();
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.starts_with("Batch_") && name.ends_with(".zip") {
                        return Some((p, manifest));
                    }
                }
            }
        }
    }
    None
}
