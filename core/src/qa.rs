//! Доменные модели и чистые функции системы пользовательской справки и QA-чеклиста.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum QaStatus {
    #[default]
    Reset = 0,
    Pass = 1,
    Bug = 2,
    Skip = 3,
}

impl QaStatus {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Pass,
            2 => Self::Bug,
            3 => Self::Skip,
            _ => Self::Reset,
        }
    }

    pub fn as_i32(self) -> i32 {
        self as i32
    }

    pub fn badge_tag(self) -> &'static str {
        match self {
            Self::Reset => "ОЖИДАЕТ",
            Self::Pass => "PASS",
            Self::Bug => "BUG",
            Self::Skip => "SKIP",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QaCheckItem {
    pub id: String,
    pub module: String,
    pub title: String,
    pub steps: String,
    pub expected: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideSection {
    pub title: String,
    pub summary: String,
    pub steps: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QaCounters {
    pub total: usize,
    pub passed: usize,
    pub bugs: usize,
    pub skipped: usize,
    pub reset: usize,
}

/// Разбирает `docs/USER_GUIDE.md` по заголовкам `## ...` в карточки разделов.
pub fn parse_user_guide_markdown(md: &str) -> Vec<GuideSection> {
    let mut sections = Vec::new();
    let mut title = String::new();
    let mut sum: Vec<String> = Vec::new();
    let mut steps: Vec<String> = Vec::new();

    let flush = |out: &mut Vec<GuideSection>,
                 t: &mut String,
                 s: &mut Vec<String>,
                 st: &mut Vec<String>| {
        if !t.is_empty() {
            out.push(GuideSection {
                title: std::mem::take(t),
                summary: std::mem::take(s).join(" "),
                steps: std::mem::take(st).join("\n"),
            });
        } else {
            s.clear();
            st.clear();
        }
    };

    for raw in md.lines() {
        let line = raw.trim();
        if let Some(heading) = line.strip_prefix("## ") {
            flush(&mut sections, &mut title, &mut sum, &mut steps);
            title = heading.trim().to_string();
        } else if !title.is_empty() && !line.is_empty() {
            let is_step = line
                .chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false)
                && line.contains(". ");
            if is_step || line.starts_with("- ") {
                steps.push(line.to_string());
            } else if steps.is_empty() {
                sum.push(line.to_string());
            } else {
                steps.push(line.to_string());
            }
        }
    }
    flush(&mut sections, &mut title, &mut sum, &mut steps);
    sections
}

pub fn compute_qa_counters(
    items: &[QaCheckItem],
    statuses: &BTreeMap<String, QaStatus>,
) -> QaCounters {
    let mut out = QaCounters {
        total: items.len(),
        ..QaCounters::default()
    };
    for it in items {
        match statuses.get(&it.id).copied().unwrap_or_default() {
            QaStatus::Pass => out.passed += 1,
            QaStatus::Bug => out.bugs += 1,
            QaStatus::Skip => out.skipped += 1,
            QaStatus::Reset => out.reset += 1,
        }
    }
    out
}

/// Генерирует компактный Markdown-отчёт проверки для отправки разработчику в чат.
pub fn generate_qa_markdown_report(
    app_version: &str,
    os_name: &str,
    timestamp_utc: &str,
    items: &[QaCheckItem],
    statuses: &BTreeMap<String, QaStatus>,
) -> String {
    let c = compute_qa_counters(items, statuses);
    let mut lines = vec![
        format!("### Отчёт проверки v{app_version} ({os_name})"),
        format!("Дата (UTC): {timestamp_utc}"),
        format!(
            "Итого: {} | Работает: {} | Багов: {} | Пропуск: {} | Не проверено: {}",
            c.total, c.passed, c.bugs, c.skipped, c.reset
        ),
        String::new(),
    ];

    let mut bugs = Vec::new();
    let mut skips = Vec::new();
    let mut passes = Vec::new();
    for it in items {
        match statuses.get(&it.id).copied().unwrap_or_default() {
            QaStatus::Bug => bugs.push(it),
            QaStatus::Skip => skips.push(it),
            QaStatus::Pass => passes.push(it),
            QaStatus::Reset => {}
        }
    }

    if !bugs.is_empty() {
        lines.push("#### Найденные баги [BUG]".to_string());
        for it in bugs {
            lines.push(format!(
                "- **[BUG]** [{}] `{}` — {} (ожидалось: {})",
                it.module, it.id, it.title, it.expected
            ));
        }
        lines.push(String::new());
    }

    if !skips.is_empty() {
        lines.push("#### Пропущено [SKIP]".to_string());
        for it in skips {
            lines.push(format!("- [SKIP] [{}] {} (`{}`)", it.module, it.title, it.id));
        }
        lines.push(String::new());
    }

    if !passes.is_empty() {
        lines.push("#### Подтверждено [PASS]".to_string());
        for it in passes {
            lines.push(format!("- [PASS] [{}] {}", it.module, it.title));
        }
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_guide_and_generates_markdown_report() {
        let md = "# Заголовок\n## 1. Старт\nКороткое описание.\n1. Шаг один.\n2. Шаг два.\n";
        let sec = parse_user_guide_markdown(md);
        assert_eq!(sec.len(), 1);
        assert_eq!(sec[0].title, "1. Старт");
        assert_eq!(sec[0].summary, "Короткое описание.");
        assert!(sec[0].steps.contains("1. Шаг один."));

        let items = vec![
            QaCheckItem {
                id: "q1".into(),
                module: "Облака".into(),
                title: "Тест".into(),
                steps: "Нажать Тест".into(),
                expected: "OK".into(),
            },
            QaCheckItem {
                id: "q2".into(),
                module: "Очередь".into(),
                title: "Загрузка".into(),
                steps: "Нажать Старт".into(),
                expected: "Файл в облаке".into(),
            },
        ];
        let mut st = BTreeMap::new();
        st.insert("q1".to_string(), QaStatus::Pass);
        st.insert("q2".to_string(), QaStatus::Bug);
        let c = compute_qa_counters(&items, &st);
        assert_eq!((c.total, c.passed, c.bugs, c.reset), (2, 1, 1, 0));

        let rep = generate_qa_markdown_report("1.1.0", "Windows", "2026-12-19", &items, &st);
        assert!(rep.contains("### Отчёт проверки v1.1.0 (Windows)"));
        assert!(rep.contains("**[BUG]**"));
        assert!(rep.contains("[PASS]"));
    }
}
