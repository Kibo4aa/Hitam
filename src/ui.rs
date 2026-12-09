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
    Margin, Order, PaintCallback, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Vec2,
    ViewportCommand, WindowLevel,
};
use eframe::egui_glow;
use eframe::glow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

// ============================================================================
// Adobe After Effects CS6 Classic Dark Graphite Palette
// ============================================================================
const CS6_GUTTER: Color32 = Color32::from_rgb(22, 22, 22); // Deep panel dock seam
const CS6_WELL: Color32 = Color32::from_rgb(28, 28, 28); // Recessed fields / timeline well
const CS6_COMP_BG: Color32 = Color32::from_rgb(16, 16, 16); // Composition matte background
const CS6_HEADER: Color32 = Color32::from_rgb(35, 35, 35); // Menu & tab bar background
const CS6_PANEL: Color32 = Color32::from_rgb(45, 45, 45); // Classic CS6 graphite panel fill
const CS6_PANEL_ALT: Color32 = Color32::from_rgb(40, 40, 40); // Zebra / alternating list row
const CS6_RAISED: Color32 = Color32::from_rgb(64, 64, 64); // Tactile raised button face
const CS6_RAISED_HOVER: Color32 = Color32::from_rgb(76, 76, 76);
const CS6_PRESSED: Color32 = Color32::from_rgb(33, 33, 33); // Pressed / toggled-on button well
const CS6_BEVEL_HI: Color32 = Color32::from_rgb(92, 92, 92); // 1px top catch-light
const CS6_BEVEL_LO: Color32 = Color32::from_rgb(24, 24, 24); // 1px bottom shadow
const CS6_BORDER: Color32 = Color32::from_rgb(28, 28, 28); // Outer dark border
const CS6_LINE_SUBTLE: Color32 = Color32::from_rgb(60, 60, 60);

const CS6_TEXT: Color32 = Color32::from_rgb(214, 214, 214); // Crisp CS6 light gray text
const CS6_TEXT_BRIGHT: Color32 = Color32::from_rgb(238, 238, 238);
const CS6_TEXT_DIM: Color32 = Color32::from_rgb(142, 142, 142);

