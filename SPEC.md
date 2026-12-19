# SPEC.md — Функциональная спецификация AsrSafe

## 1. Назначение и бренд
- **Название:** AsrSafe (`v1.0.0`)
- **Иконка:** «Замок-Блок» (`assets/icons/asrsafe.svg`, `.ico`, Android adaptive icon).
- **Цель:** быстрое, надёжное кроссплатформенное резервное копирование и синхронизация с минимальным потреблением ОЗУ/CPU и небольшим размером бинарника.

## 2. Основные разделы UI (Slint, Windows 11 Fluent)
1. **Задачи и Облака** — список хранилищ (USB, WebDAV, TeraBox, Google Drive, Dropbox), маршруты сети (Direct / Proxy / AmneziaWG), компактные карточки задач с переносимыми якорями.
2. **Активная очередь** — конвейер пакетов (`Batch_001.zip .. Batch_NNN.zip`), скользящий буфер (макс. 2 тома) или цепочка `USB → Облако`, Wake Lock, защита ротации >50%.
3. **Проводник облака** — просмотр папок, поиск внутри 200 ГБ по зашифрованному `index.zip`, безопасное восстановление по умолчанию в `*_Restored_YYYY-MM-DD`, очистка корзины TeraBox.
4. **Диагностика и Обновления** — понятный счётчик ошибок для обычного пользователя, Анализатор узких мест (CPU%, RAM МБ, Handles, операции >100 мс), живой журнал `tracing` с фильтрами и кнопкой «Лог для ИИ (без секретов)», 3 Self-Test проверки, обновление через GitHub Releases + `CHANGELOG.md`.
5. **Система и ОС** — строгое разделение: блок Windows виден только на Windows, блок Android — только на Android.
6. **О программе («Как это работает» + Интерактивный чек-лист QA)** — встроенное руководство пользователя из `docs/USER_GUIDE.md` и приёмочный чек-лист из `docs/QA_CHECKLIST.json` с фильтрацией по модулям, счётчиками статусов (`Работает / Баг / Пропуск / Сброс`), сохранением прогресса в `AppSettings.extra` и экспортом Markdown-отчёта в буфер обмена (`UserData/logs/qa_report_latest.md`).

## 3. Портативность и безопасность данных
- Внутренние пути (Windows portable): строго `UserData/` рядом с `.exe`, вычисляются динамически при каждом старте.
- Пользовательские папки: гибридные якоря (`%USERPROFILE%`, `%DOCUMENTS%`, `%APPDATA%`, относительный путь от `.exe`, USB volume label/serial + маркер `.asrbox_target`).
- Слияние настроек: по счётчику версий `revision_counter: u64` (а не last-write-wins по времени).
- Секреты: шифрованное хранилище `UserData/vault.enc` (AES-256-GCM + Argon2id) + экспорт памятки паролей.
- БД: SQLite в режиме WAL, миграции с блокировкой запуска старой версии поверх новой схемы, снимок `VACUUM INTO` и облачная блокировка `.asrbox.lock` с таймаутом автосброса.

