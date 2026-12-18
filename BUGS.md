# BUGS.md — Известные баги и ограничения ОС

## Известные ограничения (после Этапа 5)
- **Сборка и тесты Rust / Android в облаке:** локально в контейнере отсутствуют `rustc`, `cargo` и Android SDK/Gradle, поэтому весь код ещё требует первого реального прогона в GitHub Actions (`ci.yml`, `release.yml`, `android.yml`) для проверки типов, `clippy -D warnings`, `nextest`, сборки Windows portable `.exe` и `app-debug.apk`.
- **Живые интеграционные тесты облаков и VPN:** реальные API `WebDAV`, `TeraBox`, `Google Drive`, `Dropbox`, `HTTP`/`SOCKS5h`-прокси и боевые серверы AmneziaWG необходимо проверить на реальных учётных данных и конфигах после сборки бинарника.
- **Системная маршрутизация HTTP через AmneziaWG:** userspace-рукопожатие `Noise_IKpsk2`, обфускация `Jc`/`Jmin`/`Jmax`/`S1`/`S2`/`H1–H4` и шифрованный транспорт `ChaCha20-Poly1305` полностью реализованы; прозрачная маршрутизация `reqwest` (IP/TCP-стек поверх userspace-туннеля без TUN-драйвера ядра) пока не подключена и требует отдельного userspace TCP/IP-стека (например, `smoltcp` + локальный SOCKS5-прокси).
- **Релизная подпись Android APK:** `android.yml` собирает `app-debug.apk` (готовый к установке и тестированию); для публикации релизного `.apk` потребуется задать keystore и секреты подписи в GitHub Actions.

## Закрытые ограничения (Этап 5)
- Иконка в системном трее Windows теперь загружается из встроенного ресурса `asrsafe.ico` (`LoadImageW` с fallback на `IDI_APPLICATION` и `DestroyIcon`).
- Добавлено полноценное криптографическое рукопожатие `Noise_IKpsk2` + `ChaCha20-Poly1305` + `BLAKE2s` для AmneziaWG и кнопки `.conf` в UI.
- Создана полная обёртка Gradle (`cdylib` + `android_main`), `AsrSafeForegroundService` (`PARTIAL_WAKE_LOCK` + notification) и сборка `.apk` в `android.yml`.