// Iconic AE CS6 Accents
const AE_BLUE: Color32 = Color32::from_rgb(82, 173, 255); // Classic AE Timecode & CTI blue
const AE_GOLD: Color32 = Color32::from_rgb(232, 158, 46); // Active panel tab / Work Area accent
const AE_CTI_RED: Color32 = Color32::from_rgb(220, 68, 55); // Classic CTI vertical hairline
const AE_FOOTAGE_BAR: Color32 = Color32::from_rgb(74, 108, 138); // Classic steel-blue footage layer bar
const AE_FOOTAGE_BAR_HI: Color32 = Color32::from_rgb(108, 146, 178);
const AE_FOOTAGE_DIM: Color32 = Color32::from_rgb(46, 56, 66);
const AE_WORKAREA_BAR: Color32 = Color32::from_rgb(90, 98, 108);
const AE_WORKAREA_HI: Color32 = Color32::from_rgb(122, 132, 144);
const AE_GREEN: Color32 = Color32::from_rgb(84, 196, 110);
const AE_RED: Color32 = Color32::from_rgb(232, 86, 82);
const AE_PURPLE: Color32 = Color32::from_rgb(154, 144, 238); // Classic AE badge accent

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
    WorkAreaStart,
    WorkAreaEnd,
    WorkAreaSlide {
        grab_offset_secs: i64, // milliseconds offset from trim_start
        span_ms: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightDockTab {
    Project,
    Info,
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

    // Project / Playlist
    playlist: Vec<PathBuf>,
    playlist_index: Option<usize>,
    auto_advance: bool,
    eof_handled_for_current: bool,

    // Docked CS6 Workspace Panels
    show_right_dock: bool,
    right_dock_tab: RightDockTab,
    show_trim_deck: bool,
    show_url_dialog: bool,
    show_shortcuts_dialog: bool,
    url_input: String,
    fullscreen: bool,
    always_on_top: bool,
    cinema_autohide_in_window: bool,

    // Auto-hide tracking (primarily in Fullscreen or optional Cinema Mode)
    last_interaction: Instant,
    last_pointer_pos: Option<Pos2>,
    controls_hovered: bool,
    was_single_click_paused: bool,

    // Work Area / Lossless Trim state
    trim_start: f64,
    trim_end: f64,
    trim_mode: TrimMode,
    trim_include_subs: bool,
    trim_loop_preview: bool,
    timeline_drag: TimelineDrag,

    // OSD toast & window title
    toast: Option<Toast>,
    pending_open: Option<PathBuf>,
    last_window_title: String,
}

impl HitamApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        apply_cs6_theme(&cc.egui_ctx);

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
            show_right_dock: false,
            right_dock_tab: RightDockTab::Project,
            show_trim_deck: true,
            show_url_dialog: false,
            show_shortcuts_dialog: false,
            url_input: String::new(),
            fullscreen: false,
            always_on_top: false,
            cinema_autohide_in_window: false,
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
            .set_title("Import Footage — Buka Video / Audio")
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
            .set_title("Import Footage ke Project")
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
        let out_path = base_dir.join(format!("{}_snap_{}.png", stem, ts));
        match player.take_screenshot(&out_path) {
            Ok(()) => self.show_toast(format!(
                "Snapshot PNG: {}",
                out_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )),
            Err(e) => self.show_toast(format!("Snapshot gagal: {}", e)),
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
            .set_title("Render / Simpan Work Area Trim (Bitrate & Resolusi Asli Terjaga)")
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

        self.show_trim_deck = true;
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
            "Always on Top: ON"
        } else {
            "Always on Top: OFF"
        });
    }

    fn trigger_manual_update_check(&mut self, ctx: &egui::Context) {
        self.update_feedback_handled = false;
        self.update_prompted_tag = None;
        self.show_toast("Memeriksa pembaruan di GitHub...");
        self.updater.check_for_updates(true, ctx.clone());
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
            b_key,
            n_key,
            e_key,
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
            home,
            end,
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
                i.key_pressed(Key::B),
                i.key_pressed(Key::N),
                i.key_pressed(Key::E),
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
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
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
            || b_key
            || n_key
            || e_key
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
            || page_down
            || home
            || end;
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
        if ctrl && e_key {
            self.trigger_trim_export(ctx);
            return;
        }

        if f_key || f11 {
            self.toggle_fullscreen(ctx);
        }
        if esc {
            if self.show_shortcuts_dialog {
                self.show_shortcuts_dialog = false;
            } else if self.fullscreen {
                self.toggle_fullscreen(ctx);
            }
        }
        if p_key {
            if self.show_right_dock && self.right_dock_tab == RightDockTab::Project {
                self.show_right_dock = false;
            } else {
                self.show_right_dock = true;
                self.right_dock_tab = RightDockTab::Project;
            }
        }
        if tab {
            if self.show_right_dock && self.right_dock_tab == RightDockTab::Info {
                self.show_right_dock = false;
            } else {
                self.show_right_dock = true;
                self.right_dock_tab = RightDockTab::Info;
            }
        }
        if t_key && !ctrl {
            self.show_trim_deck = !self.show_trim_deck;
        }
        if f12 {
            self.take_screenshot();
        }

        // Player-dependent shortcuts (including authentic AE CS6 B/N Work Area & PageUp/PageDown frame step!)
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
                if ctrl {
                    player.frame_back_step();
                    toast_msg = Some("Frame -1".to_string());
                } else {
                    let step = if shift { 1.0 } else { 5.0 };
                    player.seek_relative(-step);
                    toast_msg = Some(format!("-{}s", step as i32));
                }
            }
            if right && player.state.is_loaded {
                if ctrl {
                    player.frame_step();
                    toast_msg = Some("Frame +1".to_string());
                } else {
                    let step = if shift { 1.0 } else { 5.0 };
                    player.seek_relative(step);
                    toast_msg = Some(format!("+{}s", step as i32));
                }
            }
            if (comma || page_up) && player.state.is_loaded {
                player.frame_back_step();
                toast_msg = Some("Frame -1".to_string());
            }
            if (period || page_down) && player.state.is_loaded {
                player.frame_step();
                toast_msg = Some("Frame +1".to_string());
            }
            if home && player.state.is_loaded {
                let target = if shift { self.trim_start } else { 0.0 };
                player.seek_absolute(target);
            }
            if end && player.state.is_loaded {
                let target = if shift {
                    self.trim_end
                } else {
                    player.state.duration
                };
                player.seek_absolute(target);
            }
            if up {
                let v = (player.state.volume + 5.0).clamp(0.0, 150.0);
                player.set_volume(v);
                toast_msg = Some(format!("Audio {}%", v.round() as i32));
            }
            if down {
                let v = (player.state.volume - 5.0).clamp(0.0, 150.0);
                player.set_volume(v);
                toast_msg = Some(format!("Audio {}%", v.round() as i32));
            }
            if m {
                player.toggle_mute();
                toast_msg = Some(if player.state.muted {
                    "Audio: Muted".to_string()
                } else {
                    format!("Audio {}%", player.state.volume.round() as i32)
                });
            }
            if open_bracket {
                let sp = ((player.state.speed - 0.25) * 4.0).round() / 4.0;
                player.set_speed(sp.clamp(0.25, 4.0));
                toast_msg = Some(format!("Rate {:.2}x", player.state.speed));
            }
            if close_bracket {
                let sp = ((player.state.speed + 0.25) * 4.0).round() / 4.0;
                player.set_speed(sp.clamp(0.25, 4.0));
                toast_msg = Some(format!("Rate {:.2}x", player.state.speed));
            }
            if backspace {
                player.set_speed(1.0);
                toast_msg = Some("Rate 1.00x".to_string());
            }
            if s_key && player.state.is_loaded {
                player.toggle_sub_visibility();
                toast_msg = Some(if player.state.sub_visible {
                    "Subtitles: ON".to_string()
                } else {
                    "Subtitles: OFF".to_string()
                });
            }
            if z_key && player.state.is_loaded {
                player.set_sub_delay(player.state.sub_delay - 0.1);
                toast_msg = Some(format!("Sub Delay {:+.1}s", player.state.sub_delay));
            }
            if x_key && player.state.is_loaded {
                player.set_sub_delay(player.state.sub_delay + 0.1);
                toast_msg = Some(format!("Sub Delay {:+.1}s", player.state.sub_delay));
            }
            if r_key && player.state.is_loaded {
                player.rotate_video_cw();
                toast_msg = Some(format!("Rotation {}°", player.state.video_rotate));
            }
            // Classic After Effects CS6 Work Area In (B / I) & Out (N / O)
            if (b_key || i_key) && !ctrl && player.state.is_loaded {
                self.show_trim_deck = true;
                let dur = player.state.duration;
                let pos = player.state.time_pos;
                self.trim_start = pos.clamp(0.0, dur);
                if self.trim_end <= self.trim_start + 0.05 {
                    self.trim_end = dur;
                }
                toast_msg = Some(format!(
                    "Work Area Start [B]: {}",
                    format_time_ms(self.trim_start)
                ));
            }
            if (n_key || o_key) && !ctrl && player.state.is_loaded {
                self.show_trim_deck = true;
                let dur = player.state.duration;
                let pos = player.state.time_pos;
                self.trim_end = pos.clamp(0.0, dur);
                if self.trim_start >= self.trim_end {
                    self.trim_start = 0.0;
                }
                toast_msg = Some(format!(
                    "Work Area End [N]: {}",
                    format_time_ms(self.trim_end)
                ));
            }
            if l_key && player.state.is_loaded {
                self.trim_loop_preview = !self.trim_loop_preview;
                if self.trim_loop_preview {
                    player.seek_absolute(self.trim_start);
                    player.set_pause(false);
                }
                toast_msg = Some(if self.trim_loop_preview {
                    "Loop Work Area: ON".to_string()
                } else {
                    "Loop Work Area: OFF".to_string()
                });
            }
        }

        if let Some(msg) = toast_msg {
            self.show_toast(msg);
        }
    }

    // ========================================================================
    // 1. Classic AE CS6 Menu Bar + Beveled Tool Strip
    // ========================================================================
    fn draw_cs6_menu_and_toolbar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let state = self
            .player
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();

        // A. Classic 24px Menu Bar (File · Video · Trim · View · Help)
        let menu_resp = egui::Panel::top("cs6_menu_bar")
            .exact_size(24.0)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_HEADER)
                    .inner_margin(Margin::symmetric(8, 2))
                    .stroke(Stroke::new(1.0, CS6_BORDER)),
            )
            .show(ui, |ui| {
                ui.visuals_mut().button_frame = false;
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    // Classic AE-style square mini badge
                    let (badge_rect, _) =
                        ui.allocate_exact_size(Vec2::new(18.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(
                        badge_rect,
                        CornerRadius::same(2),
                        Color32::from_rgb(36, 30, 58),
                    );
                    ui.painter().rect_stroke(
                        badge_rect,
                        CornerRadius::same(2),
                        Stroke::new(1.0, AE_PURPLE),
                        StrokeKind::Inside,
                    );
                    ui.painter().text(
                        badge_rect.center(),
                        Align2::CENTER_CENTER,
                        "Ht",
                        FontId::proportional(10.0),
                        AE_PURPLE,
                    );

                    // File Menu
                    ui.menu_button(RichText::new("File").size(11.5).color(CS6_TEXT), |ui| {
                        if ui.button("Import Footage / Buka File...   Ctrl+O").clicked() {
                            self.open_file_dialog();
                            ui.close();
                        }
                        if ui.button("Buka Stream URL...   Ctrl+U").clicked() {
                            self.show_url_dialog = true;
                            ui.close();
                        }
                        ui.separator();
                        ui.add_enabled_ui(state.is_loaded, |ui| {
                            if ui.button("Muat Subtitle Eksternal...").clicked() {
                                self.open_external_subtitle_dialog();
                                ui.close();
                            }
                            if ui.button("Save Frame Snapshot (PNG)   F12").clicked() {
                                self.take_screenshot();
                                ui.close();
                            }
                            if ui.button("Export Lossless Trim...   Ctrl+E").clicked() {
                                self.trigger_trim_export(ctx);
                                ui.close();
                            }
                        });
                        if let Some(ref src) = state.source_path {
                            ui.separator();
                            if ui.button("Reveal Footage in Explorer").clicked() {
                                reveal_in_explorer(src);
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("Exit").clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    });

                    // Composition / Video Menu
                    ui.menu_button(RichText::new("Footage").size(11.5).color(CS6_TEXT), |ui| {
                        ui.add_enabled_ui(state.is_loaded, |ui| {
                            if ui.button("Play / Pause   Space").clicked() {
                                if let Some(p) = self.player.as_mut() {
                                    p.toggle_pause();
                                }
                                ui.close();
                            }
                            if ui.button("Step Back 1 Frame   , / PgUp").clicked() {
                                if let Some(p) = self.player.as_mut() {
                                    p.frame_back_step();
                                }
                                ui.close();
                            }
                            if ui.button("Step Forward 1 Frame   . / PgDn").clicked() {
                                if let Some(p) = self.player.as_mut() {
                                    p.frame_step();
                                }
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(format!("Rotate 90° CW ({}°)   R", state.video_rotate))
                                .clicked()
                            {
                                if let Some(p) = self.player.as_mut() {
                                    p.rotate_video_cw();
                                }
                                ui.close();
                            }
                            if ui
                                .button(if state.hwdec_enabled {
                                    "✓ GPU Hardware Decode (ON)"
                                } else {
                                    "  GPU Hardware Decode (OFF)"
                                })
                                .clicked()
                            {
                                if let Some(p) = self.player.as_mut() {
                                    p.toggle_hwdec();
                                }
                                ui.close();
                            }
                        });
                    });

                    // Work Area / Trim Menu
                    ui.menu_button(RichText::new("Work Area").size(11.5).color(CS6_TEXT), |ui| {
                        if ui
                            .button(if self.show_trim_deck {
                                "✓ Tampilkan Panel Lossless Trim   T"
                            } else {
                                "  Tampilkan Panel Lossless Trim   T"
                            })
                            .clicked()
                        {
                            self.show_trim_deck = !self.show_trim_deck;
                            ui.close();
                        }
                        ui.separator();
                        ui.add_enabled_ui(state.is_loaded, |ui| {
                            if ui.button("Set Work Area Start (In)   B / I").clicked() {
                                self.trim_start = state.time_pos.clamp(0.0, state.duration);
                                if self.trim_end <= self.trim_start + 0.05 {
                                    self.trim_end = state.duration;
                                }
                                self.show_trim_deck = true;
                                ui.close();
                            }
                            if ui.button("Set Work Area End (Out)   N / O").clicked() {
                                self.trim_end = state.time_pos.clamp(0.0, state.duration);
                                if self.trim_start >= self.trim_end {
                                    self.trim_start = 0.0;
                                }
                                self.show_trim_deck = true;
                                ui.close();
                            }
                            if ui
                                .button(if self.trim_loop_preview {
                                    "✓ Loop Work Area Preview   L"
                                } else {
                                    "  Loop Work Area Preview   L"
                                })
                                .clicked()
                            {
                                self.trim_loop_preview = !self.trim_loop_preview;
                                if self.trim_loop_preview {
                                    if let Some(p) = self.player.as_mut() {
                                        p.seek_absolute(self.trim_start);
                                        p.set_pause(false);
                                    }
                                }
                                ui.close();
                            }
                            if ui.button("Reset Work Area to Full Comp").clicked() {
                                self.trim_start = 0.0;
                                self.trim_end = state.duration;
                                self.trim_loop_preview = false;
                                ui.close();
                            }
                            ui.separator();
                            if ui.button("Trim Comp to Work Area (Lossless)...   Ctrl+E").clicked() {
                                self.trigger_trim_export(ctx);
                                ui.close();
                            }
                        });
                    });

                    // Window / View Menu
                    ui.menu_button(RichText::new("Window").size(11.5).color(CS6_TEXT), |ui| {
                        let proj_open =
                            self.show_right_dock && self.right_dock_tab == RightDockTab::Project;
                        if ui
                            .button(if proj_open {
                                "✓ Project / Playlist Panel   P"
                            } else {
                                "  Project / Playlist Panel   P"
                            })
                            .clicked()
                        {
                            self.show_right_dock = !proj_open;
                            self.right_dock_tab = RightDockTab::Project;
                            ui.close();
                        }
                        let info_open =
                            self.show_right_dock && self.right_dock_tab == RightDockTab::Info;
                        if ui
                            .button(if info_open {
                                "✓ Info & Specs Panel   Tab"
                            } else {
                                "  Info & Specs Panel   Tab"
                            })
                            .clicked()
                        {
                            self.show_right_dock = !info_open;
                            self.right_dock_tab = RightDockTab::Info;
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .button(if self.cinema_autohide_in_window {
                                "✓ Auto-Hide Panels saat Play"
                            } else {
                                "  Auto-Hide Panels saat Play"
                            })
                            .clicked()
                        {
                            self.cinema_autohide_in_window = !self.cinema_autohide_in_window;
                            ui.close();
                        }
                        if ui
                            .button(if self.always_on_top {
                                "✓ Always on Top   Ctrl+T"
                            } else {
                                "  Always on Top   Ctrl+T"
                            })
                            .clicked()
                        {
                            self.toggle_always_on_top(ctx);
                            ui.close();
                        }
                        if ui.button("Toggle Fullscreen   F / F11").clicked() {
                            self.toggle_fullscreen(ctx);
                            ui.close();
                        }
                    });

                    // Help Menu (GitHub Auto-Update)
                    ui.menu_button(RichText::new("Help").size(11.5).color(CS6_TEXT), |ui| {
                        if ui.button("Daftar Pintasan Keyboard").clicked() {
                            self.show_shortcuts_dialog = true;
                            ui.close();
                        }
                        ui.separator();
                        let busy = self.updater.is_busy();
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui
                                .button(format!("Cek Pembaruan GitHub (v{})", CURRENT_VERSION))
                                .clicked()
                            {
                                self.trigger_manual_update_check(ctx);
                                ui.close();
                            }
                        });
                        if ui.button("Buka GitHub (Kibo4aa/Hitam)").clicked() {
                            open_url_in_browser(&releases_page_url());
                            ui.close();
                        }
                    });

                    // Right side of menu bar: Workspace label + Version + Update badge
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("Hitam CS6 · v{}", CURRENT_VERSION))
                                .size(10.5)
                                .monospace()
                                .color(CS6_TEXT_DIM),
                        );

                        match self.updater.current_state() {
                            UpdateState::UpdateAvailable(rel) => {
                                if cs6_button(
                                    ui,
                                    &format!("⬆ Update v{}", rel.version),
                                    true,
                                    AE_GREEN,
                                )
                                .on_hover_text("Pembaruan baru tersedia di GitHub!")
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
                                if cs6_button(ui, &format!("⬇ Update {}%", pct), true, AE_GOLD)
                                    .clicked()
                                {
                                    self.show_update_dialog = true;
                                }
                            }
                            UpdateState::ReadyToInstall { .. } => {
                                if cs6_button(ui, "✓ Pasang Update", true, AE_GREEN).clicked() {
                                    self.show_update_dialog = true;
                                }
                            }
                            _ => {}
                        }
                    });
                });
            });

        // B. Classic 30px Beveled CS6 Tool Strip
        let tool_resp = egui::Panel::top("cs6_tool_strip")
            .exact_size(30.0)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_PANEL)
                    .inner_margin(Margin::symmetric(8, 3)),
            )
            .show(ui, |ui| {
                // Draw subtle 1px CS6 top highlight & bottom seam
                let r = ui.max_rect();
                ui.painter().hline(
                    r.x_range(),
                    r.top(),
                    Stroke::new(1.0, CS6_LINE_SUBTLE),
                );
                ui.painter().hline(
                    r.x_range(),
                    r.bottom(),
                    Stroke::new(1.0, CS6_GUTTER),
                );

                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    if cs6_button(ui, "Open", false, AE_BLUE)
                        .on_hover_text("Import Footage / Buka File (Ctrl+O)")
                        .clicked()
                    {
                        self.open_file_dialog();
                    }
                    if cs6_button(ui, "URL", self.show_url_dialog, AE_BLUE)
                        .on_hover_text("Buka Stream URL (Ctrl+U)")
                        .clicked()
                    {
                        self.show_url_dialog = !self.show_url_dialog;
                    }

                    cs6_vsep(ui);

                    if cs6_button(ui, "✂ Trim Deck", self.show_trim_deck, AE_GOLD)
                        .on_hover_text("Buka/Tutup Panel Work Area & Lossless Trim (T)")
                        .clicked()
                    {
                        self.show_trim_deck = !self.show_trim_deck;
                    }

                    ui.add_enabled_ui(state.is_loaded, |ui| {
                        if cs6_button(ui, "Snap", false, AE_BLUE)
                            .on_hover_text("Simpan Frame PNG Lossless (F12)")
                            .clicked()
                        {
                            self.take_screenshot();
                        }
                        if cs6_button(ui, "90°", state.video_rotate != 0, AE_BLUE)
                            .on_hover_text("Putar Video 90° (R)")
                            .clicked()
                        {
                            if let Some(p) = self.player.as_mut() {
                                p.rotate_video_cw();
                            }
                        }
                    });

                    cs6_vsep(ui);

                    // Classic sunken footage summary box in tool strip
                    if state.is_loaded {
                        let info = &state.media_info;
                        let bps = info.overall_bitrate_bps(state.duration);
                        let mut summary = format!(
                            "{}  |  {:.2} fps  |  {}",
                            info.resolution_label(),
                            info.fps,
                            if info.video_codec.is_empty() {
                                "-"
                            } else {
                                &info.video_codec
                            }
                        );
                        if bps > 10_000.0 {
                            summary.push_str(&format!("  |  {}", format_bitrate(bps)));
                        }
                        if !info.hwdec_current.is_empty() && info.hwdec_current != "no" {
                            summary.push_str(&format!("  |  HW:{}", info.hwdec_current));
                        }
                        Frame::NONE
                            .fill(CS6_WELL)
                            .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                            .corner_radius(CornerRadius::same(2))
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(summary)
                                        .monospace()
                                        .size(10.5)
                                        .color(CS6_TEXT),
                                );
                            });
                    } else {
                        ui.label(
                            RichText::new("Workspace: Standard (Lossless Trim)")
                                .size(11.0)
                                .color(CS6_TEXT_DIM),
                        );
                    }

                    // Right side: Workspace panel dock toggles
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if cs6_button(ui, "FS", self.fullscreen, AE_BLUE)
                            .on_hover_text("Fullscreen (F / F11)")
                            .clicked()
                        {
                            self.toggle_fullscreen(ctx);
                        }
                        if cs6_button(ui, "Pin", self.always_on_top, AE_GOLD)
                            .on_hover_text("Always on Top (Ctrl+T)")
                            .clicked()
                        {
                            self.toggle_always_on_top(ctx);
                        }

                        cs6_vsep(ui);

                        let info_active =
                            self.show_right_dock && self.right_dock_tab == RightDockTab::Info;
                        if cs6_button(ui, "Info", info_active, AE_GOLD)
                            .on_hover_text("Panel Info Codec & Bitrate (Tab)")
                            .clicked()
                        {
                            if info_active {
                                self.show_right_dock = false;
                            } else {
                                self.show_right_dock = true;
                                self.right_dock_tab = RightDockTab::Info;
                            }
                        }

                        let proj_active =
                            self.show_right_dock && self.right_dock_tab == RightDockTab::Project;
                        let proj_label = if self.playlist.is_empty() {
                            "Project".to_string()
                        } else {
                            format!("Project ({})", self.playlist.len())
                        };
                        if cs6_button(ui, &proj_label, proj_active, AE_GOLD)
                            .on_hover_text("Panel Project / Playlist (P)")
                            .clicked()
                        {
                            if proj_active {
                                self.show_right_dock = false;
                            } else {
                                self.show_right_dock = true;
                                self.right_dock_tab = RightDockTab::Project;
                            }
                        }
                    });
                });
            });

        if menu_resp.response.hovered() || tool_resp.response.hovered() {
            self.controls_hovered = true;
        }
    }

    // ========================================================================
    // 2. Right Docked Panel: [ Project | Info ] (Classic AE CS6 Tabbed Panel)
    // ========================================================================
    fn draw_right_dock(&mut self, ui: &mut egui::Ui) {
        let mut clicked_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;
        let mut add_more = false;
        let mut clear_all = false;

        let panel_resp = egui::Panel::right("cs6_right_dock")
            .resizable(true)
            .default_size(275.0)
            .min_size(210.0)
            .max_size(440.0)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_PANEL)
                    .inner_margin(Margin {
                        left: 2,
                        right: 0,
                        top: 0,
                        bottom: 0,
                    })
                    .stroke(Stroke::new(1.0, CS6_GUTTER)),
            )
            .show(ui, |ui| {
                // CS6 Tab Bar Header
                Frame::NONE
                    .fill(CS6_HEADER)
                    .inner_margin(Margin::symmetric(4, 0))
                    .show(ui, |ui| {
                        ui.set_height(24.0);
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            if cs6_dock_tab(
                                ui,
                                &format!("Project ({})", self.playlist.len()),
                                self.right_dock_tab == RightDockTab::Project,
                            )
                            .clicked()
                            {
                                self.right_dock_tab = RightDockTab::Project;
                            }
                            if cs6_dock_tab(
                                ui,
                                "Info",
                                self.right_dock_tab == RightDockTab::Info,
                            )
                            .clicked()
                            {
                                self.right_dock_tab = RightDockTab::Info;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("×").size(12.0).color(CS6_TEXT_DIM),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("Tutup Panel")
                                    .clicked()
                                {
                                    self.show_right_dock = false;
                                }
                            });
                        });
                    });

                Frame::NONE
                    .fill(CS6_PANEL)
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| match self.right_dock_tab {
                        RightDockTab::Project => {
                            ui.horizontal(|ui| {
                                if cs6_button(ui, "+ Import", false, AE_BLUE).clicked() {
                                    add_more = true;
                                }
                                if cs6_button(ui, "Clear", false, AE_RED).clicked() {
                                    clear_all = true;
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.checkbox(&mut self.auto_advance, "Auto Next");
                                });
                            });
                            ui.add_space(5.0);

                            // Classic CS6 column header strip
                            Frame::NONE
                                .fill(CS6_HEADER)
                                .stroke(Stroke::new(1.0, CS6_BORDER))
                                .inner_margin(Margin::symmetric(6, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("#   Name")
                                                .size(10.5)
                                                .strong()
                                                .color(CS6_TEXT_DIM),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new("Type")
                                                        .size(10.5)
                                                        .strong()
                                                        .color(CS6_TEXT_DIM),
                                                );
                                            },
                                        );
                                    });
                                });

                            // Sunken project footage well with zebra rows
                            Frame::NONE
                                .fill(CS6_WELL)
                                .stroke(Stroke::new(1.0, CS6_BORDER))
                                .show(ui, |ui| {
                                    if self.playlist.is_empty() {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(ui.available_width(), 120.0),
                                            Layout::centered_and_justified(
                                                egui::Direction::TopDown,
                                            ),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(
                                                        "Project kosong.\nDrop footage / folder\natau klik + Import.",
                                                    )
                                                    .size(11.0)
                                                    .color(CS6_TEXT_DIM),
                                                );
                                            },
                                        );
                                    } else {
                                        egui::ScrollArea::vertical()
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| {
                                                ui.spacing_mut().item_spacing.y = 0.0;
                                                for (idx, path) in self.playlist.iter().enumerate()
                                                {
                                                    let is_active =
                                                        self.playlist_index == Some(idx);
                                                    let name = path
                                                        .file_name()
                                                        .map(|n| n.to_string_lossy().into_owned())
                                                        .unwrap_or_else(|| {
                                                            path.display().to_string()
                                                        });
                                                    let ext = path
                                                        .extension()
                                                        .and_then(|e| e.to_str())
                                                        .unwrap_or("")
                                                        .to_ascii_uppercase();

                                                    let row_bg = if is_active {
                                                        Color32::from_rgb(50, 72, 94)
                                                    } else if idx % 2 == 0 {
                                                        CS6_WELL
                                                    } else {
                                                        CS6_PANEL_ALT
                                                    };

                                                    Frame::NONE
                                                        .fill(row_bg)
                                                        .inner_margin(Margin::symmetric(5, 3))
                                                        .show(ui, |ui| {
                                                            ui.horizontal(|ui| {
                                                                let text_col = if is_active {
                                                                    CS6_TEXT_BRIGHT
                                                                } else {
                                                                    CS6_TEXT
                                                                };
                                                                let label = format!(
                                                                    "{:>2}  {}",
                                                                    idx + 1,
                                                                    truncate_text(&name, 22)
                                                                );
                                                                let resp = ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            RichText::new(label)
                                                                                .size(11.0)
                                                                                .color(text_col),
                                                                        )
                                                                        .frame(false),
                                                                    )
                                                                    .on_hover_text(&name);
                                                                if resp.clicked() {
                                                                    clicked_idx = Some(idx);
                                                                }

                                                                ui.with_layout(
                                                                    Layout::right_to_left(
                                                                        Align::Center,
                                                                    ),
                                                                    |ui| {
                                                                        if ui
                                                                            .add(
                                                                                egui::Button::new(
                                                                                    RichText::new(
                                                                                        "×",
                                                                                    )
                                                                                    .size(11.0)
                                                                                    .color(
                                                                                        CS6_TEXT_DIM,
                                                                                    ),
                                                                                )
                                                                                .frame(false),
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            remove_idx = Some(idx);
                                                                        }
                                                                        ui.label(
                                                                            RichText::new(ext)
                                                                                .monospace()
                                                                                .size(9.5)
                                                                                .color(if is_active {
                                                                                    AE_BLUE
                                                                                } else {
                                                                                    CS6_TEXT_DIM
                                                                                }),
                                                                        );
                                                                    },
                                                                );
                                                            });
                                                        });
                                                }
                                            });
                                    }
                                });
                        }
                        RightDockTab::Info => {
                            if let Some(player) = self.player.as_ref() {
                                let st = &player.state;
                                let info = &st.media_info;

                                egui::ScrollArea::vertical()
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        cs6_section_header(ui, "COMPOSITION / FOOTAGE");
                                        cs6_info_row(ui, "Name", &truncate_text(&st.title, 28));
                                        cs6_info_row(ui, "Format", &info.file_format);
                                        cs6_info_row(
                                            ui,
                                            "File Size",
                                            &format_bytes(info.file_size.max(0) as u64),
                                        );
                                        cs6_info_row(
                                            ui,
                                            "Duration",
                                            &format_time_ms(st.duration),
                                        );

                                        ui.add_space(6.0);
                                        cs6_section_header(ui, "VIDEO STREAM");
                                        cs6_info_row(ui, "Resolution", &info.resolution_label());
                                        cs6_info_row(
                                            ui,
                                            "Frame Rate",
                                            &format!("{:.3} fps", info.fps),
                                        );
                                        cs6_info_row(ui, "Codec", &info.video_codec);
                                        cs6_info_row(ui, "Pixel Fmt", &info.pixel_format);
                                        cs6_info_row(ui, "Color", &info.color_primaries);
                                        cs6_info_row(
                                            ui,
                                            "Video Rate",
                                            &format_bitrate(info.video_bitrate_bps),
                                        );
                                        cs6_info_row(
                                            ui,
                                            "Total Rate",
                                            &format_bitrate(info.overall_bitrate_bps(st.duration)),
                                        );
                                        cs6_info_row(ui, "HW Decode", &info.hwdec_current);

                                        ui.add_space(6.0);
                                        cs6_section_header(ui, "AUDIO STREAM");
                                        cs6_info_row(ui, "Codec", &info.audio_codec);
                                        cs6_info_row(
                                            ui,
                                            "Channels",
                                            &format!("{} ch", info.audio_channels),
                                        );
                                        cs6_info_row(
                                            ui,
                                            "Sample Rate",
                                            &format!("{} Hz", info.audio_sample_rate),
                                        );
                                        cs6_info_row(
                                            ui,
                                            "Audio Rate",
                                            &format_bitrate(info.audio_bitrate_bps),
                                        );

                                        ui.add_space(6.0);
                                        cs6_section_header(ui, "ENGINE");
                                        cs6_info_row(ui, "Version", &format!("v{}", CURRENT_VERSION));
                                        cs6_info_row(
                                            ui,
                                            "libmpv",
                                            &truncate_text(&st.mpv_dll_path, 26),
                                        );
                                        let ff = self
                                            .trimmer
                                            .ffmpeg_path
                                            .as_ref()
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_else(|| "Not Found".to_string());
                                        cs6_info_row(ui, "FFmpeg", &truncate_text(&ff, 26));
                                    });
                            }
                        }
                    });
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

    // ========================================================================
    // 3. Bottom Docked Panel: [ Timeline — CTI, Work Area & Lossless Trim ]
    // ========================================================================
    fn draw_timeline_dock(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let state = self
            .player
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();

        let panel_resp = egui::Panel::bottom("cs6_timeline_dock")
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_PANEL)
                    .stroke(Stroke::new(1.0, CS6_GUTTER)),
            )
            .show(ui, |ui| {
                // Timeline Panel Tab Header Bar
                Frame::NONE
                    .fill(CS6_HEADER)
                    .inner_margin(Margin::symmetric(6, 0))
                    .show(ui, |ui| {
                        ui.set_height(24.0);
                        ui.horizontal_centered(|ui| {
                            let tab_name = if state.is_loaded {
                                format!("Timeline: {}", truncate_text(&state.title, 34))
                            } else {
                                "Timeline: (No Footage)".to_string()
                            };
                            let _ = cs6_dock_tab(ui, &tab_name, true);

                            ui.add_space(8.0);
                            if state.is_loaded {
                                let clip_dur = (self.trim_end - self.trim_start).max(0.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Work Area: {} — {}  (Dur: {})",
                                        format_time_ms(self.trim_start),
                                        format_time_ms(self.trim_end),
                                        format_time_ms(clip_dur)
                                    ))
                                    .monospace()
                                    .size(10.5)
                                    .color(AE_GOLD),
                                );
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Audio / Sub / Speed quick switches right inside timeline header
                                self.draw_track_and_speed_controls(ui, &state);
                            });
                        });
                    });

                // Main Split Body: Left AE Timecode & Transport Column | Right Ruler + Work Area + Footage Bar
                Frame::NONE
                    .fill(CS6_PANEL)
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // LEFT COLUMN: Classic AE CS6 Blue Timecode LCD + Beveled Transport
                            ui.allocate_ui_with_layout(
                                Vec2::new(252.0, 68.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    self.draw_ae_timecode_and_transport(ui, &state);
                                },
                            );

                            // Vertical CS6 Panel Seam
                            let seam_h = 68.0;
                            let (seam_rect, _) =
                                ui.allocate_exact_size(Vec2::new(4.0, seam_h), Sense::hover());
                            ui.painter().vline(
                                seam_rect.center().x,
                                seam_rect.y_range(),
                                Stroke::new(1.0, CS6_GUTTER),
                            );
                            ui.painter().vline(
                                seam_rect.center().x + 1.0,
                                seam_rect.y_range(),
                                Stroke::new(1.0, CS6_LINE_SUBTLE),
                            );

                            // RIGHT COLUMN: AE CS6 Ruler + Work Area Bar + Steel-Blue Footage Track + CTI
                            self.draw_ae_timeline_canvas(ui, &state);
                        });

                        // Optional Lossless Trim / Render Deck right underneath
                        if self.show_trim_deck {
                            ui.add_space(6.0);
                            self.draw_cs6_trim_deck(ui, ctx, &state);
                        }
                    });
            });

        if panel_resp.response.hovered() {
            self.controls_hovered = true;
        }
    }

    fn draw_ae_timecode_and_transport(
        &mut self,
        ui: &mut egui::Ui,
        state: &crate::player::PlayerState,
    ) {
        let mut action_prev = false;
        let mut action_next = false;
        let mut action_toggle_pause = false;
        let mut action_frame_back = false;
        let mut action_frame_fwd = false;
        let mut action_toggle_mute = false;
        let mut action_volume: Option<f64> = None;

        // Top row: Iconic AE CS6 Blue Timecode LCD + Frame counter
        ui.horizontal(|ui| {
            Frame::NONE
                .fill(CS6_WELL)
                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                .corner_radius(CornerRadius::same(2))
                .inner_margin(Margin::symmetric(7, 3))
                .show(ui, |ui| {
                    let tc = if state.is_loaded {
                        format_time_ms(state.time_pos)
                    } else {
                        "00:00:00.000".to_string()
                    };
                    ui.label(
                        RichText::new(tc)
                            .monospace()
                            .strong()
                            .size(14.5)
                            .color(AE_BLUE),
                    );
                });

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let fps = if state.media_info.fps > 0.5 {
                    state.media_info.fps
                } else {
                    30.0
                };
                let frame_num = (state.time_pos * fps).round() as u64;
                ui.label(
                    RichText::new(format!("/ {}", format_time_compact(state.duration)))
                        .monospace()
                        .size(10.0)
                        .color(CS6_TEXT_DIM),
                );
                ui.label(
                    RichText::new(format!("F:{} ({:.2}fps)", frame_num, fps))
                        .monospace()
                        .size(9.5)
                        .color(CS6_TEXT_DIM),
                );
            });
        });

        ui.add_space(5.0);

        // Bottom row: Classic CS6 Beveled Transport Deck + Volume
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let has_prev = self.playlist_index.is_some_and(|i| i > 0);
            let has_next = self
                .playlist_index
                .is_some_and(|i| i + 1 < self.playlist.len());

            ui.add_enabled_ui(has_prev, |ui| {
                if cs6_button(ui, "|<", false, AE_BLUE)
                    .on_hover_text("Footage Sebelumnya")
                    .clicked()
                {
                    action_prev = true;
                }
            });
            ui.add_enabled_ui(state.is_loaded, |ui| {
                if cs6_button(ui, "<f", false, AE_BLUE)
                    .on_hover_text("Mundur 1 Frame (, / PgUp)")
                    .clicked()
                {
                    action_frame_back = true;
                }
                let play_lbl = if state.paused || !state.is_loaded {
                    " ▶ "
                } else {
                    " ⏸ "
                };
                if cs6_button(ui, play_lbl, state.is_loaded && !state.paused, AE_BLUE)
                    .on_hover_text("Play / Pause (Space)")
                    .clicked()
                {
                    action_toggle_pause = true;
                }
                if cs6_button(ui, "f>", false, AE_BLUE)
                    .on_hover_text("Maju 1 Frame (. / PgDn)")
                    .clicked()
                {
                    action_frame_fwd = true;
                }
            });
            ui.add_enabled_ui(has_next, |ui| {
                if cs6_button(ui, ">|", false, AE_BLUE)
                    .on_hover_text("Footage Berikutnya")
                    .clicked()
                {
                    action_next = true;
                }
            });

            ui.add_space(4.0);

            let mute_lbl = if state.muted || state.volume <= 0.1 {
                "M"
            } else {
                "♪"
            };
            if cs6_button(ui, mute_lbl, state.muted, AE_RED)
                .on_hover_text(format!("Mute/Unmute (M) · {}%", state.volume.round() as i32))
                .clicked()
            {
                action_toggle_mute = true;
            }

            let mut vol = state.volume as f32;
            ui.spacing_mut().slider_width = 58.0;
            if ui
                .add(
                    egui::Slider::new(&mut vol, 0.0..=150.0)
                        .show_value(false)
                        .trailing_fill(true),
                )
                .on_hover_text(format!("Volume: {}%", state.volume.round() as i32))
                .changed()
            {
                action_volume = Some(vol as f64);
            }
        });

        if action_prev {
            self.play_prev();
        }
        if action_next {
            self.play_next();
        }
        if let Some(p) = self.player.as_mut() {
            if action_toggle_pause {
                p.toggle_pause();
            }
            if action_frame_back {
                p.frame_back_step();
            }
            if action_frame_fwd {
                p.frame_step();
            }
            if action_toggle_mute {
                p.toggle_mute();
            }
            if let Some(v) = action_volume {
                p.set_volume(v);
            }
        }
    }

    fn draw_track_and_speed_controls(
        &mut self,
        ui: &mut egui::Ui,
        state: &crate::player::PlayerState,
    ) {
        let mut action_speed: Option<f64> = None;
        let mut action_audio: Option<Option<i64>> = None;
        let mut action_sub: Option<Option<i64>> = None;
        let mut action_load_sub = false;
        let mut action_sub_delay: Option<f64> = None;

        // Subtitle track menu
        let sub_tracks: Vec<_> = state
            .tracks
            .iter()
            .filter(|t| t.track_type == "sub")
            .collect();
        let active_sub = sub_tracks.iter().find(|t| t.selected && state.sub_visible);
        ui.menu_button(
            RichText::new(if active_sub.is_some() { "SUB ●" } else { "SUB" })
                .size(10.5)
                .monospace()
                .color(if active_sub.is_some() {
                    AE_BLUE
                } else {
                    CS6_TEXT_DIM
                }),
            |ui| {
                ui.label(RichText::new("Subtitles").strong().size(11.0));
                ui.separator();
                if ui
                    .selectable_label(active_sub.is_none(), "Off")
                    .clicked()
                {
                    action_sub = Some(None);
                    ui.close();
                }
                for t in &sub_tracks {
                    if ui
                        .selectable_label(t.selected && state.sub_visible, t.display_label())
                        .clicked()
                    {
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
                        RichText::new(format!("Delay: {:+.1}s", state.sub_delay)).size(10.5),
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
            RichText::new(format!("AUD({})", audio_tracks.len()))
                .size(10.5)
                .monospace()
                .color(CS6_TEXT),
            |ui| {
                ui.label(RichText::new("Audio Tracks").strong().size(11.0));
                ui.separator();
                if ui
                    .selectable_label(audio_tracks.iter().all(|t| !t.selected), "Mute / Off")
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

        // Speed selector
        ui.menu_button(
            RichText::new(format!("{:.2}x", state.speed))
                .monospace()
                .size(10.5)
                .color(if (state.speed - 1.0).abs() > 0.01 {
                    AE_GOLD
                } else {
                    CS6_TEXT
                }),
            |ui| {
                ui.label(RichText::new("Playback Rate").strong().size(11.0));
                ui.separator();
                for &sp in &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0] {
                    if ui
                        .selectable_label((state.speed - sp).abs() < 0.01, format!("{:.2}x", sp))
                        .clicked()
                    {
                        action_speed = Some(sp);
                        ui.close();
                    }
                }
            },
        );

        if action_load_sub {
            self.open_external_subtitle_dialog();
        }
        if let Some(p) = self.player.as_mut() {
            if let Some(sp) = action_speed {
                p.set_speed(sp);
            }
            if let Some(aid) = action_audio {
                p.set_audio_track(aid);
            }
            if let Some(sid) = action_sub {
                p.set_sub_track(sid);
            }
            if let Some(delay) = action_sub_delay {
                p.set_sub_delay(delay);
            }
        }
    }

    /// Authentic Adobe After Effects CS6 Timeline:
    /// - Row 1 (22px): Time Ruler with ticks & timestamps
    /// - Row 2 (16px): Draggable Work Area Bracket Bar (In [B], Slide middle, Out [N])
    /// - Row 3 (26px): Steel-Blue Footage Layer Bar (dimmed outside Work Area)
    /// - Overlay: Classic AE CS6 Current Time Indicator (CTI) shield + vertical red needle
    fn draw_ae_timeline_canvas(
        &mut self,
        ui: &mut egui::Ui,
        state: &crate::player::PlayerState,
    ) {
        let total_h = 68.0;
        let avail_w = ui.available_width().max(120.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(avail_w, total_h), Sense::click_and_drag());
        let painter = ui.painter_at(rect);

        // Sunken timeline well background + crisp dark border
        painter.rect_filled(rect, CornerRadius::same(2), CS6_WELL);
        painter.rect_stroke(
            rect,
            CornerRadius::same(2),
            Stroke::new(1.0, CS6_BEVEL_LO),
            StrokeKind::Inside,
        );

        let pad_x = 10.0;
        let inner_left = rect.left() + pad_x;
        let inner_right = rect.right() - pad_x;
        let inner_w = (inner_right - inner_left).max(1.0);

        let ruler_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 1.0, rect.top() + 23.0),
        );
        let workarea_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, ruler_rect.bottom()),
            Pos2::new(rect.right() - 1.0, ruler_rect.bottom() + 17.0),
        );
        let layer_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, workarea_rect.bottom() + 1.0),
            Pos2::new(rect.right() - 1.0, rect.bottom() - 1.0),
        );

        // Ruler background
        painter.rect_filled(ruler_rect, CornerRadius::ZERO, Color32::from_rgb(38, 38, 38));
        painter.hline(
            ruler_rect.x_range(),
            ruler_rect.bottom(),
            Stroke::new(1.0, CS6_GUTTER),
        );

        // Work Area trough
        painter.rect_filled(workarea_rect, CornerRadius::ZERO, Color32::from_rgb(26, 26, 26));
        painter.hline(
            workarea_rect.x_range(),
            workarea_rect.bottom(),
            Stroke::new(1.0, CS6_GUTTER),
        );

        let duration = state.duration;
        if !state.is_loaded || duration <= 0.0 {
            painter.text(
                layer_rect.center(),
                Align2::CENTER_CENTER,
                "Drop video / footage ke jendela ini untuk memulai timeline",
                FontId::proportional(11.0),
                CS6_TEXT_DIM,
            );
            return;
        }

        let time_to_x = |t: f64| -> f32 {
            let frac = (t / duration).clamp(0.0, 1.0) as f32;
            inner_left + frac * inner_w
        };
        let x_to_time = |x: f32| -> f64 {
            let frac = ((x - inner_left) / inner_w).clamp(0.0, 1.0);
            frac as f64 * duration
        };

        // 1. Draw Time Ruler ticks & labels
        let major_step = choose_ruler_step(duration, inner_w);
        let minor_subdivisions = 5;
        let minor_step = major_step / minor_subdivisions as f64;
        let mut t = 0.0;
        let mut tick_idx: u64 = 0;
        while t <= duration + minor_step * 0.25 {
            let x = time_to_x(t.min(duration));
            let is_major = tick_idx % (minor_subdivisions as u64) == 0;
            if is_major {
                painter.vline(
                    x,
                    (ruler_rect.bottom() - 8.0)..=ruler_rect.bottom(),
                    Stroke::new(1.0, Color32::from_rgb(130, 130, 130)),
                );
                // Subtle vertical grid line through layer track
                painter.vline(
                    x,
                    layer_rect.top()..=layer_rect.bottom(),
                    Stroke::new(1.0, Color32::from_rgb(36, 36, 36)),
                );
                if x < inner_right - 34.0 {
                    painter.text(
                        Pos2::new(x + 3.0, ruler_rect.top() + 3.0),
                        Align2::LEFT_TOP,
                        format_time_compact(t),
                        FontId::monospace(9.5),
                        CS6_TEXT_DIM,
                    );
                }
            } else {
                painter.vline(
                    x,
                    (ruler_rect.bottom() - 4.0)..=ruler_rect.bottom(),
                    Stroke::new(1.0, Color32::from_rgb(76, 76, 76)),
                );
            }
            t += minor_step;
            tick_idx += 1;
            if tick_idx > 2000 {
                break;
            }
        }

        let wa_start_x = time_to_x(self.trim_start);
        let wa_end_x = time_to_x(self.trim_end).max(wa_start_x + 4.0);
        let cti_x = time_to_x(state.time_pos);

        // 2. Draw Classic AE CS6 Footage Layer Bar (Steel-Blue inside Work Area, Dimmed outside!)
        let clip_full = Rect::from_min_max(
            Pos2::new(inner_left, layer_rect.top() + 4.0),
            Pos2::new(inner_right, layer_rect.bottom() - 4.0),
        );
        // Base dimmed bar (parts outside Work Area)
        painter.rect_filled(clip_full, CornerRadius::same(1), AE_FOOTAGE_DIM);
        painter.rect_stroke(
            clip_full,
            CornerRadius::same(1),
            Stroke::new(1.0, CS6_BEVEL_LO),
            StrokeKind::Inside,
        );

        // Active steel-blue bar inside Work Area [trim_start .. trim_end]
        let clip_active = Rect::from_min_max(
            Pos2::new(wa_start_x.max(clip_full.left()), clip_full.top()),
            Pos2::new(wa_end_x.min(clip_full.right()), clip_full.bottom()),
        );
        if clip_active.width() > 2.0 {
            painter.rect_filled(clip_active, CornerRadius::same(1), AE_FOOTAGE_BAR);
            // Classic CS6 1px top highlight bevel on layer bar
            painter.hline(
                (clip_active.left() + 1.0)..=(clip_active.right() - 1.0),
                clip_active.top() + 1.0,
                Stroke::new(1.0, AE_FOOTAGE_BAR_HI),
            );
            painter.rect_stroke(
                clip_active,
                CornerRadius::same(1),
                Stroke::new(1.0, Color32::from_rgb(38, 56, 72)),
                StrokeKind::Inside,
            );
        }

        // Footage label inside clip bar
        let clip_label = format!(
            "{}  [{} · {}]",
            truncate_text(&state.title, 36),
            state.media_info.resolution_label(),
            if state.media_info.video_codec.is_empty() {
                "media"
            } else {
                &state.media_info.video_codec
            }
        );
        painter.text(
            Pos2::new(clip_full.left() + 6.0, clip_full.center().y),
            Align2::LEFT_CENTER,
            clip_label,
            FontId::proportional(10.5),
            CS6_TEXT_BRIGHT,
        );

        // 3. Draw Classic AE CS6 Work Area Bar & Beveled Start/End Handles
        let wa_bar = Rect::from_min_max(
            Pos2::new(wa_start_x, workarea_rect.top() + 3.0),
            Pos2::new(wa_end_x, workarea_rect.bottom() - 3.0),
        );
        painter.rect_filled(wa_bar, CornerRadius::same(1), AE_WORKAREA_BAR);
        painter.hline(
            wa_bar.x_range(),
            wa_bar.top() + 1.0,
            Stroke::new(1.0, AE_WORKAREA_HI),
        );
        painter.rect_stroke(
            wa_bar,
            CornerRadius::same(1),
            Stroke::new(1.0, CS6_BEVEL_LO),
            StrokeKind::Inside,
        );

        // Left & Right AE CS6 Work Area Brackets (distinct gold-capped beveled handles)
        let in_handle = Rect::from_min_max(
            Pos2::new(wa_start_x - 3.0, workarea_rect.top() + 1.0),
            Pos2::new(wa_start_x + 6.0, workarea_rect.bottom() - 1.0),
        );
        let out_handle = Rect::from_min_max(
            Pos2::new(wa_end_x - 6.0, workarea_rect.top() + 1.0),
            Pos2::new(wa_end_x + 3.0, workarea_rect.bottom() - 1.0),
        );
        for h in [in_handle, out_handle] {
            painter.rect_filled(h, CornerRadius::same(1), AE_GOLD);
            painter.hline(
                h.x_range(),
                h.top() + 1.0,
                Stroke::new(1.0, Color32::from_rgb(255, 205, 118)),
            );
            painter.rect_stroke(
                h,
                CornerRadius::same(1),
                Stroke::new(1.0, CS6_BEVEL_LO),
                StrokeKind::Inside,
            );
        }

        // 4. Handle Pointer Interaction (Work Area Brackets, Work Area Slide, CTI Scrub)
        if let Some(pos) = response.hover_pos() {
            let in_wa_y = pos.y >= workarea_rect.top() - 2.0 && pos.y <= workarea_rect.bottom() + 2.0;
            if in_wa_y && ((pos.x - wa_start_x).abs() <= 9.0 || (pos.x - wa_end_x).abs() <= 9.0) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            } else if in_wa_y && pos.x > wa_start_x + 9.0 && pos.x < wa_end_x - 9.0 {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            } else {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }

            // Hover vertical hairline & crisp timecode tooltip
            let hover_t = x_to_time(pos.x);
            painter.vline(
                pos.x.clamp(inner_left, inner_right),
                rect.top()..=rect.bottom(),
                Stroke::new(1.0, Color32::from_rgba_premultiplied(180, 180, 180, 75)),
            );
            let tip = format_time_ms(hover_t);
            let galley = painter.layout_no_wrap(tip, FontId::monospace(10.0), CS6_TEXT_BRIGHT);
            let pill_center = Pos2::new(
                pos.x.clamp(rect.left() + 44.0, rect.right() - 44.0),
                ruler_rect.top() + 9.0,
            );
            let pill = Rect::from_center_size(pill_center, galley.size() + Vec2::new(8.0, 4.0));
            painter.rect_filled(pill, CornerRadius::same(2), Color32::from_rgb(20, 20, 20));
            painter.rect_stroke(
                pill,
                CornerRadius::same(2),
                Stroke::new(1.0, AE_BLUE),
                StrokeKind::Inside,
            );
            painter.galley(pill.center() - galley.size() * 0.5, galley, CS6_TEXT_BRIGHT);
        }

        if response.drag_started() {
            if let Some(pos) = response.interact_pointer_pos() {
                let in_wa_y =
                    pos.y >= workarea_rect.top() - 3.0 && pos.y <= workarea_rect.bottom() + 3.0;
                if in_wa_y && (pos.x - wa_start_x).abs() <= 10.0 {
                    self.timeline_drag = TimelineDrag::WorkAreaStart;
                } else if in_wa_y && (pos.x - wa_end_x).abs() <= 10.0 {
                    self.timeline_drag = TimelineDrag::WorkAreaEnd;
                } else if in_wa_y && pos.x > wa_start_x + 10.0 && pos.x < wa_end_x - 10.0 {
                    let grab_t = x_to_time(pos.x);
                    self.timeline_drag = TimelineDrag::WorkAreaSlide {
                        grab_offset_secs: ((grab_t - self.trim_start) * 1000.0) as i64,
                        span_ms: ((self.trim_end - self.trim_start) * 1000.0) as i64,
                    };
                } else {
                    self.timeline_drag = TimelineDrag::Playhead;
                }
            }
        }

        if response.dragged() {
            if let Some(pos) = response.interact_pointer_pos() {
                let t = x_to_time(pos.x);
                match self.timeline_drag {
                    TimelineDrag::WorkAreaStart => {
                        self.trim_start = t.clamp(0.0, (self.trim_end - 0.05).max(0.0));
                        if let Some(p) = self.player.as_mut() {
                            p.seek_absolute_fast(self.trim_start);
                        }
                    }
                    TimelineDrag::WorkAreaEnd => {
                        self.trim_end = t.clamp((self.trim_start + 0.05).min(duration), duration);
                        if let Some(p) = self.player.as_mut() {
                            p.seek_absolute_fast(self.trim_end);
                        }
                    }
                    TimelineDrag::WorkAreaSlide {
                        grab_offset_secs,
                        span_ms,
                    } => {
                        let span = (span_ms as f64 / 1000.0).clamp(0.05, duration);
                        let new_start = (t - (grab_offset_secs as f64 / 1000.0))
                            .clamp(0.0, (duration - span).max(0.0));
                        self.trim_start = new_start;
                        self.trim_end = (new_start + span).min(duration);
                        if let Some(p) = self.player.as_mut() {
                            p.seek_absolute_fast(self.trim_start);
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
                    TimelineDrag::WorkAreaStart | TimelineDrag::WorkAreaSlide { .. } => {
                        p.seek_absolute(self.trim_start)
                    }
                    TimelineDrag::WorkAreaEnd => p.seek_absolute(self.trim_end),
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

        // 5. Draw Iconic AE CS6 Current Time Indicator (CTI) shield + vertical red hairline
        painter.vline(
            cti_x,
            (ruler_rect.top() + 10.0)..=rect.bottom(),
            Stroke::new(1.5, AE_CTI_RED),
        );
        let head_top = ruler_rect.top() + 1.0;
        let head_mid = ruler_rect.top() + 8.0;
        let head_tip = ruler_rect.top() + 14.0;
        let cti_poly = vec![
            Pos2::new(cti_x - 6.0, head_top),
            Pos2::new(cti_x + 6.0, head_top),
            Pos2::new(cti_x + 6.0, head_mid),
            Pos2::new(cti_x, head_tip),
            Pos2::new(cti_x - 6.0, head_mid),
        ];
        painter.add(Shape::convex_polygon(
            cti_poly,
            AE_BLUE,
            Stroke::new(1.0, CS6_BEVEL_LO),
        ));
    }

    fn draw_cs6_trim_deck(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        state: &crate::player::PlayerState,
    ) {
        let duration = state.duration.max(0.0);
        let frame_step_secs = if state.media_info.fps > 1.0 {
            1.0 / state.media_info.fps
        } else {
            1.0 / 30.0
        };

        let mut seek_to: Option<f64> = None;
        let mut do_export = false;
        let mut play_output: Option<PathBuf> = None;

        Frame::NONE
            .fill(Color32::from_rgb(38, 38, 38))
            .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                // Row 1: Work Area In [B] / Out [N] precision nudgers + Loop
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.label(
                        RichText::new("WORK AREA TRIM")
                            .strong()
                            .size(10.5)
                            .color(AE_GOLD),
                    );
                    cs6_vsep(ui);

                    ui.add_enabled_ui(state.is_loaded, |ui| {
                        if cs6_button(ui, "In [B]", false, AE_GOLD)
                            .on_hover_text("Set Work Area Start ke CTI (B / I)")
                            .clicked()
                        {
                            self.trim_start = state.time_pos.clamp(0.0, duration);
                            if self.trim_end <= self.trim_start + 0.05 {
                                self.trim_end = duration;
                            }
                        }
                        if cs6_small_btn(ui, "-1s").clicked() {
                            self.trim_start = (self.trim_start - 1.0).max(0.0);
                            seek_to = Some(self.trim_start);
                        }
                        if cs6_small_btn(ui, "-f").clicked() {
                            self.trim_start = (self.trim_start - frame_step_secs).max(0.0);
                            seek_to = Some(self.trim_start);
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format_time_ms(self.trim_start))
                                        .monospace()
                                        .size(11.0)
                                        .color(AE_BLUE),
                                )
                                .fill(CS6_WELL)
                                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                .corner_radius(CornerRadius::same(2)),
                            )
                            .on_hover_text("Lompat ke Work Area Start")
                            .clicked()
                        {
                            seek_to = Some(self.trim_start);
                        }
                        if cs6_small_btn(ui, "+f").clicked() {
                            self.trim_start = (self.trim_start + frame_step_secs)
                                .min((self.trim_end - 0.05).max(0.0));
                            seek_to = Some(self.trim_start);
                        }
                        if cs6_small_btn(ui, "+1s").clicked() {
                            self.trim_start =
                                (self.trim_start + 1.0).min((self.trim_end - 0.05).max(0.0));
                            seek_to = Some(self.trim_start);
                        }

                        ui.add_space(6.0);

                        if cs6_button(ui, "Out [N]", false, AE_GOLD)
                            .on_hover_text("Set Work Area End ke CTI (N / O)")
                            .clicked()
                        {
                            self.trim_end = state.time_pos.clamp(0.0, duration);
                            if self.trim_start >= self.trim_end {
                                self.trim_start = 0.0;
                            }
                        }
                        if cs6_small_btn(ui, "-1s").clicked() {
                            self.trim_end = (self.trim_end - 1.0).max(self.trim_start + 0.05);
                            seek_to = Some(self.trim_end);
                        }
                        if cs6_small_btn(ui, "-f").clicked() {
                            self.trim_end =
                                (self.trim_end - frame_step_secs).max(self.trim_start + 0.05);
                            seek_to = Some(self.trim_end);
                        }
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format_time_ms(self.trim_end))
                                        .monospace()
                                        .size(11.0)
                                        .color(AE_BLUE),
                                )
                                .fill(CS6_WELL)
                                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                .corner_radius(CornerRadius::same(2)),
                            )
                            .on_hover_text("Lompat ke Work Area End")
                            .clicked()
                        {
                            seek_to = Some(self.trim_end);
                        }
                        if cs6_small_btn(ui, "+f").clicked() {
                            self.trim_end = (self.trim_end + frame_step_secs).min(duration);
                            seek_to = Some(self.trim_end);
                        }
                        if cs6_small_btn(ui, "+1s").clicked() {
                            self.trim_end = (self.trim_end + 1.0).min(duration);
                            seek_to = Some(self.trim_end);
                        }

                        cs6_vsep(ui);

                        if cs6_button(ui, "Loop [L]", self.trim_loop_preview, AE_GOLD)
                            .on_hover_text("Putar berulang hanya rentang Work Area (L)")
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
                        if cs6_small_btn(ui, "Reset").clicked() {
                            self.trim_start = 0.0;
                            self.trim_end = duration;
                            self.trim_loop_preview = false;
                        }
                    });
                });

                ui.add_space(5.0);

                // Row 2: Output Module (Lossless vs Frame Accurate) + Render Trim CTA
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Output Module:").size(11.0).color(CS6_TEXT_DIM));
                    egui::ComboBox::from_id_salt("cs6_trim_mode")
                        .width(325.0)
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

                    ui.checkbox(&mut self.trim_include_subs, "Include Subtitles");

                    if state.is_loaded {
                        let res = state.media_info.resolution_label();
                        let bps = state.media_info.overall_bitrate_bps(state.duration);
                        let badge = if bps > 10_000.0 {
                            format!("Terjaga: {} · {}", res, format_bitrate(bps))
                        } else {
                            format!("Terjaga: {} (Asli)", res)
                        };
                        Frame::NONE
                            .fill(Color32::from_rgb(30, 44, 34))
                            .stroke(Stroke::new(1.0, Color32::from_rgb(56, 98, 66)))
                            .corner_radius(CornerRadius::same(2))
                            .inner_margin(Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.label(RichText::new(badge).monospace().size(10.5).color(AE_GREEN));
                            });
                    }

                    let can_trim = !self.trimmer.is_running()
                        && self.trimmer.ffmpeg_path.is_some()
                        && state.source_path.is_some()
                        && self.trim_end > self.trim_start + 0.05;

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(can_trim, |ui| {
                            let btn = egui::Button::new(
                                RichText::new("  ✂ Render / Simpan Trim...  ")
                                    .strong()
                                    .size(11.5)
                                    .color(Color32::from_rgb(20, 16, 10)),
                            )
                            .fill(AE_GOLD)
                            .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                            .corner_radius(CornerRadius::same(2));
                            if ui
                                .add(btn)
                                .on_hover_text("Potong Work Area dengan bitrate & resolusi asli terjaga (Ctrl+E)")
                                .clicked()
                            {
                                do_export = true;
                            }
                        });

                        if self.trimmer.ffmpeg_path.is_none() {
                            ui.label(
                                RichText::new("ffmpeg.exe belum ditemukan")
                                    .size(10.5)
                                    .color(AE_RED),
                            );
                        }
                    });
                });

                // Row 3: Render Queue Progress / Verification Result
                match self.trimmer.current_status() {
                    TrimStatus::Idle => {}
                    TrimStatus::Running {
                        progress,
                        speed,
                        elapsed_secs,
                    } => {
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            let label = if speed.is_empty() {
                                format!(
                                    "Rendering... {:.0}% ({:.1}s)",
                                    progress * 100.0,
                                    elapsed_secs
                                )
                            } else {
                                format!(
                                    "Rendering... {:.0}% · {} · {:.1}s",
                                    progress * 100.0,
                                    speed,
                                    elapsed_secs
                                )
                            };
                            ui.add(
                                egui::ProgressBar::new(progress)
                                    .desired_width(ui.available_width() - 64.0)
                                    .text(label)
                                    .fill(AE_GOLD),
                            );
                            if cs6_small_btn(ui, "Stop").clicked() {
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
                        ui.add_space(5.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut msg = format!(
                                "✓ Render Selesai ({:.1}s · {}) — {}",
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
                            ui.label(RichText::new(msg).monospace().size(10.5).color(AE_GREEN));
                            if cs6_small_btn(ui, "Putar Hasil").clicked() {
                                play_output = Some(output_path.clone());
                            }
                            if cs6_small_btn(ui, "Buka Folder").clicked() {
                                reveal_in_explorer(&output_path);
                            }
                            if cs6_small_btn(ui, "×").clicked() {
                                self.trimmer.reset_status();
                            }
                        });
                    }
                    TrimStatus::Failed { error } => {
                        ui.add_space(5.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("✕ Render gagal: {}", error))
                                    .size(11.0)
                                    .color(AE_RED),
                            );
                            if cs6_small_btn(ui, "×").clicked() {
                                self.trimmer.reset_status();
                            }
                        });
                    }
                    TrimStatus::Cancelled => {
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Render trim dibatalkan.")
                                    .size(11.0)
                                    .color(CS6_TEXT_DIM),
                            );
                            if cs6_small_btn(ui, "×").clicked() {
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

    // ========================================================================
    // 4. Center Docked Panel: [ Composition Viewer ]
    // ========================================================================
    fn draw_composition_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, show_chrome: bool) {
        let state = self
            .player
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(CS6_COMP_BG))
            .show(ui, |ui| {
                // Classic AE CS6 Composition Tab Header (hidden during pure fullscreen cinema)
                if show_chrome {
                    Frame::NONE
                        .fill(CS6_HEADER)
                        .inner_margin(Margin::symmetric(6, 0))
                        .show(ui, |ui| {
                            ui.set_height(24.0);
                            ui.horizontal_centered(|ui| {
                                let comp_title = if state.is_loaded {
                                    format!("Composition: {}", truncate_text(&state.title, 48))
                                } else {
                                    "Composition: (Empty)".to_string()
                                };
                                let _ = cs6_dock_tab(ui, &comp_title, true);

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let status = if !state.is_loaded {
                                        "Standby"
                                    } else if state.paused {
                                        "Paused"
                                    } else {
                                        "Playing"
                                    };
                                    ui.label(
                                        RichText::new(status)
                                            .monospace()
                                            .size(10.0)
                                            .color(if state.is_loaded && !state.paused {
                                                AE_GREEN
                                            } else {
                                                CS6_TEXT_DIM
                                            }),
                                    );
                                });
                            });
                        });
                }

                // Classic AE CS6 Composition Footer Strip (Fit · Resolution · Full · RGB · Snapshot)
                if show_chrome && state.is_loaded {
                    egui::Panel::bottom("cs6_comp_footer")
                        .exact_size(22.0)
                        .show_separator_line(false)
                        .frame(
                            Frame::NONE
                                .fill(CS6_HEADER)
                                .inner_margin(Margin::symmetric(8, 2))
                                .stroke(Stroke::new(1.0, CS6_GUTTER)),
                        )
                        .show(ui, |ui| {
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(
                                    RichText::new("Fit")
                                        .monospace()
                                        .size(10.0)
                                        .color(CS6_TEXT),
                                );
                                ui.label(
                                    RichText::new("Full")
                                        .monospace()
                                        .size(10.0)
                                        .color(AE_BLUE),
                                );
                                // Subtle classic AE RGB channel dots
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    ui.label(
                                        RichText::new("■")
                                            .size(8.5)
                                            .color(Color32::from_rgb(220, 72, 72)),
                                    );
                                    ui.label(
                                        RichText::new("■")
                                            .size(8.5)
                                            .color(Color32::from_rgb(76, 198, 96)),
                                    );
                                    ui.label(
                                        RichText::new("■")
                                            .size(8.5)
                                            .color(Color32::from_rgb(76, 148, 232)),
                                    );
                                });
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {:.2} fps · {}",
                                        state.media_info.resolution_label(),
                                        state.media_info.fps,
                                        format_bitrate(
                                            state.media_info.overall_bitrate_bps(state.duration)
                                        )
                                    ))
                                    .monospace()
                                    .size(10.0)
                                    .color(CS6_TEXT_DIM),
                                );

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if self.trim_loop_preview {
                                        ui.label(
                                            RichText::new("● LOOP WORK AREA")
                                                .monospace()
                                                .size(9.5)
                                                .color(AE_GOLD),
                                        );
                                    }
                                    if !state.media_info.hwdec_current.is_empty()
                                        && state.media_info.hwdec_current != "no"
                                    {
                                        ui.label(
                                            RichText::new(format!(
                                                "GPU: {}",
                                                state.media_info.hwdec_current
                                            ))
                                            .monospace()
                                            .size(9.5)
                                            .color(AE_GREEN),
                                        );
                                    }
                                });
                            });
                        });
                }

                let available = ui.available_rect_before_wrap();

                if let Some(err) = self.init_error.clone() {
                    self.draw_error_state(ui, &err);
                    return;
                }

                if state.is_loaded {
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

                    if response.double_clicked() {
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

                    if response.hovered() {
                        let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
                        if scroll_y.abs() > 1.0 {
                            let step = if scroll_y > 0.0 { 5.0 } else { -5.0 };
                            if let Some(p) = self.player.as_mut() {
                                let v = (p.state.volume + step).clamp(0.0, 150.0);
                                p.set_volume(v);
                                self.show_toast(format!("Audio {}%", v.round() as i32));
                            }
                        }
                    }
                } else {
                    self.draw_cs6_welcome(ui, ctx);
                }

                if let Some(err) = state.last_error {
                    egui::Area::new(Id::unique("cs6_error_banner"))
                        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -18.0))
                        .order(Order::Foreground)
                        .show(ctx, |ui| {
                            Frame::NONE
                                .fill(Color32::from_rgb(56, 26, 26))
                                .stroke(Stroke::new(1.0, AE_RED))
                                .corner_radius(CornerRadius::same(2))
                                .inner_margin(Margin::symmetric(12, 6))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(err).color(CS6_TEXT_BRIGHT).size(11.5));
                                });
                        });
                }
            });
    }

    fn draw_cs6_welcome(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut open_file = false;
        let mut open_url = false;
        let mut check_update = false;

        // Subtle CS6 composition title-safe hairline guides in the dark background
        let bg_rect = ui.available_rect_before_wrap();
        let safe_outer = bg_rect.shrink2(bg_rect.size() * 0.08);
        let safe_inner = bg_rect.shrink2(bg_rect.size() * 0.14);
        ui.painter().rect_stroke(
            safe_outer,
            CornerRadius::ZERO,
            Stroke::new(1.0, Color32::from_rgb(28, 28, 28)),
            StrokeKind::Inside,
        );
        ui.painter().rect_stroke(
            safe_inner,
            CornerRadius::ZERO,
            Stroke::new(1.0, Color32::from_rgb(24, 24, 24)),
            StrokeKind::Inside,
        );

        ui.centered_and_justified(|ui| {
            Frame::NONE
                .fill(CS6_PANEL)
                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                .corner_radius(CornerRadius::same(3))
                .inner_margin(Margin::same(0))
                .show(ui, |ui| {
                    ui.set_max_width(510.0);
                    // Classic dialog title strip
                    Frame::NONE
                        .fill(CS6_HEADER)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("HITAM  v{}", CURRENT_VERSION))
                                        .strong()
                                        .size(12.5)
                                        .color(AE_PURPLE),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new("CS6 Classic Workstation UI")
                                            .monospace()
                                            .size(10.0)
                                            .color(CS6_TEXT_DIM),
                                    );
                                });
                            });
                        });

                    Frame::NONE
                        .fill(CS6_PANEL)
                        .inner_margin(Margin::symmetric(24, 18))
                        .show(ui, |ui| {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("Multi-Format Video Player & Lossless Trimmer")
                                        .strong()
                                        .size(14.0)
                                        .color(CS6_TEXT_BRIGHT),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "Drag & drop file atau folder video ke area Composition ini",
                                    )
                                    .size(11.5)
                                    .color(CS6_TEXT_DIM),
                                );

                                ui.add_space(16.0);

                                ui.horizontal(|ui| {
                                    let primary = egui::Button::new(
                                        RichText::new("   Import Footage / Buka File (Ctrl+O)   ")
                                            .strong()
                                            .size(12.0)
                                            .color(Color32::from_rgb(18, 22, 28)),
                                    )
                                    .fill(AE_BLUE)
                                    .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                    .corner_radius(CornerRadius::same(2))
                                    .min_size(Vec2::new(240.0, 30.0));
                                    if ui.add(primary).clicked() {
                                        open_file = true;
                                    }

                                    ui.add_space(6.0);

                                    let sec = egui::Button::new(
                                        RichText::new("  Buka URL Stream  ")
                                            .size(11.5)
                                            .color(CS6_TEXT_BRIGHT),
                                    )
                                    .fill(CS6_RAISED)
                                    .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                    .corner_radius(CornerRadius::same(2))
                                    .min_size(Vec2::new(140.0, 30.0));
                                    if ui.add(sec).clicked() {
                                        open_url = true;
                                    }
                                });

                                ui.add_space(16.0);

                                // Sunken specs & shortcuts info box
                                Frame::NONE
                                    .fill(CS6_WELL)
                                    .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                    .corner_radius(CornerRadius::same(2))
                                    .inner_margin(Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        ui.vertical_centered(|ui| {
                                            ui.label(
                                                RichText::new(
                                                    "MP4 · MKV · AVI · MOV · WebM · FLV · TS · HEVC · AV1 · VP9 · FLAC · ASS/SRT",
                                                )
                                                .monospace()
                                                .size(10.0)
                                                .color(CS6_TEXT),
                                            );
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(
                                                    "Space: Play  |  B / N: Work Area In / Out  |  PgUp / PgDn: Frame  |  L: Loop  |  Ctrl+E: Trim Lossless",
                                                )
                                                .monospace()
                                                .size(10.0)
                                                .color(AE_GOLD),
                                            );
                                        });
                                    });

                                ui.add_space(12.0);

                                ui.horizontal(|ui| {
                                    let mpv_ok = self.player.is_some();
                                    let ff_ok = self.trimmer.ffmpeg_path.is_some();
                                    ui.label(
                                        RichText::new(if mpv_ok {
                                            "● libmpv Ready"
                                        } else {
                                            "● libmpv Missing"
                                        })
                                        .monospace()
                                        .size(10.5)
                                        .color(if mpv_ok { AE_GREEN } else { AE_RED }),
                                    );
                                    ui.add_space(10.0);
                                    ui.label(
                                        RichText::new(if ff_ok {
                                            "● FFmpeg Lossless Ready"
                                        } else {
                                            "● FFmpeg Not Found"
                                        })
                                        .monospace()
                                        .size(10.5)
                                        .color(if ff_ok { AE_GREEN } else { AE_GOLD }),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if cs6_small_btn(ui, "Cek Update").clicked() {
                                            check_update = true;
                                        }
                                    });
                                });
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
        if check_update {
            self.trigger_manual_update_check(ctx);
        }
    }

    fn draw_error_state(&self, ui: &mut egui::Ui, err: &str) {
        ui.centered_and_justified(|ui| {
            Frame::NONE
                .fill(Color32::from_rgb(44, 24, 24))
                .stroke(Stroke::new(1.0, AE_RED))
                .corner_radius(CornerRadius::same(2))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_max_width(520.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("Engine Error")
                                .strong()
                                .size(14.0)
                                .color(AE_RED),
                        );
                        ui.add_space(6.0);
                        ui.label(RichText::new(err).monospace().size(11.0).color(CS6_TEXT_BRIGHT));
                    });
                });
        });
    }

    // ========================================================================
    // 5. Floating Overlays & Dialogs (Drop Zone, OSD Toast, URL, Shortcuts, Updater)
    // ========================================================================
    fn draw_overlays(&mut self, ctx: &egui::Context) {
        // Drag-and-drop overlay
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            egui::Area::new(Id::unique("cs6_drop_overlay"))
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .order(Order::Foreground)
                .show(ctx, |ui| {
                    Frame::NONE
                        .fill(Color32::from_rgba_premultiplied(32, 32, 32, 242))
                        .stroke(Stroke::new(2.0, AE_GOLD))
                        .corner_radius(CornerRadius::same(3))
                        .inner_margin(Margin::symmetric(24, 14))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Lepas Footage / Subtitle untuk Memuat")
                                    .strong()
                                    .size(14.0)
                                    .color(AE_GOLD),
                            );
                        });
                });
        }

        // Ephemeral OSD Toast
        if let Some(ref toast) = self.toast {
            if Instant::now() < toast.until {
                egui::Area::new(Id::unique("cs6_toast"))
                    .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 86.0))
                    .order(Order::Foreground)
                    .interactable(false)
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(Color32::from_rgba_premultiplied(28, 28, 28, 235))
                            .stroke(Stroke::new(1.0, AE_BLUE))
                            .corner_radius(CornerRadius::same(2))
                            .inner_margin(Margin::symmetric(12, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&toast.text)
                                        .monospace()
                                        .size(11.5)
                                        .color(CS6_TEXT_BRIGHT),
                                );
                            });
                    });
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
            } else {
                self.toast = None;
            }
        }

        // Open URL Dialog
        if self.show_url_dialog {
            let mut open = self.show_url_dialog;
            let mut submit = false;
            egui::Window::new("Open Stream URL")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(420.0);
                    ui.label(
                        RichText::new("URL stream video langsung (HTTP / HTTPS / HLS / RTSP):")
                            .size(11.5)
                            .color(CS6_TEXT_DIM),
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
                            if cs6_button(ui, "OK / Play", true, AE_BLUE).clicked() {
                                submit = true;
                            }
                            if cs6_button(ui, "Cancel", false, AE_BLUE).clicked() {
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

        // Keyboard Shortcuts Reference Dialog
        if self.show_shortcuts_dialog {
            let mut open = self.show_shortcuts_dialog;
            egui::Window::new("Keyboard Shortcuts — Hitam CS6")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(390.0);
                    let rows = [
                        ("Space", "Play / Pause"),
                        ("← / →", "Seek ±5 dtk (Shift = ±1 dtk)"),
                        (", / . atau PgUp / PgDn", "Step Frame Mundur / Maju"),
                        ("B / I", "Set Work Area Start (Trim In)"),
                        ("N / O", "Set Work Area End (Trim Out)"),
                        ("L", "Loop Preview Work Area"),
                        ("Ctrl + E", "Render / Simpan Trim Lossless"),
                        ("T", "Tampilkan / Sembunyikan Panel Trim"),
                        ("↑ / ↓ / Scroll", "Volume ±5% (M = Mute)"),
                        ("[ / ] / Backspace", "Kecepatan Putar / Reset 1.0x"),
                        ("S / Z / X", "Toggle Sub / Delay Sub ±0.1s"),
                        ("P / Tab", "Panel Project / Panel Info"),
                        ("F / F11 / Double-Click", "Fullscreen"),
                        ("F12 / R", "Snapshot PNG / Putar 90°"),
                    ];
                    for (k, v) in rows {
                        cs6_info_row(ui, k, v);
                    }
                });
            if !open {
                self.show_shortcuts_dialog = false;
            }
        }

        // GitHub Auto-Update Dialog
        self.draw_update_dialog(ctx);
    }

    fn draw_update_dialog(&mut self, ctx: &egui::Context) {
        let state = self.updater.current_state();

        if let UpdateState::UpdateAvailable(ref rel) = state {
            if self.update_prompted_tag.as_deref() != Some(rel.tag_name.as_str()) {
                self.update_prompted_tag = Some(rel.tag_name.clone());
                self.show_update_dialog = true;
            }
        }

        if !self.update_feedback_handled {
            match &state {
                UpdateState::UpToDate {
                    current,
                    manual: true,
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

        egui::Window::new("GitHub Software Update — Hitam")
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
                                    .monospace()
                                    .strong()
                                    .size(15.0)
                                    .color(AE_GREEN),
                            );
                            if rel.msi_size > 0 {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "MSI · {}",
                                            format_bytes(rel.msi_size)
                                        ))
                                        .monospace()
                                        .size(11.0)
                                        .color(CS6_TEXT_DIM),
                                    );
                                });
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new(&rel.title).size(12.5).color(CS6_TEXT_BRIGHT));

                        if !rel.body.trim().is_empty() {
                            ui.add_space(6.0);
                            Frame::NONE
                                .fill(CS6_WELL)
                                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                .corner_radius(CornerRadius::same(2))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(160.0)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(rel.body.trim())
                                                    .size(11.5)
                                                    .color(CS6_TEXT),
                                            );
                                        });
                                });
                        }

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if rel.msi_download_url.is_some() {
                                let btn = egui::Button::new(
                                    RichText::new("  ⬇ Unduh & Pasang Update (.msi)  ")
                                        .strong()
                                        .size(11.5)
                                        .color(Color32::from_rgb(12, 22, 14)),
                                )
                                .fill(AE_GREEN)
                                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                .corner_radius(CornerRadius::same(2));
                                if ui.add(btn).clicked() {
                                    self.update_install_launched = false;
                                    self.updater.download_msi(rel.clone(), ctx.clone());
                                }
                            }
                            if cs6_button(ui, "Buka GitHub", false, AE_BLUE).clicked() {
                                open_url_in_browser(&rel.html_url);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if cs6_button(ui, "Nanti", false, AE_BLUE).clicked() {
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
                                .size(13.0)
                                .color(CS6_TEXT_BRIGHT),
                        );
                        ui.add_space(6.0);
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
                                .fill(AE_BLUE),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Installer MSI akan terbuka otomatis setelah selesai.")
                                    .size(11.0)
                                    .color(CS6_TEXT_DIM),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if cs6_button(ui, "Batal", false, AE_RED).clicked() {
                                    self.updater.cancel();
                                }
                            });
                        });
                    }
                    UpdateState::ReadyToInstall { release, msi_path } => {
                        ui.label(
                            RichText::new(format!("✓ Hitam v{} siap dipasang!", release.version))
                                .strong()
                                .size(13.0)
                                .color(AE_GREEN),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("File: {}", msi_path.display()))
                                .monospace()
                                .size(10.5)
                                .color(CS6_TEXT_DIM),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if cs6_button(ui, "Jalankan Installer MSI", true, AE_GREEN).clicked() {
                                if launch_msi_installer(&msi_path).is_ok() {
                                    ctx.send_viewport_cmd(ViewportCommand::Close);
                                }
                            }
                            if cs6_button(ui, "Buka Folder", false, AE_BLUE).clicked() {
                                reveal_in_explorer(&msi_path);
                            }
                        });
                    }
                    UpdateState::Error { message, .. } => {
                        ui.label(RichText::new(message).color(AE_RED).size(11.5));
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if cs6_button(ui, "Coba Lagi", false, AE_BLUE).clicked() {
                                self.trigger_manual_update_check(ctx);
                            }
                            if cs6_button(ui, "Buka Releases", false, AE_BLUE).clicked() {
                                open_url_in_browser(&releases_page_url());
                            }
                        });
                    }
                    _ => {
                        ui.label(
                            RichText::new(format!("Hitam v{} sudah versi terbaru.", cur_ver))
                                .color(AE_GREEN),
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

        // 1. Poll mpv events & maintain Work Area loop / playlist advance
        if let Some(player) = self.player.as_mut() {
            let newly_loaded = player.poll_events();
            if newly_loaded {
                self.trim_start = 0.0;
                self.trim_end = player.state.duration;
                self.eof_handled_for_current = false;
            }
            if player.state.is_loaded && player.state.duration > 0.0 && self.trim_end <= 0.0 {
                self.trim_end = player.state.duration;
            }

            if self.trim_loop_preview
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

        // Sync native window title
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

        // 2. Track mouse activity
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        if pointer_pos != self.last_pointer_pos && pointer_pos.is_some() {
            self.last_pointer_pos = pointer_pos;
            self.last_interaction = Instant::now();
        }
        if ctx.input(|i| i.pointer.any_down()) {
            self.last_interaction = Instant::now();
        }

        // 3. Handle drag & drop and keyboard shortcuts
        self.handle_dropped_files(&ctx);
        self.handle_shortcuts(&ctx);

        let is_playing = self
            .player
            .as_ref()
            .is_some_and(|p| p.state.is_loaded && !p.state.paused);
        let idle_secs = self.last_interaction.elapsed().as_secs_f32();
        let allow_autohide = self.fullscreen || self.cinema_autohide_in_window;
        let show_chrome = !allow_autohide
            || !is_playing
            || self.show_url_dialog
            || self.show_update_dialog
            || self.show_shortcuts_dialog
            || self.controls_hovered
            || self.timeline_drag != TimelineDrag::None
            || idle_secs < 2.6;

        self.controls_hovered = false;

        // 4. Render Classic AE CS6 Docked Panels
        if show_chrome {
            self.draw_cs6_menu_and_toolbar(ui, &ctx);
            self.draw_timeline_dock(ui, &ctx);
            if self.show_right_dock {
                self.draw_right_dock(ui);
            }
        }
        self.draw_composition_panel(ui, &ctx, show_chrome);

        // 5. Overlays & Modals
        self.draw_overlays(&ctx);

        if allow_autohide && is_playing && show_chrome && !self.controls_hovered {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.trimmer.is_running() || self.updater.is_busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        CS6_GUTTER.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, gl: Option<&glow::Context>) {
        if let Some(player) = self.player.as_mut() {
            player.shutdown(gl);
        }
    }
}

// ============================================================================
// Classic Adobe After Effects CS6 Visual Styling & Custom Beveled Widgets
// ============================================================================
fn apply_cs6_theme(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    style.spacing.item_spacing = Vec2::new(6.0, 4.0);
    style.spacing.button_padding = Vec2::new(7.0, 3.0);
    style.spacing.window_margin = Margin::same(8);

    let mut v = egui::Visuals::dark();
    v.window_fill = CS6_PANEL;
    v.panel_fill = CS6_PANEL;
    v.faint_bg_color = CS6_PANEL_ALT;
    v.extreme_bg_color = CS6_WELL;
    v.selection.bg_fill = Color32::from_rgb(56, 86, 114);
    v.selection.stroke = Stroke::new(1.0, AE_BLUE);

    v.widgets.noninteractive.bg_fill = CS6_PANEL;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, CS6_TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CS6_BORDER);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(2);

    v.widgets.inactive.bg_fill = CS6_RAISED;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, CS6_TEXT);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, CS6_BEVEL_LO);
    v.widgets.inactive.corner_radius = CornerRadius::same(2);

    v.widgets.hovered.bg_fill = CS6_RAISED_HOVER;
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, CS6_TEXT_BRIGHT);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, CS6_BEVEL_HI);
    v.widgets.hovered.corner_radius = CornerRadius::same(2);

    v.widgets.active.bg_fill = CS6_PRESSED;
    v.widgets.active.fg_stroke = Stroke::new(1.0, AE_BLUE);
    v.widgets.active.bg_stroke = Stroke::new(1.0, AE_BLUE);
    v.widgets.active.corner_radius = CornerRadius::same(2);

    v.widgets.open.bg_fill = CS6_PRESSED;
    v.widgets.open.fg_stroke = Stroke::new(1.0, CS6_TEXT_BRIGHT);
    v.widgets.open.bg_stroke = Stroke::new(1.0, AE_GOLD);
    v.widgets.open.corner_radius = CornerRadius::same(2);

    v.window_stroke = Stroke::new(1.0, CS6_BEVEL_HI);
    v.window_corner_radius = CornerRadius::same(3);
    v.popup_shadow = egui::Shadow {
        offset: [0, 3],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(160),
    };

    style.visuals = v;
    ctx.set_global_style(style);
}

