#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod image_doc;
mod mpv_ffi;
mod player;
mod trimmer;
mod updater;

// Windows: tampilan native Win32 yang super ringan
#[cfg(all(windows, not(feature = "egui-ui")))]
mod gdi;
#[cfg(all(windows, not(feature = "egui-ui")))]
mod ui;

// Mac & Linux (dan Windows dengan `--features egui-ui`, untuk pengujian)
#[cfg(any(not(windows), feature = "egui-ui"))]
mod desktop;

use std::path::PathBuf;

fn main() {
    // Dipakai skrip paket (dan untuk melacak masalah): libmpv mana yang dimuat?
    if std::env::args_os().nth(1).is_some_and(|a| a == "--check-libmpv") {
        match mpv_ffi::MpvApi::load() {
            Ok(api) => {
                println!("{}", api.loaded_from.display());
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    }

    let initial_file = std::env::args_os()
        .nth(1)
        // macOS lama menambahkan argumen "-psn_..." saat dibuka dari Finder
        .filter(|a| !a.to_string_lossy().starts_with("-psn_"))
        .map(PathBuf::from);

    #[cfg(all(windows, not(feature = "egui-ui")))]
    ui::run(initial_file);

    #[cfg(any(not(windows), feature = "egui-ui"))]
    desktop::run(initial_file);
}
