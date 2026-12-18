# BUGS.md — Известные баги и ограничения ОС

## Известные ограничения Этапа 1
- **Windows Named Mutex / Tray / Fullscreen detect:** реализации системного трея (`Shell_NotifyIconW`) и автосоздания ярлыка `.lnk` будут расширены на Этапе 2; на Этапе 1 работают Named Mutex, перехват паник `crash.log`, `UserData/`, длинные пути `\\?\`, `Wake Lock`, детектор полноэкранных игр, питание (`SetSuspendState` / `ExitWindowsEx`) и идентификация USB.
- **WebDAV PROPFIND:** базовая поддержка стандартного RFC 4918 XML-ответа (`multistatus` / `response` / `href`); тонкие квотные расширения отдельных провайдеров (Яндекс.Диск / Mail.ru) будут дошлифованы на Этапе 2 вместе с живым интеграционным прогоном.
- **Сборка в среде AI Studio:** локально отсутствует компилятор `rustc`/`cargo`, поэтому компиляция, `clippy`, `fmt` и `nextest` выполняются в GitHub Actions CI (`ubuntu-latest` и `windows-latest`).
- **AmneziaWG Userspace:** на Этапе 1 реализован строгий парсер и валидатор `.conf` (`Jc`, `Jmin`, `Jmax`, `S1`, `S2`, `H1–H4`); сам userspace UDP-туннель планируется на Этапе 3.

## Закрытые баги
- *(пока нет — стартовая версия `v1.0.0`)*
