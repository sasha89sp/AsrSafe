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

## ADR-011: Включение `reqwest/socks` и `tokio/net` для прокси и AmneziaWG
- **Решение:** включить фичу `"socks"` в существующий крейт `reqwest 0.12` (вместо стороннего прокси-клиента) и `"net"` в `tokio 1.42` для `UdpSocket` в изолированном `infra/src/network/amneziawg.rs`.
- **Причина:** ноль новых крейтов верхнего уровня, единый билдер `build_http_client` для всех 4 облачных транспортов, защита от DNS-утечек через `socks5h://` и маскирование пароля в UI/логах.

## ADR-012: Нативный трей Windows (`Shell_NotifyIconW`) в отдельном потоке `HWND_MESSAGE`
- **Решение:** реализовать системный трей в `platform/src/windows_tray.rs` без тяжёлых сторонних tray-обёрток, с message-only окном `HWND_MESSAGE`, глобальным безопасным callback под `Mutex` и гарантированным `NIM_DELETE` в `Drop`.
- **Причина:** минимальный размер portable `.exe`, отсутствие утечек дескрипторов и нулевая привязка `windows-sys` к сборкам Android/Linux.

## ADR-013: Сквозной конвейер очереди, `uuid` в `asrsafe-app` и сворачивание в трей по «X»
- **Решение:** подключить уже входящий в workspace крейт `uuid` в `app/Cargo.toml` для CRUD-идентификаторов, разбить оркестрацию на `cloud_actions.rs`, `crud_bridge.rs`, `pipeline.rs` (<500 строк каждый) и на Windows использовать `on_close_requested(|| CloseRequestResponse::HideWindow)` + `slint::run_event_loop_until_quit()`.
- **Причина:** исключает преждевременный выход процесса при закрытии окна по «X» при активном системном трее и оставляет явный выход через пункт меню трея «Выход».

## ADR-014: Чистые RustCrypto-крейты (`x25519-dalek`, `chacha20poly1305`, `blake2`) для AmneziaWG `Noise_IKpsk2`
- **Решение:** добавить в workspace аудируемые примитивы `x25519-dalek = "2.0"` (`static_secrets`, `zeroize`), `chacha20poly1305 = "0.10"` и `blake2 = "0.10"` для настоящей реализации WireGuard `Noise_IKpsk2_25519_ChaChaPoly_BLAKE2s` в `infra/src/network/awg_noise.rs`.
- **Причина:** отсутствие самописной криптографии, зануление ключей при `Drop` (`ZeroizeOnDrop`), работа в userspace без драйверов ядра и прав администратора, чистая кросс-компиляция под Windows MSVC и Android.

## ADR-015: Android `cdylib` (`backend-android-activity-06`) и реактивный `PARTIAL_WAKE_LOCK` через файл-маркер
- **Решение:** вынести общий запуск в `app/src/lib.rs` (`crate-type = ["cdylib", "rlib"]`, `android_main`), добавить Gradle-проект `android/` (`NativeActivity` + `AsrSafeForegroundService`), передавать `Context.filesDir` через `ASRSAFE_FILES_DIR` и синхронизировать `PowerManager.PARTIAL_WAKE_LOCK` через `FileObserver` на `AsrSafe/.wake_lock_active`.
- **Причина:** позволяет собирать полноценный installable Android APK без тяжёлого `jni`-крейта, гарантирует корректные пути хранилища и безопасное освобождение `WakeLock` (плюс 1-часовой предохранительный таймаут).

## ADR-016: Строгое ограничение стека AsrSafe — только Rust, Slint и Kotlin
- **Решение:** во всех модулях приложения AsrSafe (`core/`, `infra/`, `platform/`, `app/`, `ui/`, `android/`) разрешены исключительно **Rust**, **Slint** и **Kotlin** (0% веб-технологий, WebView, Electron, Java, JavaScript и TypeScript). Нативный Android-мост, системные API (SAF, MediaStore, Contacts, SMS/CallLog, PackageManager, ForegroundService, WakeLock) и JNI-обёртки реализуются только на **Kotlin**.
- **Причина:** единый минимальный стек с низким потреблением ОЗУ/CPU, отсутствием лишних рантаймов и полным соблюдением архитектурных ограничений проекта.

