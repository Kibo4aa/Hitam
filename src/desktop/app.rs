#[path = "image_view.rs"]
mod image_view;

use super::video::VideoRenderer;
use crate::image_doc::{IMAGE_EXTENSIONS, is_image_file};
use crate::player::{MpvPlayer, WakeupSignal};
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
use std::sync::{Arc, Mutex};
use std::time::Instant;

// ============================================================================
// Minimalist Adobe After Effects CS6 Dark Graphite Palette
// ============================================================================
const CS6_GUTTER: Color32 = Color32::from_rgb(20, 20, 20);
const CS6_COMP_BG: Color32 = Color32::from_rgb(12, 12, 12);
const CS6_WELL: Color32 = Color32::from_rgb(26, 26, 26);
const CS6_BAR: Color32 = Color32::from_rgb(38, 38, 38);
const CS6_PANEL: Color32 = Color32::from_rgb(45, 45, 45);
const CS6_PANEL_ALT: Color32 = Color32::from_rgb(39, 39, 39);
const CS6_RAISED: Color32 = Color32::from_rgb(62, 62, 62);
const CS6_RAISED_HOVER: Color32 = Color32::from_rgb(76, 76, 76);
const CS6_PRESSED: Color32 = Color32::from_rgb(30, 30, 30);
const CS6_BEVEL_HI: Color32 = Color32::from_rgb(88, 88, 88);
const CS6_BEVEL_LO: Color32 = Color32::from_rgb(22, 22, 22);
const CS6_LINE_SUBTLE: Color32 = Color32::from_rgb(58, 58, 58);

const CS6_TEXT: Color32 = Color32::from_rgb(212, 212, 212);
const CS6_TEXT_BRIGHT: Color32 = Color32::from_rgb(240, 240, 240);
const CS6_TEXT_DIM: Color32 = Color32::from_rgb(138, 138, 138);

const AE_BLUE: Color32 = Color32::from_rgb(82, 173, 255);
const AE_GOLD: Color32 = Color32::from_rgb(232, 158, 46);
const AE_CTI_RED: Color32 = Color32::from_rgb(222, 68, 56);
const AE_FOOTAGE_BAR: Color32 = Color32::from_rgb(70, 102, 132);
const AE_FOOTAGE_HI: Color32 = Color32::from_rgb(104, 140, 172);
const AE_FOOTAGE_DIM: Color32 = Color32::from_rgb(42, 50, 58);
const AE_WORKAREA_BAR: Color32 = Color32::from_rgb(88, 96, 106);
const AE_GREEN: Color32 = Color32::from_rgb(86, 198, 114);
const AE_RED: Color32 = Color32::from_rgb(232, 86, 82);
const AE_PURPLE: Color32 = Color32::from_rgb(154, 144, 238);

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "ts", "m2ts", "mts", "mpg", "mpeg",
    "3gp", "ogv", "vob", "asf", "rmvb", "divx", "f4v", "mp3", "flac", "wav", "ogg", "opus", "aac",
    "m4a", "wma", "alac", "aiff", "gif",
];

/// Shortcuts use Cmd on macOS.
const MOD_KEY: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

/// The macOS dialog merges all filters and doesn't understand "*".
fn with_all_files(dialog: rfd::FileDialog) -> rfd::FileDialog {
    if cfg!(target_os = "macos") {
        dialog
    } else {
        dialog.add_filter("All Files", &["*"])
    }
}

fn media_dialog(title: &str) -> rfd::FileDialog {
    let all: Vec<&str> = MEDIA_EXTENSIONS.iter().chain(IMAGE_EXTENSIONS).copied().collect();
    with_all_files(
        rfd::FileDialog::new()
            .set_title(title)
            .add_filter("All Supported", &all)
            .add_filter("Video / Audio", MEDIA_EXTENSIONS)
            .add_filter("Images", IMAGE_EXTENSIONS),
    )
}

