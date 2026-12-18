//! Событийная шина и пошаговый журнал запуска (для Android и Windows).

use serde::{Deserialize, Serialize};

use crate::diagnostics::{HumanErrorItem, SlowOp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HealthState {
    Healthy,
    Syncing,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartupStep {
    Paths,
    SqliteWal,
    Migrations,
    Secrets,
    SlintUi,
}

impl StartupStep {
    pub fn display_ru(self) -> &'static str {
        match self {
            Self::Paths => "1. Инициализация путей (UserData / ОС)",
            Self::SqliteWal => "2. Открытие SQLite в режиме WAL",
            Self::Migrations => "3. Проверка и миграция схемы БД",
            Self::Secrets => "4. Загрузка хранилища секретов",
            Self::SlintUi => "5. Запуск интерфейса Slint UI",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupStepEntry {
    pub step: StartupStep,
    pub ok: bool,
    pub duration_ms: u64,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupReport {
    pub entries: Vec<StartupStepEntry>,
    pub failed_step: Option<StartupStep>,
    pub fatal_message: Option<String>,
}

impl StartupReport {
    pub fn record_ok(&mut self, step: StartupStep, duration_ms: u64, message: impl Into<String>) {
        self.entries.push(StartupStepEntry {
            step,
            ok: true,
            duration_ms,
            message: message.into(),
        });
    }

    pub fn record_fail(
        &mut self,
        step: StartupStep,
        duration_ms: u64,
        message: impl Into<String>,
    ) {
        let msg = message.into();
        self.entries.push(StartupStepEntry {
            step,
            ok: false,
            duration_ms,
            message: msg.clone(),
        });
        self.failed_step = Some(step);
        self.fatal_message = Some(msg);
    }

    pub fn format_log(&self) -> String {
        let mut lines = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let status = if entry.ok { "OK" } else { "FAIL" };
            lines.push(format!(
                "[{status}] {} ({} мс) — {}",
                entry.step.display_ru(),
                entry.duration_ms,
                entry.message
            ));
        }
        lines.join("\n")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AppEvent {
    HealthChanged(HealthState),
    QueueProgress {
        batch_name: String,
        completed_batches: usize,
        total_batches: usize,
        speed_mb_s: f32,
        status_text: String,
    },
    MetricsUpdated {
        cpu_percent: f32,
        ram_mb: f32,
        handles: u64,
        slow_ops: Vec<SlowOp>,
    },
    ErrorDetected(HumanErrorItem),
    Toast(String),
}
