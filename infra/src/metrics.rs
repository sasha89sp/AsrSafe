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

pub struct BottleneckAnalyzer {
    sys: System,
    pid: Pid,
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
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        Self {
            sys,
            pid,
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

        let (cpu_percent, ram_mb) = match self.sys.process(self.pid) {
            Some(proc_info) => (
                proc_info.cpu_usage(),
                proc_info.memory() as f32 / (1024.0 * 1024.0),
            ),
            None => (0.0, 0.0),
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

    pub fn measure<T, F: FnOnce() -> T>(
        &mut self,
        module: &str,
        operation: &str,
        f: F,
    ) -> T {
        let start = Instant::now();
        let out = f();
        let elapsed_ms = start.elapsed().as_millis() as u64;
        self.record_duration(module, operation, elapsed_ms);
        out
    }
}
