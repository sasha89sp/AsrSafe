# CHANGELOG.md — История версий AsrSafe

## [1.1.0] - 2026-12-19
### Добавлено и исправлено
- Мультиплатформенная публикация релизов (`.github/workflows/release.yml`): RC-пререлизы `v1.1.0-rc-<run>` на `main` (без LTO) и финальные релизы с `ThinLTO`, независимые джобы Windows x64, macOS arm64/x64, Linux x64 и Android arm64, `checksums.txt` (`sha256sum`) и встроенный `ASRSAFE_BUILD_VERSION` для точного сравнения версий RC-сборок.
- Безопасное двухшаговое самообновление через GitHub Releases (проверка `checksums.txt`, потоковый SHA-256 в `.part`, применение только по клику с полным бэкапом, `wal_checkpoint(TRUNCATE)`, проверкой PE/`PK` и откатом `.old.exe`/`.app.old`).
- Полный портативный бэкап (`VACUUM INTO`, `settings.json`, `secrets.enc`, опционально бинарник и исходники GitHub `main.zip`→`master.zip`, ротация 5/3, `pre_upgrade_*` до миграции БД, расписание, восстановление с очисткой `-wal`/`-shm` и выгрузка в WebDAV).
- Переработан интерфейс Fluent (нормализованный CPU %, векторные 24×24 SVG-иконки, нерастягивающиеся кнопки, плейсхолдеры, модалки CRUD, пауза/ETA/2 слота очереди, живой проводник и фильтры логов).
- Исправлены расхождения `cargo fmt --all -- --check` (`explorer_actions.rs`, `pipeline.rs`, `settings_bridge.rs`).
- Исправлена ошибка сборки Slint CI (`clip: true;` удалено из `Flickable` во всех 5 вкладках).
- Добавлены настоящее ожидание `--wait-pid` (Win32 `OpenProcess` + `WaitForSingleObject`, `/proc/<pid>` на Linux/Android), нативный Android APK-установщик (`AsrSafeApkProvider` + `AsrSafeApkInstaller`), опциональная подпись релизов в CI (Windows Authenticode / macOS Developer ID + notarization) и явный выбор аккаунта WebDAV для полного бэкапа.
- Усилена надёжность и скорость: безопасное отложенное восстановление SQLite (`.pending_restore` + `integrity_check` + проверка свободного места), неблокирующий `tokio::fs` и retry/backoff в загрузчиках, параллельный 2-слотовый конвейер очереди с докачкой по чекпоинтам, санитизацией USB-путей, гарантированным снятием `.asrbox.lock`, Wake Lock, отложенным стартом, автопаузой для игр и лимитом скорости, синхронизация `settings.json`, переключатель `read_only_mode` и кнопка запроса прав Контакты/SMS/Звонки на Android.
- Мгновенный выбор папок и файлов на Windows (`platform/src/windows.rs`): переход на прямой вызов Win32 C API (`SHBrowseForFolderW`, `SHGetPathFromIDListW`, `GetOpenFileNameW` через `shell32.dll`, `ole32.dll`, `comdlg32.dll`), устранена 2–3-секундная задержка от вызова `powershell.exe`.
- Поддержка произвольного локального и USB-хранилища: добавлена кнопка «Обзор…» для целевого хранилища в диалоге создания/редактирования задачи, кнопка «+ Папка / USB» на главной вкладке, автоматическая привязка к `CloudProviderKind::LocalUsb` и запись архивов/index/manifest/README прямо в выбранную папку в `pipeline.rs`.
- Интерактивные инструкции по хранилищам: добавлена подсказка `? Как взять ndus` в форму TeraBox с пошаговой 4-этапной инструкцией (F12 → Application → Cookies → ndus) и модальное окно `StorageHelpModal` (`? Справка` рядом с заголовком Хранилищ) с памятками по TeraBox, WebDAV и локальным дискам.
- Устранены замечания CI и компиляции: перенесён padding с элементов Rectangle на VerticalLayout в ui/sync_modals.slint, исправлено сопоставление Result<UsbWriteResult, UsbError> в конвейере записи app/src/pipeline.rs, скорректировано обращение к полю lpstr_title в структуре OpenFileNameW (platform/src/windows_dialogs.rs).
- **Тестирование подключения к облакам и хранилищам:** добавлены кнопка «Тест подключения» в модалке редактирования хранилища и кнопка «Тест» на каждой карточке облака (проверка авторизации, квоты и доступности с выводом детального статуса в тоаст), автоматическая санация cookie `ndus` и нормализация хоста `locateupload` для TeraBox (передача `uploadid` после `precreate`, чтение полных 4 МБ чанков, параметры `channel/clienttype/web` и заголовок `Origin` для устранения ошибки 400 на чанках `superfile2`).
- **Сброс застрявшего UI очереди и исправление Android CI:** при ошибке или отмене конвейера `pipeline.rs` гарантированно очищает таймер «Отложенный старт», ETA и слоты очереди (`push_queue_stopped`); во всех Android workflow (`ci.yml`, `android.yml`, `release.yml`) убран устаревший вызов `sdkmanager tools` и настроена прямая установка NDK/SDK через `cmdline-tools`.
- **Раздел «О программе» (Инструкция + Интерактивный QA):** добавлена 6-я вкладка с руководством для новичков (`docs/USER_GUIDE.md`), интерактивным приёмочным чек-листом (`docs/QA_CHECKLIST.json`) с фильтрацией по модулям, сохранением статусов в `AppSettings.extra` и кнопкой «Копировать отчёт (для чата)» (Markdown-отчёт в буфер обмена и `logs/qa_report_latest.md`).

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

