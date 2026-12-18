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
