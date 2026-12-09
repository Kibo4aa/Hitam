use crate::player::MpvPlayer;
use crate::trimmer::{
    TrimController, TrimMode, TrimRequest, TrimStatus, reveal_in_explorer,
    suggested_trim_output_path,
};
use crate::updater::{
    CURRENT_VERSION, UpdateController, UpdateState, effective_current_version,
    launch_msi_installer, open_url_in_browser, releases_page_url,
};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Id, Key, Layout,
    Margin, Order, PaintCallback, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
    ViewportCommand, WindowLevel,
};
use eframe::egui_glow;
use eframe::glow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

// Palette: "Hitam" OLED Minimalist Dark
const BG_PURE: Color32 = Color32::from_rgb(5, 5, 7);
const BG_PANEL: Color32 = Color32::from_rgb(13, 14, 18);
const BG_SURFACE: Color32 = Color32::from_rgb(22, 24, 30);
const BG_SURFACE_HOVER: Color32 = Color32::from_rgb(33, 36, 46);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(38, 41, 52);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249);
const TEXT_MUTED: Color32 = Color32::from_rgb(148, 163, 184);
const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248);
const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 158, 11);
const ACCENT_AMBER_SOFT: Color32 = Color32::from_rgba_premultiplied(78, 52, 8, 95);
const ACCENT_GREEN: Color32 = Color32::from_rgb(34, 197, 94);
const ACCENT_RED: Color32 = Color32::from_rgb(239, 68, 68);

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "ts", "m2ts", "mts", "mpg", "mpeg",
    "3gp", "ogv", "vob", "asf", "rmvb", "divx", "f4v", "mp3", "flac", "wav", "ogg", "opus", "aac",
    "m4a", "wma", "alac", "aiff",
];

const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "lrc"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimelineDrag {
    None,
    Playhead,
    TrimStart,
    TrimEnd,
}

struct Toast {
    text: String,
    until: Instant,
}

pub struct HitamApp {
    player: Option<MpvPlayer>,
    init_error: Option<String>,
    trimmer: TrimController,
    updater: UpdateController,
    show_update_dialog: bool,
    update_prompted_tag: Option<String>,
    update_feedback_handled: bool,
    update_install_launched: bool,

    // Playlist
    playlist: Vec<PathBuf>,
    playlist_index: Option<usize>,
    auto_advance: bool,
    eof_handled_for_current: bool,

    // UI Panels & Toggles
    show_playlist: bool,
    show_trim: bool,
    show_info: bool,
    show_url_dialog: bool,
    url_input: String,
    fullscreen: bool,
    always_on_top: bool,

    // Auto-hide controls
    last_interaction: Instant,
    last_pointer_pos: Option<Pos2>,
    controls_hovered: bool,
    was_single_click_paused: bool,

    // Trim state
    trim_start: f64,
    trim_end: f64,
    trim_mode: TrimMode,
    trim_include_subs: bool,
    trim_loop_preview: bool,
    timeline_drag: TimelineDrag,

    // Ephemeral OSD toast
    toast: Option<Toast>,
    pending_open: Option<PathBuf>,
    last_window_title: String,
}

