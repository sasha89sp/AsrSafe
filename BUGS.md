# BUGS.md — Известные баги и ограничения ОС

## Известные ограничения (после Этапа 3)
- **Криптообмен AmneziaWG:** реализованы парсер `.conf`, генерация junk-пакетов (`Jc`, `Jmin`, `Jmax`), обфускация кадров (`S1`, `S2`, `H1–H4`) и изолированный UDP-сокет (`AwgTunnelManager`); полный криптографический handshake `Noise_IKpsk2` + `ChaCha20-Poly1305` / туннельный стек для маршрутизации HTTP поверх WG запланированы на Этап 4.
- **Интеграционные тесты облаков и прокси:** `WebDavTransport`, `TeraBoxTransport`, `GoogleDriveTransport`, `DropboxTransport` и `ProxyConfig` (`HTTP`/`SOCKS5`/`socks5h`) готовы в коде; живой прогон против реальных API и доводка квот выполняются после первого пуша на GitHub.
- **Сборка в среде AI Studio:** локально отсутствует компилятор `rustc`/`cargo`, поэтому компиляция, `clippy`, `fmt` и `nextest` выполняются в GitHub Actions CI (`ubuntu-latest` и `windows-latest`).
- **Android Foreground Service:** UI-адаптация (свайп-меню, нижняя панель, позиция статус-бара, переключатели Wi-Fi/зарядка, диалог сбоя запуска) завершена; связка с нативным Android Foreground Service / WakeLock JNI выполняется при настройке Android-сборки (`cargo-apk` / `gradle`).

## Закрытые баги
- *(пока нет — стартовая версия `v1.0.0`)*
