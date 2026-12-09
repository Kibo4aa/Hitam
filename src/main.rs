#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gdi;
mod mpv_ffi;
mod player;
mod trimmer;
mod ui;
mod updater;

use std::path::PathBuf;

fn main() {
    let initial_file = std::env::args_os().nth(1).map(PathBuf::from);
    ui::run(initial_file);
}