impl HitamApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        apply_hitam_theme(&cc.egui_ctx);

        let (player, init_error) = match (cc.gl.as_ref(), cc.get_proc_address.as_ref()) {
            (Some(gl), Some(gpa)) => {
                match MpvPlayer::new(gl, Arc::clone(gpa), cc.egui_ctx.clone()) {
                    Ok(p) => (Some(p), None),
                    Err(e) => (None, Some(e)),
                }
            }
            _ => (
                None,
                Some("Backend OpenGL (glow) tidak tersedia pada eframe.".to_string()),
            ),
        };

        let mut app = Self {
            player,
            init_error,
            trimmer: TrimController::new(),
            updater: UpdateController::new(),
            show_update_dialog: false,
            update_prompted_tag: None,
            update_feedback_handled: false,
            update_install_launched: false,
            playlist: Vec::new(),
            playlist_index: None,
            auto_advance: true,
            eof_handled_for_current: false,
            show_playlist: false,
            show_trim: false,
            show_info: false,
            show_url_dialog: false,
            url_input: String::new(),
            fullscreen: false,
            always_on_top: false,
            last_interaction: Instant::now(),
            last_pointer_pos: None,
            controls_hovered: false,
            was_single_click_paused: false,
            trim_start: 0.0,
            trim_end: 0.0,
            trim_mode: TrimMode::LosslessCopy,
            trim_include_subs: true,
            trim_loop_preview: false,
            timeline_drag: TimelineDrag::None,
            toast: None,
            pending_open: initial_file,
            last_window_title: "Hitam".to_string(),
        };

        if let Some(path) = app.pending_open.take() {
            app.open_media_file(path, true);
        }

        // Silent background GitHub update check on startup
        app.updater.check_for_updates(false, cc.egui_ctx.clone());

        app
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some(Toast {
            text: msg.into(),
            until: Instant::now() + std::time::Duration::from_millis(1800),
        });
    }

    fn open_file_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Buka Video / Audio")
            .add_filter("Semua Media", MEDIA_EXTENSIONS)
            .add_filter("Semua File", &["*"]);
        if let Some(cur) = self
            .player
            .as_ref()
            .and_then(|p| p.state.source_path.as_deref())
            .and_then(|p| p.parent())
        {
            dialog = dialog.set_directory(cur);
        }
        if let Some(files) = dialog.pick_files() {
            if files.len() == 1 {
                self.open_media_file(files[0].clone(), true);
            } else if files.len() > 1 {
                self.playlist = files;
                self.playlist_index = Some(0);
                if let Some(first) = self.playlist.first().cloned() {
                    self.play_path_only(first);
                }
            }
        }
    }

    fn add_files_to_playlist_dialog(&mut self) {
        let dialog = rfd::FileDialog::new()
            .set_title("Tambah ke Playlist")
            .add_filter("Semua Media", MEDIA_EXTENSIONS)
            .add_filter("Semua File", &["*"]);
        if let Some(files) = dialog.pick_files() {
            let was_empty = self.playlist.is_empty();
            for f in files {
                if !self.playlist.contains(&f) {
                    self.playlist.push(f);
                }
            }
            if was_empty && !self.playlist.is_empty() {
                self.playlist_index = Some(0);
                if let Some(first) = self.playlist.first().cloned() {
                    self.play_path_only(first);
                }
            }
        }
    }

    fn open_external_subtitle_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Muat File Subtitle")
            .add_filter("Subtitle", SUBTITLE_EXTENSIONS)
            .add_filter("Semua File", &["*"]);
        if let Some(cur) = self
            .player
            .as_ref()
            .and_then(|p| p.state.source_path.as_deref())
            .and_then(|p| p.parent())
        {
            dialog = dialog.set_directory(cur);
        }
        if let Some(sub_path) = dialog.pick_file() {
            let res = self
                .player
                .as_mut()
                .map(|p| p.add_external_sub(&sub_path));
            match res {
                Some(Ok(())) => self.show_toast(format!(
                    "Subtitle dimuat: {}",
                    sub_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                )),
                Some(Err(e)) => self.show_toast(format!("Gagal muat subtitle: {}", e)),
                None => {}
            }
        }
    }

    fn open_media_file(&mut self, path: PathBuf, populate_siblings: bool) {
        if is_subtitle_file(&path) {
            if let Some(player) = self.player.as_mut() {
                if player.state.is_loaded {
                    match player.add_external_sub(&path) {
                        Ok(()) => self.show_toast("Subtitle eksternal dimuat"),
                        Err(e) => self.show_toast(format!("Gagal muat subtitle: {}", e)),
                    }
                    return;
                }
            }
        }

        if populate_siblings {
            self.populate_playlist_from_folder(&path);
        } else if let Some(idx) = self.playlist.iter().position(|p| p == &path) {
            self.playlist_index = Some(idx);
        } else {
            self.playlist.push(path.clone());
            self.playlist_index = Some(self.playlist.len() - 1);
        }

        self.play_path_only(path);
    }

    fn play_path_only(&mut self, path: PathBuf) {
        self.eof_handled_for_current = false;
        self.trim_loop_preview = false;
        self.trim_start = 0.0;
        self.trim_end = 0.0;
        if let Some(player) = self.player.as_mut() {
            player.load_file(&path);
        }
        self.last_interaction = Instant::now();
    }

    fn populate_playlist_from_folder(&mut self, target: &Path) {
        let mut items = Vec::new();
        if let Some(parent) = target.parent() {
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() && is_media_file(&p) {
                        items.push(p);
                    }
                }
            }
        }
        items.sort_by(|a, b| {
            let an = a
                .file_name()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let bn = b
                .file_name()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            an.cmp(&bn)
        });
        if !items.iter().any(|p| p == target) {
            items.push(target.to_path_buf());
        }
        let idx = items.iter().position(|p| p == target);
        self.playlist = items;
        self.playlist_index = idx;
    }

    fn play_next(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        let next_idx = match self.playlist_index {
            Some(i) if i + 1 < self.playlist.len() => i + 1,
            _ => return,
        };
        self.playlist_index = Some(next_idx);
        if let Some(p) = self.playlist.get(next_idx).cloned() {
            self.play_path_only(p);
        }
    }

    fn play_prev(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        let prev_idx = match self.playlist_index {
            Some(i) if i > 0 => i - 1,
            _ => return,
        };
        self.playlist_index = Some(prev_idx);
        if let Some(p) = self.playlist.get(prev_idx).cloned() {
            self.play_path_only(p);
        }
    }

    fn take_screenshot(&mut self) {
        let Some(player) = self.player.as_ref() else {
            return;
        };
        if !player.state.is_loaded {
            return;
        }
        let base_dir = player
            .state
            .source_path
            .as_deref()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let stem = player
            .state
            .source_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("hitam");
        let ts = format_time_compact(player.state.time_pos).replace(':', "-");
        let out_path = base_dir.join(format!("{}_shot_{}.png", stem, ts));
        match player.take_screenshot(&out_path) {
            Ok(()) => self.show_toast(format!(
                "Screenshot: {}",
                out_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )),
            Err(e) => self.show_toast(format!("Screenshot gagal: {}", e)),
        }
    }

    fn trigger_trim_export(&mut self, ctx: &egui::Context) {
        let Some(player) = self.player.as_ref() else {
            return;
        };
        let Some(input_path) = player.state.source_path.clone() else {
            self.show_toast("Trim hanya tersedia untuk file lokal (bukan URL stream).");
            return;
        };

        let suggested = suggested_trim_output_path(&input_path, self.trim_start, self.trim_end);
        let default_dir = suggested
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let default_name = suggested
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "trimmed.mp4".to_string());
        let orig_ext = input_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp4");

        let save_path = rfd::FileDialog::new()
            .set_title("Simpan Hasil Trim (Resolusi & Bitrate Terjaga)")
            .set_directory(&default_dir)
            .set_file_name(&default_name)
            .add_filter(
                &format!("Format Asli (.{}) - Disarankan", orig_ext),
                &[orig_ext],
            )
            .add_filter("Matroska (.mkv)", &["mkv"])
            .add_filter("MP4 (.mp4)", &["mp4"])
            .add_filter("Semua File", &["*"])
            .save_file();

        let Some(output_path) = save_path else {
            return;
        };

        if output_path == input_path {
            self.show_toast("File tujuan tidak boleh menimpa file asli yang sedang dibuka.");
            return;
        }

        let fallback_bps = if player.state.media_info.video_bitrate_bps > 100_000.0 {
            Some(player.state.media_info.video_bitrate_bps as u64)
        } else {
            let overall = player
                .state
                .media_info
                .overall_bitrate_bps(player.state.duration);
            if overall > 200_000.0 {
                Some((overall as u64).saturating_sub(192_000))
            } else {
                None
            }
        };

        let req = TrimRequest {
            input_path,
            output_path,
            start_secs: self.trim_start,
            end_secs: self.trim_end,
            mode: self.trim_mode,
            include_subtitles: self.trim_include_subs,
            fallback_video_bitrate_bps: fallback_bps,
            fallback_video_codec: Some(player.state.media_info.video_codec.clone()),
        };

        self.trimmer.start_trim(req, ctx.clone());
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
    }

    fn toggle_always_on_top(&mut self, ctx: &egui::Context) {
        self.always_on_top = !self.always_on_top;
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if self.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        }));
        self.show_toast(if self.always_on_top {
            "Always on Top: Aktif"
        } else {
            "Always on Top: Nonaktif"
        });
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }

        let paths: Vec<PathBuf> = dropped
            .into_iter()
            .map(|f| f.path().to_path_buf())
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
        if paths.is_empty() {
            return;
        }

        // Expand dropped folders into their media files
        let mut media_paths = Vec::new();
        let mut sub_paths = Vec::new();
        for p in paths {
            if p.is_dir() {
                if let Ok(entries) = std::fs::read_dir(&p) {
                    let mut dir_media: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|ep| ep.is_file() && is_media_file(ep))
                        .collect();
                    dir_media.sort();
                    media_paths.extend(dir_media);
                }
            } else if is_subtitle_file(&p) {
                sub_paths.push(p);
            } else {
                media_paths.push(p);
            }
        }

        if media_paths.len() == 1 {
            self.open_media_file(media_paths[0].clone(), true);
        } else if media_paths.len() > 1 {
            self.playlist = media_paths;
            self.playlist_index = Some(0);
            if let Some(first) = self.playlist.first().cloned() {
                self.play_path_only(first);
            }
        }

        for sub in sub_paths {
            if let Some(player) = self.player.as_mut() {
                if player.state.is_loaded && player.add_external_sub(&sub).is_ok() {
                    self.show_toast(format!(
                        "Subtitle dimuat: {}",
                        sub.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    ));
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Don't hijack keys when typing in URL input or any text box.
        if ctx.egui_wants_keyboard_input() || self.show_url_dialog {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.show_url_dialog = false;
            }
            return;
        }

        let (
            ctrl,
            shift,
            space,
            left,
            right,
            up,
            down,
            comma,
            period,
            m,
            f_key,
            f11,
            f12,
            esc,
            t_key,
            i_key,
            o_key,
            l_key,
            p_key,
            s_key,
            z_key,
            x_key,
            r_key,
            u_key,
            tab,
            open_bracket,
            close_bracket,
            backspace,
            page_up,
            page_down,
        ) = ctx.input(|i| {
            (
                i.modifiers.ctrl || i.modifiers.command,
                i.modifiers.shift,
                i.key_pressed(Key::Space),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::Comma),
                i.key_pressed(Key::Period),
                i.key_pressed(Key::M),
                i.key_pressed(Key::F),
                i.key_pressed(Key::F11),
                i.key_pressed(Key::F12),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::T),
                i.key_pressed(Key::I),
                i.key_pressed(Key::O),
                i.key_pressed(Key::L),
                i.key_pressed(Key::P),
                i.key_pressed(Key::S),
                i.key_pressed(Key::Z),
                i.key_pressed(Key::X),
                i.key_pressed(Key::R),
                i.key_pressed(Key::U),
                i.key_pressed(Key::Tab),
                i.key_pressed(Key::OpenBracket),
                i.key_pressed(Key::CloseBracket),
                i.key_pressed(Key::Backspace),
                i.key_pressed(Key::PageUp),
                i.key_pressed(Key::PageDown),
            )
        });

        let any_key = space
            || left
            || right
            || up
            || down
            || comma
            || period
            || m
            || f_key
            || f11
            || f12
            || esc
            || t_key
            || i_key
            || o_key
            || l_key
            || p_key
            || s_key
            || z_key
            || x_key
            || r_key
            || u_key
            || tab
            || open_bracket
            || close_bracket
            || backspace
            || page_up
            || page_down;
        if any_key {
            self.last_interaction = Instant::now();
        }

        if ctrl && o_key {
            self.open_file_dialog();
            return;
        }
        if ctrl && u_key {
            self.show_url_dialog = true;
            return;
        }
        if ctrl && t_key {
            self.toggle_always_on_top(ctx);
            return;
        }

        if f_key || f11 {
            self.toggle_fullscreen(ctx);
        }
        if esc && self.fullscreen {
            self.toggle_fullscreen(ctx);
        }
        if p_key {
            self.show_playlist = !self.show_playlist;
        }
        if tab {
            self.show_info = !self.show_info;
        }
        if t_key && !ctrl {
            self.show_trim = !self.show_trim;
            if self.show_trim {
                if let Some(p) = self.player.as_ref() {
                    if self.trim_end <= 0.0 && p.state.duration > 0.0 {
                        self.trim_start = 0.0;
                        self.trim_end = p.state.duration;
                    }
                }
            }
        }
        if page_down {
            self.play_next();
        }
        if page_up {
            self.play_prev();
        }
        if f12 {
            self.take_screenshot();
        }

        // Player-dependent shortcuts
        let mut toast_msg: Option<String> = None;
        if let Some(player) = self.player.as_mut() {
            if space && player.state.is_loaded {
                player.toggle_pause();
                toast_msg = Some(if player.state.paused {
                    "Pause".to_string()
                } else {
                    "Play".to_string()
                });
            }
            if left && player.state.is_loaded {
                let step = if ctrl {
                    30.0
                } else if shift {
                    1.0
                } else {
                    5.0
                };
                player.seek_relative(-step);
                toast_msg = Some(format!("-{} dtk", step as i32));
            }
            if right && player.state.is_loaded {
                let step = if ctrl {
                    30.0
                } else if shift {
                    1.0
                } else {
                    5.0
                };
                player.seek_relative(step);
                toast_msg = Some(format!("+{} dtk", step as i32));
            }
            if comma && player.state.is_loaded {
                player.frame_back_step();
                toast_msg = Some("Frame mundur".to_string());
            }
            if period && player.state.is_loaded {
                player.frame_step();
                toast_msg = Some("Frame maju".to_string());
            }
            if up {
                let v = (player.state.volume + 5.0).clamp(0.0, 150.0);
                player.set_volume(v);
                toast_msg = Some(format!("Volume {}%", v.round() as i32));
            }
            if down {
                let v = (player.state.volume - 5.0).clamp(0.0, 150.0);
                player.set_volume(v);
                toast_msg = Some(format!("Volume {}%", v.round() as i32));
            }
            if m {
                player.toggle_mute();
                toast_msg = Some(if player.state.muted {
                    "Mute".to_string()
                } else {
                    format!("Volume {}%", player.state.volume.round() as i32)
                });
            }
            if open_bracket {
                let sp = ((player.state.speed - 0.25) * 4.0).round() / 4.0;
                player.set_speed(sp.clamp(0.25, 4.0));
                toast_msg = Some(format!("Kecepatan {:.2}x", player.state.speed));
            }
            if close_bracket {
                let sp = ((player.state.speed + 0.25) * 4.0).round() / 4.0;
                player.set_speed(sp.clamp(0.25, 4.0));
                toast_msg = Some(format!("Kecepatan {:.2}x", player.state.speed));
            }
            if backspace {
                player.set_speed(1.0);
                toast_msg = Some("Kecepatan 1.00x".to_string());
            }
            if s_key && player.state.is_loaded {
                player.toggle_sub_visibility();
                toast_msg = Some(if player.state.sub_visible {
                    "Subtitle: Aktif".to_string()
                } else {
                    "Subtitle: Tersembunyi".to_string()
                });
            }
            if z_key && player.state.is_loaded {
                player.set_sub_delay(player.state.sub_delay - 0.1);
                toast_msg = Some(format!("Delay Sub: {:+.1}s", player.state.sub_delay));
            }
            if x_key && player.state.is_loaded {
                player.set_sub_delay(player.state.sub_delay + 0.1);
                toast_msg = Some(format!("Delay Sub: {:+.1}s", player.state.sub_delay));
            }
            if r_key && player.state.is_loaded {
                player.rotate_video_cw();
                toast_msg = Some(format!("Rotasi {}°", player.state.video_rotate));
            }
            if i_key && player.state.is_loaded {
                self.show_trim = true;
                let dur = player.state.duration;
                let pos = player.state.time_pos;
                self.trim_start = pos.clamp(0.0, dur);
                if self.trim_end <= self.trim_start + 0.1 {
                    self.trim_end = dur;
                }
                toast_msg = Some(format!("Trim In: {}", format_time_ms(self.trim_start)));
            }
            if o_key && !ctrl && player.state.is_loaded {
                self.show_trim = true;
                let dur = player.state.duration;
                let pos = player.state.time_pos;
                self.trim_end = pos.clamp(0.0, dur);
                if self.trim_start >= self.trim_end {
                    self.trim_start = 0.0;
                }
                toast_msg = Some(format!("Trim Out: {}", format_time_ms(self.trim_end)));
            }
            if l_key && self.show_trim && player.state.is_loaded {
                self.trim_loop_preview = !self.trim_loop_preview;
                if self.trim_loop_preview {
                    player.seek_absolute(self.trim_start);
                    player.set_pause(false);
                }
                toast_msg = Some(if self.trim_loop_preview {
                    "Loop Preview Trim: Aktif".to_string()
                } else {
                    "Loop Preview Trim: Nonaktif".to_string()
                });
            }
        }

        if let Some(msg) = toast_msg {
            self.show_toast(msg);
        }
    }

    fn draw_top_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let panel_resp = egui::Panel::top("hitam_top_bar")
            .exact_size(40.0)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(12, 6))
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    // Brand pill
                    ui.label(
                        RichText::new("HITAM")
                            .strong()
                            .size(13.0)
                            .color(ACCENT_CYAN),
                    );
                    ui.separator();

                    // Title & compact media spec badge
                    if let Some(player) = self.player.as_ref() {
                        if player.state.is_loaded {
                            let title = truncate_text(&player.state.title, 44);
                            ui.label(RichText::new(title).size(13.0).color(TEXT_PRIMARY));

                            let info = &player.state.media_info;
                            if info.width > 0 && info.height > 0 {
                                let mut spec = format!("{}x{}", info.width, info.height);
                                if info.fps > 1.0 {
                                    spec.push_str(&format!(" · {:.0}fps", info.fps));
                                }
                                let bps = info.overall_bitrate_bps(player.state.duration);
                                if bps > 10_000.0 {
                                    spec.push_str(&format!(" · {}", format_bitrate(bps)));
                                }
                                if !info.hwdec_current.is_empty() && info.hwdec_current != "no" {
                                    spec.push_str(&format!(" · HW:{}", info.hwdec_current));
                                }
                                ui.add_space(6.0);
                                Frame::NONE
                                    .fill(BG_SURFACE)
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(spec)
                                                .size(11.0)
                                                .monospace()
                                                .color(TEXT_MUTED),
                                        );
                                    });
                            }
                        } else {
                            ui.label(
                                RichText::new("Multi-Format Player & Lossless Trimmer")
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                    }

                    // Right-aligned toolbar actions
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let fs_label = if self.fullscreen { "Keluar FS" } else { "FS" };
                        if toolbar_btn(ui, fs_label, self.fullscreen, ACCENT_CYAN)
                            .on_hover_text("Fullscreen (F / F11)")
                            .clicked()
                        {
                            self.toggle_fullscreen(ctx);
                        }

                        if toolbar_btn(ui, "Pin", self.always_on_top, ACCENT_CYAN)
                            .on_hover_text("Selalu di Atas (Ctrl+T)")
                            .clicked()
                        {
                            self.toggle_always_on_top(ctx);
                        }

                        if toolbar_btn(ui, "Info", self.show_info, ACCENT_CYAN)
                            .on_hover_text("Detail Codec & Bitrate (Tab)")
                            .clicked()
                        {
                            self.show_info = !self.show_info;
                        }

                        let pl_label = if self.playlist.is_empty() {
                            "Playlist".to_string()
                        } else {
                            format!("Playlist ({})", self.playlist.len())
                        };
                        if toolbar_btn(ui, &pl_label, self.show_playlist, ACCENT_CYAN)
                            .on_hover_text("Daftar Putar (P)")
                            .clicked()
                        {
                            self.show_playlist = !self.show_playlist;
                        }

                        let is_loaded = self.player.as_ref().is_some_and(|p| p.state.is_loaded);
                        ui.add_enabled_ui(is_loaded, |ui| {
                            if toolbar_btn(ui, "✂ Trim", self.show_trim, ACCENT_AMBER)
                                .on_hover_text(
                                    "Mode Trim Lossless - Bitrate & Resolusi Asli Terjaga (T)",
                                )
                                .clicked()
                            {
                                self.show_trim = !self.show_trim;
                                if self.show_trim {
                                    if let Some(p) = self.player.as_ref() {
                                        if self.trim_end <= 0.0 && p.state.duration > 0.0 {
                                            self.trim_start = 0.0;
                                            self.trim_end = p.state.duration;
                                        }
                                    }
                                }
                            }
                        });

                        if toolbar_btn(ui, "URL", self.show_url_dialog, ACCENT_CYAN)
                            .on_hover_text("Buka Stream URL (Ctrl+U)")
                            .clicked()
                        {
                            self.show_url_dialog = !self.show_url_dialog;
                        }

                        if toolbar_btn(ui, "Buka", false, ACCENT_CYAN)
                            .on_hover_text("Buka File Video / Audio (Ctrl+O)")
                            .clicked()
                        {
                            self.open_file_dialog();
                        }

                        // Highlight update pill when a newer GitHub release is available
                        match self.updater.current_state() {
                            UpdateState::UpdateAvailable(rel) => {
                                if toolbar_btn(
                                    ui,
                                    &format!("⬆ Update v{}", rel.version),
                                    true,
                                    ACCENT_GREEN,
                                )
                                .on_hover_text("Pembaruan baru tersedia di GitHub! Klik untuk melihat detail & pasang.")
                                .clicked()
                                {
                                    self.show_update_dialog = true;
                                }
                            }
                            UpdateState::Downloading {
                                downloaded, total, ..
                            } => {
                                let pct = if total > 0 {
                                    (downloaded as f64 / total as f64 * 100.0) as u32
                                } else {
                                    0
                                };
                                if toolbar_btn(
                                    ui,
                                    &format!("⬇ Update {}%", pct),
                                    true,
                                    ACCENT_AMBER,
                                )
                                .clicked()
                                {
                                    self.show_update_dialog = true;
                                }
                            }
                            UpdateState::ReadyToInstall { .. } => {
                                if toolbar_btn(ui, "✓ Pasang Update", true, ACCENT_GREEN).clicked() {
                                    self.show_update_dialog = true;
                                }
                            }
                            _ => {}
                        }
                    });
                });
            });

        if panel_resp.response.hovered() {
            self.controls_hovered = true;
        }
    }

    fn draw_playlist_panel(&mut self, ui: &mut egui::Ui) {
        let mut clicked_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;
        let mut add_more = false;
        let mut clear_all = false;

        let panel_resp = egui::Panel::right("hitam_playlist")
            .resizable(true)
            .default_size(260.0)
            .min_size(190.0)
            .max_size(420.0)
            .show_separator_line(true)
            .frame(
                Frame::NONE
                    .fill(BG_PANEL)
                    .inner_margin(Margin::same(10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Playlist ({})", self.playlist.len()))
                            .strong()
                            .size(13.0)
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Bersih").clicked() {
                            clear_all = true;
                        }
                        if ui.small_button("+ File").clicked() {
                            add_more = true;
                        }
                    });
                });

                ui.add_space(4.0);
                ui.checkbox(&mut self.auto_advance, "Auto putar berikutnya");
                ui.separator();

                if self.playlist.is_empty() {
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new("Belum ada file di playlist.\nDrop folder atau klik + File.")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                } else {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (idx, path) in self.playlist.iter().enumerate() {
                                let is_active = self.playlist_index == Some(idx);
                                let name = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.display().to_string());

                                ui.horizontal(|ui| {
                                    let bg = if is_active {
                                        Color32::from_rgba_premultiplied(20, 62, 85, 220)
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    let text_col = if is_active { ACCENT_CYAN } else { TEXT_PRIMARY };
                                    let label = format!("{:>2}. {}", idx + 1, truncate_text(&name, 26));
                                    let btn = egui::Button::new(
                                        RichText::new(label).size(12.0).color(text_col),
                                    )
                                    .fill(bg)
                                    .corner_radius(CornerRadius::same(5))
                                    .min_size(Vec2::new(ui.available_width() - 26.0, 26.0));
                                    if ui.add(btn).on_hover_text(&name).clicked() {
                                        clicked_idx = Some(idx);
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("×").size(12.0).color(TEXT_MUTED),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        remove_idx = Some(idx);
                                    }
                                });
                            }
                        });
                }
            });

        if panel_resp.response.hovered() {
            self.controls_hovered = true;
        }

        if add_more {
            self.add_files_to_playlist_dialog();
        }
        if clear_all {
            self.playlist.clear();
            self.playlist_index = None;
        }
        if let Some(idx) = remove_idx {
            if idx < self.playlist.len() {
                self.playlist.remove(idx);
                if let Some(cur) = self.playlist_index {
                    if cur == idx {
                        self.playlist_index = None;
                    } else if cur > idx {
                        self.playlist_index = Some(cur - 1);
                    }
                }
            }
        }
        if let Some(idx) = clicked_idx {
            if let Some(path) = self.playlist.get(idx).cloned() {
                self.playlist_index = Some(idx);
                self.play_path_only(path);
            }
        }
    }

    fn draw_bottom_controls(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let panel_resp = egui::Panel::bottom("hitam_bottom_controls")
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(BG_PANEL)
                    .inner_margin(Margin::symmetric(14, 8))
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE)),
            )
            .show(ui, |ui| {
                // 1. Optional Trim Panel (docked directly above timeline when active)
                if self.show_trim {
                    self.draw_trim_bar(ui, ctx);
                    ui.add_space(6.0);
                }

                // 2. Interactive Custom Timeline with Trim Range & Handles
                self.draw_timeline(ui);
                ui.add_space(6.0);

                // 3. Transport + Audio/Sub/Speed Controls
                self.draw_transport_row(ui);
            });

        if panel_resp.response.hovered() {
            self.controls_hovered = true;
        }
    }

    fn draw_trim_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(player_state) = self.player.as_ref().map(|p| p.state.clone()) else {
            return;
        };
        let duration = player_state.duration.max(0.0);
        let frame_step_secs = if player_state.media_info.fps > 1.0 {
            1.0 / player_state.media_info.fps
        } else {
            1.0 / 30.0
        };

        let mut seek_to: Option<f64> = None;
        let mut do_export = false;
        let mut play_output: Option<PathBuf> = None;

        Frame::NONE
            .fill(Color32::from_rgb(20, 19, 17))
            .corner_radius(CornerRadius::same(8))
            .stroke(Stroke::new(1.0, Color32::from_rgb(92, 62, 16)))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                // Row 1: In / Out precise controls & Loop Preview
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("✂ TRIM")
                            .strong()
                            .size(12.0)
                            .color(ACCENT_AMBER),
                    );
                    ui.separator();

                    // IN Controls
                    if ui
                        .button(RichText::new("Set In [I]").size(11.5).color(ACCENT_AMBER))
                        .on_hover_text("Tetapkan awal potongan ke posisi saat ini (I)")
                        .clicked()
                    {
                        self.trim_start = player_state.time_pos.clamp(0.0, duration);
                        if self.trim_end <= self.trim_start + 0.1 {
                            self.trim_end = duration;
                        }
                    }
                    if ui.small_button("-1s").clicked() {
                        self.trim_start = (self.trim_start - 1.0).max(0.0);
                        seek_to = Some(self.trim_start);
                    }
                    if ui.small_button("-f").on_hover_text("Mundur 1 frame").clicked() {
                        self.trim_start = (self.trim_start - frame_step_secs).max(0.0);
                        seek_to = Some(self.trim_start);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format_time_ms(self.trim_start))
                                    .monospace()
                                    .size(11.5)
                                    .color(TEXT_PRIMARY),
                            )
                            .fill(BG_SURFACE),
                        )
                        .on_hover_text("Klik untuk lompat ke titik In")
                        .clicked()
                    {
                        seek_to = Some(self.trim_start);
                    }
                    if ui.small_button("+f").on_hover_text("Maju 1 frame").clicked() {
                        self.trim_start =
                            (self.trim_start + frame_step_secs).min((self.trim_end - 0.05).max(0.0));
                        seek_to = Some(self.trim_start);
                    }
                    if ui.small_button("+1s").clicked() {
                        self.trim_start =
                            (self.trim_start + 1.0).min((self.trim_end - 0.05).max(0.0));
                        seek_to = Some(self.trim_start);
                    }

                    ui.add_space(6.0);

                    // OUT Controls
                    if ui
                        .button(RichText::new("Set Out [O]").size(11.5).color(ACCENT_AMBER))
                        .on_hover_text("Tetapkan akhir potongan ke posisi saat ini (O)")
                        .clicked()
                    {
                        self.trim_end = player_state.time_pos.clamp(0.0, duration);
                        if self.trim_start >= self.trim_end {
                            self.trim_start = 0.0;
                        }
                    }
                    if ui.small_button("-1s").clicked() {
                        self.trim_end = (self.trim_end - 1.0).max(self.trim_start + 0.05);
                        seek_to = Some(self.trim_end);
                    }
                    if ui.small_button("-f").on_hover_text("Mundur 1 frame").clicked() {
                        self.trim_end =
                            (self.trim_end - frame_step_secs).max(self.trim_start + 0.05);
                        seek_to = Some(self.trim_end);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format_time_ms(self.trim_end))
                                    .monospace()
                                    .size(11.5)
                                    .color(TEXT_PRIMARY),
                            )
                            .fill(BG_SURFACE),
                        )
                        .on_hover_text("Klik untuk lompat ke titik Out")
                        .clicked()
                    {
                        seek_to = Some(self.trim_end);
                    }
                    if ui.small_button("+f").on_hover_text("Maju 1 frame").clicked() {
                        self.trim_end = (self.trim_end + frame_step_secs).min(duration);
                        seek_to = Some(self.trim_end);
                    }
                    if ui.small_button("+1s").clicked() {
                        self.trim_end = (self.trim_end + 1.0).min(duration);
                        seek_to = Some(self.trim_end);
                    }

                    ui.separator();

                    let clip_dur = (self.trim_end - self.trim_start).max(0.0);
                    ui.label(
                        RichText::new(format!("Durasi: {}", format_time_ms(clip_dur)))
                            .monospace()
                            .size(11.5)
                            .color(ACCENT_AMBER),
                    );

                    if toolbar_btn(ui, "Loop Preview", self.trim_loop_preview, ACCENT_AMBER)
                        .on_hover_text("Putar berulang hanya rentang In..Out (L)")
                        .clicked()
                    {
                        self.trim_loop_preview = !self.trim_loop_preview;
                        if self.trim_loop_preview {
                            seek_to = Some(self.trim_start);
                            if let Some(p) = self.player.as_mut() {
                                p.set_pause(false);
                            }
                        }
                    }

                    if ui.small_button("Reset").clicked() {
                        self.trim_start = 0.0;
                        self.trim_end = duration;
                        self.trim_loop_preview = false;
                    }
                });

                ui.add_space(6.0);

                // Row 2: Mode, Bitrate/Resolution Preservation Badge, & Export CTA
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Mode:").size(11.5).color(TEXT_MUTED));
                    egui::ComboBox::from_id_salt("hitam_trim_mode")
                        .width(330.0)
                        .selected_text(self.trim_mode.label())
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.trim_mode,
                                TrimMode::LosslessCopy,
                                TrimMode::LosslessCopy.label(),
                            );
                            ui.selectable_value(
                                &mut self.trim_mode,
                                TrimMode::FrameAccurateMatchBitrate,
                                TrimMode::FrameAccurateMatchBitrate.label(),
                            );
                        });

                    ui.checkbox(&mut self.trim_include_subs, "Subtitle");

                    // Original bitrate & resolution preservation indicator
                    let res = player_state.media_info.resolution_label();
                    let bps = player_state
                        .media_info
                        .overall_bitrate_bps(player_state.duration);
                    let spec_badge = if bps > 10_000.0 {
                        format!("Terjaga: {} • {}", res, format_bitrate(bps))
                    } else {
                        format!("Terjaga: {} (Asli)", res)
                    };
                    Frame::NONE
                        .fill(Color32::from_rgb(16, 40, 26))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(7, 3))
                        .show(ui, |ui| {
                            ui.label(RichText::new(spec_badge).size(11.0).color(ACCENT_GREEN));
                        });

                    let can_trim = !self.trimmer.is_running()
                        && self.trimmer.ffmpeg_path.is_some()
                        && player_state.source_path.is_some()
                        && self.trim_end > self.trim_start + 0.05;

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(can_trim, |ui| {
                            let btn = egui::Button::new(
                                RichText::new("✂ Simpan Trim...")
                                    .strong()
                                    .size(12.0)
                                    .color(Color32::from_rgb(12, 10, 6)),
                            )
                            .fill(ACCENT_AMBER)
                            .corner_radius(CornerRadius::same(6));
                            if ui.add(btn).clicked() {
                                do_export = true;
                            }
                        });

                        if self.trimmer.ffmpeg_path.is_none() {
                            ui.label(
                                RichText::new("ffmpeg.exe belum ditemukan")
                                    .size(11.0)
                                    .color(ACCENT_RED),
                            );
                        }
                    });
                });

                // Row 3: Live Trim Job Status / Verification Result
                match self.trimmer.current_status() {
                    TrimStatus::Idle => {}
                    TrimStatus::Running {
                        progress,
                        speed,
                        elapsed_secs,
                    } => {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let label = if speed.is_empty() {
                                format!("Memotong... {:.0}% ({:.1}s)", progress * 100.0, elapsed_secs)
                            } else {
                                format!(
                                    "Memotong... {:.0}% · {} · {:.1}s",
                                    progress * 100.0,
                                    speed,
                                    elapsed_secs
                                )
                            };
                            ui.add(
                                egui::ProgressBar::new(progress)
                                    .desired_width(ui.available_width() - 70.0)
                                    .text(label)
                                    .fill(ACCENT_AMBER),
                            );
                            if ui.small_button("Batal").clicked() {
                                self.trimmer.cancel();
                            }
                        });
                    }
                    TrimStatus::Done {
                        output_path,
                        elapsed_secs,
                        output_size_bytes,
                        probe,
                        mode,
                    } => {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut msg = format!(
                                "✓ Selesai ({:.1}s · {}) — {}",
                                elapsed_secs,
                                mode.short_label(),
                                format_bytes(output_size_bytes)
                            );
                            if let Some(p) = probe {
                                if p.width > 0 && p.height > 0 {
                                    msg.push_str(&format!(" · {}x{}", p.width, p.height));
                                }
                                let out_bps = if p.video_bitrate_bps > 0 {
                                    p.video_bitrate_bps as f64
                                } else {
                                    p.overall_bitrate_bps as f64
                                };
                                if out_bps > 10_000.0 {
                                    msg.push_str(&format!(" · {}", format_bitrate(out_bps)));
                                }
                                if !p.video_codec.is_empty() {
                                    msg.push_str(&format!(" · {}", p.video_codec.to_uppercase()));
                                }
                            }
                            ui.label(RichText::new(msg).size(11.5).color(ACCENT_GREEN));
                            if ui.small_button("Putar Hasil").clicked() {
                                play_output = Some(output_path.clone());
                            }
                            if ui.small_button("Buka Folder").clicked() {
                                reveal_in_explorer(&output_path);
                            }
                            if ui.small_button("×").clicked() {
                                self.trimmer.reset_status();
                            }
                        });
                    }
                    TrimStatus::Failed { error } => {
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("✕ Gagal trim: {}", error))
                                    .size(11.5)
                                    .color(ACCENT_RED),
                            );
                            if ui.small_button("×").clicked() {
                                self.trimmer.reset_status();
                            }
                        });
                    }
                    TrimStatus::Cancelled => {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Trim dibatalkan.")
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                            );
                            if ui.small_button("×").clicked() {
                                self.trimmer.reset_status();
                            }
                        });
                    }
                }
            });

        if let Some(t) = seek_to {
            if let Some(p) = self.player.as_mut() {
                p.seek_absolute(t);
            }
        }
        if do_export {
            self.trigger_trim_export(ctx);
        }
        if let Some(path) = play_output {
            self.open_media_file(path, false);
        }
    }

    fn draw_timeline(&mut self, ui: &mut egui::Ui) {
        let (is_loaded, time_pos, duration) = self
            .player
            .as_ref()
            .map(|p| (p.state.is_loaded, p.state.time_pos, p.state.duration))
            .unwrap_or((false, 0.0, 0.0));

        let desired_size = Vec2::new(ui.available_width(), 24.0);
        let (rect, response) = ui.allocate_exact_size(desired_size, Sense::click_and_drag());
        let painter = ui.painter();

        let track_h = 6.0;
        let track_rect = Rect::from_min_max(
            Pos2::new(rect.left(), rect.center().y - track_h * 0.5),
            Pos2::new(rect.right(), rect.center().y + track_h * 0.5),
        );

        // Background track
        painter.rect_filled(track_rect, CornerRadius::same(3), Color32::from_rgb(36, 40, 50));

        if !is_loaded || duration <= 0.0 {
            return;
        }

        let time_to_x = |t: f64| -> f32 {
            let frac = (t / duration).clamp(0.0, 1.0) as f32;
            track_rect.left() + frac * track_rect.width()
        };
        let x_to_time = |x: f32| -> f64 {
            let frac = ((x - track_rect.left()) / track_rect.width().max(1.0)).clamp(0.0, 1.0);
            frac as f64 * duration
        };

        let playhead_x = time_to_x(time_pos);

        // Played progress bar
        let played_rect = Rect::from_min_max(
            track_rect.min,
            Pos2::new(playhead_x, track_rect.max.y),
        );
        painter.rect_filled(played_rect, CornerRadius::same(3), ACCENT_CYAN);

        // Trim range highlight & draggable handles
        let trim_start_x = time_to_x(self.trim_start);
        let trim_end_x = time_to_x(self.trim_end);

        if self.show_trim {
            let trim_band = Rect::from_min_max(
                Pos2::new(trim_start_x, rect.top() + 2.0),
                Pos2::new(trim_end_x.max(trim_start_x + 2.0), rect.bottom() - 2.0),
            );
            painter.rect_filled(trim_band, CornerRadius::same(3), ACCENT_AMBER_SOFT);
            painter.rect_stroke(
                trim_band,
                CornerRadius::same(3),
                Stroke::new(1.5, ACCENT_AMBER),
                StrokeKind::Inside,
            );

            // Start & End handle pills
            let in_handle = Rect::from_center_size(
                Pos2::new(trim_start_x, rect.center().y),
                Vec2::new(8.0, 20.0),
            );
            let out_handle = Rect::from_center_size(
                Pos2::new(trim_end_x, rect.center().y),
                Vec2::new(8.0, 20.0),
            );
            painter.rect_filled(in_handle, CornerRadius::same(3), ACCENT_AMBER);
            painter.rect_filled(out_handle, CornerRadius::same(3), ACCENT_AMBER);
        }

        // Handle pointer interaction
        if response.hovered() {
            if let Some(pos) = response.hover_pos() {
                if self.show_trim
                    && ((pos.x - trim_start_x).abs() <= 9.0 || (pos.x - trim_end_x).abs() <= 9.0)
                {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                } else {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }

                // Hover timestamp tooltip pill
                let hover_time = x_to_time(pos.x);
                let tip_text = if self.show_trim {
                    format_time_ms(hover_time)
                } else {
                    format_time_compact(hover_time)
                };
                let tip_pos = Pos2::new(
                    pos.x.clamp(rect.left() + 36.0, rect.right() - 36.0),
                    rect.top() - 14.0,
                );
                let galley = painter.layout_no_wrap(
                    tip_text,
                    FontId::monospace(11.0),
                    TEXT_PRIMARY,
                );
                let pill_rect =
                    Rect::from_center_size(tip_pos, galley.size() + Vec2::new(10.0, 4.0));
                painter.rect_filled(pill_rect, CornerRadius::same(4), BG_SURFACE);
                painter.rect_stroke(
                    pill_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, BORDER_SUBTLE),
                    StrokeKind::Inside,
                );
                painter.galley(
                    pill_rect.center() - galley.size() * 0.5,
                    galley,
                    TEXT_PRIMARY,
                );
            }
        }

        if response.drag_started() {
            if let Some(pos) = response.interact_pointer_pos() {
                if self.show_trim && (pos.x - trim_start_x).abs() <= 10.0 {
                    self.timeline_drag = TimelineDrag::TrimStart;
                } else if self.show_trim && (pos.x - trim_end_x).abs() <= 10.0 {
                    self.timeline_drag = TimelineDrag::TrimEnd;
                } else {
                    self.timeline_drag = TimelineDrag::Playhead;
                }
            }
        }

        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                let t = x_to_time(pos.x);
                match self.timeline_drag {
                    TimelineDrag::TrimStart => {
                        self.trim_start = t.clamp(0.0, (self.trim_end - 0.05).max(0.0));
                        if let Some(p) = self.player.as_mut() {
                            p.seek_absolute_fast(self.trim_start);
                        }
                    }
                    TimelineDrag::TrimEnd => {
                        self.trim_end = t.clamp((self.trim_start + 0.05).min(duration), duration);
                        if let Some(p) = self.player.as_mut() {
                            p.seek_absolute_fast(self.trim_end);
                        }
                    }
                    TimelineDrag::Playhead | TimelineDrag::None => {
                        if let Some(p) = self.player.as_mut() {
                            p.seek_absolute_fast(t);
                        }
                    }
                }
            }
        }

        if response.drag_stopped() {
            if let Some(p) = self.player.as_mut() {
                match self.timeline_drag {
                    TimelineDrag::TrimStart => p.seek_absolute(self.trim_start),
                    TimelineDrag::TrimEnd => p.seek_absolute(self.trim_end),
                    TimelineDrag::Playhead => {
                        if let Some(pos) = response.interact_pointer_pos() {
                            p.seek_absolute(x_to_time(pos.x));
                        }
                    }
                    TimelineDrag::None => {}
                }
            }
            self.timeline_drag = TimelineDrag::None;
        } else if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute(x_to_time(pos.x));
                }
            }
        }

        // Playhead knob (drawn on top)
        let knob_radius = if response.hovered() || response.dragged() {
            6.5
        } else {
            5.0
        };
        painter.circle_filled(
            Pos2::new(playhead_x, rect.center().y),
            knob_radius,
            TEXT_PRIMARY,
        );
        painter.circle_stroke(
            Pos2::new(playhead_x, rect.center().y),
            knob_radius,
            Stroke::new(1.5, ACCENT_CYAN),
        );
    }

    fn draw_transport_row(&mut self, ui: &mut egui::Ui) {
        let state = self
            .player
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();

        let mut action_prev = false;
        let mut action_next = false;
        let mut action_toggle_pause = false;
        let mut action_frame_back = false;
        let mut action_frame_fwd = false;
        let mut action_toggle_mute = false;
        let mut action_volume: Option<f64> = None;
        let mut action_speed: Option<f64> = None;
        let mut action_audio: Option<Option<i64>> = None;
        let mut action_sub: Option<Option<i64>> = None;
        let mut action_load_sub = false;
        let mut action_sub_delay: Option<f64> = None;
        let mut action_screenshot = false;
        let mut action_rotate = false;
        let mut action_hwdec = false;
        let mut action_reveal = false;
        let mut action_check_update = false;
        let mut action_open_github = false;

        ui.horizontal_centered(|ui| {
            // Left: Transport buttons + Time display
            let has_prev = self.playlist_index.is_some_and(|i| i > 0);
            let has_next = self
                .playlist_index
                .is_some_and(|i| i + 1 < self.playlist.len());

            ui.add_enabled_ui(has_prev, |ui| {
                if icon_btn(ui, "⏮", false)
                    .on_hover_text("Video Sebelumnya (PageUp)")
                    .clicked()
                {
                    action_prev = true;
                }
            });

            ui.add_enabled_ui(state.is_loaded, |ui| {
                let play_icon = if state.paused || !state.is_loaded {
                    "▶"
                } else {
                    "⏸"
                };
                let play_btn = egui::Button::new(
                    RichText::new(play_icon)
                        .size(15.0)
                        .strong()
                        .color(Color32::from_rgb(8, 12, 18)),
                )
                .fill(ACCENT_CYAN)
                .corner_radius(CornerRadius::same(16))
                .min_size(Vec2::new(34.0, 28.0));
                if ui
                    .add(play_btn)
                    .on_hover_text("Play / Pause (Space)")
                    .clicked()
                {
                    action_toggle_pause = true;
                }
            });

            ui.add_enabled_ui(has_next, |ui| {
                if icon_btn(ui, "⏭", false)
                    .on_hover_text("Video Berikutnya (PageDown)")
                    .clicked()
                {
                    action_next = true;
                }
            });

            ui.add_enabled_ui(state.is_loaded, |ui| {
                if icon_btn(ui, "<|", false)
                    .on_hover_text("Mundur 1 Frame (,)")
                    .clicked()
                {
                    action_frame_back = true;
                }
                if icon_btn(ui, "|>", false)
                    .on_hover_text("Maju 1 Frame (.)")
                    .clicked()
                {
                    action_frame_fwd = true;
                }
            });

            ui.add_space(6.0);

            let time_label = if state.is_loaded {
                format!(
                    "{} / {}",
                    format_time_compact(state.time_pos),
                    format_time_compact(state.duration)
                )
            } else {
                "00:00 / 00:00".to_string()
            };
            ui.label(
                RichText::new(time_label)
                    .monospace()
                    .size(12.0)
                    .color(TEXT_PRIMARY),
            );

            // Right: Tools, Subtitles, Audio, Speed, Volume
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Extra tools menu
                ui.menu_button(RichText::new("•••").size(12.0).color(TEXT_PRIMARY), |ui| {
                    ui.add_enabled_ui(state.is_loaded, |ui| {
                        if ui.button("Screenshot PNG (F12)").clicked() {
                            action_screenshot = true;
                            ui.close();
                        }
                        if ui
                            .button(format!("Putar 90° (Saat ini: {}°) [R]", state.video_rotate))
                            .clicked()
                        {
                            action_rotate = true;
                            ui.close();
                        }
                        if ui
                            .button(if state.hwdec_enabled {
                                "Hardware Decode: Aktif (Klik matikan)"
                            } else {
                                "Hardware Decode: Nonaktif (Klik aktifkan)"
                            })
                            .clicked()
                        {
                            action_hwdec = true;
                            ui.close();
                        }
                    });
                    if state.source_path.is_some() && ui.button("Buka Lokasi File").clicked() {
                        action_reveal = true;
                        ui.close();
                    }
                    ui.separator();
                    let checking = self.updater.is_busy();
                    ui.add_enabled_ui(!checking, |ui| {
                        let upd_label = if checking {
                            "Memeriksa Pembaruan...".to_string()
                        } else {
                            format!("Cek Pembaruan (v{})", CURRENT_VERSION)
                        };
                        if ui.button(upd_label).clicked() {
                            action_check_update = true;
                            ui.close();
                        }
                    });
                    if ui.button("Halaman GitHub (Kibo4aa/Hitam)").clicked() {
                        action_open_github = true;
                        ui.close();
                    }
                });

                // Subtitle track menu
                let sub_tracks: Vec<_> = state
                    .tracks
                    .iter()
                    .filter(|t| t.track_type == "sub")
                    .collect();
                let active_sub = sub_tracks.iter().find(|t| t.selected && state.sub_visible);
                let sub_btn_text = if active_sub.is_some() {
                    "SUB ●"
                } else {
                    "SUB"
                };
                ui.menu_button(
                    RichText::new(sub_btn_text).size(11.5).color(if active_sub.is_some() {
                        ACCENT_CYAN
                    } else {
                        TEXT_MUTED
                    }),
                    |ui| {
                        ui.label(RichText::new("Subtitle").strong().size(11.5));
                        ui.separator();
                        if ui
                            .selectable_label(active_sub.is_none(), "Nonaktif (Off)")
                            .clicked()
                        {
                            action_sub = Some(None);
                            ui.close();
                        }
                        for t in &sub_tracks {
                            let selected = t.selected && state.sub_visible;
                            if ui.selectable_label(selected, t.display_label()).clicked() {
                                action_sub = Some(Some(t.id));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("+ Muat File Subtitle...").clicked() {
                            action_load_sub = true;
                            ui.close();
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Delay: {:+.1}s", state.sub_delay))
                                    .size(11.0),
                            );
                            if ui.small_button("-0.1s").clicked() {
                                action_sub_delay = Some(state.sub_delay - 0.1);
                            }
                            if ui.small_button("0").clicked() {
                                action_sub_delay = Some(0.0);
                            }
                            if ui.small_button("+0.1s").clicked() {
                                action_sub_delay = Some(state.sub_delay + 0.1);
                            }
                        });
                    },
                );

                // Audio track menu
                let audio_tracks: Vec<_> = state
                    .tracks
                    .iter()
                    .filter(|t| t.track_type == "audio")
                    .collect();
                ui.menu_button(
                    RichText::new(format!("AUD ({})", audio_tracks.len()))
                        .size(11.5)
                        .color(TEXT_MUTED),
                    |ui| {
                        ui.label(RichText::new("Track Audio").strong().size(11.5));
                        ui.separator();
                        if ui
                            .selectable_label(
                                audio_tracks.iter().all(|t| !t.selected),
                                "Nonaktif (Off)",
                            )
                            .clicked()
                        {
                            action_audio = Some(None);
                            ui.close();
                        }
                        for t in &audio_tracks {
                            if ui
                                .selectable_label(t.selected, t.display_label())
                                .clicked()
                            {
                                action_audio = Some(Some(t.id));
                                ui.close();
                            }
                        }
                    },
                );

                // Speed menu
                ui.menu_button(
                    RichText::new(format!("{:.2}x", state.speed))
                        .monospace()
                        .size(11.5)
                        .color(if (state.speed - 1.0).abs() > 0.01 {
                            ACCENT_AMBER
                        } else {
                            TEXT_PRIMARY
                        }),
                    |ui| {
                        ui.label(RichText::new("Kecepatan Putar").strong().size(11.5));
                        ui.separator();
                        for &sp in &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0] {
                            let selected = (state.speed - sp).abs() < 0.01;
                            if ui
                                .selectable_label(selected, format!("{:.2}x", sp))
                                .clicked()
                            {
                                action_speed = Some(sp);
                                ui.close();
                            }
                        }
                    },
                );

                ui.add_space(6.0);

                // Volume slider & mute button
                let mut vol = state.volume as f32;
                let slider_resp = ui.add(
                    egui::Slider::new(&mut vol, 0.0..=150.0)
                        .show_value(false)
                        .trailing_fill(true),
                );
                if slider_resp.changed() {
                    action_volume = Some(vol as f64);
                }

                let vol_label = if state.muted || state.volume <= 0.1 {
                    "Mute".to_string()
                } else {
                    format!("Vol {}%", state.volume.round() as i32)
                };
                if icon_btn(ui, &vol_label, state.muted)
                    .on_hover_text("Mute / Unmute (M)")
                    .clicked()
                {
                    action_toggle_mute = true;
                }
            });
        });

        // Apply deferred actions
        if action_prev {
            self.play_prev();
        }
        if action_next {
            self.play_next();
        }
        if action_load_sub {
            self.open_external_subtitle_dialog();
        }
        if action_screenshot {
            self.take_screenshot();
        }
        if action_reveal {
            if let Some(p) = self
                .player
                .as_ref()
                .and_then(|pl| pl.state.source_path.as_deref())
            {
                reveal_in_explorer(p);
            }
        }
        if action_check_update {
            self.update_feedback_handled = false;
            self.update_prompted_tag = None;
            self.show_toast("Memeriksa pembaruan di GitHub...");
            self.updater.check_for_updates(true, ui.ctx().clone());
        }
        if action_open_github {
            open_url_in_browser(&releases_page_url());
        }
        if let Some(player) = self.player.as_mut() {
            if action_toggle_pause {
                player.toggle_pause();
            }
            if action_frame_back {
                player.frame_back_step();
            }
            if action_frame_fwd {
                player.frame_step();
            }
            if action_toggle_mute {
                player.toggle_mute();
            }
            if let Some(v) = action_volume {
                player.set_volume(v);
            }
            if let Some(sp) = action_speed {
                player.set_speed(sp);
            }
            if let Some(aid) = action_audio {
                player.set_audio_track(aid);
            }
            if let Some(sid) = action_sub {
                player.set_sub_track(sid);
            }
            if let Some(delay) = action_sub_delay {
                player.set_sub_delay(delay);
            }
            if action_rotate {
                player.rotate_video_cw();
            }
            if action_hwdec {
                player.toggle_hwdec();
            }
        }
    }

    fn draw_video_or_welcome(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(BG_PURE))
            .show(ui, |ui| {
                let available = ui.available_rect_before_wrap();

                if let Some(err) = self.init_error.clone() {
                    self.draw_error_state(ui, &err);
                    return;
                }

                let is_loaded = self.player.as_ref().is_some_and(|p| p.state.is_loaded);

                if is_loaded {
                    let response = ui.allocate_rect(available, Sense::click());

                    if let Some(player) = self.player.as_ref() {
                        let renderer = player.renderer();
                        let cb = egui_glow::CallbackFn::new(move |info, painter| {
                            if let Ok(mut r) = renderer.lock() {
                                r.paint(info, painter);
                            }
                        });
                        ui.painter().add(PaintCallback {
                            rect: available,
                            callback: Arc::new(cb),
                        });
                    }

                    // Video surface mouse interactions
                    if response.double_clicked() {
                        // Undo the pause flip from the first click of double-click
                        if self.was_single_click_paused {
                            if let Some(p) = self.player.as_mut() {
                                p.toggle_pause();
                            }
                            self.was_single_click_paused = false;
                        }
                        self.toggle_fullscreen(ctx);
                    } else if response.clicked() {
                        if let Some(p) = self.player.as_mut() {
                            p.toggle_pause();
                            self.was_single_click_paused = true;
                            let paused = p.state.paused;
                            self.show_toast(if paused { "Pause" } else { "Play" });
                        }
                    }

                    // Scroll wheel on video adjusts volume
                    if response.hovered() {
                        let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
                        if scroll_y.abs() > 1.0 {
                            let step = if scroll_y > 0.0 { 5.0 } else { -5.0 };
                            if let Some(p) = self.player.as_mut() {
                                let v = (p.state.volume + step).clamp(0.0, 150.0);
                                p.set_volume(v);
                                self.show_toast(format!("Volume {}%", v.round() as i32));
                            }
                        }
                    }
                } else {
                    self.draw_welcome_screen(ui);
                }

                // Error banner if playback failed
                if let Some(err) = self
                    .player
                    .as_ref()
                    .and_then(|p| p.state.last_error.clone())
                {
                    egui::Area::new(Id::unique("hitam_error_banner"))
                        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -24.0))
                        .order(Order::Foreground)
                        .show(ctx, |ui| {
                            Frame::NONE
                                .fill(Color32::from_rgb(56, 16, 18))
                                .stroke(Stroke::new(1.0, ACCENT_RED))
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(14, 8))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(err).color(TEXT_PRIMARY).size(12.5));
                                });
                        });
                }
            });
    }

    fn draw_welcome_screen(&mut self, ui: &mut egui::Ui) {
        let mut open_file = false;
        let mut open_url = false;

        ui.centered_and_justified(|ui| {
            Frame::NONE
                .fill(Color32::from_rgb(11, 12, 16))
                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(36, 30))
                .show(ui, |ui| {
                    ui.set_max_width(540.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("HITAM")
                                .strong()
                                .size(34.0)
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(
                                "Pemutar Video Multi-Format & Lossless Trimmer (Rust + libmpv)",
                            )
                            .size(13.5)
                            .color(TEXT_MUTED),
                        );

                        ui.add_space(22.0);

                        ui.horizontal(|ui| {
                            let btn_primary = egui::Button::new(
                                RichText::new("  Buka Video / Audio (Ctrl+O)  ")
                                    .strong()
                                    .size(13.5)
                                    .color(Color32::from_rgb(8, 12, 18)),
                            )
                            .fill(ACCENT_CYAN)
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(220.0, 38.0));
                            if ui.add(btn_primary).clicked() {
                                open_file = true;
                            }

                            ui.add_space(8.0);

                            let btn_sec = egui::Button::new(
                                RichText::new("  Buka URL Stream  ")
                                    .size(13.0)
                                    .color(TEXT_PRIMARY),
                            )
                            .fill(BG_SURFACE)
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(150.0, 38.0));
                            if ui.add(btn_sec).clicked() {
                                open_url = true;
                            }
                        });

                        ui.add_space(14.0);
                        ui.label(
                            RichText::new(
                                "atau seret & lepas (Drag & Drop) file / folder video langsung ke jendela ini",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );

                        ui.add_space(20.0);
                        ui.separator();
                        ui.add_space(12.0);

                        ui.label(
                            RichText::new(
                                "MP4 · MKV · AVI · MOV · WebM · FLV · WMV · TS · HEVC · AV1 · VP9 · FLAC · ASS/SRT",
                            )
                            .monospace()
                            .size(11.0)
                            .color(Color32::from_rgb(120, 134, 156)),
                        );

                        ui.add_space(12.0);

                        ui.label(
                            RichText::new(
                                "Space: Play/Pause  ·  ←/→: Seek  ·  ,/·: Frame Step  ·  T: Trim Lossless  ·  I/O: In/Out  ·  F: Fullscreen",
                            )
                            .size(11.0)
                            .color(TEXT_MUTED),
                        );

                        ui.add_space(16.0);

                        // Engine readiness status row
                        ui.horizontal(|ui| {
                            let mpv_ok = self.player.is_some();
                            let ff_ok = self.trimmer.ffmpeg_path.is_some();
                            ui.label(
                                RichText::new(if mpv_ok {
                                    "● libmpv siap"
                                } else {
                                    "● libmpv tidak ditemukan"
                                })
                                .size(11.0)
                                .color(if mpv_ok { ACCENT_GREEN } else { ACCENT_RED }),
                            );
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(if ff_ok {
                                    "● FFmpeg Lossless Trim siap"
                                } else {
                                    "● FFmpeg tidak ditemukan (Trim nonaktif)"
                                })
                                .size(11.0)
                                .color(if ff_ok { ACCENT_GREEN } else { ACCENT_AMBER }),
                            );
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(format!("v{} · GitHub Auto-Update", CURRENT_VERSION))
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            );
                        });
                    });
                });
        });

        if open_file {
            self.open_file_dialog();
        }
        if open_url {
            self.show_url_dialog = true;
        }
    }

    fn draw_error_state(&self, ui: &mut egui::Ui, err: &str) {
        ui.centered_and_justified(|ui| {
            Frame::NONE
                .fill(Color32::from_rgb(30, 14, 16))
                .stroke(Stroke::new(1.0, ACCENT_RED))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(24))
                .show(ui, |ui| {
                    ui.set_max_width(540.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Gagal Memulai Engine Video")
                                .strong()
                                .size(16.0)
                                .color(ACCENT_RED),
                        );
                        ui.add_space(8.0);
                        ui.label(RichText::new(err).monospace().size(12.0).color(TEXT_PRIMARY));
                    });
                });
        });
    }

    fn draw_overlays(&mut self, ctx: &egui::Context) {
        // 1. Drag-and-drop hover overlay
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            egui::Area::new(Id::unique("hitam_drop_overlay"))
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .order(Order::Foreground)
                .show(ctx, |ui| {
                    Frame::NONE
                        .fill(Color32::from_rgba_premultiplied(10, 14, 22, 235))
                        .stroke(Stroke::new(2.0, ACCENT_CYAN))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(28, 18))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Lepas file media / subtitle di sini")
                                    .strong()
                                    .size(16.0)
                                    .color(ACCENT_CYAN),
                            );
                        });
                });
        }

        // 2. Ephemeral OSD Toast
        if let Some(ref toast) = self.toast {
            if Instant::now() < toast.until {
                egui::Area::new(Id::unique("hitam_toast"))
                    .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 56.0))
                    .order(Order::Foreground)
                    .interactable(false)
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(Color32::from_rgba_premultiplied(12, 14, 20, 225))
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(20))
                            .inner_margin(Margin::symmetric(16, 7))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&toast.text)
                                        .strong()
                                        .size(13.0)
                                        .color(TEXT_PRIMARY),
                                );
                            });
                    });
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
            } else {
                self.toast = None;
            }
        }

        // 3. Technical Media Info Overlay (Tab)
        if self.show_info {
            if let Some(player) = self.player.as_ref() {
                let st = &player.state;
                let info = &st.media_info;
                egui::Area::new(Id::unique("hitam_media_info"))
                    .anchor(Align2::LEFT_TOP, Vec2::new(14.0, 52.0))
                    .order(Order::Foreground)
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(Color32::from_rgba_premultiplied(10, 12, 16, 232))
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_min_width(300.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Detail Media")
                                            .strong()
                                            .size(13.0)
                                            .color(ACCENT_CYAN),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.small_button("×").clicked() {
                                            self.show_info = false;
                                        }
                                    });
                                });
                                ui.separator();

                                info_row(ui, "File", &truncate_text(&st.title, 42));
                                info_row(ui, "Container", &info.file_format);
                                info_row(ui, "Ukuran", &format_bytes(info.file_size.max(0) as u64));
                                info_row(
                                    ui,
                                    "Resolusi",
                                    &format!("{} ({:.3} fps)", info.resolution_label(), info.fps),
                                );
                                info_row(ui, "Video Codec", &info.video_codec);
                                info_row(
                                    ui,
                                    "Pixel / Warna",
                                    &format!("{} / {}", info.pixel_format, info.color_primaries),
                                );
                                info_row(
                                    ui,
                                    "Bitrate Video",
                                    &format_bitrate(info.video_bitrate_bps),
                                );
                                info_row(
                                    ui,
                                    "Bitrate Total",
                                    &format_bitrate(info.overall_bitrate_bps(st.duration)),
                                );
                                info_row(ui, "HW Decode", &info.hwdec_current);
                                info_row(
                                    ui,
                                    "Audio",
                                    &format!(
                                        "{} · {}ch · {} Hz ({})",
                                        info.audio_codec,
                                        info.audio_channels,
                                        info.audio_sample_rate,
                                        format_bitrate(info.audio_bitrate_bps)
                                    ),
                                );
                                ui.separator();
                                info_row(ui, "libmpv", &truncate_text(&st.mpv_dll_path, 42));
                                let ff = self
                                    .trimmer
                                    .ffmpeg_path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "Tidak ditemukan".to_string());
                                info_row(ui, "FFmpeg", &truncate_text(&ff, 42));
                            });
                    });
            }
        }

        // 4. Open URL Dialog
        if self.show_url_dialog {
            let mut open = self.show_url_dialog;
            let mut submit = false;
            egui::Window::new("Buka URL Stream")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    ui.label(
                        RichText::new("Masukkan tautan video/stream langsung (HTTP/HTTPS/HLS/RTSP):")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(6.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.url_input)
                            .desired_width(f32::INFINITY)
                            .hint_text("https://..."),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Putar").clicked() {
                                submit = true;
                            }
                            if ui.button("Batal").clicked() {
                                self.show_url_dialog = false;
                            }
                        });
                    });
                });
            if !open {
                self.show_url_dialog = false;
            }
            if submit {
                let url = self.url_input.trim().to_string();
                if !url.is_empty() {
                    self.show_url_dialog = false;
                    self.trim_start = 0.0;
                    self.trim_end = 0.0;
                    self.trim_loop_preview = false;
                    if let Some(p) = self.player.as_mut() {
                        p.load_url(&url);
                    }
                }
            }
        }

        // 5. GitHub Update Notification Dialog
        self.draw_update_dialog(ctx);
    }

    fn draw_update_dialog(&mut self, ctx: &egui::Context) {
        let state = self.updater.current_state();

        // Automatically open popup once when a newer release is discovered
        if let UpdateState::UpdateAvailable(ref rel) = state {
            if self.update_prompted_tag.as_deref() != Some(rel.tag_name.as_str()) {
                self.update_prompted_tag = Some(rel.tag_name.clone());
                self.show_update_dialog = true;
            }
        }

        // One-shot toast for manual update check outcomes
        if !self.update_feedback_handled {
            match &state {
                UpdateState::UpToDate {
                    current,
                    manual: true,
                    ..
                } => {
                    self.update_feedback_handled = true;
                    self.show_toast(format!("Hitam v{} sudah versi terbaru ✓", current));
                }
                UpdateState::Error {
                    message,
                    manual: true,
                } => {
                    self.update_feedback_handled = true;
                    self.show_toast(format!("Cek update gagal: {}", message));
                }
                _ => {}
            }
        }

        // Auto-launch MSI installer once download finishes
        if let UpdateState::ReadyToInstall { ref msi_path, .. } = state {
            if !self.update_install_launched {
                self.update_install_launched = true;
                match launch_msi_installer(msi_path) {
                    Ok(()) => {
                        self.show_toast("Installer pembaruan dibuka, menutup Hitam...");
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    Err(e) => {
                        self.show_toast(e);
                    }
                }
            }
        }

        if !self.show_update_dialog {
            return;
        }

        let mut open = self.show_update_dialog;
        let cur_ver = effective_current_version();

        egui::Window::new("Pembaruan Hitam Tersedia")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(450.0);
                ui.set_max_width(500.0);

                match state {
                    UpdateState::UpdateAvailable(rel) => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("v{}  →  v{}", cur_ver, rel.version))
                                    .strong()
                                    .size(16.0)
                                    .color(ACCENT_GREEN),
                            );
                            if rel.msi_size > 0 {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "MSI · {}",
                                            format_bytes(rel.msi_size)
                                        ))
                                        .monospace()
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                    );
                                });
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(&rel.title)
                                .size(13.0)
                                .color(TEXT_PRIMARY),
                        );

                        if !rel.body.trim().is_empty() {
                            ui.add_space(8.0);
                            Frame::NONE
                                .fill(BG_PURE)
                                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                                .corner_radius(CornerRadius::same(6))
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(160.0)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(rel.body.trim())
                                                    .size(12.0)
                                                    .color(TEXT_MUTED),
                                            );
                                        });
                                });
                        }

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if rel.msi_download_url.is_some() {
                                let btn = egui::Button::new(
                                    RichText::new("  ⬇ Unduh & Pasang Update (.msi)  ")
                                        .strong()
                                        .size(12.5)
                                        .color(Color32::from_rgb(8, 12, 18)),
                                )
                                .fill(ACCENT_GREEN)
                                .corner_radius(CornerRadius::same(6));
                                if ui.add(btn).clicked() {
                                    self.update_install_launched = false;
                                    self.updater.download_msi(rel.clone(), ctx.clone());
                                }
                            }

                            if ui.button("Buka GitHub").clicked() {
                                open_url_in_browser(&rel.html_url);
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("Nanti").clicked() {
                                    self.show_update_dialog = false;
                                }
                            });
                        });
                    }
                    UpdateState::Downloading {
                        release,
                        downloaded,
                        total,
                    } => {
                        let frac = if total > 0 {
                            (downloaded as f32 / total as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        ui.label(
                            RichText::new(format!("Mengunduh Hitam v{}...", release.version))
                                .strong()
                                .size(14.0)
                                .color(TEXT_PRIMARY),
                        );
                        ui.add_space(8.0);
                        let prog_text = if total > 0 {
                            format!(
                                "{} / {} ({:.0}%)",
                                format_bytes(downloaded),
                                format_bytes(total),
                                frac * 100.0
                            )
                        } else {
                            format!("{} diunduh...", format_bytes(downloaded))
                        };
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(ui.available_width())
                                .text(prog_text)
                                .fill(ACCENT_CYAN),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(
                                    "Installer MSI akan terbuka otomatis setelah selesai.",
                                )
                                .size(11.5)
                                .color(TEXT_MUTED),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("Batal").clicked() {
                                    self.updater.cancel();
                                }
                            });
                        });
                    }
                    UpdateState::ReadyToInstall { release, msi_path } => {
                        ui.label(
                            RichText::new(format!(
                                "✓ Hitam v{} siap dipasang!",
                                release.version
                            ))
                            .strong()
                            .size(14.0)
                            .color(ACCENT_GREEN),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!("File: {}", msi_path.display()))
                                .monospace()
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if ui.button("Jalankan Installer MSI").clicked() {
                                if launch_msi_installer(&msi_path).is_ok() {
                                    ctx.send_viewport_cmd(ViewportCommand::Close);
                                }
                            }
                            if ui.button("Buka Folder").clicked() {
                                reveal_in_explorer(&msi_path);
                            }
                        });
                    }
                    UpdateState::Error { message, .. } => {
                        ui.label(RichText::new(message).color(ACCENT_RED).size(12.5));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui.button("Coba Lagi").clicked() {
                                self.update_feedback_handled = false;
                                self.updater.check_for_updates(true, ctx.clone());
                            }
                            if ui.button("Buka Halaman Releases").clicked() {
                                open_url_in_browser(&releases_page_url());
                            }
                        });
                    }
                    _ => {
                        ui.label(
                            RichText::new(format!("Hitam v{} sudah versi terbaru.", cur_ver))
                                .color(ACCENT_GREEN),
                        );
                    }
                }
            });

        if !open {
            self.show_update_dialog = false;
        }
    }
}