### Добавлено (Модуль бэкапа Android — Шаг 3: USB / Wireless ADB, Максимальный режим и Root)
- Реализован модуль `infra/src/phone_adb/` без новых зависимостей Cargo (ADR-018): `parser.rs` (чистые парсеры `adb devices -l`, `pm list packages`, `pm path`, `dumpsys`, `find/stat`, диагностика ограничений Android 12–15+, строгие валидаторы путей/пакетов/`IP:PORT`), `mod.rs` (`AdbClient`, `AdbRunner`, `SystemAdbRunner` с `CREATE_NO_WINDOW` на Windows, Wireless ADB `connect`/`pair`/`disconnect`, инспекция Root), `source.rs` (`AdbBackupSource` — read-only `/sdcard`, `_exports/packages.json`, `_exports/diagnostics.json`, split-APK/OBB с точным `stat -c '%s'`, опциональный Root `/data/data/<pkg>.tar` с `wc -c` и контрактные тесты `MockAdbRunner → ZIP64+AES-256`).
- Добавлен `app/src/phone_adb_actions.rs` (подключение Wireless ADB, сканирование, `Dry-Run`, потоковый инкрементальный бэкап с сохранением `phone_packages` и `phone_file_index` в SQLite v2).
- Обновлена Windows-only панель `ui/phone_panel.slint` (переключатель `USB-MTP` / `ADB (Максимум)`, тумблеры `APK/OBB` и `Root /data/data`, ввод `IP:ПОРТ` для Wireless ADB и вывод честных ограничений Android 12–15+) и проброс через `ui/tab_sync.slint` / `ui/main.slint`.

