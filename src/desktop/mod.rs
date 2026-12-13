//! Tampilan egui untuk macOS dan Linux.

mod app;
#[cfg(target_os = "macos")]
mod mac;
mod video;

use eframe::egui;
use std::path::PathBuf;

pub fn run(initial_file: Option<PathBuf>) {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Hitam")
            .with_app_id("hitam")
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([640.0, 420.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    let creator: eframe::AppCreator =
        Box::new(move |cc| Ok(Box::new(app::HitamApp::new(cc, initial_file))));
    #[cfg(target_os = "macos")]
    let result = mac::run(options, creator);
    #[cfg(not(target_os = "macos"))]
    let result = eframe::run_native("Hitam", options, creator);
    if let Err(e) = result {
        eprintln!("Hitam gagal dibuka: {e}");
        std::process::exit(1);
    }
}