impl eframe::App for HitamApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // 1. Poll mpv events & sync trim range when a new file loads
        if let Some(player) = self.player.as_mut() {
            let newly_loaded = player.poll_events();
            if newly_loaded {
                self.trim_start = 0.0;
                self.trim_end = player.state.duration;
                self.eof_handled_for_current = false;
            }
            // Keep trim_end initialized once duration becomes known
            if player.state.is_loaded && player.state.duration > 0.0 && self.trim_end <= 0.0 {
                self.trim_end = player.state.duration;
            }

            // Loop Preview Trim segment [trim_start .. trim_end]
            if self.show_trim
                && self.trim_loop_preview
                && player.state.is_loaded
                && !player.state.paused
                && self.trim_end > self.trim_start + 0.1
            {
                if player.state.time_pos >= self.trim_end
                    || player.state.time_pos < self.trim_start - 0.5
                {
                    player.seek_absolute(self.trim_start);
                }
            }

            // Auto-advance playlist at EOF (when not in trim loop preview)
            if self.auto_advance
                && !self.trim_loop_preview
                && player.state.is_loaded
                && player.state.eof_reached
                && !self.eof_handled_for_current
            {
                self.eof_handled_for_current = true;
                let has_next = self
                    .playlist_index
                    .is_some_and(|i| i + 1 < self.playlist.len());
                if has_next {
                    self.play_next();
                }
            }
        }

        // Update native window title when media changes
        let desired_title = match self.player.as_ref() {
            Some(p) if p.state.is_loaded && !p.state.title.is_empty() => {
                format!("{} — Hitam", p.state.title)
            }
            _ => "Hitam".to_string(),
        };
        if desired_title != self.last_window_title {
            self.last_window_title = desired_title.clone();
            ctx.send_viewport_cmd(ViewportCommand::Title(desired_title));
        }

        // 2. Track mouse movement for HUD auto-hide
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        if pointer_pos != self.last_pointer_pos && pointer_pos.is_some() {
            self.last_pointer_pos = pointer_pos;
            self.last_interaction = Instant::now();
        }
        if ctx.input(|i| i.pointer.any_down()) {
            self.last_interaction = Instant::now();
        }

        // 3. Handle drag & drop + keyboard shortcuts
        self.handle_dropped_files(&ctx);
        self.handle_shortcuts(&ctx);

        let is_playing = self
            .player
            .as_ref()
            .is_some_and(|p| p.state.is_loaded && !p.state.paused);
        let idle_secs = self.last_interaction.elapsed().as_secs_f32();
        let show_chrome = !is_playing
            || self.show_trim
            || self.show_playlist
            || self.show_url_dialog
            || self.show_update_dialog
            || self.controls_hovered
            || self.timeline_drag != TimelineDrag::None
            || idle_secs < 2.6;

        // Reset hover flag before rendering panels this frame
        self.controls_hovered = false;

        // 4. Layout panels (Top, Bottom, Right Playlist, Center Video)
        if show_chrome {
            self.draw_top_bar(ui, &ctx);
            self.draw_bottom_controls(ui, &ctx);
        }
        if self.show_playlist {
            self.draw_playlist_panel(ui);
        }
        self.draw_video_or_welcome(ui, &ctx);

        // 5. Floating overlays (Drop zone, OSD toast, Info overlay, URL dialog)
        self.draw_overlays(&ctx);

        // Schedule gentle repaint for auto-hide timer when playing
        if is_playing && show_chrome && !self.show_trim && !self.controls_hovered {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.trimmer.is_running() || self.updater.is_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        BG_PURE.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        if let Some(player) = self.player.as_mut() {
            player.shutdown(gl);
        }
    }
}