## 4. Потоковый архиватор (Rust, без внешних .exe)
- Режимы: `Direct`, `EncryptSingle`, `EncryptAndSplit` (по умолчанию `split_size_mb = 3800`).
- Формат: ZIP64 + потоковая запись с Data Descriptor (bit 3) + внутренний `payload.tar` (Stored, 1–3% CPU) + шифрование WinZip AE-2 (AES-256), совместимое с WinRAR.
- Артефакты: зашифрованный `index.zip`, `README_RESTORE.txt`, `manifest.txt` (SHA-256).
- Стратегии: `Incremental (FULL + INC)` и `FullSnapshot`, защита ротации >50%, проверка size/mtime до и после чтения, пропуск заблокированных файлов и симлинков, длинные пути Windows `\\?\`.
- Цепочка «USB → Облако»: однократная запись на USB с `sync_all()`, сверка SHA-256 и отправка в облако (0 ГБ буфера на SSD).

## 5. Облака и сеть (по этапам)
- **Этап 1:** `CloudTransport` trait + `WebDavTransport` + парсер и валидатор `AmneziaWG .conf`.
- **Этап 2:** `TeraBoxTransport` (cookie `ndus`, `jsToken`, 3-этапная загрузка, очистка корзины), `GoogleDriveTransport` (OAuth PKCE / Shared Folder), `DropboxTransport` (OAuth PKCE), автообновление GitHub Releases.
- **Этап 3:** HTTP/SOCKS5 прокси + userspace-туннель AmneziaWG + полная адаптация Android (включая диалог ошибки при сбое запуска с пошаговым журналом).

## 6. Адаптивность UI
- Windows: 1140px и сжатие до 540px без обрезания, 3 режима меню (`Значки + текст` / `Только значки` / `Скрыто`), одноразовый выбор «После завершения: Сон / Гибернация / Выкл».
- Android: 390px, свайп-шторка слева, скрываемая нижняя панель, настраиваемая позиция статус-бара.

## 7. Модуль бэкапа Android-смартфона (read-only по умолчанию)
- **Стек:** строго Rust, Slint и Kotlin (ADR-016).
- **Режимы:** Режим А с Windows ПК — USB (MTP / WPD), ADB (USB / Wireless, «Максимальный режим» с честными пометками об ограничениях Android 12–15+ и опциональным Root для `/data/data`), Wi-Fi LAN (TLS + 6-значный PIN); Режим Б — автономный бэкап с самого Android-смартфона (облако или ПК по Wi-Fi).
- **Категории:** Фото/Видео (`DCIM/`, `Pictures/`, `Movies/`), Документы/Загрузки, Медиа мессенджеров (с фильтрацией `Cache`/`Thumbnails`/`.thumbnails`), Контакты `.vcf`, SMS и журнал звонков (где разрешено), APK/split-APK/OBB (опционально), данные `/data/data` (только Root).
- **Инкремент и БД (схема v2):** единый read-only трейт `BackupSource`, таблицы `phone_devices`, `phone_file_index`, `phone_packages`, сравнение по `(device_id, relative_path, size_bytes, mtime_unix)` без повторного хеширования 100 ГБ по MTP/ADB.
- **Windows USB-MTP (Шаг 2):** нативный `MtpBackupSource` (`platform/src/windows/mtp.rs` поверх WPD COM `GENERIC_READ`/`STGM_READ`), автопроверка блокировки экрана/зарядки, `Dry-Run` и панель `ui/phone_panel.slint` (только на Windows).
- **Windows USB/Wireless ADB — Максимальный режим (Шаг 3):** `infra/src/phone_adb/` (`AdbClient`, `AdbBackupSource`, `AdbRunner`), списки пакетов и версий (`phone_packages`), split-APK/OBB (с точным размером через `stat -c '%s'`), диагностические JSON-выгрузки (`_exports/packages.json`, `_exports/diagnostics.json`), честная диагностика ограничений `adb backup` на Android 12–15+ и опциональный read-only Root-режим (`/data/data/<pkg>.tar`, размер через `wc -c`).
- **Wi-Fi LAN-мост (Шаг 4):** `infra/src/phone_lan/` (UDP-маяк обнаружения `45821` / ручной `IP:PORT`, шифрованный канал `X25519 + одноразовый 6-значный PIN + ChaCha20-Poly1305` по ADR-019, докачка `.part` по смещению и проверка `SHA-256`).
- **Автономный бэкап на Android (Шаг 5):** Kotlin-экспортёр `AsrSafeDeviceExporter.kt` (батарея, Wi-Fi, зарядка, температура, разрешения, контакты `.vcf`, SMS/звонки, список пакетов и APK/OBB через файловый мост `device_bridge/`), `AndroidPhoneSource` (`platform/src/android/phone_source.rs`), защитные пороги `DeviceHealthState::evaluate_guards` (`<20%` батареи, `≥43°C`, Wi-Fi-only, зарядка), удержание `PARTIAL_WAKE_LOCK`, отправка на ПК по Wi-Fi LAN **или напрямую в настроенное облако** (`ZIP64 + Stored TAR + AES-256`, `archive.password`) и панель `ui/android_backup_panel.slint` (только на Android).