/// Classic CS6 tactile 1px-beveled raised button (or recessed glowing button when `active`).
fn cs6_button(ui: &mut egui::Ui, label: &str, active: bool, accent: Color32) -> egui::Response {
    let font_id = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, CS6_TEXT);
    let desired = Vec2::new((galley.size().x + 14.0).max(24.0), 21.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let down = response.is_pointer_button_down_on();
        let fill = if active || down {
            CS6_PRESSED
        } else if hovered {
            CS6_RAISED_HOVER
        } else {
            CS6_RAISED
        };

        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(2), fill);

        // Classic CS6 1px top highlight / inner bevel
        if active || down {
            painter.hline(
                (rect.left() + 1.0)..=(rect.right() - 1.0),
                rect.top() + 1.0,
                Stroke::new(1.0, Color32::from_rgb(18, 18, 18)),
            );
            painter.hline(
                (rect.left() + 2.0)..=(rect.right() - 2.0),
                rect.bottom() - 1.5,
                Stroke::new(1.5, accent),
            );
        } else {
            let hi = if hovered {
                Color32::from_rgb(108, 108, 108)
            } else {
                CS6_BEVEL_HI
            };
            painter.hline(
                (rect.left() + 1.0)..=(rect.right() - 1.0),
                rect.top() + 1.0,
                Stroke::new(1.0, hi),
            );
        }

        let border = if active {
            accent
        } else if hovered {
            Color32::from_rgb(90, 90, 90)
        } else {
            CS6_BEVEL_LO
        };
        painter.rect_stroke(
            rect,
            CornerRadius::same(2),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );

        let text_col = if !ui.is_enabled() {
            Color32::from_rgb(95, 95, 95)
        } else if active {
            accent
        } else if hovered {
            CS6_TEXT_BRIGHT
        } else {
            CS6_TEXT
        };
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.0),
            text_col,
        );
    }

    response
}

