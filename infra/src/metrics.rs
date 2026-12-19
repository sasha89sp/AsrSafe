//! Анализатор узких мест (Bottleneck Analyzer):
//! CPU %, RAM МБ, количество открытых дескрипторов и список операций >100 мс.

use std::collections::VecDeque;
use std::time::Instant;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use asrsafe_core::SlowOp;

pub const SLOW_OP_THRESHOLD_MS: u64 = 100;
const MAX_SLOW_OPS: usize = 32;

#[derive(Debug, Clone, Default)]
pub struct MetricsSnapshot {
    pub cpu_percent: f32,
    pub ram_mb: f32,
    pub peak_ram_mb: f32,
    pub handles: u64,
    pub slow_ops: Vec<SlowOp>,
}

impl MetricsSnapshot {
    /// Форматирует список медленных операций (>100 мс) для отображения в диагностике.
    pub fn format_slow_ops(&self) -> String {
        if self.slow_ops.is_empty() {
            return "Медленных операций (>100 мс) не зафиксировано.".to_string();
        }
        self.slow_ops
            .iter()
            .take(8)
            .map(|op| {
                format!(
                    "[SLOW {}ms] {}::{}",
                    op.duration_ms, op.module, op.operation
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub struct BottleneckAnalyzer {
    sys: System,
    pid: Pid,
    cpu_count: f32,
    warmed_up: bool,
    peak_ram_mb: f32,
    slow_ops: VecDeque<SlowOp>,
}

impl Default for BottleneckAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl BottleneckAnalyzer {
    pub fn new() -> Self {
        let mut sys = System::new();
        let pid = Pid::from_u32(std::process::id());
        let cpu_count = std::thread::available_parallelism()
            .map(|n| n.get().max(1) as f32)
            .unwrap_or(1.0);
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        Self {
            sys,
            pid,
            cpu_count,
            warmed_up: false,
            peak_ram_mb: 0.0,
            slow_ops: VecDeque::with_capacity(MAX_SLOW_OPS),
        }
    }

    pub fn sample(&mut self, handles: u64) -> MetricsSnapshot {
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );

        let (raw_cpu, ram_mb) = match self.sys.process(self.pid) {
            Some(proc_info) => (
                proc_info.cpu_usage(),
                proc_info.memory() as f32 / (1024.0 * 1024.0),
            ),
            None => (0.0, 0.0),
        };

        // sysinfo::Process::cpu_usage() возвращает сумму по всем ядрам (0..=N*100%).
        // Нормализуем к 0..=100% от общей мощности CPU и пропускаем первый прогревочный тик.
        let cpu_percent = if self.warmed_up {
            (raw_cpu / self.cpu_count).clamp(0.0, 100.0)
        } else {
            self.warmed_up = true;
            0.0
        };

        if ram_mb > self.peak_ram_mb {
            self.peak_ram_mb = ram_mb;
        }

        MetricsSnapshot {
            cpu_percent,
            ram_mb,
            peak_ram_mb: self.peak_ram_mb,
            handles,
            slow_ops: self.slow_ops.iter().cloned().collect(),
        }
    }

    pub fn record_duration(&mut self, module: &str, operation: &str, duration_ms: u64) {
        if duration_ms > SLOW_OP_THRESHOLD_MS {
            if self.slow_ops.len() >= MAX_SLOW_OPS {
                self.slow_ops.pop_back();
            }
            self.slow_ops.push_front(SlowOp {
                module: module.to_string(),
                operation: operation.to_string(),
                duration_ms,
            });
            tracing::warn!(
                target: "asrsafe::bottleneck",
                module = module,
                operation = operation,
                duration_ms = duration_ms,
                "Обнаружена медленная операция (>100 мс)"
            );
        }
    }

    pub fn measure<T, F: FnOnce() -> T>(&mut self, module: &str, operation: &str, f: F) -> T {
        let start = Instant::now();
        let out = f();
        let elapsed_ms = start.elapsed().as_millis() as u64;
        self.record_duration(module, operation, elapsed_ms);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_cpu_and_formats_slow_ops() {
        let mut an = BottleneckAnalyzer::new();
        let first = an.sample(10);
        assert_eq!(first.cpu_percent, 0.0);
        let second = an.sample(10);
        assert!((0.0..=100.0).contains(&second.cpu_percent));

        an.record_duration("infra::usb", "sync_all", 184);
        let snap = an.sample(12);
        assert_eq!(snap.slow_ops.len(), 1);
        assert!(snap.format_slow_ops().contains("[SLOW 184ms]"));
    }
}