## ADR-017: Windows-only `windows = "0.59"` для нативных COM-интерфейсов WPD / MTP
- **Решение:** подключить официальный крейт Microsoft `windows = "0.59"` только под `[target.'cfg(target_os = "windows")'.dependencies]` в `platform/Cargo.toml` с минимальными фичами (`Win32_Devices_PortableDevices`, `Win32_System_Com`, `Win32_System_Com_StructuredStorage`, `Win32_UI_Shell_PropertiesSystem`, `Win32_Storage_FileSystem`, `Win32_Foundation`).
- **Причина:** `windows-sys` не содержит COM vtable-обёрток (`IPortableDeviceManager`, `IPortableDeviceContent`, `IPortableDeviceResources`, `IStream`); целевая привязка оставляет сборки Android/Linux/macOS/iOS без лишних зависимостей.

## ADR-018: Изолированная read-only обёртка ADB без новых зависимостей (`std::process::Command` + `AdbRunner`)
- **Решение:** реализовать `infra/src/phone_adb/` поверх `std::process::Command::args` (без shell-инъекций, с `CREATE_NO_WINDOW` на Windows, жёсткой валидацией `package_name` / `IP:PORT` / путей и `shell_single_quote`), с абстрактным трейтом `AdbRunner` для контрактных тестов без реального телефона и локального `adb.exe`. Точные размеры split-APK запрашиваются через `stat -c '%s'`, а размеры Root-потоков `/data/data/<pkg>.tar` — через read-only `tar -cf - ... | wc -c` (0 байт записи на телефон и без искажения заголовков TAR внутри ZIP64).
- **Причина:** нулевые новые зависимости в `Cargo.toml`, честная диагностика ограничений Android 12–15+ (`adb backup`) и проверяемость в CI без физического Android-устройства.

## ADR-019: Wi-Fi LAN-мост на `X25519 + 6-значный PIN + ChaCha20-Poly1305` (без `rcgen` / `tokio-rustls`)
- **Решение:** реализовать шифрованный кадровый транспорт в `infra/src/phone_lan/` на уже подключённых крейтах RustCrypto (`x25519-dalek`, `chacha20poly1305`, `blake2`, `sha2`, `rand`, `zeroize`): эфемерный обмен X25519 (Forward Secrecy), взаимное подтверждение владения одноразовым 6-значным PIN с константным сравнением `ct_eq`, монотонные счётчики nonce, UDP-маяк обнаружения (`45821`), докачка `.part` по байтовому смещению и атомарное переименование после проверки `SHA-256`.
- **Причина:** ноль новых крейтов, отсутствие хрупкого self-signed certificate pinning и полная защита локального трафика от подслушивания и подмены.

## ADR-020: Автономный Android On-Device мост на чистом Kotlin через файловый канал `device_bridge/`
- **Решение:** расширить существующий паттерн `FileObserver` (ADR-015) в `AsrSafeForegroundService.kt` и `AsrSafeDeviceExporter.kt` (чистый Kotlin, ADR-016): Kotlin формирует read-only `status.json` (батарея, зарядка, Wi-Fi, температура, разрешения, наличие `su`) и по маркеру `.export_request` выгружает `contacts.vcf`, `sms_and_calls.json`, `packages.json` в `filesDir/AsrSafe/device_bridge/exports/`. Rust-слой `platform/src/android/phone_source.rs` (`AndroidPhoneSource`) и `DeviceHealthState::evaluate_guards` обеспечивают паузу при батарее `<20%`, перегреве `>=43°C`, отключении Wi-Fi или зарядки.
- **Причина:** сохраняет минимальный размер APK без тяжёлого `jni`-крейта, строго соблюдает стек Rust + Slint + Kotlin и не рискует изменением или удалением пользовательских данных.

## ADR-021: Нормализация CPU, нативные WinForms-диалоги без новых крейтов и модульная переработка Fluent Slint UI
- **Решение:**
  1. В `infra/src/metrics.rs` делить `sysinfo::Process::cpu_usage()` на число логических ядер (`available_parallelism`), пропускать первый warmup-тик, ограничивать диапазон `0.0..=100.0` и передавать `cpu-level` (`0`/`1`/`2`) + `format_slow_ops()` в UI.
  2. Реализовать `pick_folder_dialog` / `pick_file_dialog` в `platform/src/windows.rs` через `powershell.exe -NoProfile -STA` + `System.Windows.Forms` с `CREATE_NO_WINDOW` (`0x0800_0000`) и мягкой деградацией (`None`) на Android/fallback — **0 новых зависимостей в `Cargo.toml`**.
  3. Переработать Slint UI: чистые векторные `Path` 24×24 иконки (`ui/icons.slint`), нерастягивающиеся кнопки (`horizontal-stretch: 0`), `InputField` с плейсхолдерами, единый компактный `TopToolbar` (`ui/sidebar.slint`), модальные формы CRUD (`ui/sync_modals.slint`), пауза/ETA/2 слота/мини-лог очереди, живой листинг/mkdir проводника, чистый предпросмотр `CHANGELOG.md` и репозиторий `sasha89sp/AsrSafe`.
  4. Разбить разросшиеся модули строго до `<500` строк: `ui/sidebar.slint`, `ui/sync_modals.slint`, `ui/types.slint`, `app/src/explorer_actions.rs`, `app/src/network_bridge.rs`, `app/src/pipeline_ui.rs`, `app/src/settings_bridge.rs`, `app/src/task_crud.rs`.
