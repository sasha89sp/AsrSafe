//! Понятная пользователю диагностика, SlowOp (>100 мс) и автоматическое скрытие секретов.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogCategory {
    General,
    Network,
    Archiver,
    Database,
    Platform,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: LogLevel,
    pub category: LogCategory,
    pub module: String,
    pub message: String,
    pub code: String,
    pub target: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanErrorItem {
    pub id: String,
    pub title: String,
    pub plain_reason: String,
    pub action_label: String,
    pub is_warning: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlowOp {
    pub module: String,
    pub operation: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticSummary {
    pub errors: Vec<HumanErrorItem>,
    pub warnings: Vec<HumanErrorItem>,
}

impl DiagnosticSummary {
    pub fn headline_ru(&self) -> String {
        if self.errors.is_empty() && self.warnings.is_empty() {
            "Всё в порядке".to_string()
        } else if self.errors.is_empty() {
            format!("Предупреждений: {}", self.warnings.len())
        } else {
            format!("Найдено {} проблем", self.errors.len())
        }
    }
}

/// Заменяет значения секретных ключей (`ndus`, токены, пароли, приватные ключи AmneziaWG)
/// на `***` перед копированием лога пользователем или отправкой в отчёт.
pub fn redact_secrets(input: &str) -> String {
    let sensitive_keys = [
        "ndus",
        "token",
        "access_token",
        "refresh_token",
        "password",
        "passwd",
        "privatekey",
        "private_key",
        "presharedkey",
        "authorization",
        "cookie",
        "secret",
        "bearer",
    ];

    let mut out_lines = Vec::new();
    for line in input.lines() {
        let lower = line.to_lowercase();
        let mut redacted = line.to_string();
        for key in sensitive_keys {
            if let Some(pos) = lower.find(key) {
                let after = pos + key.len();
                let rest = &line[after..];
                if let Some(sep_offset) = rest.find(['=', ':']) {
                    let prefix_end = after + sep_offset + 1;
                    let prefix = &line[..prefix_end];
                    let tail = &line[prefix_end..];
                    let trimmed_tail = tail.trim_start();
                    let leading_spaces = &tail[..tail.len() - trimmed_tail.len()];
                    let suffix = trimmed_tail
                        .find([';', ' ', ',', '\t'])
                        .map(|idx| &trimmed_tail[idx..])
                        .unwrap_or("");
                    redacted = format!("{prefix}{leading_spaces}***{suffix}");
                    break;
                }
            }
        }
        out_lines.push(redacted);
    }
    out_lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_ndus_passwords_and_awg_keys() {
        let raw = "Cookie: ndus=ABCDEF12345; path=/\n\
                   PrivateKey = wXyZ987654==\n\
                   password=SuperSecret2026\n\
                   INFO module ok duration=12ms";
        let clean = redact_secrets(raw);
        assert!(!clean.contains("ABCDEF12345"));
        assert!(!clean.contains("wXyZ987654=="));
        assert!(!clean.contains("SuperSecret2026"));
        assert!(clean.contains("***"));
        assert!(clean.contains("duration=12ms"));
    }

    #[test]
    fn diagnostic_summary_formats_plain_headline() {
        let mut s = DiagnosticSummary::default();
        assert_eq!(s.headline_ru(), "Всё в порядке");
        s.errors.push(HumanErrorItem {
            id: "tb-ndus".to_string(),
            title: "TeraBox".to_string(),
            plain_reason: "Истекла сессия входа".to_string(),
            action_label: "Обновить ndus".to_string(),
            is_warning: false,
        });
        assert_eq!(s.headline_ru(), "Найдено 1 проблем");
    }
}
