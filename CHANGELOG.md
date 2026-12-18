# CHANGELOG.md — История версий AsrSafe

## [1.0.0] - 2026-12-18
### Добавлено (Этап 1 — Ядро, База, Диагностика и CI)
- Созданы 8 обязательных корневых документов (`AGENTS.md`, `SPEC.md`, `ARCHITECTURE.md`, `ATLAS.md`, `DECISIONS.md`, `HANDOFF.yaml`, `BUGS.md`, `CHANGELOG.md`).
- Добавлен логотип «Замок-Блок»: векторный `assets/icons/asrsafe.svg`, многоразмерный Windows `asrsafe.ico` (16–256px) и Android adaptive icon XML/PNG.
- Построен 5-слойный Cargo workspace: `core/`, `infra/`, `platform/`, `app/`, `ui/`.
- Реализовано слияние настроек по `revision_counter: u64` и гибридные переносимые якоря путей (`%USERPROFILE%`, `%DOCUMENTS%`, `%APPDATA%`, relative, USB label/serial + `.asrbox_target`).
- Реализована база SQLite в режиме `WAL` с миграциями, защитой от запуска старой версии поверх новой схемы, снимком `VACUUM INTO` и облачной блокировкой `.asrbox.lock`.
- Реализовано хранилище секретов `UserData/vault.enc` (AES-256-GCM + Argon2id) с экспортом памятки паролей.
- Реализован потоковый архиватор на чистом Rust: ZIP64 (Data Descriptor) + Stored TAR + WinZip AE-2 (AES-256 для WinRAR), независимые пакеты, `index.zip`, `README_RESTORE.txt`, `manifest.txt` (SHA-256) и защита ротации >50%.
- Реализован USB-транспорт с проверкой `.asrbox_target`, `sync_all()` Flush и сверкой SHA-256.
- Реализован `CloudTransport` и `WebDavTransport` (на `reqwest` + `rustls-tls`), а также клиент проверки обновлений GitHub Releases с `include_str!("../../CHANGELOG.md")`.
- Реализован центр диагностики: понятный счётчик ошибок, `tracing` с ротацией и маскированием секретов, Анализатор узких мест (CPU %, RAM МБ, Handles, операции >100 мс), 3 Self-Test проверки и 5-шаговый журнал старта.
- Реализован парсер и валидатор конфигурации `AmneziaWG .conf` (`Jc`, `Jmin`, `Jmax`, `S1`, `S2`, `H1–H4`).
- Создан адаптивный Windows 11 Fluent UI на Slint (5 вкладок, 1140px / 540px / Android 390px, строгое разделение настроек ОС).
- Настроены ускоренные workflow GitHub Actions (`ci.yml` с `cargo-nextest` и `rust-cache`, `release.yml` для `x86_64-pc-windows-msvc` portable `.exe` + SHA-256).

### Добавлено (Этап 2 — Облака, Проводник и Автообновление)
- Добавлен общий генератор OAuth 2.0 PKCE (`RFC 7636`, `S256`) в `infra/src/cloud/oauth_pkce.rs`.
- Реализован `TeraBoxTransport`: cookie `ndus`, автоопределение зеркала `base_host`, автоизвлечение `jsToken` из `/main`, 3-этапная загрузка (`locateupload` → `precreate` → `superfile2` 4 МБ с MD5 → `create`), лимит 4 ГБ, очистка 10-дневной корзины (`/api/recycle/clear`), обработка `errno -6`, `111`, `-8`, `9013`/`9019`.
- Реализован `GoogleDriveTransport` (2 режима: OAuth 2.0 PKCE и общая папка `folder_id` с `supportsAllDrives=true`, Resumable Upload API v3).
- Реализован `DropboxTransport` (API v2 `upload_session`, `list_folder`, `download`, `delete_v2`, `get_space_usage`, `create_folder_v2`).
- Реализован модуль `infra/src/explorer.rs`: поиск по зашифрованному `index.zip`, сверка SHA-256 по `manifest.txt`, безопасное восстановление по умолчанию в `*_Restored_YYYY-MM-DD` с явным подтверждением перезаписи и опцией удалений из `INC`.
- Расширен `infra/src/updater.rs`: подбор ассета под ОС (`.exe`/`.apk`/`.AppImage`/`.dmg`), скачивание, автобэкап `UserData/` перед обновлением и генерация скрипта самозамены Windows portable `.exe`.
- Добавлен автозапуск Windows (`HKCU\...\Run --minimized`, выключен по умолчанию) с автопочинкой пути при переносе `.exe`.
- Обновлены вкладки Slint (`TabExplorer`, `TabQueue`, `TabDiag`, `TabPlatform`) и `ui_bridge.rs` (Wake Lock, защита ротации `>50%`, одноразовый сон/гибернация/выкл, очистка корзины TeraBox, безопасное восстановление, автобэкап `UserData/`).

