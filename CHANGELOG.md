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

### Добавлено (Этап 5 — Иконка трея Windows, криптостек AmneziaWG и Android APK)
- В `platform/src/windows_tray.rs` загрузка системной иконки заменена на встроенный ресурс `asrsafe.ico` (ID `1` от `winres`) через `LoadImageW` с учётом `SM_CXSMICON`/`SM_CYSMICON`, резервом `IDI_APPLICATION` и корректным `DestroyIcon` при выходе.
- В `core/src/amneziawg_conf.rs` добавлена поддержка опционального `PresharedKey` в `[Peer]`.
- Реализован криптодвижок `infra/src/network/awg_noise.rs` (`Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` на `x25519-dalek`, `chacha20poly1305`, `blake2`): TAI64N, MAC1, DH + `psk2`, `seal_transport`/`open_transport` с защитой от replay и `ZeroizeOnDrop`.
- Интегрированы `perform_handshake`, `send_encrypted_transport` и `recv_encrypted_transport` в `AwgTunnelManager` (`infra/src/network/amneziawg.rs`) + полный loopback-тест рукопожатия и шифрованного обмена.
- В `ui/tab_platform.slint`, `ui/main.slint`, `app/src/workers.rs` и `app/src/ui_bridge.rs` добавлены поле пути к `.conf` и кнопки подключения/отключения AmneziaWG.
- Общий запуск вынесен в `app/src/lib.rs` (`cdylib` + `android_main` для `backend-android-activity-06`), создан Gradle-проект `android/` (`MainActivity`, `AsrSafeForegroundService` с `PARTIAL_WAKE_LOCK` через `FileObserver`, `AndroidManifest.xml`, адаптивные иконки «Замок-Блок»), а `.github/workflows/android.yml` переведён на сборку готового `app-debug.apk`.

### Добавлено (Модуль бэкапа Android — Шаг 1: Ядро и SQLite v2)
- В `core/src/phone.rs` добавлены `PhoneTransportKind`, `BackupCapability`, `PhoneCategory`/`PhoneBackupPreset` (с фильтрацией папок кэша мессенджеров), `PhoneDevice`, `PhoneBackupTask`, `PhoneSyncState::compute_delta` (инкремент по `device_id + path + size + mtime`) и `PhonePackageRecord` с unit-тестами.
- В `core/src/backup_source.rs` добавлен read-only трейт `BackupSource`, `SourceEntry`, `BackupSourceError` (с понятными подсказками о блокировке MTP/авторизации ADB/Root) и `MemoryBackupSource`.
- В `infra/src/db/migrations.rs` схема SQLite обновлена до `v2` (`phone_devices`, `phone_file_index`, `phone_packages`) без потери данных `v1`.
- Добавлен репозиторий `infra/src/db/phone_repo.rs` с CRUD и тестами миграции `v1 → v2` и инкрементальной синхронизации.
- В `infra/src/archiver/zip64_aes.rs` и `mod.rs` добавлена потоковая упаковка `pack_streaming_batch_from_source(&dyn BackupSource, ...)` + интеграционный тест `MemoryBackupSource → ZIP64+AES-256 → index.zip → восстановление`.

### Добавлено (Модуль бэкапа Android — Шаг 2: Windows USB / MTP)
- Подключён Windows-only крейт `windows = "0.59"` (COM/WPD фичи, ADR-017) для нативной работы с Android по USB без внешних `.exe` и без прав администратора.
- Реализован read-only адаптер `platform/src/windows/mtp.rs` (`list_mtp_devices`, `MtpBackupSource` поверх `IPortableDeviceManager`/`IPortableDevice`/`IStream` `STGM_READ`, `DeviceLockedOrChargeOnly` при блокировке экрана/зарядке); добавлена корректная деградация на Android/Linux/macOS/iOS.
- Добавлен модуль `app/src/phone_backup.rs` (скан USB-MTP, `Dry-Run` инкремента по `PhoneSyncState`, потоковый бэкап в `ZIP64 + Stored TAR + AES-256` с `index.zip`/`README_RESTORE.txt`/`manifest.txt` и обновлением `phone_file_index`).
- Создана компактная Windows-only панель `ui/phone_panel.slint` и встроена в `ui/tab_sync.slint` / `ui/main.slint`.