### Добавлено (Модуль бэкапа Android — Шаги 4 и 5: Wi-Fi LAN-мост и Android On-Device)
- Реализован шифрованный Wi-Fi LAN-мост `infra/src/phone_lan/` без новых зависимостей (ADR-019): `crypto.rs` (`X25519` + одноразовый 6-значный PIN + `ChaCha20-Poly1305` AEAD, константное сравнение `ct_eq`, `ZeroizeOnDrop`), `discovery.rs` (UDP-маяк `45821` и парсер ручного `IP:PORT`), `mod.rs` (`LanReceiverHandle`, `send_source_over_lan`, докачка `.part`, проверка `SHA-256`, защита от Path Traversal и loopback-тесты на `127.0.0.1`).
- Реализован автономный Android On-Device мост строго на Kotlin + Rust + Slint (ADR-016, ADR-020): `AsrSafeDeviceExporter.kt` (`status.json`, `contacts.vcf`, `sms_and_calls.json`, `packages.json`), read-only разрешения в `AndroidManifest.xml`, наблюдение за `.export_request` в `AsrSafeForegroundService.kt`, `MainActivity.kt`, `platform/src/android/phone_source.rs` (`AndroidPhoneSource`), защитные пороги `DeviceHealthState::evaluate_guards` (`<20%`, `≥43°C`, Wi-Fi, зарядка) с unit-тестом.
- Добавлен `app/src/phone_lan_actions.rs` (Windows LAN-приёмник с PIN и Android LAN-отправка с `PARTIAL_WAKE_LOCK`), Android-only панель `ui/android_backup_panel.slint` в `ui/tab_platform.slint` и кнопка запуска LAN-приёмника в Windows-only `ui/phone_panel.slint`.

### Исправлено и доведено (Финализация)
- Исправлен ключ пароля архива в `app/src/phone_backup.rs` и `app/src/phone_adb_actions.rs` (`archive_password` → `archive.password`) для единого шифрования и поиска в `index.zip`.
- В `app/src/phone_lan_actions.rs` и `ui/android_backup_panel.slint` добавлена прямая автономная отправка **Android → Облако** (защитные пороги + `PARTIAL_WAKE_LOCK` + `ZIP64 + Stored TAR + AES-256` + `CloudTransport` с прокси).
- В `android/app/build.gradle.kts` и `.github/workflows/android.yml` добавлена опциональная подпись `app-release.apk` через секреты GitHub Actions (`ANDROID_KEYSTORE_*`) с автоматическим fallback на `app-debug.apk`.
- Актуализирован `BUGS.md` с честными ограничениями MTP, ADB (Android 12–15+), прав SMS/звонков и UDP-маяка в Wi-Fi.

