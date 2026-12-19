//! Мост вкладки «О программе»: встроенное руководство пользователя (USER_GUIDE.md),
//! интерактивный приёмочный чек-лист (QA_CHECKLIST.json) с сохранением в AppSettings
//! и экспорт отчёта в Markdown + системный буфер обмена.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, ModelRc, VecModel};

use asrsafe_core::{
    compute_qa_counters, generate_qa_markdown_report, parse_user_guide_markdown, QaCheckItem,
    QaStatus,
};

use crate::workers::{app_version, AppContext};
use crate::{GuideSectionData, MainWindow, QaCheckRowData};

const EMBEDDED_USER_GUIDE: &str = include_str!("../../docs/USER_GUIDE.md");
const EMBEDDED_QA_CHECKLIST: &str = include_str!("../../docs/QA_CHECKLIST.json");
const QA_SETTINGS_KEY: &str = "qa_checklist_statuses_v1";

struct QaBridgeState {
    items: Vec<QaCheckItem>,
    modules: Vec<String>,
    module_idx: usize,
    statuses: BTreeMap<String, QaStatus>,
}

fn load_qa_items() -> Vec<QaCheckItem> {
    serde_json::from_str(EMBEDDED_QA_CHECKLIST).unwrap_or_default()
}

fn collect_modules(items: &[QaCheckItem]) -> Vec<String> {
    let mut modules = vec!["Все модули".to_string()];
    for it in items {
        if !modules.iter().any(|m| m == &it.module) {
            modules.push(it.module.clone());
        }
    }
    modules
}

fn load_saved_statuses(ctx: &AppContext) -> BTreeMap<String, QaStatus> {
    let Ok(store) = ctx.store.lock() else {
        return BTreeMap::new();
    };
    let Ok(ver) = store.load_settings(&ctx.device_id) else {
        return BTreeMap::new();
    };
    ver.value
        .extra
        .get(QA_SETTINGS_KEY)
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, QaStatus>>(raw).ok())
        .unwrap_or_default()
}

fn persist_statuses(
    ui: &MainWindow,
    ctx: &AppContext,
    statuses: &BTreeMap<String, QaStatus>,
) -> Result<(), String> {
    let serialized = serde_json::to_string(statuses).map_err(|e| e.to_string())?;
    let store = ctx.store.lock().map_err(|_| "SQLite занята".to_string())?;
    let mut ver = store
        .load_settings(&ctx.device_id)
        .map_err(|e| e.to_string())?;
    let mut next = ver.value.clone();
    next.extra.insert(QA_SETTINGS_KEY.to_string(), serialized);
    ver.update(next, &ctx.device_id);
    store.save_settings(&ver).map_err(|e| e.to_string())?;
    let _ = asrsafe_infra::full_backup::save_settings_json_atomic(
        &ctx.paths.data_dir.join("settings.json"),
        &ver.value,
    );
    ui.set_revision_counter(ver.revision_counter as i32);
    Ok(())
}

fn refresh_qa_ui(ui: &MainWindow, state: &QaBridgeState) {
    let counters = compute_qa_counters(&state.items, &state.statuses);
    ui.set_qa_total_count(counters.total as i32);
    ui.set_qa_pass_count(counters.passed as i32);
    ui.set_qa_bug_count(counters.bugs as i32);
    ui.set_qa_skip_count(counters.skipped as i32);
    ui.set_qa_reset_count(counters.reset as i32);

    let active_mod = state
        .modules
        .get(state.module_idx)
        .map(String::as_str)
        .unwrap_or("Все модули");
    ui.set_qa_module_filter_label(active_mod.into());

    let rows: Vec<QaCheckRowData> = state
        .items
        .iter()
        .filter(|it| state.module_idx == 0 || it.module == active_mod)
        .map(|it| {
            let st = state.statuses.get(&it.id).copied().unwrap_or_default();
            QaCheckRowData {
                id: it.id.clone().into(),
                module: it.module.clone().into(),
                title: it.title.clone().into(),
                steps: it.steps.clone().into(),
                expected: it.expected.clone().into(),
                status_idx: st.as_i32(),
            }
        })
        .collect();
    ui.set_qa_items(ModelRc::from(Rc::new(VecModel::from(rows))));
}