const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "lrc"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimelineDrag {
    None,
    Playhead,
    WorkAreaStart,
    WorkAreaEnd,
    WorkAreaSlide { grab_offset_ms: i64, span_ms: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightDockTab {
    Project,
    Info,
}

#[derive(Debug, Clone, Copy)]
enum VecIcon {
    Play,
    Pause,
    Prev,
    Next,
    FrameBack,
    FrameFwd,
    Speaker,
    Muted,
    Trim,
    Fullscreen,
    Loop,
}

struct Toast {
    text: String,
    until: Instant,
}

pub struct HitamApp {
    // the renderer must be dropped before the player
    renderer: Option<Arc<Mutex<VideoRenderer>>>,
    player: Option<MpvPlayer>,
    image: Option<image_view::ImageView>,
    pending_discard: Option<image_view::Pending>,
    trim_wakeup: Arc<WakeupSignal>,
    update_wakeup: Arc<WakeupSignal>,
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

    // Panels & Toggles
    show_right_dock: bool,
    right_dock_tab: RightDockTab,
    show_trim: bool,
    show_url_dialog: bool,
    show_shortcuts_dialog: bool,
    url_input: String,
    fullscreen: bool,
    always_on_top: bool,
    cinema_autohide_in_window: bool,

    // Auto-hide tracking
    last_interaction: Instant,
    last_pointer_pos: Option<Pos2>,
    controls_hovered: bool,
    was_single_click_paused: bool,

    // Work Area / Trim state
    trim_start: f64,
    trim_end: f64,
    trim_mode: TrimMode,
    trim_include_subs: bool,
    trim_loop_preview: bool,
    loop_video: bool,
    timeline_drag: TimelineDrag,

    toast: Option<Toast>,
    pending_open: Option<PathBuf>,
    last_window_title: String,
}

/// Signal that wakes egui from other threads.
fn repaint_signal(ctx: &egui::Context) -> Arc<WakeupSignal> {
    let ctx = ctx.clone();
    WakeupSignal::from_fn(move || ctx.request_repaint())
}

impl HitamApp {
    fn blank(ctx: &egui::Context) -> Self {
        Self {
            renderer: None,
            player: None,
            image: None,
            pending_discard: None,
            trim_wakeup: repaint_signal(ctx),
            update_wakeup: repaint_signal(ctx),
            init_error: None,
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
            show_trim: false, // Clean & spacious by default; press T or B/N or click Trim to open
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
            loop_video: false,
            timeline_drag: TimelineDrag::None,
            toast: None,
            pending_open: None,
            last_window_title: "Hitam".to_string(),
        }
    }

    pub fn new(cc: &eframe::CreationContext<'_>, initial_file: Option<PathBuf>) -> Self {
        apply_cs6_theme(&cc.egui_ctx);
        #[cfg(target_os = "macos")]
        super::mac::set_context(&cc.egui_ctx);

        let (player, renderer, init_error) = match (cc.gl.as_ref(), cc.get_proc_address.as_ref()) {
            (Some(gl), Some(gpa)) => {
                let created = MpvPlayer::new_render(repaint_signal(&cc.egui_ctx)).and_then(|p| {
                    VideoRenderer::new(&p, gl, Arc::clone(gpa), cc.egui_ctx.clone())
                        .map(|r| (p, r))
                });
                match created {
                    Ok((p, r)) => (Some(p), Some(Arc::new(Mutex::new(r))), None),
                    Err(e) => (None, None, Some(e)),
                }
            }
            _ => (
                None,
                None,
                Some("eframe's OpenGL (glow) backend isn't available.".to_string()),
            ),
        };

        let mut app = Self::blank(&cc.egui_ctx);
        app.renderer = renderer;
        app.player = player;
        app.init_error = init_error;
        app.pending_open = initial_file;
        app.loop_video = crate::settings::loop_video();

        if let Some(path) = app.pending_open.take() {
            app.open_media_file(path, true);
        }

        app.updater
            .check_for_updates(false, Arc::clone(&app.update_wakeup));

        app
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some(Toast {
            text: msg.into(),
            until: Instant::now() + std::time::Duration::from_millis(1600),
        });
    }

    fn current_path(&self) -> Option<PathBuf> {
        match self.image.as_ref() {
            Some(v) => Some(v.doc.path.clone()),
            None => self.player.as_ref().and_then(|p| p.state.source_path.clone()),
        }
    }

    fn open_file_dialog(&mut self) {
        let mut dialog = media_dialog("Open Video / Audio / Image");
        if let Some(cur) = self.current_path().as_deref().and_then(|p| p.parent()) {
            dialog = dialog.set_directory(cur);
        }
        if let Some(files) = dialog.pick_files() {
            if files.len() == 1 {
                self.open_media_file(files[0].clone(), true);
            } else {
                self.open_list(files);
            }
        }
    }

    fn open_list(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() || self.hold_for_unsaved(|| image_view::Pending::List(files.clone())) {
            return;
        }
        self.playlist = files;
        self.playlist_index = Some(0);
        self.play_path_only(self.playlist[0].clone());
    }

    fn open_url(&mut self, url: &str) {
        if self.hold_for_unsaved(|| image_view::Pending::Url(url.to_string())) {
            return;
        }
        self.image = None;
        self.trim_start = 0.0;
        self.trim_end = 0.0;
        self.trim_loop_preview = false;
        if let Some(p) = self.player.as_mut() {
            p.load_url(url);
        }
    }

    fn add_files_to_playlist_dialog(&mut self) {
        if let Some(files) = media_dialog("Add to Playlist").pick_files() {
            let was_empty = self.playlist.is_empty();
            for f in files {
                if !self.playlist.contains(&f) {
                    self.playlist.push(f);
                }
            }
            if was_empty && !self.playlist.is_empty() {
                self.play_index(0);
            }
        }
    }

    fn open_external_subtitle_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Load Subtitle File")
            .add_filter("Subtitle", SUBTITLE_EXTENSIONS);
        dialog = with_all_files(dialog);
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
                Some(Ok(())) => self.show_toast("Subtitle loaded"),
                Some(Err(e)) => self.show_toast(format!("Failed: {}", e)),
                None => {}
            }
        }
    }

    fn open_media_file(&mut self, path: PathBuf, populate_siblings: bool) {
        if is_subtitle_file(&path) {
            if let Some(player) = self.player.as_mut() {
                if player.state.is_loaded {
                    match player.add_external_sub(&path) {
                        Ok(()) => self.show_toast("Subtitle loaded"),
                        Err(e) => self.show_toast(format!("Failed: {}", e)),
                    }
                    return;
                }
            }
        }

        if self.hold_for_unsaved(|| image_view::Pending::Media(path.clone(), populate_siblings)) {
            return;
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
        if is_image_file(&path) {
            self.open_image(path);
            return;
        }
        self.image = None;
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
        // Browse images with images, media with media
        let wanted: fn(&Path) -> bool = if is_image_file(target) {
            is_image_file
        } else {
            is_media_file
        };
        let mut items = Vec::new();
        if let Some(parent) = target.parent() {
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() && wanted(&p) {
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

    fn play_index(&mut self, idx: usize) {
        let Some(path) = self.playlist.get(idx).cloned() else {
            return;
        };
        if self.hold_for_unsaved(|| image_view::Pending::Item(idx)) {
            return;
        }
        self.playlist_index = Some(idx);
        self.play_path_only(path);
    }

    fn play_next(&mut self) {
        if let Some(i) = self.playlist_index {
            self.play_index(i + 1);
        }
    }

    fn play_prev(&mut self) {
        if let Some(i @ 1..) = self.playlist_index {
            self.play_index(i - 1);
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
            Ok(()) => self.show_toast("PNG snapshot saved"),
            Err(e) => self.show_toast(format!("Snapshot failed: {}", e)),
        }
    }

    fn trigger_trim_export(&mut self) {
        let Some(player) = self.player.as_ref() else {
            return;
        };
        let Some(input_path) = player.state.source_path.clone() else {
            self.show_toast("Trim works on local files only.");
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
            .set_title("Save Trim")
            .set_directory(&default_dir)
            .set_file_name(&default_name)
            .add_filter(&format!("Original Format (.{})", orig_ext), &[orig_ext])
            .add_filter("Matroska (.mkv)", &["mkv"])
            .add_filter("MP4 (.mp4)", &["mp4"]);
        let save_path = with_all_files(save_path).save_file();

        let Some(output_path) = save_path else {
            return;
        };

        if output_path == input_path {
            self.show_toast("The output can't overwrite the original file.");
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

        self.show_trim = true;
        self.trimmer.start_trim(req, Arc::clone(&self.trim_wakeup));
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
    }

    /// The video repeats unless the Trim panel is in charge of playback.
    fn sync_loop(&mut self) {
        let on = self.loop_video && !self.show_trim && !self.trim_loop_preview;
        if let Some(p) = self.player.as_mut() {
            p.set_loop(on);
        }
    }

    fn toggle_loop_video(&mut self) {
        self.loop_video = !self.loop_video;
        crate::settings::set_loop_video(self.loop_video);
        self.sync_loop();
        // A video that already stopped on its last frame starts over right away
        if let Some(p) = self.player.as_mut() {
            if self.loop_video && !self.show_trim && p.state.eof_reached {
                p.seek_absolute(0.0);
                p.set_pause(false);
            }
        }
        self.show_toast(if self.loop_video { "Loop on" } else { "Loop off" });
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

    fn trigger_manual_update_check(&mut self) {
        self.update_feedback_handled = false;
        self.update_prompted_tag = None;
        self.show_toast("Checking for updates...");
        self.updater
            .check_for_updates(true, Arc::clone(&self.update_wakeup));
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
        self.open_paths(paths);
    }

    fn open_paths(&mut self, paths: Vec<PathBuf>) {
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
                        .filter(|ep| ep.is_file() && (is_media_file(ep) || is_image_file(ep)))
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
            self.open_list(media_paths);
        }

        for sub in sub_paths {
            if let Some(player) = self.player.as_mut() {
                if player.state.is_loaded && player.add_external_sub(&sub).is_ok() {
                    self.show_toast("Subtitle loaded");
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

        if self.pending_discard.is_some() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.pending_discard = None;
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
            self.trigger_trim_export();
            return;
        }

        if f_key || f11 {
            self.toggle_fullscreen(ctx);
        }
        if esc {
            if self.is_cropping() {
                self.image_action(image_view::ImgBtn::Cancel);
            } else if self.show_shortcuts_dialog {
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
        // While an image is open, the other keys belong to image mode
        if self.image.is_some() {
            self.image_shortcuts(ctx);
            return;
        }
        if t_key && !ctrl {
            self.show_trim = !self.show_trim;
            // The range preview belongs to the Trim panel
            self.trim_loop_preview &= self.show_trim;
        }
        // L: loop the video, or the In-Out range while the Trim panel is open
        if l_key && !self.show_trim {
            self.toggle_loop_video();
        }
        if f12 {
            self.take_screenshot();
        }

        let mut toast_msg: Option<String> = None;
        if let Some(player) = self.player.as_mut() {
            if space && player.state.is_loaded {
                player.toggle_pause();
                toast_msg = Some(if player.state.paused { "Pause" } else { "Play" }.to_string());
            }
            if left && player.state.is_loaded {
                if ctrl {
                    player.frame_back_step();
                } else {
                    let step = if shift { 1.0 } else { 5.0 };
                    player.seek_relative(-step);
                    toast_msg = Some(format!("-{}s", step as i32));
                }
            }
            if right && player.state.is_loaded {
                if ctrl {
                    player.frame_step();
                } else {
                    let step = if shift { 1.0 } else { 5.0 };
                    player.seek_relative(step);
                    toast_msg = Some(format!("+{}s", step as i32));
                }
            }
            if (comma || page_up) && player.state.is_loaded {
                player.frame_back_step();
            }
            if (period || page_down) && player.state.is_loaded {
                player.frame_step();
            }
            if home && player.state.is_loaded {
                player.seek_absolute(if shift { self.trim_start } else { 0.0 });
            }
            if end && player.state.is_loaded {
                player.seek_absolute(if shift {
                    self.trim_end
                } else {
                    player.state.duration
                });
            }
            if up {
                let v = (player.state.volume + 5.0).clamp(0.0, 150.0);
                player.set_volume(v);
                toast_msg = Some(format!("Vol {}%", v.round() as i32));
            }
            if down {
                let v = (player.state.volume - 5.0).clamp(0.0, 150.0);
                player.set_volume(v);
                toast_msg = Some(format!("Vol {}%", v.round() as i32));
            }
            if m {
                player.toggle_mute();
                toast_msg = Some(if player.state.muted {
                    "Muted".to_string()
                } else {
                    format!("Vol {}%", player.state.volume.round() as i32)
                });
            }
            if open_bracket {
                let sp = ((player.state.speed - 0.25) * 4.0).round() / 4.0;
                player.set_speed(sp.clamp(0.25, 4.0));
                toast_msg = Some(format!("{:.2}x", player.state.speed));
            }
            if close_bracket {
                let sp = ((player.state.speed + 0.25) * 4.0).round() / 4.0;
                player.set_speed(sp.clamp(0.25, 4.0));
                toast_msg = Some(format!("{:.2}x", player.state.speed));
            }
            if backspace {
                player.set_speed(1.0);
                toast_msg = Some("1.00x".to_string());
            }
            if s_key && player.state.is_loaded {
                player.toggle_sub_visibility();
                toast_msg = Some(if player.state.sub_visible {
                    "Sub ON".to_string()
                } else {
                    "Sub OFF".to_string()
                });
            }
            if z_key && player.state.is_loaded {
                player.set_sub_delay(player.state.sub_delay - 0.1);
                toast_msg = Some(format!("Sub {:+.1}s", player.state.sub_delay));
            }
            if x_key && player.state.is_loaded {
                player.set_sub_delay(player.state.sub_delay + 0.1);
                toast_msg = Some(format!("Sub {:+.1}s", player.state.sub_delay));
            }
            if r_key && player.state.is_loaded {
                player.rotate_video_cw();
                toast_msg = Some(format!("{}°", player.state.video_rotate));
            }
            if (b_key || i_key) && !ctrl && player.state.is_loaded {
                self.show_trim = true;
                let dur = player.state.duration;
                self.trim_start = player.state.time_pos.clamp(0.0, dur);
                if self.trim_end <= self.trim_start + 0.05 {
                    self.trim_end = dur;
                }
                toast_msg = Some(format!("In {}", format_time_short_ms(self.trim_start)));
            }
            if (n_key || o_key) && !ctrl && player.state.is_loaded {
                self.show_trim = true;
                let dur = player.state.duration;
                self.trim_end = player.state.time_pos.clamp(0.0, dur);
                if self.trim_start >= self.trim_end {
                    self.trim_start = 0.0;
                }
                toast_msg = Some(format!("Out {}", format_time_short_ms(self.trim_end)));
            }
            if l_key && self.show_trim && player.state.is_loaded {
                self.trim_loop_preview = !self.trim_loop_preview;
                if self.trim_loop_preview {
                    player.seek_absolute(self.trim_start);
                    player.set_pause(false);
                }
                toast_msg = Some(if self.trim_loop_preview {
                    "Loop ON".to_string()
                } else {
                    "Loop OFF".to_string()
                });
            }
        }

        if let Some(msg) = toast_msg {
            self.show_toast(msg);
        }
    }

    // ========================================================================
    // 1. SINGLE Ultra-Slim CS6 Top Bar (28px total — zero stacked clutter!)
    // ========================================================================
    fn draw_top_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let state = self
            .player
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();

        let resp = egui::Panel::top("cs6_top_bar")
            .exact_size(28.0)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_BAR)
                    .inner_margin(Margin::symmetric(8, 3)),
            )
            .show(ui, |ui| {
                let r = ui.max_rect();
                ui.painter()
                    .hline(r.x_range(), r.bottom(), Stroke::new(1.0, CS6_GUTTER));

                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    // Classic AE purple mini badge
                    let (badge_rect, _) =
                        ui.allocate_exact_size(Vec2::new(18.0, 17.0), Sense::hover());
                    ui.painter().rect_filled(
                        badge_rect,
                        CornerRadius::same(2),
                        Color32::from_rgb(34, 28, 54),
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
                        FontId::proportional(9.5),
                        AE_PURPLE,
                    );

                    // Clean flat CS6 menus (no boxes around menu words)
                    ui.scope(|ui| {
                        ui.visuals_mut().button_frame = false;

                        ui.menu_button(RichText::new("File").size(11.5).color(CS6_TEXT), |ui| {
                            if ui.button(format!("Open File...   {MOD_KEY}+O")).clicked() {
                                self.open_file_dialog();
                                ui.close();
                            }
                            if ui.button(format!("Open URL...   {MOD_KEY}+U")).clicked() {
                                self.show_url_dialog = true;
                                ui.close();
                            }
                            ui.separator();
                            if self.image.is_some()
                                && ui.button(format!("Save Image...   {MOD_KEY}+S")).clicked()
                            {
                                self.save_image();
                                ui.close();
                            }
                            ui.add_enabled_ui(state.is_loaded, |ui| {
                                if ui.button("Load Subtitle...").clicked() {
                                    self.open_external_subtitle_dialog();
                                    ui.close();
                                }
                                if ui.button(format!("Save Trim...   {MOD_KEY}+E")).clicked() {
                                    self.trigger_trim_export();
                                    ui.close();
                                }
                                if ui.button("Snapshot PNG   F12").clicked() {
                                    self.take_screenshot();
                                    ui.close();
                                }
                            });
                            if let Some(src) = self.current_path() {
                                ui.separator();
                                if ui.button("Open File Location").clicked() {
                                    reveal_in_explorer(&src);
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button("Quit").clicked() {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        });

                        ui.menu_button(RichText::new("Video").size(11.5).color(CS6_TEXT), |ui| {
                            if ui
                                .button(if self.loop_video {
                                    "Loop Video: ON   L"
                                } else {
                                    "Loop Video: OFF   L"
                                })
                                .clicked()
                            {
                                self.toggle_loop_video();
                                ui.close();
                            }
                            ui.add_enabled_ui(state.is_loaded, |ui| {
                                if ui
                                    .button(format!("Rotate 90° ({}°)   R", state.video_rotate))
                                    .clicked()
                                {
                                    if let Some(p) = self.player.as_mut() {
                                        p.rotate_video_cw();
                                    }
                                    ui.close();
                                }
                                if ui
                                    .button(if state.hwdec_enabled {
                                        "HW Decode: ON"
                                    } else {
                                        "HW Decode: OFF"
                                    })
                                    .clicked()
                                {
                                    if let Some(p) = self.player.as_mut() {
                                        p.toggle_hwdec();
                                    }
                                    ui.close();
                                }
                            });
                            ui.separator();
                            if ui
                                .button(if self.cinema_autohide_in_window {
                                    "Auto-Hide Panel: ON"
                                } else {
                                    "Auto-Hide Panel: OFF"
                                })
                                .clicked()
                            {
                                self.cinema_autohide_in_window = !self.cinema_autohide_in_window;
                                ui.close();
                            }
                            if ui
                                .button(format!(
                                    "Always on Top: {}   {MOD_KEY}+T",
                                    if self.always_on_top { "ON" } else { "OFF" }
                                ))
                                .clicked()
                            {
                                self.toggle_always_on_top(ctx);
                                ui.close();
                            }
                        });

                        ui.menu_button(RichText::new("Help").size(11.5).color(CS6_TEXT), |ui| {
                            if ui.button("Keyboard Shortcuts").clicked() {
                                self.show_shortcuts_dialog = true;
                                ui.close();
                            }
                            ui.separator();
                            let busy = self.updater.is_busy();
                            ui.add_enabled_ui(!busy, |ui| {
                                if ui
                                    .button(format!("Check for Updates (v{})", CURRENT_VERSION))
                                    .clicked()
                                {
                                    self.trigger_manual_update_check();
                                    ui.close();
                                }
                            });
                            if ui.button("GitHub").clicked() {
                                open_url_in_browser(&releases_page_url());
                                ui.close();
                            }
                        });
                    });

                    cs6_vsep(ui);

                    // Clean, concise spec readout (no ugly raw ffmpeg codec strings!)
                    if let Some(text) = self.image_specs() {
                        ui.label(
                            RichText::new(text)
                                .monospace()
                                .size(10.5)
                                .color(CS6_TEXT_DIM),
                        );
                    } else if state.is_loaded {
                        let info = &state.media_info;
                        let mut parts = Vec::new();
                        if info.width > 0 && info.height > 0 {
                            parts.push(format!("{}x{}", info.width, info.height));
                        }
                        if info.fps > 1.0 {
                            parts.push(format!("{:.0}fps", info.fps));
                        }
                        let codec = short_codec_name(&info.video_codec);
                        if !codec.is_empty() {
                            parts.push(codec);
                        }
                        let bps = info.overall_bitrate_bps(state.duration);
                        if bps > 10_000.0 {
                            parts.push(format_bitrate(bps));
                        }
                        if !parts.is_empty() {
                            ui.label(
                                RichText::new(parts.join("  |  "))
                                    .monospace()
                                    .size(10.5)
                                    .color(CS6_TEXT_DIM),
                            );
                        }
                    }

                    // Far right: compact CS6 panel buttons + update badge (only when available)
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;

                        if cs6_icon_btn(ui, VecIcon::Fullscreen, self.fullscreen, AE_BLUE)
                            .on_hover_text("Fullscreen (F)")
                            .clicked()
                        {
                            self.toggle_fullscreen(ctx);
                        }

                        let info_active =
                            self.show_right_dock && self.right_dock_tab == RightDockTab::Info;
                        if cs6_btn(ui, "Info", info_active, AE_GOLD)
                            .on_hover_text("Media Details (Tab)")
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
                        let list_lbl = if self.playlist.len() > 1 {
                            format!("List ({})", self.playlist.len())
                        } else {
                            "List".to_string()
                        };
                        if cs6_btn(ui, &list_lbl, proj_active, AE_GOLD)
                            .on_hover_text("Playlist (P)")
                            .clicked()
                        {
                            if proj_active {
                                self.show_right_dock = false;
                            } else {
                                self.show_right_dock = true;
                                self.right_dock_tab = RightDockTab::Project;
                            }
                        }

                        match self.updater.current_state() {
                            UpdateState::UpdateAvailable(rel) => {
                                if cs6_btn(ui, &format!("Update v{}", rel.version), true, AE_GREEN)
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
                                if cs6_btn(ui, &format!("{}%", pct), true, AE_GOLD).clicked() {
                                    self.show_update_dialog = true;
                                }
                            }
                            UpdateState::ReadyToInstall { .. } => {
                                if cs6_btn(ui, "Install Update", true, AE_GREEN).clicked() {
                                    self.show_update_dialog = true;
                                }
                            }
                            _ => {}
                        }
                    });
                });
            });

        if resp.response.hovered() {
            self.controls_hovered = true;
        }
    }

    // ========================================================================
    // 2. Right Dock Panel: [ List | Info ] (Only visible when toggled on!)
    // ========================================================================
    fn draw_right_dock(&mut self, ui: &mut egui::Ui) {
        let mut clicked_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;
        let mut add_more = false;
        let mut clear_all = false;

        let panel_resp = egui::Panel::right("cs6_right_dock")
            .resizable(true)
            .default_size(255.0)
            .min_size(190.0)
            .max_size(400.0)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_PANEL)
                    .stroke(Stroke::new(1.0, CS6_GUTTER)),
            )
            .show(ui, |ui| {
                // Tab header
                Frame::NONE
                    .fill(CS6_BAR)
                    .inner_margin(Margin::symmetric(4, 0))
                    .show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(ui.available_width(), 24.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                if cs6_dock_tab(
                                    ui,
                                    &format!("List ({})", self.playlist.len()),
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
                                                RichText::new("x").size(11.0).color(CS6_TEXT_DIM),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        self.show_right_dock = false;
                                    }
                                });
                            },
                        );
                    });

                Frame::NONE
                    .fill(CS6_PANEL)
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| match self.right_dock_tab {
                        RightDockTab::Project => {
                            ui.horizontal(|ui| {
                                if cs6_btn(ui, "+ File", false, AE_BLUE).clicked() {
                                    add_more = true;
                                }
                                if cs6_btn(ui, "Clear", false, AE_RED).clicked() {
                                    clear_all = true;
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.checkbox(&mut self.auto_advance, "Auto Next");
                                });
                            });
                            ui.add_space(4.0);

                            Frame::NONE
                                .fill(CS6_WELL)
                                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                .show(ui, |ui| {
                                    if self.playlist.is_empty() {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(ui.available_width(), 90.0),
                                            Layout::centered_and_justified(
                                                egui::Direction::TopDown,
                                            ),
                                            |ui| {
                                                ui.label(
                                                    RichText::new("Empty")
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
                                                    let row_bg = if is_active {
                                                        Color32::from_rgb(50, 74, 96)
                                                    } else if idx % 2 == 0 {
                                                        CS6_WELL
                                                    } else {
                                                        CS6_PANEL_ALT
                                                    };

                                                    Frame::NONE
                                                        .fill(row_bg)
                                                        .inner_margin(Margin::symmetric(6, 3))
                                                        .show(ui, |ui| {
                                                            ui.horizontal(|ui| {
                                                                let label = format!(
                                                                    "{:>2}. {}",
                                                                    idx + 1,
                                                                    truncate_text(&name, 24)
                                                                );
                                                                if ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            RichText::new(label)
                                                                                .size(11.0)
                                                                                .color(if is_active {
                                                                                    CS6_TEXT_BRIGHT
                                                                                } else {
                                                                                    CS6_TEXT
                                                                                }),
                                                                        )
                                                                        .frame(false),
                                                                    )
                                                                    .on_hover_text(&name)
                                                                    .clicked()
                                                                {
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
                                                                                        "x",
                                                                                    )
                                                                                    .size(10.0)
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
                            if let Some(rows) = self.image_info_rows() {
                                for (key, val) in rows {
                                    cs6_info_row(ui, key, &val);
                                }
                            } else if let Some(player) = self.player.as_ref() {
                                let st = &player.state;
                                let info = &st.media_info;
                                egui::ScrollArea::vertical()
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        cs6_info_row(ui, "File", &truncate_text(&st.title, 24));
                                        cs6_info_row(ui, "Resolution", &info.resolution_label());
                                        cs6_info_row(ui, "FPS", &format!("{:.2}", info.fps));
                                        cs6_info_row(
                                            ui,
                                            "Video",
                                            &short_codec_name(&info.video_codec),
                                        );
                                        cs6_info_row(
                                            ui,
                                            "Bitrate",
                                            &format_bitrate(info.overall_bitrate_bps(st.duration)),
                                        );
                                        cs6_info_row(ui, "HW Decode", &info.hwdec_current);
                                        cs6_info_row(
                                            ui,
                                            "Audio",
                                            &format!(
                                                "{} {}ch",
                                                short_codec_name(&info.audio_codec),
                                                info.audio_channels
                                            ),
                                        );
                                        cs6_info_row(
                                            ui,
                                            "Size",
                                            &format_bytes(info.file_size.max(0) as u64),
                                        );
                                        cs6_info_row(ui, "Version", &format!("v{}", CURRENT_VERSION));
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
            self.play_index(idx);
        }
    }

    // ========================================================================
    // 3. Minimalist CS6 Bottom Timeline Dock (~76px normal, +34px when Trim ON)
    // ========================================================================
    fn draw_bottom_dock(&mut self, ui: &mut egui::Ui) {
        if self.image.is_some() {
            self.draw_image_toolbar(ui);
            return;
        }
        let state = self
            .player
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();

        let has_trim_status = !matches!(self.trimmer.current_status(), TrimStatus::Idle);
        let bottom_h = if !self.show_trim {
            76.0
        } else if has_trim_status {
            158.0
        } else {
            128.0
        };

        let panel_resp = egui::Panel::bottom("cs6_bottom_dock")
            .exact_size(bottom_h)
            .show_separator_line(false)
            .frame(
                Frame::NONE
                    .fill(CS6_PANEL)
                    .inner_margin(Margin::symmetric(10, 6)),
            )
            .show(ui, |ui| {
                // Crisp 1px CS6 dock top seam + subtle bevel catch-light
                let r = ui.max_rect();
                ui.painter()
                    .hline(r.x_range(), r.top(), Stroke::new(1.0, CS6_GUTTER));
                ui.painter().hline(
                    r.x_range(),
                    r.top() + 1.0,
                    Stroke::new(1.0, CS6_LINE_SUBTLE),
                );

                // Row 1: Clean AE CS6 Timeline (Ruler + Work Area + Steel-Blue Track + CTI)
                self.draw_cs6_timeline(ui, &state);
                ui.add_space(6.0);

                // Row 2: Single Clean Transport + Timecode + Volume + Track + Trim Toggle Bar
                self.draw_transport_bar(ui, &state);

                // Row 3 (ONLY when Trim is active): Compact 1-line Lossless Trim Strip
                if self.show_trim {
                    ui.add_space(6.0);
                    self.draw_compact_trim_strip(ui, &state);
                }
            });

        if panel_resp.response.hovered() {
            self.controls_hovered = true;
        }
    }

    fn draw_cs6_timeline(&mut self, ui: &mut egui::Ui, state: &crate::player::PlayerState) {
        // Compact 40px normally (Ruler + Track), 52px when Trim is ON (Ruler + Work Area + Track)
        let total_h = if self.show_trim { 50.0 } else { 36.0 };
        let avail_w = ui.available_width().max(120.0);
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(avail_w, total_h), Sense::click_and_drag());
        let painter = ui.painter_at(rect);

        // Sunken CS6 timeline well
        painter.rect_filled(rect, CornerRadius::same(2), CS6_WELL);
        painter.rect_stroke(
            rect,
            CornerRadius::same(2),
            Stroke::new(1.0, CS6_BEVEL_LO),
            StrokeKind::Inside,
        );

        let pad_x = 9.0;
        let inner_left = rect.left() + pad_x;
        let inner_right = rect.right() - pad_x;
        let inner_w = (inner_right - inner_left).max(1.0);

        let ruler_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 1.0, rect.top() + 18.0),
        );
        let workarea_rect = if self.show_trim {
            Some(Rect::from_min_max(
                Pos2::new(rect.left() + 1.0, ruler_rect.bottom()),
                Pos2::new(rect.right() - 1.0, ruler_rect.bottom() + 14.0),
            ))
        } else {
            None
        };
        let track_top = workarea_rect
            .map(|w| w.bottom() + 1.0)
            .unwrap_or(ruler_rect.bottom() + 1.0);
        let track_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, track_top),
            Pos2::new(rect.right() - 1.0, rect.bottom() - 1.0),
        );

        // Ruler bar
        painter.rect_filled(ruler_rect, CornerRadius::ZERO, Color32::from_rgb(36, 36, 36));
        painter.hline(
            ruler_rect.x_range(),
            ruler_rect.bottom(),
            Stroke::new(1.0, CS6_GUTTER),
        );

        if let Some(wa) = workarea_rect {
            painter.rect_filled(wa, CornerRadius::ZERO, Color32::from_rgb(24, 24, 24));
            painter.hline(wa.x_range(), wa.bottom(), Stroke::new(1.0, CS6_GUTTER));
        }

        let duration = state.duration;
        if !state.is_loaded || duration <= 0.0 {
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

        // 1. Clean Time Ruler ticks & timestamps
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
                    (ruler_rect.bottom() - 6.0)..=ruler_rect.bottom(),
                    Stroke::new(1.0, Color32::from_rgb(122, 122, 122)),
                );
                if x < inner_right - 34.0 {
                    painter.text(
                        Pos2::new(x + 3.0, ruler_rect.top() + 2.0),
                        Align2::LEFT_TOP,
                        format_time_compact(t),
                        FontId::monospace(9.0),
                        CS6_TEXT_DIM,
                    );
                }
            } else {
                painter.vline(
                    x,
                    (ruler_rect.bottom() - 3.0)..=ruler_rect.bottom(),
                    Stroke::new(1.0, Color32::from_rgb(72, 72, 72)),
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

        // 2. Clean Steel-Blue CS6 Footage Bar (zero cluttered text inside!)
        let clip_bar = Rect::from_min_max(
            Pos2::new(inner_left, track_rect.top() + 3.0),
            Pos2::new(inner_right, track_rect.bottom() - 3.0),
        );
        if self.show_trim {
            // Dimmed outside Work Area, steel-blue inside
            painter.rect_filled(clip_bar, CornerRadius::same(1), AE_FOOTAGE_DIM);
            let active_clip = Rect::from_min_max(
                Pos2::new(wa_start_x.max(clip_bar.left()), clip_bar.top()),
                Pos2::new(wa_end_x.min(clip_bar.right()), clip_bar.bottom()),
            );
            if active_clip.width() > 1.0 {
                painter.rect_filled(active_clip, CornerRadius::same(1), AE_FOOTAGE_BAR);
                painter.hline(
                    active_clip.x_range(),
                    active_clip.top() + 1.0,
                    Stroke::new(1.0, AE_FOOTAGE_HI),
                );
            }
        } else {
            // Clean base track + classic AE blue played fill
            painter.rect_filled(clip_bar, CornerRadius::same(1), Color32::from_rgb(44, 52, 60));
            let played = Rect::from_min_max(
                clip_bar.min,
                Pos2::new(cti_x.clamp(clip_bar.left(), clip_bar.right()), clip_bar.max.y),
            );
            if played.width() > 1.0 {
                painter.rect_filled(played, CornerRadius::same(1), AE_FOOTAGE_BAR);
                painter.hline(
                    played.x_range(),
                    played.top() + 1.0,
                    Stroke::new(1.0, AE_FOOTAGE_HI),
                );
            }
        }
        painter.rect_stroke(
            clip_bar,
            CornerRadius::same(1),
            Stroke::new(1.0, CS6_BEVEL_LO),
            StrokeKind::Inside,
        );

        // 3. Work Area Bracket Bar (only when Trim is active)
        if let Some(wa) = workarea_rect {
            let wa_bar = Rect::from_min_max(
                Pos2::new(wa_start_x, wa.top() + 2.0),
                Pos2::new(wa_end_x, wa.bottom() - 2.0),
            );
            painter.rect_filled(wa_bar, CornerRadius::same(1), AE_WORKAREA_BAR);
            painter.rect_stroke(
                wa_bar,
                CornerRadius::same(1),
                Stroke::new(1.0, CS6_BEVEL_LO),
                StrokeKind::Inside,
            );
            let in_h = Rect::from_min_max(
                Pos2::new(wa_start_x - 3.0, wa.top() + 1.0),
                Pos2::new(wa_start_x + 5.0, wa.bottom() - 1.0),
            );
            let out_h = Rect::from_min_max(
                Pos2::new(wa_end_x - 5.0, wa.top() + 1.0),
                Pos2::new(wa_end_x + 3.0, wa.bottom() - 1.0),
            );
            for h in [in_h, out_h] {
                painter.rect_filled(h, CornerRadius::same(1), AE_GOLD);
                painter.rect_stroke(
                    h,
                    CornerRadius::same(1),
                    Stroke::new(1.0, CS6_BEVEL_LO),
                    StrokeKind::Inside,
                );
            }
        }

        // 4. Pointer Interaction
        if let Some(pos) = response.hover_pos() {
            let in_wa_y = workarea_rect
                .is_some_and(|w| pos.y >= w.top() - 2.0 && pos.y <= w.bottom() + 2.0);
            if in_wa_y && ((pos.x - wa_start_x).abs() <= 9.0 || (pos.x - wa_end_x).abs() <= 9.0) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            } else if in_wa_y && pos.x > wa_start_x + 9.0 && pos.x < wa_end_x - 9.0 {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            } else {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }

            let hover_t = x_to_time(pos.x);
            let tip = if self.show_trim {
                format_time_short_ms(hover_t)
            } else {
                format_time_compact(hover_t)
            };
            let galley = painter.layout_no_wrap(tip, FontId::monospace(9.5), CS6_TEXT_BRIGHT);
            let pill_center = Pos2::new(
                pos.x.clamp(rect.left() + 34.0, rect.right() - 34.0),
                ruler_rect.center().y,
            );
            let pill = Rect::from_center_size(pill_center, galley.size() + Vec2::new(8.0, 3.0));
            painter.rect_filled(pill, CornerRadius::same(2), Color32::from_rgb(18, 18, 18));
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
                let in_wa_y = workarea_rect
                    .is_some_and(|w| pos.y >= w.top() - 3.0 && pos.y <= w.bottom() + 3.0);
                if in_wa_y && (pos.x - wa_start_x).abs() <= 10.0 {
                    self.timeline_drag = TimelineDrag::WorkAreaStart;
                } else if in_wa_y && (pos.x - wa_end_x).abs() <= 10.0 {
                    self.timeline_drag = TimelineDrag::WorkAreaEnd;
                } else if in_wa_y && pos.x > wa_start_x + 10.0 && pos.x < wa_end_x - 10.0 {
                    let grab_t = x_to_time(pos.x);
                    self.timeline_drag = TimelineDrag::WorkAreaSlide {
                        grab_offset_ms: ((grab_t - self.trim_start) * 1000.0) as i64,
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
                        grab_offset_ms,
                        span_ms,
                    } => {
                        let span = (span_ms as f64 / 1000.0).clamp(0.05, duration);
                        let new_start = (t - (grab_offset_ms as f64 / 1000.0))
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

        // 5. Classic AE CS6 CTI (Blue Shield + Crisp Vertical Red Hairline)
        painter.vline(
            cti_x,
            (ruler_rect.top() + 8.0)..=rect.bottom(),
            Stroke::new(1.5, AE_CTI_RED),
        );
        let head_top = ruler_rect.top() + 1.0;
        let head_mid = ruler_rect.top() + 7.0;
        let head_tip = ruler_rect.top() + 12.0;
        let cti_poly = vec![
            Pos2::new(cti_x - 5.0, head_top),
            Pos2::new(cti_x + 5.0, head_top),
            Pos2::new(cti_x + 5.0, head_mid),
            Pos2::new(cti_x, head_tip),
            Pos2::new(cti_x - 5.0, head_mid),
        ];
        painter.add(Shape::convex_polygon(
            cti_poly,
            AE_BLUE,
            Stroke::new(1.0, CS6_BEVEL_LO),
        ));
    }

    fn draw_transport_bar(&mut self, ui: &mut egui::Ui, state: &crate::player::PlayerState) {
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
        let mut action_loop = false;

        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), 22.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

            // Left: Crisp Vector Transport Controls
            let has_prev = self.playlist_index.is_some_and(|i| i > 0);
            let has_next = self
                .playlist_index
                .is_some_and(|i| i + 1 < self.playlist.len());

            ui.add_enabled_ui(has_prev, |ui| {
                if cs6_icon_btn(ui, VecIcon::Prev, false, AE_BLUE)
                    .on_hover_text("Previous")
                    .clicked()
                {
                    action_prev = true;
                }
            });

            ui.add_enabled_ui(state.is_loaded, |ui| {
                if cs6_icon_btn(ui, VecIcon::FrameBack, false, AE_BLUE)
                    .on_hover_text("Back 1 Frame (, / PgUp)")
                    .clicked()
                {
                    action_frame_back = true;
                }
                let is_playing = state.is_loaded && !state.paused;
                let play_icon = if is_playing {
                    VecIcon::Pause
                } else {
                    VecIcon::Play
                };
                if cs6_icon_btn(ui, play_icon, is_playing, AE_BLUE)
                    .on_hover_text("Play / Pause (Space)")
                    .clicked()
                {
                    action_toggle_pause = true;
                }
                if cs6_icon_btn(ui, VecIcon::FrameFwd, false, AE_BLUE)
                    .on_hover_text("Forward 1 Frame (. / PgDn)")
                    .clicked()
                {
                    action_frame_fwd = true;
                }
            });

            ui.add_enabled_ui(has_next, |ui| {
                if cs6_icon_btn(ui, VecIcon::Next, false, AE_BLUE)
                    .on_hover_text("Next")
                    .clicked()
                {
                    action_next = true;
                }
            });

            if cs6_icon_btn(ui, VecIcon::Loop, self.loop_video, AE_GOLD)
                .on_hover_text("Loop video (L)")
                .clicked()
            {
                action_loop = true;
            }

            ui.add_space(4.0);

            // Signature AE CS6 Sunken Blue LCD Timecode
            Frame::NONE
                .fill(CS6_WELL)
                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                .corner_radius(CornerRadius::same(2))
                .inner_margin(Margin::symmetric(7, 2))
                .show(ui, |ui| {
                    let tc = if state.is_loaded {
                        format_time_short_ms(state.time_pos)
                    } else {
                        "00:00.0".to_string()
                    };
                    ui.label(
                        RichText::new(tc)
                            .monospace()
                            .strong()
                            .size(12.5)
                            .color(AE_BLUE),
                    );
                });

            ui.label(
                RichText::new(format!("/ {}", format_time_compact(state.duration)))
                    .monospace()
                    .size(11.0)
                    .color(CS6_TEXT_DIM),
            );

            // Right: Trim toggle, Tracks, Speed, Volume
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;

                // Trim toggle button (clean vector scissors + label)
                ui.add_enabled_ui(state.is_loaded, |ui| {
                    if cs6_trim_toggle_btn(ui, self.show_trim)
                        .on_hover_text("Show / Hide Lossless Trim (T)")
                        .clicked()
                    {
                        self.show_trim = !self.show_trim;
                        self.trim_loop_preview &= self.show_trim;
                    }
                });

                cs6_vsep(ui);

                // Subtitle menu
                let sub_tracks: Vec<_> = state
                    .tracks
                    .iter()
                    .filter(|t| t.track_type == "sub")
                    .collect();
                let active_sub = sub_tracks.iter().find(|t| t.selected && state.sub_visible);
                ui.menu_button(
                    RichText::new("SUB")
                        .monospace()
                        .size(10.5)
                        .color(if active_sub.is_some() {
                            AE_BLUE
                        } else {
                            CS6_TEXT_DIM
                        }),
                    |ui| {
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
                        if ui.button("+ Load Subtitle...").clicked() {
                            action_load_sub = true;
                            ui.close();
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{:+.1}s", state.sub_delay)).size(10.5));
                            if ui.small_button("-0.1").clicked() {
                                action_sub_delay = Some(state.sub_delay - 0.1);
                            }
                            if ui.small_button("0").clicked() {
                                action_sub_delay = Some(0.0);
                            }
                            if ui.small_button("+0.1").clicked() {
                                action_sub_delay = Some(state.sub_delay + 0.1);
                            }
                        });
                    },
                );

                // Audio track menu (shown cleanly)
                let audio_tracks: Vec<_> = state
                    .tracks
                    .iter()
                    .filter(|t| t.track_type == "audio")
                    .collect();
                if audio_tracks.len() > 1 {
                    ui.menu_button(
                        RichText::new("AUD").monospace().size(10.5).color(CS6_TEXT),
                        |ui| {
                            if ui
                                .selectable_label(audio_tracks.iter().all(|t| !t.selected), "Off")
                                .clicked()
                            {
                                action_audio = Some(None);
                                ui.close();
                            }
                            for t in &audio_tracks {
                                if ui.selectable_label(t.selected, t.display_label()).clicked() {
                                    action_audio = Some(Some(t.id));
                                    ui.close();
                                }
                            }
                        },
                    );
                }

                // Speed menu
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
                        for &sp in &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0] {
                            if ui
                                .selectable_label(
                                    (state.speed - sp).abs() < 0.01,
                                    format!("{:.2}x", sp),
                                )
                                .clicked()
                            {
                                action_speed = Some(sp);
                                ui.close();
                            }
                        }
                    },
                );

                cs6_vsep(ui);

                // Volume slider + vector speaker icon
                let mut vol = state.volume as f32;
                ui.spacing_mut().slider_width = 74.0;
                if ui
                    .add(
                        egui::Slider::new(&mut vol, 0.0..=150.0)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .on_hover_text(format!("Volume {}%", state.volume.round() as i32))
                    .changed()
                {
                    action_volume = Some(vol as f64);
                }

                let spk_icon = if state.muted || state.volume <= 0.1 {
                    VecIcon::Muted
                } else {
                    VecIcon::Speaker
                };
                if cs6_icon_btn(ui, spk_icon, state.muted, AE_RED)
                    .on_hover_text("Mute (M)")
                    .clicked()
                {
                    action_toggle_mute = true;
                }
            });
        });

        if action_prev {
            self.play_prev();
        }
        if action_next {
            self.play_next();
        }
        if action_load_sub {
            self.open_external_subtitle_dialog();
        }
        if action_loop {
            self.toggle_loop_video();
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

    /// Ultra-clean SINGLE-ROW Lossless Trim bar (only shown when Trim is toggled ON)
    fn draw_compact_trim_strip(
        &mut self,
        ui: &mut egui::Ui,
        state: &crate::player::PlayerState,
    ) {
        let duration = state.duration.max(0.0);
        let mut seek_to: Option<f64> = None;
        let mut do_export = false;
        let mut play_output: Option<PathBuf> = None;

        Frame::NONE
            .fill(CS6_BAR)
            .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), 22.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;

                    if cs6_btn(ui, "In [B]", false, AE_GOLD)
                        .on_hover_text("Set trim start to the current position (B / I)")
                        .clicked()
                    {
                        self.trim_start = state.time_pos.clamp(0.0, duration);
                        if self.trim_end <= self.trim_start + 0.05 {
                            self.trim_end = duration;
                        }
                    }
                    if cs6_time_pill(ui, &format_time_short_ms(self.trim_start))
                        .on_hover_text("Jump to the In point")
                        .clicked()
                    {
                        seek_to = Some(self.trim_start);
                    }

                    if cs6_btn(ui, "Out [N]", false, AE_GOLD)
                        .on_hover_text("Set trim end to the current position (N / O)")
                        .clicked()
                    {
                        self.trim_end = state.time_pos.clamp(0.0, duration);
                        if self.trim_start >= self.trim_end {
                            self.trim_start = 0.0;
                        }
                    }
                    if cs6_time_pill(ui, &format_time_short_ms(self.trim_end))
                        .on_hover_text("Jump to the Out point")
                        .clicked()
                    {
                        seek_to = Some(self.trim_end);
                    }

                    let clip_dur = (self.trim_end - self.trim_start).max(0.0);
                    ui.label(
                        RichText::new(format!("({})", format_time_short_ms(clip_dur)))
                            .monospace()
                            .size(10.5)
                            .color(AE_GOLD),
                    );

                    cs6_vsep(ui);

                    if cs6_btn(ui, "Loop", self.trim_loop_preview, AE_GOLD)
                        .on_hover_text("Loop the trim range (L)")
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
                    if cs6_btn(ui, "Reset", false, AE_BLUE).clicked() {
                        self.trim_start = 0.0;
                        self.trim_end = duration;
                        self.trim_loop_preview = false;
                    }

                    cs6_vsep(ui);

                    egui::ComboBox::from_id_salt("cs6_trim_mode_min")
                        .width(116.0)
                        .selected_text(match self.trim_mode {
                            TrimMode::LosslessCopy => "Lossless Copy",
                            TrimMode::FrameAccurateMatchBitrate => "Frame Accurate",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.trim_mode,
                                TrimMode::LosslessCopy,
                                "Lossless Copy (Instant)",
                            );
                            ui.selectable_value(
                                &mut self.trim_mode,
                                TrimMode::FrameAccurateMatchBitrate,
                                "Frame Accurate (Original Bitrate)",
                            );
                        });

                    ui.checkbox(&mut self.trim_include_subs, "Sub");

                    let can_trim = !self.trimmer.is_running()
                        && self.trimmer.ffmpeg_path.is_some()
                        && state.source_path.is_some()
                        && self.trim_end > self.trim_start + 0.05;

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(can_trim, |ui| {
                            let btn = egui::Button::new(
                                RichText::new("  Save Trim...  ")
                                    .strong()
                                    .size(11.0)
                                    .color(Color32::from_rgb(18, 14, 8)),
                            )
                            .fill(AE_GOLD)
                            .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                            .corner_radius(CornerRadius::same(2));
                            if ui
                                .add(btn)
                                .on_hover_text("Trim while keeping the original bitrate & resolution (Ctrl+E)")
                                .clicked()
                            {
                                do_export = true;
                            }
                        });
                        if self.trimmer.ffmpeg_path.is_none() {
                            ui.label(
                                RichText::new("FFmpeg not found")
                                    .size(10.5)
                                    .color(AE_RED),
                            );
                        }
                    });
                });

                // Compact status strip only while running or finished
                match self.trimmer.current_status() {
                    TrimStatus::Idle => {}
                    TrimStatus::Running {
                        progress,
                        speed,
                        elapsed_secs,
                    } => {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let label = if speed.is_empty() {
                                format!("{:.0}% ({:.1}s)", progress * 100.0, elapsed_secs)
                            } else {
                                format!("{:.0}% · {} · {:.1}s", progress * 100.0, speed, elapsed_secs)
                            };
                            ui.add(
                                egui::ProgressBar::new(progress)
                                    .desired_width(ui.available_width() - 56.0)
                                    .text(label)
                                    .fill(AE_GOLD),
                            );
                            if cs6_btn(ui, "Stop", false, AE_RED).clicked() {
                                self.trimmer.cancel();
                            }
                        });
                    }
                    TrimStatus::Done {
                        output_path,
                        elapsed_secs,
                        output_size_bytes,
                        probe,
                        ..
                    } => {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut msg = format!(
                                "Done ({:.1}s) · {}",
                                elapsed_secs,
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
                            }
                            ui.label(RichText::new(msg).monospace().size(10.5).color(AE_GREEN));
                            if cs6_btn(ui, "Play", false, AE_BLUE).clicked() {
                                play_output = Some(output_path.clone());
                            }
                            if cs6_btn(ui, "Folder", false, AE_BLUE).clicked() {
                                reveal_in_explorer(&output_path);
                            }
                            if cs6_btn(ui, "x", false, AE_RED).clicked() {
                                self.trimmer.reset_status();
                            }
                        });
                    }
                    TrimStatus::Failed { error } => {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Failed: {}", error))
                                    .size(10.5)
                                    .color(AE_RED),
                            );
                            if cs6_btn(ui, "x", false, AE_RED).clicked() {
                                self.trimmer.reset_status();
                            }
                        });
                    }
                    TrimStatus::Cancelled => {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Cancelled.").size(10.5).color(CS6_TEXT_DIM));
                            if cs6_btn(ui, "x", false, AE_BLUE).clicked() {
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
            self.trigger_trim_export();
        }
        if let Some(path) = play_output {
            self.open_media_file(path, false);
        }
    }

    // ========================================================================
    // 4. Spacious Composition Viewport (Maximum Screen Area for Video!)
    // ========================================================================
    fn draw_viewport(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let state = self
            .player
            .as_ref()
            .map(|p| p.state.clone())
            .unwrap_or_default();

        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(CS6_COMP_BG))
            .show(ui, |ui| {
                let available = ui.available_rect_before_wrap();

                // Images still open when libmpv isn't installed
                if self.image.is_some() {
                    self.draw_image(ui, ctx, available);
                    return;
                }

                if let Some(err) = self.init_error.clone() {
                    self.draw_error_state(ui, &err);
                    return;
                }

                if state.is_loaded {
                    let response = ui.allocate_rect(available, Sense::click());

                    if let Some(renderer) = self.renderer.clone() {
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
                                self.show_toast(format!("Vol {}%", v.round() as i32));
                            }
                        }
                    }
                }

                if let Some(err) = state.last_error {
                    egui::Area::new(Id::unique("cs6_err_min"))
                        .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -16.0))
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

    fn draw_error_state(&self, ui: &mut egui::Ui, err: &str) {
        ui.centered_and_justified(|ui| {
            Frame::NONE
                .fill(Color32::from_rgb(44, 24, 24))
                .stroke(Stroke::new(1.0, AE_RED))
                .corner_radius(CornerRadius::same(2))
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_max_width(480.0);
                    ui.label(RichText::new(err).monospace().size(11.0).color(CS6_TEXT_BRIGHT));
                });
        });
    }

    // ========================================================================
    // 5. Overlays & Dialogs
    // ========================================================================
    fn draw_overlays(&mut self, ctx: &egui::Context) {
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            egui::Area::new(Id::unique("cs6_drop_min"))
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .order(Order::Foreground)
                .show(ctx, |ui| {
                    Frame::NONE
                        .fill(Color32::from_rgba_premultiplied(30, 30, 30, 240))
                        .stroke(Stroke::new(2.0, AE_GOLD))
                        .corner_radius(CornerRadius::same(2))
                        .inner_margin(Margin::symmetric(20, 12))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Drop a file to open it")
                                    .strong()
                                    .size(13.0)
                                    .color(AE_GOLD),
                            );
                        });
                });
        }

        if let Some(ref toast) = self.toast {
            if Instant::now() < toast.until {
                egui::Area::new(Id::unique("cs6_toast_min"))
                    .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 40.0))
                    .order(Order::Foreground)
                    .interactable(false)
                    .show(ctx, |ui| {
                        Frame::NONE
                            .fill(Color32::from_rgba_premultiplied(26, 26, 26, 232))
                            .stroke(Stroke::new(1.0, AE_BLUE))
                            .corner_radius(CornerRadius::same(2))
                            .inner_margin(Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(&toast.text)
                                        .monospace()
                                        .size(11.0)
                                        .color(CS6_TEXT_BRIGHT),
                                );
                            });
                    });
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
            } else {
                self.toast = None;
            }
        }

        if self.show_url_dialog {
            let mut open = self.show_url_dialog;
            let mut submit = false;
            egui::Window::new("Open Stream URL")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.url_input)
                            .desired_width(f32::INFINITY)
                            .hint_text("https://..."),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if cs6_btn(ui, "Play", true, AE_BLUE).clicked() {
                                submit = true;
                            }
                            if cs6_btn(ui, "Cancel", false, AE_BLUE).clicked() {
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
                    self.open_url(&url);
                }
            }
        }

        if self.show_shortcuts_dialog {
            let mut open = self.show_shortcuts_dialog;
            egui::Window::new("Keyboard Shortcuts")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(340.0);
                    let rows = [
                        ("Space", "Play / Pause"),
                        ("Left / Right", "Seek 5s (Shift = 1s)"),
                        (", / . or PgUp/Dn", "Previous / Next Frame"),
                        ("B / N (or I / O)", "Set Trim In / Out"),
                        ("T", "Toggle Trim"),
                        ("L", "Loop Video (Trim open: loop range)"),
                        ("Ctrl/Cmd + E", "Save Lossless Trim"),
                        ("Up / Down / Scroll", "Volume (M = Mute)"),
                        ("[ / ] / Backspace", "Playback Speed"),
                        ("S / Z / X", "Subtitle / Delay"),
                        ("P / Tab / F", "Playlist / Info / Fullscreen"),
                        ("F12 / R", "PNG Snapshot / Rotate 90°"),
                        ("Image: C / Enter", "Crop / Apply"),
                        ("Image: R / H / V", "Rotate / Flip"),
                        ("Image: 0 / 1", "Fit Window / 100%"),
                        ("Image: Ctrl/Cmd+S, Z", "Save / Undo"),
                    ];
                    for (k, v) in rows {
                        cs6_info_row(ui, k, v);
                    }
                });
            if !open {
                self.show_shortcuts_dialog = false;
            }
        }

        self.draw_update_dialog(ctx);
        self.draw_discard_prompt(ctx);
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
                    self.show_toast(format!("Hitam v{} is up to date", current));
                }
                UpdateState::Error {
                    message,
                    manual: true,
                } => {
                    self.update_feedback_handled = true;
                    self.show_toast(format!("Update check failed: {}", message));
                }
                _ => {}
            }
        }

        if let UpdateState::ReadyToInstall { ref msi_path, .. } = state {
            if !self.update_install_launched {
                self.update_install_launched = true;
                match launch_msi_installer(msi_path) {
                    Ok(()) => {
                        self.show_toast("Opening the installer...");
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    Err(e) => self.show_toast(e),
                }
            }
        }

        if !self.show_update_dialog {
            return;
        }

        let mut open = self.show_update_dialog;
        let cur_ver = effective_current_version();

        egui::Window::new("Hitam Update")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(430.0);
                ui.set_max_width(480.0);

                match state {
                    UpdateState::UpdateAvailable(rel) => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("v{} -> v{}", cur_ver, rel.version))
                                    .monospace()
                                    .strong()
                                    .size(14.0)
                                    .color(AE_GREEN),
                            );
                            if cfg!(windows) && rel.msi_size > 0 {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!("MSI · {}", format_bytes(rel.msi_size)))
                                            .monospace()
                                            .size(10.5)
                                            .color(CS6_TEXT_DIM),
                                    );
                                });
                            }
                        });
                        if !rel.body.trim().is_empty() {
                            ui.add_space(6.0);
                            Frame::NONE
                                .fill(CS6_WELL)
                                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                .corner_radius(CornerRadius::same(2))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical()
                                        .max_height(150.0)
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(rel.body.trim())
                                                    .size(11.0)
                                                    .color(CS6_TEXT),
                                            );
                                        });
                                });
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            // The MSI installer is Windows-only; macOS/Linux go to the release page
                            if !cfg!(windows) {
                                if cs6_btn(ui, "Open Download Page", true, AE_GREEN).clicked() {
                                    open_url_in_browser(&rel.html_url);
                                }
                            } else if rel.msi_download_url.is_some() {
                                let btn = egui::Button::new(
                                    RichText::new("  Download & Install Update (.msi)  ")
                                        .strong()
                                        .size(11.5)
                                        .color(Color32::from_rgb(12, 22, 14)),
                                )
                                .fill(AE_GREEN)
                                .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
                                .corner_radius(CornerRadius::same(2));
                                if ui.add(btn).clicked() {
                                    self.update_install_launched = false;
                                    self.updater
                                        .download_msi(rel.clone(), Arc::clone(&self.update_wakeup));
                                }
                            }
                            if cs6_btn(ui, "GitHub", false, AE_BLUE).clicked() {
                                open_url_in_browser(&rel.html_url);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if cs6_btn(ui, "Later", false, AE_BLUE).clicked() {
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
                            RichText::new(format!("Downloading v{}...", release.version))
                                .size(12.5)
                                .color(CS6_TEXT_BRIGHT),
                        );
                        ui.add_space(6.0);
                        let prog = if total > 0 {
                            format!(
                                "{} / {} ({:.0}%)",
                                format_bytes(downloaded),
                                format_bytes(total),
                                frac * 100.0
                            )
                        } else {
                            format!("{}...", format_bytes(downloaded))
                        };
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_width(ui.available_width())
                                .text(prog)
                                .fill(AE_BLUE),
                        );
                        ui.add_space(8.0);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if cs6_btn(ui, "Cancel", false, AE_RED).clicked() {
                                self.updater.cancel();
                            }
                        });
                    }
                    UpdateState::ReadyToInstall { release, msi_path } => {
                        ui.label(
                            RichText::new(format!("Hitam v{} is ready to install.", release.version))
                                .color(AE_GREEN),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if cs6_btn(ui, "Install Now", true, AE_GREEN).clicked() {
                                if launch_msi_installer(&msi_path).is_ok() {
                                    ctx.send_viewport_cmd(ViewportCommand::Close);
                                }
                            }
                            if cs6_btn(ui, "Folder", false, AE_BLUE).clicked() {
                                reveal_in_explorer(&msi_path);
                            }
                        });
                    }
                    UpdateState::Error { message, .. } => {
                        ui.label(RichText::new(message).color(AE_RED).size(11.5));
                        ui.add_space(8.0);
                        if cs6_btn(ui, "Try Again", false, AE_BLUE).clicked() {
                            self.trigger_manual_update_check();
                        }
                    }
                    _ => {
                        ui.label(
                            RichText::new(format!("Hitam v{} is up to date.", cur_ver))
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
    // Also runs while minimized, so the playlist keeps auto-advancing
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.trim_wakeup.clear();
        self.update_wakeup.clear();
        #[cfg(target_os = "macos")]
        self.open_paths(super::mac::take_opened_files());

        let mut advance = false;
        if let Some(player) = self.player.as_mut() {
            let newly_loaded = player.poll_events().newly_loaded;
            if self.image.is_some() {
                // Ignore leftover events from the previous video
                player.state.is_loaded = false;
            }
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
                && (player.state.time_pos >= self.trim_end
                    || player.state.time_pos < self.trim_start - 0.5)
            {
                player.seek_absolute(self.trim_start);
            }

            if self.auto_advance
                && !self.trim_loop_preview
                && player.state.is_loaded
                && player.state.eof_reached
                && !self.eof_handled_for_current
            {
                self.eof_handled_for_current = true;
                advance = true;
            }
        }
        if advance {
            self.play_next();
        }
        self.sync_loop();

        let desired_title = match (&self.image, &self.player) {
            (Some(v), _) => {
                let name = v.doc.path.file_name().unwrap_or_default().to_string_lossy();
                let mark = if v.doc.is_dirty() { "* " } else { "" };
                format!("{mark}{name} — Hitam")
            }
            (None, Some(p)) if p.state.is_loaded && !p.state.title.is_empty() => {
                format!("{} — Hitam", p.state.title)
            }
            _ => "Hitam".to_string(),
        };
        if desired_title != self.last_window_title {
            self.last_window_title = desired_title.clone();
            ctx.send_viewport_cmd(ViewportCommand::Title(desired_title));
        }

        // Hold the window close while the image has unsaved changes
        if ctx.input(|i| i.viewport().close_requested()) && self.image_is_dirty() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            self.pending_discard = Some(image_view::Pending::Close);
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        if pointer_pos != self.last_pointer_pos && pointer_pos.is_some() {
            self.last_pointer_pos = pointer_pos;
            self.last_interaction = Instant::now();
        }
        if ctx.input(|i| i.pointer.any_down()) {
            self.last_interaction = Instant::now();
        }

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

        if show_chrome {
            self.draw_top_bar(ui, &ctx);
            self.draw_bottom_dock(ui);
            if self.show_right_dock {
                self.draw_right_dock(ui);
            }
        }
        self.draw_viewport(ui, &ctx);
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
        if let Some(renderer) = self.renderer.take() {
            if let Ok(mut r) = renderer.lock() {
                r.destroy(gl);
            }
        }
        if let Some(player) = self.player.as_mut() {
            player.shutdown();
        }
    }
}