### Улучшено (Переработка интерфейса Fluent и исправления по скриншотам Windows)
- Исправлен расчёт нагрузки CPU в `infra/src/metrics.rs`: деление на число логических ядер, пропуск первого прогревочного замера и ограничение `0–100%` (устранены ложные `100.0%–266.7%` в простое); добавлена цветовая индикация порога CPU (`cpu-level`) и список медленных операций `>100 мс`.
- Переработаны все векторные 24×24 иконки (`ui/icons.slint`), убраны сломанные символы `□`/`⚙` и дублирующаяся верхняя полоса (`TopToolbar` + `SidebarPanel` в `ui/sidebar.slint`), сокращён путь в карточке здоровья (`Portable • .\UserData\`).
- В `ui/widgets.slint` исправлено растягивание кнопок на всю ширину экрана (`horizontal-stretch: 0`), добавлены плейсхолдеры и фокус-рамка в `InputField`, выровнены анимированные переключатели `ToggleRow`.
- Добавлены нативные Windows-диалоги выбора папки и файла `.conf` (`platform/src/windows.rs`, WinForms через PowerShell с `CREATE_NO_WINDOW`, 0 новых крейтов) с безопасным `None` fallback на других ОС.
- В «Задачи и Облака» добавлены модальные формы редактирования облаков и задач (`ui/sync_modals.slint`, `app/src/task_crud.rs`, `app/src/crud_bridge.rs`) и умная кнопка `Создать`/`Открыть` для `vault.enc`.
- В «Активную очередь» добавлены кооперативная пауза/продолжение, выбор режима `USB → Облако` / `SSD-буфер`, расчёт ETA, 2 слота конвейера и живой мини-лог (`app/src/pipeline.rs`, `app/src/pipeline_ui.rs`).
- В «Проводник облака» добавлены живой листинг каталогов (`CloudTransport::list_dir` / локальный `UserData/LastRun`), создание папок, быстрые фильтры (`.pdf`, `.docx`, `.jpg`, `Batch_`) и явный выбор пакета восстановления (`app/src/explorer_actions.rs`).
- В «Диагностике» добавлены фильтры логов по категории (`Сеть`/`БД`/`Архив`/`Телефон`) и тексту, автоподгрузка логов при старте, чистый предпросмотр `CHANGELOG.md` без сырого Markdown и корректный репозиторий обновлений `sasha89sp/AsrSafe` (`app/src/workers.rs`).
- В «Система и ОС» добавлены живые Windows-переключатели (`minimize_to_tray`, пауза в полноэкранных играх, `Wake Lock`, отложенный старт, лимит скорости, автозапуск, экспорт памятки), проверка `.asrbox.lock` и отображение `rev #N` (`app/src/settings_bridge.rs`, `app/src/network_bridge.rs`).
- Разросшиеся файлы разделены на чистые подмодули строго `<500` строк (`ui/types.slint`, `ui/sidebar.slint`, `ui/sync_modals.slint`, `app/src/explorer_actions.rs`, `app/src/network_bridge.rs`, `app/src/pipeline_ui.rs`, `app/src/settings_bridge.rs`, `app/src/task_crud.rs`).

### Добавлено (Безопасное самообновление, полный бэкап и исходники GitHub)
- **CI/CD (`.github/workflows/release.yml`):** автоматические RC-пререлизы `v<ver>-rc-<run>` при `push` в `main` (без LTO) и финальные релизы `v<ver>` с `ThinLTO` по тегу `v*` или `workflow_dispatch` (`final_release: true`); игнорирование правок `*.md` и веб-прототипа; независимые джобы Windows x64, macOS arm64/x64, Linux x64 и Android arm64; генерация `checksums.txt` (`sha256sum`) и описания из верхнего блока `CHANGELOG.md` + таблица платформ.
- **Двухшаговое обновление (`infra/src/updater.rs`, `updater_apply.rs`, `app/src/update_bridge.rs`):** нормализация `owner/repo`, переключатель пререлизов (`-rc-*`), тихая проверка через 2.5 с после старта с toast, подбор ассета по ОС и архитектуре, потоковое скачивание в `UserData/Updates/*.part` с обязательным `checksums.txt`, SHA-256 и `sync_all()`. Применение только по клику: полный бэкап, остановка очереди, атомарный `settings.json`, `wal_checkpoint(TRUNCATE)`, PE/`PK` проверка, откат `.old.exe`/`.app.old`, перезапуск `--after-update --wait-pid <PID>`, очистка `.old.exe` при старте и кнопка «Папка Updates».
- **Полный портативный бэкап (`infra/src/full_backup.rs`, `app/src/backup_bridge.rs`):** `full_backup_YYYYMMDD_HHMMSS/` со снимком `VACUUM INTO` (`app_data.db`), атомарным `settings.json`, JSON-файлами, опциональными `secrets.enc` и копией бинарника, `manifest.json`; защитный `pre_upgrade_*` до миграции БД; ротация (5 полных / 3 `pre_upgrade`); расписание (`Выкл / Ежедневно / Еженедельно`); восстановление с запретом в read-only режиме и страховочным бэкапом; автовыгрузка в WebDAV.
- **Автобэкап исходников GitHub (`infra/src/github_source.rs`):** цепочка `main.zip` → `master.zip`, прямое подключение с переключением на прокси (10/90 с), атомарная запись `AsrSafe_source.zip.tmp` → `rename`, регистрация в `manifest.json` и выгрузка в WebDAV (ошибка не ломает основной бэкап).
- **UI (`ui/updates_backup_card.slint`, `ui/tab_diag.slint`, `ui/main.slint`):** компактная панель управления репозиторием, каналом, прогрессом загрузки, кнопками 2-шагового обновления, расписанием, опциями бэкапа и списком локальных копий.






