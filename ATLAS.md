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
│   ├── ci.yml                      # Быстрый CI (fmt, clippy, nextest, slint, docs)
│   ├── release.yml                 # Релиз x86_64-pc-windows-msvc portable .exe + SHA-256
│   └── android.yml                 # Сборка Android APK (arm64-v8a cargo-ndk + Gradle 8.9)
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
│       ├── metrics.rs              # BottleneckAnalyzer (CPU/RAM/Handles/>100мс)
│       ├── network/
│       │   ├── mod.rs              # Экспорт прокси и AmneziaWG
│       │   ├── proxy.rs            # HTTP/SOCKS5/socks5h ProxyConfig + build_http_client
│       │   ├── awg_noise.rs        # Noise_IKpsk2 + ChaCha20-Poly1305 + BLAKE2s MAC1
│       │   └── amneziawg.rs        # Изолированный userspace UDP-менеджер AmneziaWG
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
│       └── updater.rs              # GitHub Releases, SemVer, SHA-256, UserData backup, self-replace
│
├── platform/                       # Слой 3: Единственный ОС-зависимый слой
│   ├── Cargo.toml
│   └── src/
│       ├── lib.rs
│       ├── common.rs               # PlatformPaths, Capabilities, PowerAction, TrayAction/Handle
│       ├── windows.rs              # Portable UserData/, Mutex, crash.log, power, автозапуск, USB
│       ├── windows_tray.rs         # Нативный трей Windows (Shell_NotifyIconW + меню)
│       ├── windows/
│       │   └── mtp.rs              # Нативный WPD/MTP read-only BackupSource (COM API)
│       ├── android.rs              # Каталоги Android, Wi-Fi/charging, журнал старта
│       └── fallback.rs             # Linux / macOS / iOS мягкая деградация
│
├── app/                            # Слой 4: Мост Tokio ↔ Slint
│   ├── Cargo.toml
│   ├── build.rs                    # Компиляция ui/main.slint + встраивание .ico (winres)
│   └── src/
│       ├── lib.rs                  # Общий bootstrap (Desktop + android_main для cdylib)
│       ├── main.rs                 # Компактная точка входа Desktop / Windows portable
│       ├── cloud_actions.rs        # Сборка CloudTransport, поиск index.zip, восстановление, TeraBox корзина
│       ├── crud_bridge.rs          # Живой CRUD облаков/задач и разблокировка vault.enc
│       ├── phone_backup.rs         # Оркестрация бэкапа Android (скан, Dry-Run, ZIP64+AES-256)
│       ├── pipeline.rs             # Реальный конвейер очереди (ZIP64+TAR+AES, USB, lock, облако, питание)
│       ├── ui_bridge.rs            # Связка данных, прокси, AmneziaWG, Self-Test и лог-просмотрщика
│       └── workers.rs              # Фоновые задачи (Self-Test ×3, метрики, бэкап, обновления, лог)
│
├── android/                        # Gradle-обёртка и нативные компоненты Android APK
│   ├── settings.gradle.kts
│   ├── build.gradle.kts
│   ├── gradle.properties
│   └── app/
│       ├── build.gradle.kts        # arm64-v8a, jniLibs, minSdk 26 / targetSdk 34
│       └── src/main/
│           ├── AndroidManifest.xml # NativeActivity + ForegroundService(dataSync) + WAKE_LOCK
│           ├── java/app/asrsafe/
│           │   ├── MainActivity.kt # ASRSAFE_FILES_DIR + запуск AsrSafeForegroundService
│           │   └── AsrSafeForegroundService.kt # PARTIAL_WAKE_LOCK по маркеру .wake_lock_active
│           └── res/                # Adaptive icons «Замок-Блок» и strings.xml
│
└── ui/                             # Слой 5: Чистый Slint UI
    ├── theme.slint                 # Палитра Fluent (dark/light/accent)
    ├── icons.slint                 # Логотип «Замок-Блок» и векторные значки
    ├── strings.slint               # Строки локализации (ru / en)
    ├── widgets.slint               # Карточки, бейджи, кнопки, прогресс, чипы сети
    ├── mobile_chrome.slint         # Свайп-меню, нижняя панель, статус-бар, диалог сбоя старта
    ├── phone_panel.slint           # Компактная панель «Бэкап Android» (только Windows)
    ├── tab_sync.slint              # Вкладка «Задачи и Облака»
    ├── tab_queue.slint             # Вкладка «Активная очередь»
    ├── tab_explorer.slint          # Вкладка «Проводник облака»
    ├── tab_diag.slint              # Вкладка «Диагностика и Обновления»
    ├── tab_platform.slint          # Вкладка «Система и ОС» (сеть/прокси + Windows/Android)
    └── main.slint                  # Адаптивное окно (1140/540/390px) и модалки
```