pub fn bind_qa_and_guide(ui: &MainWindow, ctx: Arc<AppContext>) {
    ui.set_app_version_text(format!("v{}", app_version()).into());

    let guide_rows: Vec<GuideSectionData> = parse_user_guide_markdown(EMBEDDED_USER_GUIDE)
        .into_iter()
        .map(|s| GuideSectionData {
            title: s.title.into(),
            summary: s.summary.into(),
            steps: s.steps.into(),
        })
        .collect();
    ui.set_guide_sections(ModelRc::from(Rc::new(VecModel::from(guide_rows))));

    let items = load_qa_items();
    let modules = collect_modules(&items);
    let statuses = load_saved_statuses(&ctx);
    let state = Arc::new(Mutex::new(QaBridgeState {
        items,
        modules,
        module_idx: 0,
        statuses,
    }));

    if let Ok(st) = state.lock() {
        refresh_qa_ui(ui, &st);
    }

    {
        let weak = ui.as_weak();
        ui.on_set_qa_subtab(move |idx| {
            if let Some(win) = weak.upgrade() {
                win.set_qa_subtab(idx);
            }
        });
    }

    {
        let weak = ui.as_weak();
        let st_ref = Arc::clone(&state);
        ui.on_cycle_qa_module(move || {
            let Some(win) = weak.upgrade() else { return };
            if let Ok(mut st) = st_ref.lock() {
                if !st.modules.is_empty() {
                    st.module_idx = (st.module_idx + 1) % st.modules.len();
                }
                refresh_qa_ui(&win, &st);
            }
        });
    }

    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let st_ref = Arc::clone(&state);
        ui.on_set_qa_item_status(move |id_str, status_idx| {
            let Some(win) = weak.upgrade() else { return };
            let next_status = QaStatus::from_i32(status_idx);
            if let Ok(mut st) = st_ref.lock() {
                if next_status == QaStatus::Reset {
                    st.statuses.remove(id_str.as_str());
                } else {
                    st.statuses.insert(id_str.to_string(), next_status);
                }
                refresh_qa_ui(&win, &st);
                if let Err(err) = persist_statuses(&win, &c, &st.statuses) {
                    win.set_toast_text(format!("Ошибка сохранения QA: {err}").into());
                }
            }
        });
    }

    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let st_ref = Arc::clone(&state);
        ui.on_reset_qa_checklist(move || {
            let Some(win) = weak.upgrade() else { return };
            if let Ok(mut st) = st_ref.lock() {
                st.statuses.clear();
                refresh_qa_ui(&win, &st);
                let msg = match persist_statuses(&win, &c, &st.statuses) {
                    Ok(()) => "Статусы чек-листа QA сброшены".to_string(),
                    Err(err) => format!("Ошибка сброса QA: {err}"),
                };
                win.set_toast_text(msg.into());
            }
        });
    }

    {
        let weak = ui.as_weak();
        let c = Arc::clone(&ctx);
        let st_ref = Arc::clone(&state);
        ui.on_copy_qa_report(move || {
            let Some(win) = weak.upgrade() else { return };
            let report = {
                let Ok(st) = st_ref.lock() else { return };
                let caps = asrsafe_platform::capabilities();
                let ts = chrono::Utc::now().format("%Y-%m-%d %H:%M").to_string();
                generate_qa_markdown_report(
                    app_version(),
                    caps.os_name,
                    &ts,
                    &st.items,
                    &st.statuses,
                )
            };
            win.set_qa_report_preview(report.clone().into());

            let report_file = c.paths.logs_dir.join("qa_report_latest.md");
            let _ = std::fs::create_dir_all(&c.paths.logs_dir);
            let _ = std::fs::write(&report_file, &report);

            let msg = match asrsafe_platform::copy_text_to_clipboard(&report) {
                Ok(()) => format!(
                    "Отчёт QA скопирован в буфер обмена и сохранён в {}",
                    report_file.display()
                ),
                Err(_) => format!("Отчёт QA сохранён в файл: {}", report_file.display()),
            };
            win.set_toast_text(msg.into());
        });
    }
}
