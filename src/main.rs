#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod image_doc;
mod mpv_ffi;
mod player;
mod settings;
mod trimmer;
mod updater;

// Windows: the lightweight native Win32 front-end
#[cfg(all(windows, not(feature = "egui-ui")))]
mod gdi;
#[cfg(all(windows, not(feature = "egui-ui")))]
mod ui;

// macOS & Linux (and Windows with `--features egui-ui`, for testing)
#[cfg(any(not(windows), feature = "egui-ui"))]
mod desktop;

use std::path::PathBuf;

fn main() {
    // Used by the packaging scripts (and for troubleshooting): which libmpv gets loaded?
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

    // Called by the Windows MSI after install/upgrade to refresh Explorer icons & thumbnails
    #[cfg(all(windows, not(feature = "egui-ui")))]
    if std::env::args_os().nth(1).is_some_and(|a| a == "--refresh-shell") {
        ui::notify_shell_assoc_changed();
        std::process::exit(0);
    }

    let initial_file = std::env::args_os()
        .nth(1)
        // Older macOS adds a "-psn_..." argument when opened from Finder
        .filter(|a| !a.to_string_lossy().starts_with("-psn_"))
        .map(PathBuf::from);

    #[cfg(all(windows, not(feature = "egui-ui")))]
    ui::run(initial_file);

    #[cfg(any(not(windows), feature = "egui-ui"))]
    desktop::run(initial_file);
}
