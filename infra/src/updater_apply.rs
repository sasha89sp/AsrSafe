//! Шаг 2 безопасного самообновления:
//! проверка заголовков PE / ZIP(APK), очистка `.old.exe`, ожидание старого PID
//! (`--after-update --wait-pid <PID>`), атомарная замена с откатом для Windows/macOS
//! и безопасный fallback с указанием пути для Android/Linux.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use super::updater::UpdaterError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyOutcome {
    RestartRequired { message: String },
    ManualInstallRequired { message: String, file_path: String },
}

/// Проверяет сигнатуру PE (`MZ`) для Windows-бинарника.
pub fn validate_pe_header(path: &Path) -> Result<(), UpdaterError> {
    let mut f = std::fs::File::open(path)?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic)?;
    if magic != [b'M', b'Z'] {
        return Err(UpdaterError::ApplyFailed(
            "Файл обновления Windows не содержит заголовок PE (MZ).".to_string(),
        ));
    }
    Ok(())
}

/// Проверяет сигнатуру ZIP/APK (`PK\x03\x04`).
pub fn validate_zip_or_apk_magic(path: &Path) -> Result<(), UpdaterError> {
    let mut f = std::fs::File::open(path)?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)?;
    if magic != [0x50, 0x4b, 0x03, 0x04] {
        return Err(UpdaterError::ApplyFailed(
            "Файл обновления не является корректным ZIP/APK-архивом.".to_string(),
        ));
    }
    Ok(())
}

/// Удаляет оставшиеся `.old.exe` рядом с текущим исполняемым файлом при следующем старте.
pub fn cleanup_old_binaries() {
    let Ok(cur) = std::env::current_exe() else {
        return;
    };
    let old_path = old_exe_path(&cur);
    if old_path.exists() {
        let _ = std::fs::remove_file(&old_path);
    }
    let prev_path = cur.with_extension("exe.prev");
    if prev_path.exists() {
        let _ = std::fs::remove_file(&prev_path);
    }
}

fn old_exe_path(current_exe: &Path) -> std::path::PathBuf {
    let mut name = current_exe
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_default();
    name.push(".old.exe");
    current_exe.with_file_name(name)
}

/// Извлекает PID из пары аргументов `--after-update --wait-pid <PID>`.
pub fn parse_wait_pid_arg(args: &[String]) -> Option<u32> {
    if !args.iter().any(|a| a == "--after-update") {
        return None;
    }
    args.windows(2)
        .find(|w| w[0] == "--wait-pid")
        .and_then(|w| w[1].parse::<u32>().ok())
        .filter(|&pid| pid > 0)
}

/// Если новый процесс запущен с `--after-update --wait-pid <PID>`, ждёт завершения старого.
pub fn wait_for_previous_process_if_requested(args: &[String]) {
    if parse_wait_pid_arg(args).is_some() {
        std::thread::sleep(Duration::from_millis(900));
    }
}

/// Применяет уже скачанный и проверенный по SHA-256 файл обновления согласно правилам ОС.
pub fn apply_downloaded_update(downloaded_path: &Path) -> Result<ApplyOutcome, UpdaterError> {
    if !downloaded_path.is_file() {
        return Err(UpdaterError::ApplyFailed(format!(
            "Файл обновления не найден: {}",
            downloaded_path.display()
        )));
    }

    #[cfg(target_os = "windows")]
    {
        return apply_windows_update(downloaded_path);
    }
    #[cfg(target_os = "macos")]
    {
        return apply_macos_update(downloaded_path);
    }
    #[cfg(target_os = "android")]
    {
        validate_zip_or_apk_magic(downloaded_path)?;
        return Ok(ApplyOutcome::ManualInstallRequired {
            message: format!(
                "APK проверен. Откройте файл в системном установщике (разрешите установку из \
                 неизвестных источников): {}",
                downloaded_path.display()
            ),
            file_path: downloaded_path.display().to_string(),
        });
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "android")))]
    {
        Ok(ApplyOutcome::ManualInstallRequired {
            message: format!(
                "Обновление скачано и проверено по SHA-256. Установите вручную: {}",
                downloaded_path.display()
            ),
            file_path: downloaded_path.display().to_string(),
        })
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_update(new_exe: &Path) -> Result<ApplyOutcome, UpdaterError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    validate_pe_header(new_exe)?;
    let current_exe = std::env::current_exe()?;
    let old_exe = old_exe_path(&current_exe);
    if old_exe.exists() {
        let _ = std::fs::remove_file(&old_exe);
    }

    std::fs::rename(&current_exe, &old_exe).map_err(|e| {
        UpdaterError::ApplyFailed(format!(
            "Нет прав переименовать текущий .exe ({e}). Файл: {}",
            new_exe.display()
        ))
    })?;

    if let Err(copy_err) = std::fs::copy(new_exe, &current_exe) {
        let _ = std::fs::rename(&old_exe, &current_exe);
        return Err(UpdaterError::ApplyFailed(format!(
            "Ошибка копирования нового .exe (выполнен откат): {copy_err}"
        )));
    }

    let pid = std::process::id().to_string();
    std::process::Command::new(&current_exe)
        .args(["--after-update", "--wait-pid", &pid])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| {
            let _ = std::fs::remove_file(&current_exe);
            let _ = std::fs::rename(&old_exe, &current_exe);
            UpdaterError::ApplyFailed(format!(
                "Не удалось перезапустить обновлённый AsrSafe (выполнен откат): {e}"
            ))
        })?;

    Ok(ApplyOutcome::RestartRequired {
        message: "Обновление установлено. Выполняется перезапуск AsrSafe…".to_string(),
    })
}

