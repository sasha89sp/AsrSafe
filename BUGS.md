# BUGS.md — Известные баги и ограничения ОС

## Известные ограничения и внешние проверки (актуально после завершения модуля бэкапа Android)
- **Первый прогон CI / сборки:** локально в контейнере отсутствуют `rustc`, `cargo` и Android SDK/Gradle, поэтому требуется первый запуск GitHub Actions (`ci.yml`, `release.yml`, `android.yml`) для проверки `rustfmt`, `clippy -D warnings`, тестов `nextest`, сборки Windows portable `.exe` и Android APK.
- **Живые интеграционные тесты:** требуется ручная проверка на реальных учётных данных `WebDAV`, `TeraBox`, `Google Drive`, `Dropbox`, `HTTP`/`SOCKS5h`-прокси, боевом сервере AmneziaWG и физическом Android-смартфоне (MTP, USB/Wireless ADB, Wi-Fi LAN).
- **Ограничения Android для резервного копирования:**
  - **USB-MTP (WPD):** работает без Root и отладки USB, но требует разблокированного экрана и режима передачи файлов; контакты, SMS и APK через MTP недоступны.
  - **ADB (Android 12–15+):** системный `adb backup` урезан/отключён производителями; доступны `/sdcard`, списки пакетов, split-APK/OBB и диагностика. Закрытые каталоги `/data/data/<pkg>` и системные базы доступны только при реальном Root (`su` или `adb root`) и явном включении пользователем.
  - **Автономный режим на Android:** права `READ_SMS` и `READ_CALL_LOG` могут ограничиваться политикой Android/прошивкой — при отсутствии разрешения `sms_and_calls.json` честно помечает соответствующие разделы как недоступные.
  - **Wi-Fi LAN (UDP-маяк):** часть роутеров включает AP Isolation / блокирует UDP broadcast `45821`; в этом случае используйте ручной ввод `IP:ПОРТ` и 6-значный PIN.
- **Прозрачная маршрутизация HTTP через AmneziaWG:** userspace-рукопожатие `Noise_IKpsk2`, обфускация `Jc`/`Jmin`/`Jmax`/`S1`/`S2`/`H1–H4` и шифрованный транспорт `ChaCha20-Poly1305` реализованы; прозрачный проброс `reqwest` поверх userspace-туннеля (без драйвера TUN) требует отдельного TCP/IP-стека (`smoltcp` + локальный SOCKS5-мост).
- **Подпись релизного Android APK:** `android/app/build.gradle.kts` и `.github/workflows/android.yml` готовы к подписанной сборке `app-release.apk` при добавлении секретов `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` и `ANDROID_KEY_PASSWORD` в GitHub Actions; без них автоматически собирается `app-debug.apk`.

## Закрытые баги и задачи
- Исправлено расхождение ключа пароля архива в `app/src/phone_backup.rs` и `app/src/phone_adb_actions.rs` (`archive_password` → канонический `archive.password`), чтобы резервные копии Android всегда шифровались тем же паролем `vault.enc`, что и задачи ПК/проводника.
- Добавлена прямая автономная отправка **Android → Облако** (`spawn_android_backup_cloud`) с проверкой батареи/температуры/Wi-Fi/зарядки, `PARTIAL_WAKE_LOCK`, `ZIP64 + Stored TAR + AES-256` и загрузкой через активный `CloudTransport`.
- Поддержана опциональная подпись релизного Android APK через переменные окружения в Gradle и GitHub Actions (без секретов в репозитории).
- Иконка трея Windows загружается из встроенного ресурса `asrsafe.ico` (`LoadImageW` с fallback на `IDI_APPLICATION` и `DestroyIcon`).