- **Причина:** устраняет ложные 100%–266.7% CPU и визуальные дефекты на Windows, снижает лишнюю нагрузку при простое и сохраняет минимальный размер portable `.exe`.

## ADR-022: Двухшаговое самообновление с `checksums.txt`, полный бэкап (`VACUUM INTO`) и бэкап исходников GitHub
- **Решение:** реализовать всю цепочку **без единой новой зависимости в `Cargo.toml`**:
  1. `.github/workflows/release.yml`: на `push` в `main` — быстрый пререлиз `v<version>-rc-<run_number>` (`CARGO_PROFILE_RELEASE_LTO=off`, `codegen-units=16`), на теге `v*` или `workflow_dispatch(final_release=true)` — финальный релиз с `ThinLTO`. Платформенные джобы независимы; `publish-release` собирает `checksums.txt` (`sha256sum AsrSafe-*`) и верхний блок `CHANGELOG.md` + таблицу статусов.
  2. Обновление разделено на Шаг 1 («Скачать обновление»: обязательный `checksums.txt`, потоковый SHA-256 в `.part`, `min size`, `sync_all()`, атомарный `rename`) и Шаг 2 («Применить обновление» только по явному клику: полный бэкап, остановка воркеров, атомарный `settings.json`, `wal_checkpoint(TRUNCATE)`, PE/ZIP magic, откат `.old.exe`/`.app.old`, `--after-update --wait-pid <PID>`).
  3. Полный бэкап `full_backup_YYYYMMDD_HHMMSS/` (ротация **5**) и `pre_upgrade_*` до миграции (ротация **3**), плюс опциональная загрузка `main.zip`/`master.zip` (direct → proxy, 10/90 с, атомарный `.tmp`, ошибка не ломает основной бэкап) и выгрузка в WebDAV. JSON-хелперы `save_settings_json_atomic` / `load_settings_json` вынесены в `infra/src/full_backup.rs`, чтобы не добавлять `serde_json` в `app/Cargo.toml`.
- **Причина:** снижает ложные срабатывания антивирусов, защищает от потери данных при сбоях сети/питания и сохраняет полную автономность portable-сборки.

## ADR-023: Реальное ожидание `--wait-pid`, zero-dependency установщик APK и опциональная подпись в CI
- **Решение:** реализовать все платформенные доработки **без новых зависимостей в `Cargo.toml` и Gradle**:
  1. Ожидание старого процесса (`--after-update --wait-pid <PID>`) вынесено в `platform::wait_for_pid_exit`: на Windows используется `OpenProcess(PROCESS_SYNCHRONIZE)` + `WaitForSingleObject` + `CloseHandle` (через уже подключённый `windows-sys`), на Linux/Android — опрос `/proc/<pid>`, на прочих ОС — короткая пауза.
  2. Для установки проверенного APK на Android вместо подключения `androidx.core:core` (`FileProvider`) реализован минимальный read-only `AsrSafeApkProvider` (проверка `canonicalPath` строго внутри `filesDir/AsrSafe/Updates/` и расширения `.apk`) и `AsrSafeApkInstaller` (проверка `canRequestPackageInstalls()` + `ACTION_MANAGE_UNKNOWN_APP_SOURCES` fallback), вызываемый через уже существующий `FileObserver` по маркеру `.install_apk_request`.
  3. В `.github/workflows/release.yml` добавлены опциональные шаги подписи (Windows Authenticode `signtool.exe` по `WINDOWS_CERT_PFX_BASE64`/`WINDOWS_CERT_PASSWORD`; macOS Developer ID `codesign` + `notarytool` по `APPLE_*`), которые корректно пропускаются (с ad-hoc подписью на macOS), если секреты не заданы.
  4. В UI полного бэкапа (`UpdatesBackupCard`) добавлен явный переключатель аккаунта WebDAV (`backup_webdav_cloud_id`).
