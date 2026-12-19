# ATLAS.md — Карта файлов и папок AsrSafe

```text
/
├── Cargo.toml                      # Корневой workspace и профили (dev, ci, release)
├── rustfmt.toml                    # Правила форматирования для CI
├── clippy.toml                     # Пороги lint для CI
├── AGENTS.md                       # Регламент разработки и формат отчёта
├── SPEC.md                         # Функциональная спецификация
├── ARCHITECTURE.md                 # 5-слойная архитектура и контракты
├── ATLAS.md                        # Карта файлов (этот документ)
├── DECISIONS.md                    # Журнал архитектурных решений (ADR)
├── HANDOFF.yaml                    # Текущий этап, прогресс и следующий шаг
├── BUGS.md                         # Известные баги и ограничения ОС
├── CHANGELOG.md                    # Единый источник истории версий (include_str!)
│
├── .github/workflows/
│   ├── ci.yml                      # Быстрый CI (fmt, clippy, nextest, slint, docs/QA check)
│   ├── release.yml                 # Мультиплатформенные релизы (RC/Final ThinLTO, checksums.txt)
│   └── android.yml                 # Сборка Android APK (arm64-v8a cargo-ndk + Gradle 8.9)
│
├── docs/                           # Пользовательское руководство и чек-лист приёмки (вшиваются в бинарник)
│   ├── USER_GUIDE.md               # Инструкция для новичков («Как это работает»)
│   └── QA_CHECKLIST.json           # Приёмочные сценарии QA по всем модулям
│
├── assets/icons/
│   ├── asrsafe.svg                 # Векторная иконка «Замок-Блок»
│   ├── asrsafe.ico                 # Многоразмерная иконка Windows (16..256px)
│   ├── asrsafe_{16..256}.png       # Растровые PNG иконки
│   └── android/
│       ├── ic_launcher.xml         # Adaptive icon descriptor
│       ├── ic_launcher_background.xml
│       ├── ic_launcher_foreground.xml
│       └── ic_launcher_512.png     # Store-иконка 512x512
│
├── core/                           # Слой 1: Чистая бизнес-логика (0% ОС/UI)
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs
│       ├── models.rs               # Задачи, облака, маршруты, настройки
│       ├── qa.rs                   # Парсер USER_GUIDE.md, статусы QA, счётчики и Markdown-отчёт
│       ├── revision.rs             # Слияние настроек по revision_counter: u64
│       ├── portability.rs          # Гибридные якоря путей (%DOCUMENTS%, relative, USB)
│       ├── events.rs               # События, HealthState, StartupStep, StartupReport
│       ├── state_machine.rs        # Очередь, RotationGuard (>50%), .asrbox.lock state
│       ├── diagnostics.rs          # Понятные ошибки, SlowOp, Redactor секретов
│       ├── archive_plan.rs         # План пакетов (Direct / Single / Split), исключения
│       ├── backup_source.rs        # Абстрактный read-only трейт BackupSource + MemoryBackupSource
│       ├── phone.rs                # Модели бэкапа Android, пресеты, BackupCapability, PhoneSyncState
│       └── amneziawg_conf.rs       # Парсер и валидатор AmneziaWG .conf
│
├── infra/                          # Слой 2: БД, шифрование, архиватор, USB, сеть
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs
│       ├── db/
│       │   ├── mod.rs              # SqliteStore (WAL, integrity_check, VACUUM INTO)
│       │   ├── migrations.rs       # Миграции v1–v2 + блокировка старой версии бинарника
│       │   ├── phone_repo.rs       # CRUD phone_devices, phone_file_index, phone_packages
│       │   ├── repo.rs             # CRUD облаков, задач, чекпоинтов и кэша индекса
│       │   └── lock.rs             # Облачный .asrbox.lock с таймаутом автосброса
│       ├── secrets.rs              # Vault AES-256-GCM + Argon2id + памятка паролей
│       ├── logging.rs              # tracing + ротация в UserData/logs/ + маскирование
│       ├── metrics.rs              # BottleneckAnalyzer (норм. CPU %, RAM, Handles, >100мс)
│       ├── network/
│       │   ├── mod.rs              # Экспорт прокси и AmneziaWG
│       │   ├── proxy.rs            # HTTP/SOCKS5/socks5h ProxyConfig + build_http_client
│       │   ├── awg_noise.rs        # Noise_IKpsk2 + ChaCha20-Poly1305 + BLAKE2s MAC1
│       │   └── amneziawg.rs        # Изолированный userspace UDP-менеджер AmneziaWG
│       ├── phone_adb/
│       │   ├── mod.rs              # AdbClient, AdbRunner, SystemAdbRunner, Wireless ADB
│       │   ├── parser.rs           # Чистые парсеры devices/pm/dumpsys/stat и валидаторы
│       │   ├── source.rs           # AdbBackupSource (read-only, APK/OBB, Root tar)
│       │   └── source_tests.rs     # Модульные тесты MockAdbRunner и ZIP64-упаковки
│       ├── phone_lan/
│       │   ├── mod.rs              # LanReceiverHandle, send_source_over_lan, докачка, SHA-256
│       │   ├── crypto.rs           # X25519 + 6-значный PIN + ChaCha20-Poly1305 AEAD
│       │   └── discovery.rs        # UDP-маяк (45821) и парсер ручного IP:PORT
│       ├── archiver/
│       │   ├── mod.rs              # Публичный API архиватора + Self-Test roundtrip
│       │   ├── zip64_aes.rs        # Потоковый ZIP64 + Stored TAR + WinZip AE-2
│       │   ├── index_meta.rs       # index.zip, README_RESTORE.txt, manifest.txt
│       │   └── scanner.rs          # Сканер файлов, исключения, \\?\, retry блокировок
│       ├── usb.rs                  # Проверка USB (.asrbox_target), sync_all, SHA-256
│       ├── explorer.rs             # Поиск по index.zip, manifest.txt, безопасное восстановление
│       ├── cloud/
│       │   ├── mod.rs              # CloudTransport trait, ошибки (incl. Proxy), QuotaInfo, Entry
│       │   ├── oauth_pkce.rs       # OAuth 2.0 PKCE (RFC 7636 S256)
│       │   ├── webdav.rs           # WebDavTransport (PROPFIND/MKCOL/PUT/GET/DELETE + прокси)
│       │   ├── terabox.rs          # TeraBoxTransport (ndus, jsToken, 3-этапная, корзина + прокси)
│       │   ├── terabox_protocol.rs # DTO, errno, jsToken парсер, multipart-билдер
│       │   ├── gdrive.rs           # GoogleDriveTransport (OAuth2 + Shared Folder + прокси)
│       │   └── dropbox.rs          # DropboxTransport (API v2 upload_session + прокси)
│       ├── full_backup.rs          # Полный бэкап (VACUUM INTO), pre_upgrade, ротация 5/3, restore, WebDAV
│       ├── full_backup_disk.rs     # Проверка свободного места (sysinfo) и отложенный .pending_restore БД
│       ├── full_backup_tests.rs    # Модульные тесты ротации, расписания и manifest.json
│       ├── github_source.rs        # Атомарное скачивание исходников GitHub (main→master, direct→proxy)
│       ├── updater.rs              # GitHub Releases API, нормализация репо, пререлизы, checksums.txt, .part
│       ├── updater_tests.rs        # Модульные тесты нормализации репо, checksums.txt и ОС/арх.
│       └── updater_apply.rs        # Применение обновлений (PE/ZIP, .old.exe, откат Windows/macOS/Android)
│
├── platform/                       # Слой 3: Единственный ОС-зависимый слой
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs
│       ├── common.rs               # PlatformPaths, Capabilities, PowerAction, TrayAction/Handle
│       ├── windows.rs              # Portable UserData/, Mutex, crash.log, power, автозапуск, USB
│       ├── windows_dialogs.rs      # Нативные Win32 C API диалоги папок/файлов (SHBrowseForFolderW, GetOpenFileNameW)
│       ├── windows_tray.rs         # Нативный трей Windows (Shell_NotifyIconW + меню)
│       ├── windows/
│       │   └── mtp.rs              # Нативный WPD/MTP read-only BackupSource (COM API)
│       ├── android.rs              # Каталоги Android, WakeLock, мост device_bridge/
│       ├── android/
│       │   └── phone_source.rs     # Read-only AndroidPhoneSource + status.json/.export_request
│       └── fallback.rs             # Linux / macOS / iOS мягкая деградация
│
├── app/                            # Слой 4: Мост Tokio ↔ Slint
│   ├── Cargo.toml
│   ├── build.rs                    # Компиляция ui/main.slint + встраивание .ico (winres)
│   └── src/
│       ├── lib.rs                  # Общий bootstrap (Desktop + android_main для cdylib)
│       ├── main.rs                 # Компактная точка входа Desktop / Windows portable
│       ├── backup_bridge.rs        # Мост полного бэкапа, pre_upgrade, расписания, исходников и restore
│       ├── backup_helpers.rs       # Список WebDAV, обновление меток UI и сохранение настроек/read-only
│       ├── cloud_actions.rs        # Сборка CloudTransport и живая очистка корзины TeraBox
│       ├── crud_bridge.rs          # Живой CRUD облаков (VecModel) и создание/открытие vault.enc
│       ├── explorer_actions.rs     # Листинг облака/локального USB/LastRun, mkdir, поиск index.zip, safe restore
│       ├── network_bridge.rs       # Памятка паролей, Wake Lock, автозапуск, прокси, AmneziaWG
│       ├── phone_adb_actions.rs    # Оркестрация режима «Максимум (ADB / Wi-Fi ADB / Root)»
│       ├── phone_backup.rs         # Оркестрация бэкапа Android (MTP и маршрутизация ADB)
│       ├── phone_lan_actions.rs    # Wi-Fi LAN приёмник (Windows) и Android On-Device отправка
│       ├── pipeline.rs             # Параллельный 2-слотовый конвейер очереди (докачка, .asrbox.lock)
│       ├── pipeline_ops.rs         # Целевой путь USB/папки, санитизация, WakeGuard, игры, retry, лимит
│       ├── pipeline_ui.rs          # Обновление UI очереди (2 слота, ETA, буфер, мини-лог, питание)
│       ├── qa_bridge.rs            # Мост «О программе»: USER_GUIDE, QA_CHECKLIST, отчёт в буфер обмена
│       ├── settings_bridge.rs      # Загрузка/сохранение настроек Windows, rev #N, .asrbox.lock, .conf
│       ├── task_crud.rs            # Модальный CRUD задач, нативный выбор исходной папки и целевого USB
│       ├── ui_bridge.rs            # Оркестратор связки Slint ↔ Tokio (фильтры, диагностика, телефон)
│       ├── update_bridge.rs        # Тихая проверка (+2.5с), двухшаговое обновление, WAL checkpoint
│       └── workers.rs              # Фоновые задачи (Self-Test ×3, метрики, лог)
│
├── android/                        # Gradle-обёртка и нативные компоненты Android APK
│   ├── settings.gradle.kts
│   ├── build.gradle.kts
│   ├── gradle.properties
│   └── app/
│       ├── build.gradle.kts        # arm64-v8a, jniLibs, minSdk 26 / targetSdk 34
│       └── src/main/
│           ├── AndroidManifest.xml # NativeActivity + ForegroundService + REQUEST_INSTALL_PACKAGES + ApkProvider
│           ├── java/app/asrsafe/
│           │   ├── MainActivity.kt # ASRSAFE_FILES_DIR + read-only разрешения + статус
│           │   ├── AsrSafeForegroundService.kt # WakeLock и FileObserver (.export_request / .install_apk_request)
│           │   ├── AsrSafeDeviceExporter.kt    # Kotlin экспорт status/vcf/SMS/CallLog/packages
│           │   ├── AsrSafeApkProvider.kt       # Zero-dependency read-only ContentProvider для APK из Updates/
│           │   └── AsrSafeApkInstaller.kt      # Проверка REQUEST_INSTALL_PACKAGES и запуск установщика APK
│           └── res/                # Adaptive icons «Замок-Блок» и strings.xml
│
└── ui/                             # Слой 5: Чистый Slint UI
    ├── theme.slint                 # Палитра Fluent (dark/light/accent)
    ├── types.slint                 # Структуры Slint (CloudCardData, TaskCardData, ExplorerRowData)
    ├── icons.slint                 # Логотип «Замок-Блок» и векторные 24×24 SVG Path иконки
    ├── strings.slint               # Строки локализации (ru / en)
    ├── widgets.slint               # FluentCard, ActionButton, InputField (placeholder), ToggleRow, MetricTile
    ├── sidebar.slint               # TopToolbar (36px) и SidebarPanel (векторные иконки, компактный путь)
    ├── sync_modals.slint           # Модальные окна CloudEditModal (ndus подсказка), TaskEditModal, StorageHelpModal
    ├── mobile_chrome.slint         # Свайп-меню, нижняя панель, статус-бар с CPU/rev/питанием, диалог старта
    ├── android_backup_panel.slint  # Панель «Бэкап этого телефона» (только Android)
    ├── phone_panel.slint           # Компактная панель «Бэкап Android» (MTP/ADB/LAN, Windows)
    ├── tab_sync.slint              # Вкладка «Задачи и Облака» (vault.enc + карточки + модалки)
    ├── tab_queue.slint             # Вкладка «Активная очередь» (пауза, ETA, 2 слота, мини-лог)
    ├── tab_explorer.slint          # Вкладка «Проводник облака» (листинг, mkdir, поиск, выбор пакета)
│   ├── tab_diag.slint              # Вкладка «Диагностика и Обновления» (CPU-уровень, фильтры логов)
│   ├── updates_backup_card.slint   # Карточка 2-шаговых обновлений GitHub и полного бэкапа/исходников
│   ├── tab_platform.slint          # Вкладка «Система и ОС» (прокси/AWG, тумблеры Windows, Android)
│   ├── tab_about.slint             # Вкладка «О программе» (инструкция для новичков + чек-лист QA)
│   └── main.slint                  # Адаптивное окно (1140/540/390px) и привязки к Rust
```