fn apply_hitam_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_PANEL;
    visuals.panel_fill = BG_PANEL;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.extreme_bg_color = BG_PURE;
    visuals.selection.bg_fill = Color32::from_rgb(14, 96, 134);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_CYAN);
    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.inactive.bg_fill = BG_SURFACE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.widgets.hovered.bg_fill = BG_SURFACE_HOVER;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_CYAN);
    visuals.widgets.active.bg_fill = Color32::from_rgb(38, 46, 62);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    visuals.window_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    visuals.window_corner_radius = CornerRadius::same(10);
    ctx.set_visuals(visuals);
}

fn toolbar_btn(ui: &mut egui::Ui, label: &str, active: bool, accent: Color32) -> egui::Response {
    let fill = if active {
        Color32::from_rgba_premultiplied(
            (accent.r() as u16 / 4) as u8,
            (accent.g() as u16 / 4) as u8,
            (accent.b() as u16 / 4) as u8,
            230,
        )
    } else {
        BG_SURFACE
    };
    let text_color = if active { accent } else { TEXT_PRIMARY };
    let stroke = if active {
        Stroke::new(1.0, accent)
    } else {
        Stroke::new(1.0, BORDER_SUBTLE)
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(11.5).color(text_color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(6)),
    )
}

fn icon_btn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let text_color = if active { ACCENT_CYAN } else { TEXT_PRIMARY };
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(text_color))
            .fill(BG_SURFACE)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(6)),
    )
}