- **Причина:** закрывает все критические пробелы самообновления и подписи без раздувания бинарника и зависимостей.

## ADR-024: Отложенное восстановление БД, параллельные 2 слота очереди и неблокирующий `tokio::fs`
- **Решение:**
  1. Восстановление SQLite переведено на схему `.pending_restore` (`infra/src/full_backup_disk.rs`): сначала проверяется `PRAGMA integrity_check` (`SQLITE_OPEN_READ_ONLY`) и свободное место (`sysinfo::Disks`), файл копируется рядом с БД и применяется в `app/src/lib.rs` при следующем старте **до** открытия соединения (безопасно для Windows, без новых фич `rusqlite`).
  2. Конвейер очереди (`app/src/pipeline.rs` + `pipeline_ops.rs`) переведён на реальную параллельную работу 2 слотов через ограниченный `mpsc::channel(1)` с докачкой по `load_checkpoint`, санитизацией имён папок USB, гарантированным удалением `.asrbox.lock` при любом выходе, retry/backoff (3 попытки) и применением `wake_lock_enabled`, `delayed_start_minutes`, `pause_in_fullscreen_games` и `upload_limit_mb_s`.
  3. Загрузчики обновлений и исходников GitHub (`updater.rs`, `github_source.rs`) переведены на неблокирующий `tokio::fs` + retry/backoff.
  4. На Android добавлена кнопка явного запроса прав `READ_CONTACTS` / `READ_SMS` / `READ_CALL_LOG` через `.request_perms_flag` → `MainActivity` (`singleTask`). В UI диагностики добавлен переключатель `read_only_mode`, а `backup_bridge.rs` разделён с `backup_helpers.rs`.
- **Причина:** устраняет риск порчи открытой БД на Windows, зависания `.asrbox.lock`, блокировки Tokio-потоков и простаивания слотов очереди без единой новой зависимости.

## ADR-025: Мгновенные Win32 C API диалоги папок, выбор любого локального хранилища/USB и интерактивная памятка TeraBox
- **Решение:**
  1. **Мгновенный выбор папок и файлов на Windows (`platform/src/windows.rs`):** устранён медленный запуск `powershell.exe` с задержкой в 2–3 секунды при клике «Обзор…». Реализован прямой вызов нативных Win32 C API функций (`SHBrowseForFolderW`, `SHGetPathFromIDListW`, `CoTaskMemFree` из `shell32.dll`/`ole32.dll` и `GetOpenFileNameW` из `comdlg32.dll`) с флагами `BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE`. Открытие диалога стало мгновенным (<50 мс), без создания дочерних процессов и окон консоли.
  2. **Выбор локального целевого хранилища / USB:**
     - В модальном окне редактирования задачи (`TaskEditModal`) рядом с кнопкой типа облака добавлена кнопка «Обзор…» (`ui.on_browse_task_target`), позволяющая сразу указать целевую локальную папку или USB-диск (автоматически создаёт/привязывает аккаунт `CloudProviderKind::LocalUsb`).
     - При циклическом переключении целевого хранилища при 0 добавленных облаках выводится информативное уведомление, подсказывающее использовать «Обзор» или «+ Облако».
     - Добавлена кнопка «+ Папка / USB» в верхней панели вкладки «Задачи и Облака» и в карточке пустого состояния хранилищ.
     - В конвейере резервного копирования (`app/src/pipeline.rs`) при выборе хранилища `LocalUsb` целевая директория `usb_target_dir` указывает непосредственно на заданный путь `c.root_folder`, куда пишутся пакеты архивов с проверкой SHA-256, а по завершении копируются `index.zip`, `manifest.json` и `README_RESTORE.txt`.
  3. **Интерактивные инструкции по хранилищам:**
     - В форму добавления TeraBox встроен переключатель `? Как взять ndus` с пошаговой 4-этапной инструкцией (F12 → Application/Хранилище → Cookies → terabox.com → ndus).
     - Добавлено модальное окно `StorageHelpModal` (открывающееся по кнопке `? Справка` рядом с заголовком «ХРАНИЛИЩА») с памятками по подключению TeraBox, WebDAV (Яндекс.Диск, Nextcloud) и локальных/USB дисков.
- **Причина:** устранение задержек интерфейса Windows при выборе папок, решение проблемы невозможности локального бэкапа без внешних облаков и повышение прозрачности настройки облачных провайдеров для пользователей.






