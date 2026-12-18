# DECISIONS.md — Журнал архитектурных решений (ADR)

## ADR-001: Чистый Rust + нативный Slint UI
- **Решение:** использовать Slint (`1.9`) вместо Electron/WebView/Tauri.
- **Причина:** минимальный расход ОЗУ (~20–30 МБ), быстрый холодный старт, малый размер portable `.exe`, строгая типобезопасность UI без JS-рантайма.

## ADR-002: `panic = "unwind"` в release-профиле
- **Решение:** сохранить `panic = "unwind"` вместо `abort` в `[profile.release]`.
- **Причина:** требуется для перехвата паник через `std::panic::set_hook` и записи отчёта в `UserData/logs/crash.log` (и показа диалога ошибки на Android).

## ADR-003: `reqwest` с `rustls-tls` и `default-features = false`
- **Решение:** отказаться от системного OpenSSL.
- **Причина:** упрощает кросс-компиляцию для Windows MSVC и Android, ускоряет CI и уменьшает размер бинарника.

## ADR-004: `rusqlite` с фичей `bundled`
- **Решение:** встроить SQLite прямо в бинарник.
- **Причина:** 100% портативность на Windows без внешних `.dll` и идентичная работа `WAL`, `PRAGMA integrity_check` и `VACUUM INTO` на всех ОС.

## ADR-005: Потоковый архиватор `ZIP64 + payload.tar (Stored) + WinZip AE-2 (AES-256)`
- **Решение:** использовать крейты `tar 0.4` и `zip 2.2` (`aes-crypto`, `deflate`, `ZipWriter::new_stream`) без внешних `.exe`.
- **Причина:** нулевое дублирование временных данных, 1–3% CPU, 100% совместимость с WinRAR, потоковая запись с Data Descriptor (bit 3) и независимые пакеты по 3800 МБ для докачки после обрыва питания.

## ADR-006: Слияние настроек по `revision_counter: u64`
- **Решение:** заменить last-write-wins по времени часов на монотонный счётчик ревизий + детерминированный tie-break по `device_id`.
- **Причина:** рассинхрон системных часов между Windows и Android не должен перезаписывать более свежие изменения.

## ADR-007: `sysinfo 0.33` + `windows-sys 0.59` + `winres 0.1`
- **Решение:** использовать `sysinfo` для кроссплатформенного CPU/RAM и точечные фичи `windows-sys` для Windows API (Named Mutex, `SetThreadExecutionState`, `SHQueryUserNotificationState`, `GetProcessHandleCount`, реестр/питание).
- **Причина:** минимальный размер зависимостей без тяжёлых фреймворков.

## ADR-008: Ускоренный CI с `cargo-nextest` и `Swatinem/rust-cache@v2`
- **Решение:** использовать профиль `ci` (`opt-level = 0`, `codegen-units = 256`, без LTO), `Swatinem/rust-cache@v2`, `cargo-nextest` и `paths-ignore: ['**.md']` для пропуска сборки при правке документации.
- **Причина:** сокращение времени проверки PR/коммитов в 2–3 раза без снижения качества тестов.

## ADR-009: Чистый Rust `md-5 = "0.10"` и компактный multipart-билдер для TeraBox
- **Решение:** добавить минимальный крейт `md-5` для контрольных сумм 4 МБ чанков `superfile2` / `block_list` в `TeraBoxTransport`, а тело `multipart/form-data` формировать напрямую без включения фичи `reqwest/multipart`.
- **Причина:** минимизирует дерево зависимостей (`mime_guess` и пр.), ускоряет сборку и уменьшает размер бинарника.

## ADR-010: Самозамена portable `.exe` и автозапуск Windows через `HKCU\...\Run`
- **Решение:** использовать автобэкап `UserData/` + отложенный `.cmd`-скрипт замены (`move /y` + перезапуск) и выключенный по умолчанию автозапуск в `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` со стартом `--minimized` и автопочинкой пути при переносе `.exe`.
- **Причина:** Windows блокирует перезапись запущенного `.exe`; запись в `HKCU` не требует прав администратора.