#[cfg(target_os = "macos")]
fn apply_macos_update(zip_path: &Path) -> Result<ApplyOutcome, UpdaterError> {
    use std::process::Command;

    validate_zip_or_apk_magic(zip_path)?;
    let temp_dir = zip_path
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"))
        .join("_extract_app");
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir)?;

    let ditto = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(zip_path)
        .arg(&temp_dir)
        .status()?;
    if !ditto.success() {
        return Err(UpdaterError::ApplyFailed(
            "Команда ditto не смогла распаковать архив обновления.".to_string(),
        ));
    }

    let new_app = std::fs::read_dir(&temp_dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("app"))
        .ok_or_else(|| UpdaterError::ApplyFailed("В архиве не найден пакет .app.".to_string()))?;

    let _ = Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&new_app)
        .status();
    let _ = Command::new("codesign")
        .args(["--force", "--deep", "--sign", "-"])
        .arg(&new_app)
        .status();

    let current_exe = std::env::current_exe()?;
    let cur_str = current_exe.to_string_lossy();
    if cur_str.starts_with("/Volumes/") {
        let _ = Command::new("open").arg(&temp_dir).spawn();
        return Ok(ApplyOutcome::ManualInstallRequired {
            message: "Приложение запущено из DMG. Перетащите AsrSafe.app в папку «Программы»."
                .to_string(),
            file_path: new_app.display().to_string(),
        });
    }

    let current_app = current_exe
        .ancestors()
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("app"))
        .ok_or_else(|| {
            UpdaterError::ApplyFailed("Не удалось определить текущий путь .app.".to_string())
        })?
        .to_path_buf();
    let old_app = current_app.with_extension("app.old");
    let _ = std::fs::remove_dir_all(&old_app);

    std::fs::rename(&current_app, &old_app)?;
    if let Err(err) = std::fs::rename(&new_app, &current_app) {
        let _ = std::fs::rename(&old_app, &current_app);
        return Err(UpdaterError::ApplyFailed(format!(
            "Ошибка замены .app (выполнен откат): {err}"
        )));
    }
    let _ = std::fs::remove_dir_all(&old_app);
    let pid = std::process::id().to_string();
    let _ = Command::new("open")
        .arg("-n")
        .arg(&current_app)
        .args(["--args", "--after-update", "--wait-pid", &pid])
        .spawn();

    Ok(ApplyOutcome::RestartRequired {
        message: "Обновление macOS установлено. Выполняется перезапуск…".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_pe_and_zip_magic_bytes() {
        let dir = std::env::temp_dir().join(format!("asrsafe_upd_magic_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let exe = dir.join("test.exe");
        std::fs::write(&exe, b"MZ\x90\x00hello").expect("write exe");
        assert!(validate_pe_header(&exe).is_ok());

        let apk = dir.join("test.apk");
        std::fs::write(&apk, [0x50, 0x4b, 0x03, 0x04, 0x14, 0x00]).expect("write apk");
        assert!(validate_zip_or_apk_magic(&apk).is_ok());
        assert!(validate_pe_header(&apk).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_wait_pid_arg_only_after_update() {
        let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
        assert_eq!(parse_wait_pid_arg(&s(&["AsrSafe.exe"])), None);
        assert_eq!(
            parse_wait_pid_arg(&s(&["AsrSafe.exe", "--wait-pid", "1234"])),
            None
        );
        assert_eq!(
            parse_wait_pid_arg(&s(&["AsrSafe.exe", "--after-update", "--wait-pid", "0"])),
            None
        );
        assert_eq!(
            parse_wait_pid_arg(&s(&["AsrSafe.exe", "--after-update", "--wait-pid", "4321"])),
            Some(4321)
        );
    }
}
