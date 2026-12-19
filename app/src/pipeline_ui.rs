//! Вспомогательные функции UI-обновлений для конвейера активной очереди (ETA, слоты, мини-лог).

use std::collections::VecDeque;

use slint::Weak;

use asrsafe_core::BackupTask;
use asrsafe_platform::PowerAction;

use crate::MainWindow;

pub struct QueueUiPayload {
    pub stage: String,
    pub progress: f32,
    pub batch: String,
    pub speed: String,
    pub eta: String,
    pub done: String,
    pub slot1: String,
    pub slot2: String,
    pub buffer: String,
}

pub fn format_eta(remaining_bytes: u64, speed_bps: f64) -> String {
    if speed_bps <= 1.0 || remaining_bytes == 0 {
        return "—".to_string();
    }
    let secs = (remaining_bytes as f64 / speed_bps).ceil() as u64;
    if secs >= 3600 {
        format!("{} ч {} м", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{} м {} с", secs / 60, secs % 60)
    } else {
        format!("{secs} с")
    }
}

pub fn push_queue_ui(weak: &Weak<MainWindow>, p: QueueUiPayload) {
    let w = weak.clone();
    let clamped = p.progress.clamp(0.0, 1.0);
    let pct_label = format!("{}%", (clamped * 100.0).round() as u32);
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_queue_stage_text(p.stage.into());
            ui.set_queue_progress(clamped);
            ui.set_queue_progress_label(pct_label.into());
            ui.set_queue_current_batch(p.batch.into());
            ui.set_queue_speed_text(p.speed.into());
            ui.set_queue_eta_text(p.eta.into());
            ui.set_queue_done_text(p.done.into());
            ui.set_queue_slot1_text(p.slot1.into());
            ui.set_queue_slot2_text(p.slot2.into());
            ui.set_queue_buffer_text(p.buffer.into());
        }
    });
}

pub fn push_running_state(weak: &Weak<MainWindow>, running: bool, paused: bool) {
    let w = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_queue_running(running);
            ui.set_queue_paused(paused);
        }
    });
}

pub fn push_queue_started(weak: &Weak<MainWindow>, task_name: &str, total: usize) {
    push_queue_ui(
        weak,
        QueueUiPayload {
            stage: format!("Упаковка и отправка «{task_name}»…"),
            progress: 0.0,
            batch: "—".into(),
            speed: "0.0 МБ/с".into(),
            eta: "Расчёт…".into(),
            done: format!("0 / {total}"),
            slot1: "Упаковка пакета #1".into(),
            slot2: "Ожидание пакета".into(),
            buffer: "Буфер: подготовка".into(),
        },
    );
}

pub fn push_queue_stopped(weak: &Weak<MainWindow>, stage: String, slot_label: &str) {
    let toast = stage.clone();
    let w = weak.clone();
    let slot = slot_label.to_string();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_queue_running(false);
            ui.set_queue_paused(false);
            ui.set_queue_stage_text(stage.into());
            ui.set_queue_speed_text("0.0 МБ/с".into());
            ui.set_queue_eta_text("—".into());
            ui.set_queue_slot1_text(slot.clone().into());
            ui.set_queue_slot2_text(slot.into());
            ui.set_queue_buffer_text("Буфер: очищен".into());
            ui.set_toast_text(toast.into());
        }
    });
}

pub fn push_mini_log(weak: &Weak<MainWindow>, buf: &mut VecDeque<String>, line: String) {
    if buf.len() >= 10 {
        buf.pop_front();
    }
    buf.push_back(line);
    let text = buf.iter().cloned().collect::<Vec<_>>().join("\n");
    let w = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_queue_mini_log(text.into());
        }
    });
}

pub fn push_toast(weak: &Weak<MainWindow>, msg: String) {
    let w = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_toast_text(msg.into());
        }
    });
}

pub fn finish_with_optional_power(
    weak: &Weak<MainWindow>,
    task: &BackupTask,
    post_action_idx: i32,
    total: usize,
    mini_log: &mut VecDeque<String>,
) {
    let stage = format!("Задача «{}» завершена ({total}/{total})", task.name);
    push_mini_log(weak, mini_log, format!("[OK] {stage}"));
    push_running_state(weak, false, false);
    push_queue_ui(
        weak,
        QueueUiPayload {
            stage: stage.clone(),
            progress: 1.0,
            batch: "—".into(),
            speed: "0.0 МБ/с".into(),
            eta: "Готово".into(),
            done: format!("{total} / {total}"),
            slot1: "Свободен".into(),
            slot2: "Свободен".into(),
            buffer: "Буфер: 0 МБ".into(),
        },
    );
    push_toast(weak, stage);

    let action = match post_action_idx {
        1 => PowerAction::Sleep,
        2 => PowerAction::Hibernate,
        3 => PowerAction::Shutdown,
        _ => PowerAction::None,
    };
    if action != PowerAction::None {
        let w = weak.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = w.upgrade() {
                ui.set_post_action_idx(0);
            }
        });
        let _ = asrsafe_platform::execute_power_action(action);
    }
}