// ============================================================================
// Theme, Beveled CS6 Widgets & Crisp Vector-Drawn Icons (Zero Missing Glyphs!)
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
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CS6_BEVEL_LO);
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

    style.visuals = v;
    ctx.set_global_style(style);
}

fn paint_cs6_button_bg(
    painter: &egui::Painter,
    rect: Rect,
    active: bool,
    hovered: bool,
    down: bool,
    accent: Color32,
) {
    let fill = if active || down {
        CS6_PRESSED
    } else if hovered {
        CS6_RAISED_HOVER
    } else {
        CS6_RAISED
    };
    painter.rect_filled(rect, CornerRadius::same(2), fill);

    if active || down {
        painter.hline(
            (rect.left() + 1.0)..=(rect.right() - 1.0),
            rect.top() + 1.0,
            Stroke::new(1.0, Color32::from_rgb(16, 16, 16)),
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
        Color32::from_rgb(92, 92, 92)
    } else {
        CS6_BEVEL_LO
    };
    painter.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
}

fn cs6_btn(ui: &mut egui::Ui, label: &str, active: bool, accent: Color32) -> egui::Response {
    let font_id = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font_id, CS6_TEXT);
    let desired = Vec2::new((galley.size().x + 14.0).max(24.0), 21.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() && ui.is_enabled();
        let down = response.is_pointer_button_down_on();
        let painter = ui.painter();
        paint_cs6_button_bg(painter, rect, active, hovered, down, accent);

        let col = if !ui.is_enabled() {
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
            col,
        );
    }

    response
}

