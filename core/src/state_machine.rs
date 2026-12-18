//! State-машина очереди, защита ротации (>50%) и статус блокировки `.asrbox.lock`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueState {
    Idle,
    Running,
    Paused,
    WaitingForUsb,
    Interrupted,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QueueAction {
    Start,
    Pause,
    Resume,
    WaitUsb,
    UsbAttached,
    Interrupt,
    Complete,
    Cancel,
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueStateMachine {
    state: QueueState,
    pub total_batches: usize,
    pub completed_batches: usize,
}

impl Default for QueueStateMachine {
    fn default() -> Self {
        Self::new(0)
    }
}

impl QueueStateMachine {
    pub fn new(total_batches: usize) -> Self {
        Self {
            state: QueueState::Idle,
            total_batches,
            completed_batches: 0,
        }
    }

    pub fn state(&self) -> QueueState {
        self.state
    }

    pub fn transition(&mut self, action: QueueAction) -> Result<QueueState, String> {
        let next = match (self.state, action) {
            (
                QueueState::Idle | QueueState::Interrupted | QueueState::Completed,
                QueueAction::Start,
            ) => QueueState::Running,
            (QueueState::Running, QueueAction::Pause) => QueueState::Paused,
            (QueueState::Paused, QueueAction::Resume) => QueueState::Running,
            (QueueState::Running, QueueAction::WaitUsb) => QueueState::WaitingForUsb,
            (QueueState::WaitingForUsb, QueueAction::UsbAttached) => QueueState::Running,
            (QueueState::Running | QueueState::Paused, QueueAction::Interrupt) => {
                QueueState::Interrupted
            }
            (QueueState::Running, QueueAction::Complete) => QueueState::Completed,
            (
                QueueState::Running
                | QueueState::Paused
                | QueueState::WaitingForUsb
                | QueueState::Interrupted,
                QueueAction::Cancel,
            ) => QueueState::Cancelled,
            (_, QueueAction::Reset) => {
                self.completed_batches = 0;
                QueueState::Idle
            }
            (cur, act) => {
                return Err(format!("Недопустимый переход очереди: {cur:?} -> {act:?}"));
            }
        };
        self.state = next;
        Ok(next)
    }

    pub fn progress_percent(&self) -> u8 {
        if self.total_batches == 0 {
            return 0;
        }
        let pct = (self.completed_batches as u64 * 100) / (self.total_batches as u64);
        pct.min(100) as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationDecision {
    AllowCleanup,
    PauseForConfirmation { changed_percent: u8 },
}

/// Защита ротации (>50%): предотвращает случайное удаление старой цепочки
/// при массовом удалении или шифровании файлов программой-вымогателем.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationGuard {
    pub threshold_pct: u8,
}

impl Default for RotationGuard {
    fn default() -> Self {
        Self { threshold_pct: 50 }
    }
}

impl RotationGuard {
    pub fn evaluate(
        &self,
        total_previous_files: usize,
        changed_or_deleted: usize,
    ) -> RotationDecision {
        if total_previous_files == 0 {
            return RotationDecision::AllowCleanup;
        }
        let pct = ((changed_or_deleted as u64) * 100) / (total_previous_files as u64);
        let pct_u8 = pct.min(100) as u8;
        if pct_u8 > self.threshold_pct {
            RotationDecision::PauseForConfirmation {
                changed_percent: pct_u8,
            }
        } else {
            RotationDecision::AllowCleanup
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CloudLockStatus {
    Free,
    HeldBySelf,
    HeldByOther {
        device_id: String,
        expires_in_secs: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_guard_pauses_above_fifty_percent() {
        let guard = RotationGuard::default();
        assert_eq!(guard.evaluate(100, 50), RotationDecision::AllowCleanup);
        assert_eq!(
            guard.evaluate(100, 51),
            RotationDecision::PauseForConfirmation {
                changed_percent: 51
            }
        );
        assert_eq!(guard.evaluate(0, 0), RotationDecision::AllowCleanup);
    }

    #[test]
    fn queue_supports_interrupt_and_resume() {
        let mut q = QueueStateMachine::new(53);
        assert_eq!(
            q.transition(QueueAction::Start).unwrap(),
            QueueState::Running
        );
        q.completed_batches = 14;
        assert_eq!(
            q.transition(QueueAction::Interrupt).unwrap(),
            QueueState::Interrupted
        );
        assert_eq!(
            q.transition(QueueAction::Start).unwrap(),
            QueueState::Running
        );
        assert_eq!(q.progress_percent(), 26);
    }
}