fn cs6_small_btn(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let font_id = FontId::monospace(10.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, CS6_TEXT);
    let desired = Vec2::new((galley.size().x + 10.0).max(20.0), 19.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let down = response.is_pointer_button_down_on();
        let fill = if down {
            CS6_PRESSED
        } else if hovered {
            CS6_RAISED_HOVER
        } else {
            CS6_RAISED
        };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(2), fill);
        if !down {
            painter.hline(
                (rect.left() + 1.0)..=(rect.right() - 1.0),
                rect.top() + 1.0,
                Stroke::new(1.0, CS6_BEVEL_HI),
            );
        }
        painter.rect_stroke(
            rect,
            CornerRadius::same(2),
            Stroke::new(1.0, CS6_BEVEL_LO),
            StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(10.0),
            if hovered { CS6_TEXT_BRIGHT } else { CS6_TEXT },
        );
    }

    response
}

/// Classic AE CS6 Docked Panel Tab (with 2px top gold focus stripe when active).
fn cs6_dock_tab(ui: &mut egui::Ui, title: &str, active: bool) -> egui::Response {
    let font_id = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(title.to_string(), font_id, CS6_TEXT);
    let desired = Vec2::new(galley.size().x + 22.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if active {
            CS6_PANEL
        } else if response.hovered() {
            Color32::from_rgb(42, 42, 42)
        } else {
            CS6_HEADER
        };
        painter.rect_filled(rect, CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, fill);
        if active {
            // Iconic CS6 active panel tab top highlight
            painter.hline(
                (rect.left() + 1.0)..=(rect.right() - 1.0),
                rect.top() + 1.0,
                Stroke::new(2.0, AE_GOLD),
            );
            painter.vline(rect.left(), rect.y_range(), Stroke::new(1.0, CS6_GUTTER));
            painter.vline(rect.right(), rect.y_range(), Stroke::new(1.0, CS6_GUTTER));
        }
        painter.text(
            Pos2::new(rect.left() + 8.0, rect.center().y + 1.0),
            Align2::LEFT_CENTER,
            format!("≡  {}", title),
            FontId::proportional(11.0),
            if active { CS6_TEXT_BRIGHT } else { CS6_TEXT_DIM },
        );
    }

    response
}

