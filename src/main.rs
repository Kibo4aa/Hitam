#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod mpv_ffi;
mod player;
mod trimmer;
mod ui;
mod updater;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let initial_file = std::env::args_os().nth(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Hitam")
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([640.0, 420.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "Hitam",
        options,
        Box::new(move |cc| Ok(Box::new(ui::HitamApp::new(cc, initial_file)))),
    )
}
