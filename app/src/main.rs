//! Точка входа исполняемого файла AsrSafe (Desktop / Windows portable).
//! - Без консольного окна в Windows release (`windows_subsystem = "windows"`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    asrsafe_app::run_app()
}