fn cs6_icon_btn(
    ui: &mut egui::Ui,
    icon: VecIcon,
    active: bool,
    accent: Color32,
) -> egui::Response {
    let w = match icon {
        VecIcon::Play | VecIcon::Pause => 28.0,
        _ => 23.0,
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(w, 21.0), Sense::click());

    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() && ui.is_enabled();
        let down = response.is_pointer_button_down_on();
        let painter = ui.painter();
        paint_cs6_button_bg(painter, rect, active, hovered, down, accent);

        let col = if !ui.is_enabled() {
            Color32::from_rgb(90, 90, 90)
        } else if active {
            accent
        } else if hovered {
            CS6_TEXT_BRIGHT
        } else {
            CS6_TEXT
        };
        paint_vec_icon(painter, rect.center(), icon, col);
    }

    response
}

fn cs6_trim_toggle_btn(ui: &mut egui::Ui, active: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(56.0, 21.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() && ui.is_enabled();
        let down = response.is_pointer_button_down_on();
        let painter = ui.painter();
        paint_cs6_button_bg(painter, rect, active, hovered, down, AE_GOLD);

        let col = if !ui.is_enabled() {
            Color32::from_rgb(90, 90, 90)
        } else if active {
            AE_GOLD
        } else if hovered {
            CS6_TEXT_BRIGHT
        } else {
            CS6_TEXT
        };
        paint_vec_icon(
            painter,
            Pos2::new(rect.left() + 11.0, rect.center().y),
            VecIcon::Trim,
            col,
        );
        painter.text(
            Pos2::new(rect.left() + 22.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Trim",
            FontId::proportional(11.0),
            col,
        );
    }
    response
}

fn paint_vec_icon(painter: &egui::Painter, c: Pos2, icon: VecIcon, col: Color32) {
    match icon {
        VecIcon::Play => {
            let pts = vec![
                Pos2::new(c.x - 3.5, c.y - 5.0),
                Pos2::new(c.x - 3.5, c.y + 5.0),
                Pos2::new(c.x + 5.0, c.y),
            ];
            painter.add(Shape::convex_polygon(pts, col, Stroke::NONE));
        }
        VecIcon::Pause => {
            let r1 = Rect::from_min_max(
                Pos2::new(c.x - 4.0, c.y - 4.5),
                Pos2::new(c.x - 1.2, c.y + 4.5),
            );
            let r2 = Rect::from_min_max(
                Pos2::new(c.x + 1.2, c.y - 4.5),
                Pos2::new(c.x + 4.0, c.y + 4.5),
            );
            painter.rect_filled(r1, CornerRadius::ZERO, col);
            painter.rect_filled(r2, CornerRadius::ZERO, col);
        }
        VecIcon::Prev => {
            let bar = Rect::from_min_max(
                Pos2::new(c.x - 4.5, c.y - 4.0),
                Pos2::new(c.x - 2.8, c.y + 4.0),
            );
            painter.rect_filled(bar, CornerRadius::ZERO, col);
            let tri = vec![
                Pos2::new(c.x + 4.5, c.y - 4.2),
                Pos2::new(c.x + 4.5, c.y + 4.2),
                Pos2::new(c.x - 2.2, c.y),
            ];
            painter.add(Shape::convex_polygon(tri, col, Stroke::NONE));
        }
        VecIcon::Next => {
            let bar = Rect::from_min_max(
                Pos2::new(c.x + 2.8, c.y - 4.0),
                Pos2::new(c.x + 4.5, c.y + 4.0),
            );
            painter.rect_filled(bar, CornerRadius::ZERO, col);
            let tri = vec![
                Pos2::new(c.x - 4.5, c.y - 4.2),
                Pos2::new(c.x - 4.5, c.y + 4.2),
                Pos2::new(c.x + 2.2, c.y),
            ];
            painter.add(Shape::convex_polygon(tri, col, Stroke::NONE));
        }
        VecIcon::FrameBack => {
            let tri = vec![
                Pos2::new(c.x + 2.0, c.y - 3.8),
                Pos2::new(c.x + 2.0, c.y + 3.8),
                Pos2::new(c.x - 3.5, c.y),
            ];
            painter.add(Shape::convex_polygon(tri, col, Stroke::NONE));
            painter.vline(c.x + 3.8, (c.y - 3.5)..=(c.y + 3.5), Stroke::new(1.4, col));
        }
        VecIcon::FrameFwd => {
            let tri = vec![
                Pos2::new(c.x - 2.0, c.y - 3.8),
                Pos2::new(c.x - 2.0, c.y + 3.8),
                Pos2::new(c.x + 3.5, c.y),
            ];
            painter.add(Shape::convex_polygon(tri, col, Stroke::NONE));
            painter.vline(c.x - 3.8, (c.y - 3.5)..=(c.y + 3.5), Stroke::new(1.4, col));
        }
        VecIcon::Speaker => {
            let box_r = Rect::from_min_max(
                Pos2::new(c.x - 5.5, c.y - 2.2),
                Pos2::new(c.x - 2.5, c.y + 2.2),
            );
            painter.rect_filled(box_r, CornerRadius::ZERO, col);
            let cone = vec![
                Pos2::new(c.x - 2.8, c.y - 2.2),
                Pos2::new(c.x + 1.2, c.y - 4.8),
                Pos2::new(c.x + 1.2, c.y + 4.8),
                Pos2::new(c.x - 2.8, c.y + 2.2),
            ];
            painter.add(Shape::convex_polygon(cone, col, Stroke::NONE));
            painter.line_segment(
                [Pos2::new(c.x + 3.2, c.y - 2.4), Pos2::new(c.x + 3.2, c.y + 2.4)],
                Stroke::new(1.3, col),
            );
            painter.line_segment(
                [Pos2::new(c.x + 5.2, c.y - 4.0), Pos2::new(c.x + 5.2, c.y + 4.0)],
                Stroke::new(1.3, col),
            );
        }
        VecIcon::Muted => {
            let box_r = Rect::from_min_max(
                Pos2::new(c.x - 5.5, c.y - 2.2),
                Pos2::new(c.x - 2.5, c.y + 2.2),
            );
            painter.rect_filled(box_r, CornerRadius::ZERO, col);
            let cone = vec![
                Pos2::new(c.x - 2.8, c.y - 2.2),
                Pos2::new(c.x + 0.8, c.y - 4.5),
                Pos2::new(c.x + 0.8, c.y + 4.5),
                Pos2::new(c.x - 2.8, c.y + 2.2),
            ];
            painter.add(Shape::convex_polygon(cone, col, Stroke::NONE));
            painter.line_segment(
                [Pos2::new(c.x + 2.6, c.y - 2.6), Pos2::new(c.x + 6.0, c.y + 2.6)],
                Stroke::new(1.4, col),
            );
            painter.line_segment(
                [Pos2::new(c.x + 6.0, c.y - 2.6), Pos2::new(c.x + 2.6, c.y + 2.6)],
                Stroke::new(1.4, col),
            );
        }
        VecIcon::Trim => {
            // Crisp AE Work Area brackets [ ]
            let s = Stroke::new(1.6, col);
            painter.line_segment([Pos2::new(c.x - 4.0, c.y - 4.0), Pos2::new(c.x - 4.0, c.y + 4.0)], s);
            painter.line_segment([Pos2::new(c.x - 4.0, c.y - 4.0), Pos2::new(c.x - 1.5, c.y - 4.0)], s);
            painter.line_segment([Pos2::new(c.x - 4.0, c.y + 4.0), Pos2::new(c.x - 1.5, c.y + 4.0)], s);

            painter.line_segment([Pos2::new(c.x + 4.0, c.y - 4.0), Pos2::new(c.x + 4.0, c.y + 4.0)], s);
            painter.line_segment([Pos2::new(c.x + 1.5, c.y - 4.0), Pos2::new(c.x + 4.0, c.y - 4.0)], s);
            painter.line_segment([Pos2::new(c.x + 1.5, c.y + 4.0), Pos2::new(c.x + 4.0, c.y + 4.0)], s);
        }
        VecIcon::Loop => {
            // Two arrows chasing each other: top one points right, bottom one points left
            let s = Stroke::new(1.3, col);
            let at = |dx: f32, dy: f32| Pos2::new(c.x + dx, c.y + dy);
            painter.line_segment([at(-5.0, -3.0), at(2.0, -3.0)], s);
            painter.line_segment([at(-5.0, -3.0), at(-5.0, 0.5)], s);
            painter.add(Shape::convex_polygon(
                vec![at(1.5, -5.8), at(5.5, -3.0), at(1.5, -0.2)],
                col,
                Stroke::NONE,
            ));
            painter.line_segment([at(-2.0, 3.0), at(5.0, 3.0)], s);
            painter.line_segment([at(5.0, -0.5), at(5.0, 3.0)], s);
            painter.add(Shape::convex_polygon(
                vec![at(-1.5, 0.2), at(-1.5, 5.8), at(-5.5, 3.0)],
                col,
                Stroke::NONE,
            ));
        }
        VecIcon::Fullscreen => {
            let s = Stroke::new(1.4, col);
            let d = 4.5;
            let l = 2.6;
            // Top-left
            painter.line_segment([Pos2::new(c.x - d, c.y - d), Pos2::new(c.x - d + l, c.y - d)], s);
            painter.line_segment([Pos2::new(c.x - d, c.y - d), Pos2::new(c.x - d, c.y - d + l)], s);
            // Top-right
            painter.line_segment([Pos2::new(c.x + d, c.y - d), Pos2::new(c.x + d - l, c.y - d)], s);
            painter.line_segment([Pos2::new(c.x + d, c.y - d), Pos2::new(c.x + d, c.y - d + l)], s);
            // Bottom-left
            painter.line_segment([Pos2::new(c.x - d, c.y + d), Pos2::new(c.x - d + l, c.y + d)], s);
            painter.line_segment([Pos2::new(c.x - d, c.y + d), Pos2::new(c.x - d, c.y + d - l)], s);
            // Bottom-right
            painter.line_segment([Pos2::new(c.x + d, c.y + d), Pos2::new(c.x + d - l, c.y + d)], s);
            painter.line_segment([Pos2::new(c.x + d, c.y + d), Pos2::new(c.x + d, c.y + d - l)], s);
        }
    }
}

fn cs6_time_pill(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .monospace()
                .size(10.5)
                .color(AE_BLUE),
        )
        .fill(CS6_WELL)
        .stroke(Stroke::new(1.0, CS6_BEVEL_LO))
        .corner_radius(CornerRadius::same(2)),
    )
}