fn cs6_vsep(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(4.0, 18.0), Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range(),
        Stroke::new(1.0, CS6_BEVEL_LO),
    );
    ui.painter().vline(
        rect.center().x + 1.0,
        rect.y_range(),
        Stroke::new(1.0, CS6_LINE_SUBTLE),
    );
}

fn cs6_section_header(ui: &mut egui::Ui, label: &str) {
    Frame::NONE
        .fill(CS6_HEADER)
        .stroke(Stroke::new(1.0, CS6_BORDER))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(label).strong().size(10.0).color(AE_GOLD));
        });
}

fn cs6_info_row(ui: &mut egui::Ui, key: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(112.0, 16.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.label(RichText::new(key).size(10.5).color(CS6_TEXT_DIM));
            },
        );
        let display = if val.is_empty() { "-" } else { val };
        ui.label(
            RichText::new(display)
                .monospace()
                .size(10.5)
                .color(CS6_TEXT),
        );
    });
}

fn choose_ruler_step(duration: f64, width_px: f32) -> f64 {
    let min_px_per_label = 68.0;
    let max_labels = (width_px / min_px_per_label).max(2.0) as f64;
    let raw_step = duration / max_labels;
    const NICE_STEPS: &[f64] = &[
        1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0,
    ];
    for &step in NICE_STEPS {
        if step >= raw_step {
            return step;
        }
    }
    3600.0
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