fn info_row(ui: &mut egui::Ui, key: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(98.0, 16.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(RichText::new(key).size(11.5).color(TEXT_MUTED));
            },
        );
        let display = if val.is_empty() { "-" } else { val };
        ui.label(
            RichText::new(display)
                .monospace()
                .size(11.5)
                .color(TEXT_PRIMARY),
        );
    });
}

fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| {
            let low = s.to_ascii_lowercase();
            MEDIA_EXTENSIONS.contains(&low.as_str())
        })
        .unwrap_or(false)
}

fn is_subtitle_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| {
            let low = s.to_ascii_lowercase();
            SUBTITLE_EXTENSIONS.contains(&low.as_str())
        })
        .unwrap_or(false)
}

pub fn format_time_compact(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{:02}:{:02}:{:02}", h, m, s)
    } else {
        format!("{:02}:{:02}", m, s)
    }
}

pub fn format_time_ms(secs: f64) -> String {
    let clamped = secs.max(0.0);
    let total_ms = (clamped * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let h = total_s / 3600;
    let m = (total_s % 3600) / 60;
    let s = total_s % 60;
    format!("{:02}:{:02}:{:02}.{:03}", h, m, s, ms)
}

pub fn format_bitrate(bps: f64) -> String {
    if bps <= 0.0 {
        "-".to_string()
    } else if bps >= 1_000_000.0 {
        format!("{:.2} Mbps", bps / 1_000_000.0)
    } else {
        format!("{:.0} kbps", bps / 1_000.0)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

fn truncate_text(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
