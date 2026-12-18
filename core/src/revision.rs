//! Слияние настроек и метаданных по счётчикам версий (`revision_counter: u64`)
//! вместо хрупкого last-write-wins по системным часам.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versioned<T> {
    pub value: T,
    pub revision_counter: u64,
    pub updated_by_device: String,
}

impl<T> Versioned<T> {
    pub fn new(value: T, device_id: impl Into<String>) -> Self {
        Self {
            value,
            revision_counter: 1,
            updated_by_device: device_id.into(),
        }
    }

    pub fn update(&mut self, new_value: T, device_id: impl Into<String>) {
        self.value = new_value;
        self.revision_counter = self.revision_counter.saturating_add(1);
        self.updated_by_device = device_id.into();
    }
}

/// Детерминированное слияние двух состояний:
/// - Побеждает запись с большим `revision_counter`.
/// - При равном счётчике конфликт разрешается лексикографически по `updated_by_device`
///   (одинаковый результат на всех устройствах без зависимости от часов ОС).
pub fn merge_by_revision<T: Clone>(local: &Versioned<T>, remote: &Versioned<T>) -> Versioned<T> {
    if remote.revision_counter > local.revision_counter {
        remote.clone()
    } else if remote.revision_counter < local.revision_counter {
        local.clone()
    } else if remote.updated_by_device > local.updated_by_device {
        remote.clone()
    } else {
        local.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higher_revision_wins_regardless_of_device() {
        let mut a = Versioned::new("old", "device-z");
        let mut b = Versioned::new("base", "device-a");
        b.update("newer", "device-a");
        a.revision_counter = 1;

        let merged = merge_by_revision(&a, &b);
        assert_eq!(merged.value, "newer");
        assert_eq!(merged.revision_counter, 2);
    }

    #[test]
    fn equal_revision_tie_breaks_deterministically() {
        let a = Versioned {
            value: "from-a",
            revision_counter: 5,
            updated_by_device: "alpha".to_string(),
        };
        let b = Versioned {
            value: "from-b",
            revision_counter: 5,
            updated_by_device: "beta".to_string(),
        };

        assert_eq!(merge_by_revision(&a, &b).value, "from-b");
        assert_eq!(merge_by_revision(&b, &a).value, "from-b");
    }
}