fn cs6_dock_tab(ui: &mut egui::Ui, title: &str, active: bool) -> egui::Response {
    let font_id = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(title.to_string(), font_id, CS6_TEXT);
    let desired = Vec2::new(galley.size().x + 16.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if active { CS6_PANEL } else { CS6_BAR };
        painter.rect_filled(rect, CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, fill);
        if active {
            painter.hline(
                (rect.left() + 1.0)..=(rect.right() - 1.0),
                rect.top() + 1.0,
                Stroke::new(2.0, AE_GOLD),
            );
        }
        painter.text(
            rect.center() + Vec2::new(0.0, 1.0),
            Align2::CENTER_CENTER,
            title,
            FontId::proportional(11.0),
            if active { CS6_TEXT_BRIGHT } else { CS6_TEXT_DIM },
        );
    }

    response
}

fn cs6_vsep(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(4.0, 16.0), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, CS6_BEVEL_LO));
    ui.painter().vline(
        rect.center().x + 1.0,
        rect.y_range(),
        Stroke::new(1.0, CS6_LINE_SUBTLE),
    );
}

fn cs6_info_row(ui: &mut egui::Ui, key: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(108.0, 16.0),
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

fn short_codec_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let low = trimmed.to_ascii_lowercase();
    if low.contains("h.264") || low.contains("h264") || low.contains("avc") {
        return "H.264".to_string();
    }
    if low.contains("hevc") || low.contains("h.265") || low.contains("h265") {
        return "HEVC".to_string();
    }
    if low.contains("av1") {
        return "AV1".to_string();
    }
    if low.contains("vp9") {
        return "VP9".to_string();
    }
    if low.contains("vp8") {
        return "VP8".to_string();
    }
    if low.contains("prores") {
        return "ProRes".to_string();
    }
    if low.contains("aac") {
        return "AAC".to_string();
    }
    if low.contains("opus") {
        return "Opus".to_string();
    }
    if low.contains("flac") {
        return "FLAC".to_string();
    }
    if low.contains("mp3") {
        return "MP3".to_string();
    }
    trimmed
        .split(['/', '('])
        .next()
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

fn choose_ruler_step(duration: f64, width_px: f32) -> f64 {
    let min_px_per_label = 72.0;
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

pub fn format_time_short_ms(secs: f64) -> String {
    let clamped = secs.max(0.0);
    let tenths = ((clamped * 10.0).floor() as u64) % 10;
    let total = clamped.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{:02}:{:02}:{:02}.{}", h, m, s, tenths)
    } else {
        format!("{:02}:{:02}.{}", m, s, tenths)
    }
}

pub fn format_bitrate(bps: f64) -> String {
    if bps <= 0.0 {
        "-".to_string()
    } else if bps >= 1_000_000.0 {
        format!("{:.1} Mbps", bps / 1_000_000.0)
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
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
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
        out.push_str("...");
        out
    }
}
