//! Облачный файл блокировки `.asrbox.lock` с автосбросом по таймауту
//! для защиты от одновременной записи Windows ↔ Android.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use asrsafe_core::CloudLockStatus;

pub const LOCK_FILE_NAME: &str = ".asrbox.lock";
pub const DEFAULT_LOCK_TIMEOUT_SECS: i64 = 180;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudLockFile {
    pub lock_id: Uuid,
    pub device_id: String,
    pub platform: String,
    pub acquired_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl CloudLockFile {
    pub fn acquire(
        device_id: impl Into<String>,
        platform: impl Into<String>,
        timeout_secs: i64,
    ) -> Self {
        let now = Utc::now();
        let ttl = timeout_secs.max(30);
        Self {
            lock_id: Uuid::new_v4(),
            device_id: device_id.into(),
            platform: platform.into(),
            acquired_at: now,
            expires_at: now + Duration::seconds(ttl),
        }
    }

    pub fn is_expired_at(&self, now: DateTime<Utc>) -> bool {
        now >= self.expires_at
    }

    pub fn status_for(&self, local_device_id: &str, now: DateTime<Utc>) -> CloudLockStatus {
        if self.is_expired_at(now) {
            CloudLockStatus::Free
        } else if self.device_id == local_device_id {
            CloudLockStatus::HeldBySelf
        } else {
            let secs = (self.expires_at - now).num_seconds().max(0) as u64;
            CloudLockStatus::HeldByOther {
                device_id: self.device_id.clone(),
                expires_in_secs: secs,
            }
        }
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_lock_becomes_free_for_other_device() {
        let mut lock = CloudLockFile::acquire("win-pc-1", "windows", 60);
        lock.expires_at = Utc::now() - Duration::seconds(5);
        assert_eq!(
            lock.status_for("android-1", Utc::now()),
            CloudLockStatus::Free
        );
    }

    #[test]
    fn active_foreign_lock_reports_holder() {
        let lock = CloudLockFile::acquire("android-1", "android", 120);
        match lock.status_for("win-pc-1", Utc::now()) {
            CloudLockStatus::HeldByOther {
                device_id,
                expires_in_secs,
            } => {
                assert_eq!(device_id, "android-1");
                assert!(expires_in_secs > 0);
            }
            other => panic!("unexpected status: {other:?}"),
        }
    }
}
