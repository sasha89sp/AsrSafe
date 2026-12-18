# BUGS.md — Известные баги и ограничения ОС

## Известные ограничения (после Этапа 2)
- **Windows Tray:** автозапуск через реестр `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` с флагом `--minimized` и самовосстановлением пути уже реализован; системный трей (`Shell_NotifyIconW`) перенесён на Этап 3.
- **Интеграционные тесты облаков:** `WebDavTransport`, `TeraBoxTransport`, `GoogleDriveTransport` (OAuth2 PKCE и общая папка) и `DropboxTransport` реализованы в коде; живой прогон против реальных API и тонкая доводка нестандартных ответов квот (например, Яндекс.Диск / Mail.ru WebDAV) выполняются после первого пуша на GitHub.
- **Сборка в среде AI Studio:** локально отсутствует компилятор `rustc`/`cargo`, поэтому компиляция, `clippy`, `fmt` и `nextest` выполняются в GitHub Actions CI (`ubuntu-latest` и `windows-latest`).
- **Сеть и AmneziaWG Userspace:** реализован строгий парсер/валидатор `.conf` (`Jc`, `Jmin`, `Jmax`, `S1`, `S2`, `H1–H4`); проксирование HTTP/SOCKS5 в `CloudTransport` и сам userspace UDP-туннель запланированы на Этап 3.

## Закрытые баги
- *(пока нет — стартовая версия `v1.0.0`)*