### Добавлено (Этап 3 — Прокси, AmneziaWG Userspace, Трей Windows и Android UI)
- Добавлен сетевой слой `infra/src/network/`: `ProxyConfig` (`Direct`, `HTTP`, `SOCKS5`, `socks5h` с маскированием паролей) и единый `build_http_client`, подключённый во все 4 `CloudTransport` (`WebDAV`, `TeraBox`, `Google Drive`, `Dropbox`).
- Добавлен `CloudError::Proxy` для понятной диагностики ошибок прокси.
- Реализован изолированный userspace UDP-менеджер `infra/src/network/amneziawg.rs` (жизненный цикл `tokio::net::UdpSocket`, генерация junk-пакетов `Jc`/`Jmin`/`Jmax`, обфускация кадров `S1`/`S2` + `H1–H4`, `recv_with_timeout`, loopback-тесты).
- Реализован нативный системный трей Windows (`platform/src/windows_tray.rs`, `Shell_NotifyIconW`, `HWND_MESSAGE`, меню «Показать AsrSafe» / «Активная очередь» / «Выход», автоудаление иконки в `Drop`) с безопасными заглушками для Android/fallback.
- Создан модуль `ui/mobile_chrome.slint` и обновлены `ui/main.slint`, `ui/tab_platform.slint`, `app/src/main.rs`, `app/src/ui_bridge.rs`: выдвижное меню свайпом слева, скрываемая нижняя панель, выбор позиции строки состояния (снизу/сверху/скрыта), переключатели Android (`Только Wi-Fi` / `На зарядке`), блок проверки прокси и модальный диалог сбоя запуска с 5-шаговым журналом.

### Добавлено (Этап 4 — Полный конвейер очереди, CRUD/Vault UI, 3-й Self-Test, Логи и Android CI)
- Добавлен SQLite CRUD-репозиторий `infra/src/db/repo.rs` (`upsert/list/delete` для облаков и задач, чтение/очистка `queue_checkpoints`, замена/чтение `file_index_cache`) с модульными тестами.
- Реализован реальный фоновый конвейер `app/src/pipeline.rs`: сканирование → `RotationGuard` (>50%) → упаковка `ZIP64 + Stored TAR + WinZip AE-2` → запись на USB (`sync_all` + SHA-256) → `.asrbox.lock` → загрузка через выбранный `CloudTransport` (с прокси) → `index.zip` / `README_RESTORE.txt` / `manifest.txt` → живой прогресс/скорость → одноразовое питание Windows.
- Вынесен `app/src/cloud_actions.rs`: сборка активного `CloudTransport` из `vault.enc` + прокси, реальный поиск по локальным `index.zip`, безопасное восстановление (`explorer.rs` с проверкой `manifest.txt` SHA-256) и живая очистка корзины TeraBox (`/api/recycle/clear`).
- Добавлен `app/src/crud_bridge.rs` и полностью переработана вкладка `ui/tab_sync.slint` (убраны старые метки этапов; добавлены разблокировка/создание `vault.enc` под мастер-паролем и CRUD-формы облаков и задач).
- В `ui/tab_diag.slint` и `app/src/workers.rs` добавлены 3-й Self-Test («Тест сети / облака») и живой просмотрщик логов `tracing` с фильтром уровня (`ALL` / `WARN+` / `ERROR`) и маскированием секретов.
- В `app/src/main.rs` перехвачено закрытие окна по «X» на Windows для сворачивания в системный трей (`CloseRequestResponse::HideWindow` + `run_event_loop_until_quit`).
- Добавлен `.github/workflows/android.yml` для сборки Android `arm64-v8a` через `cargo-ndk` (`workflow_dispatch` / теги `v*-android`).
