use crate::gdi::*;
use crate::image_doc::{IMAGE_EXTENSIONS, is_image_file};
use crate::player::{MpvPlayer, PlayerState, WakeupSignal};
use crate::trimmer::{
    TrimController, TrimMode, TrimRequest, TrimStatus, reveal_in_explorer,
    suggested_trim_output_path,
};
use crate::updater::{
    CURRENT_VERSION, ReleaseInfo, UpdateController, UpdateState, effective_current_version,
    launch_msi_installer, open_url_in_browser, releases_page_url,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegCreateKeyW,
    RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, HDROP, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
    SHChangeNotify, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[path = "ui_image.rs"]
mod ui_image;

const WM_APP_MPV_WAKEUP: u32 = WM_APP + 1;
const WM_APP_TRIM_WAKEUP: u32 = WM_APP + 2;
const WM_APP_UPDATE_WAKEUP: u32 = WM_APP + 3;
const WM_APP_OPEN_INITIAL: u32 = WM_APP + 4;

const TIMER_HUD: usize = 1;

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const MEDIA_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "ts", "m2ts", "mts", "mpg", "mpeg",
    "3gp", "gif", "ogv", "vob", "asf", "rmvb", "divx", "f4v", "mp3", "flac", "wav", "ogg", "opus", "aac",
    "m4a", "wma", "alac", "aiff",
];
const VIDEO_THUMB_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "ts", "m2ts", "mts", "mpg", "mpeg",
    "3gp", "ogv", "vob", "asf", "rmvb", "divx", "f4v",
];
const THUMB_PROVIDER_CLSID: &str = "{B7A4E319-5C82-4F6E-9D1A-3E8C72F4B601}";
const THUMB_HANDLER_IID: &str = "{e357fccd-a995-4576-b01f-234630154e96}";
const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "idx", "sup", "lrc"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragMode {
    None,
    Playhead,
    WorkAreaStart,
    WorkAreaEnd,
    WorkAreaSlide { grab_offset_ms: i64, span_ms: i64 },
    Volume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightTab {
    List,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitId {
    None,
    MenuFile,
    MenuVideo,
    MenuHelp,
    UpdateBtn,
    ListBtn,
    InfoBtn,
    FsBtn,
    // Right dock
    TabList,
    TabInfo,
    CloseDock,
    ListAdd,
    ListClear,
    ListAutoNext,
    ListRow(usize),
    ListDel(usize),
    // Bottom timeline & transport
    Timeline,
    Prev,
    FrameBack,
    PlayPause,
    FrameFwd,
    Next,
    Loop,
    Mute,
    VolumeTrack,
    SpeedMenu,
    AudioMenu,
    SubMenu,
    TrimToggle,
    // Trim bar
    TrimIn,
    TrimInJump,
    TrimOut,
    TrimOutJump,
    TrimLoop,
    TrimReset,
    TrimModeMenu,
    TrimSubCheck,
    TrimExport,
    TrimStop,
    TrimPlayOut,
    TrimOpenFolder,
    TrimDismiss,
    // Image toolbar
    Image(ui_image::ImgBtn),
    // Video surface
    VideoArea,
}

#[derive(Default)]
struct LayoutCache {
    win_w: i32,
    win_h: i32,
    top_bar: IRect,
    bottom_dock: IRect,
    right_dock: IRect,
    video_rect: IRect,
    timeline: IRect,
    ruler: IRect,
    workarea: Option<IRect>,
    track: IRect,
    tl_inner_left: i32,
    tl_inner_right: i32,
    vol_track: IRect,
    list_area: IRect,
    hits: Vec<(IRect, HitId)>,
}

impl LayoutCache {
    fn hit_test(&self, x: i32, y: i32) -> HitId {
        for &(r, id) in self.hits.iter().rev() {
            if r.contains(x, y) {
                return id;
            }
        }
        if self.video_rect.contains(x, y) {
            return HitId::VideoArea;
        }
        HitId::None
    }

    fn rect_of(&self, target: HitId) -> Option<IRect> {
        self.hits
            .iter()
            .find(|(_, id)| *id == target)
            .map(|(r, _)| *r)
    }
}

struct Toast {
    text: String,
    until: Instant,
}

pub struct App {
    hwnd: HWND,
    video_hwnd: HWND,
    hinstance: HINSTANCE,
    fonts: FontPack,
    dpi: u32,

    // Lazy-initialized zero-copy Direct3D 11 libmpv player
    player: Option<MpvPlayer>,
    init_error: Option<String>,
    idle_state: PlayerState,

    // Engines & wakeups
    trimmer: TrimController,
    trim_wakeup: Arc<WakeupSignal>,
    updater: UpdateController,
    update_wakeup: Arc<WakeupSignal>,
    update_prompted_tag: Option<String>,
    update_feedback_handled: bool,
    update_install_launched: bool,

    // Image mode (None = video mode)
    image: Option<ui_image::ImageView>,

    // Playlist
    playlist: Vec<PathBuf>,
    playlist_index: Option<usize>,
    auto_advance: bool,
    eof_handled: bool,
    list_scroll: i32,

    // UI state
    show_right_dock: bool,
    right_tab: RightTab,
    show_trim: bool,
    fullscreen: bool,
    saved_placement: WINDOWPLACEMENT,
    saved_style: i32,
    always_on_top: bool,
    autohide_in_window: bool,
    chrome_visible: bool,

    // Work Area / Trim
    trim_start: f64,
    trim_end: f64,
    trim_mode: TrimMode,
    trim_include_subs: bool,
    trim_loop_preview: bool,
    loop_video: bool,

    // Input & hover
    drag_mode: DragMode,
    hover_id: HitId,
    mouse_pos: (i32, i32),
    mouse_in_window: bool,
    last_interaction: Instant,
    last_time_paint: Instant,
    was_single_click_paused: bool,

    toast: Option<Toast>,
    pending_initial: Option<PathBuf>,
    last_title: String,
    layout: LayoutCache,
}

impl App {
    fn s(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn state(&self) -> &PlayerState {
        self.player
            .as_ref()
            .map(|p| &p.state)
            .unwrap_or(&self.idle_state)
    }

    fn ensure_player(&mut self) -> bool {
        if self.player.is_some() {
            return true;
        }
        match MpvPlayer::new(self.video_hwnd, self.hwnd, WM_APP_MPV_WAKEUP) {
            Ok(p) => {
                self.player = Some(p);
                self.init_error = None;
                true
            }
            Err(e) => {
                self.init_error = Some(e);
                self.invalidate_all();
                false
            }
        }
    }

    fn invalidate_all(&self) {
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    fn invalidate_rect(&self, r: IRect) {
        if r.w > 0 && r.h > 0 {
            let wr = r.to_win();
            unsafe {
                InvalidateRect(self.hwnd, &wr, 0);
            }
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some(Toast {
            text: msg.into(),
            until: Instant::now() + std::time::Duration::from_millis(1600),
        });
        self.sync_timer();
        self.invalidate_all();
    }

    /// The file on screen (image or local media).
    fn current_path(&self) -> Option<PathBuf> {
        match self.image.as_ref() {
            Some(v) => Some(v.doc.path.clone()),
            None => self.state().source_path.clone(),
        }
    }

    fn sync_window_title(&mut self) {
        let title = if let Some(v) = self.image.as_ref() {
            let name = v.doc.path.file_name().unwrap_or_default().to_string_lossy();
            let mark = if v.doc.is_dirty() { "* " } else { "" };
            format!("{}{} — Hitam", mark, name)
        } else {
            let st = self.state();
            if st.is_loaded && !st.title.is_empty() {
                format!("{} — Hitam", st.title)
            } else {
                "Hitam".to_string()
            }
        };
        if title != self.last_title {
            self.last_title = title.clone();
            let wide = to_wide(&title);
            unsafe {
                SetWindowTextW(self.hwnd, wide.as_ptr());
            }
        }
    }

    fn sync_timer(&self) {
        let need_timer = self.toast.is_some()
            || self.trimmer.is_running()
            || self.updater.is_busy()
            || ((self.fullscreen || self.autohide_in_window)
                && self.state().is_loaded
                && !self.state().paused);
        unsafe {
            if need_timer {
                SetTimer(self.hwnd, TIMER_HUD, 200, None);
            } else {
                KillTimer(self.hwnd, TIMER_HUD);
            }
        }
    }

    fn update_video_hwnd_bounds(&self) {
        let loaded = self.state().is_loaded;
        unsafe {
            if loaded && self.layout.video_rect.w > 0 && self.layout.video_rect.h > 0 {
                let r = self.layout.video_rect;
                SetWindowPos(
                    self.video_hwnd,
                    std::ptr::null_mut(),
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            } else {
                ShowWindow(self.video_hwnd, SW_HIDE);
            }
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
            } else if files.len() > 1 {
                self.playlist = files;
                self.playlist_index = Some(0);
                if let Some(first) = self.playlist.first().cloned() {
                    self.play_path_only(first);
                }
            }
        }
    }

    fn add_files_dialog(&mut self) {
        let dialog = media_dialog("Add to Playlist");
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
            self.invalidate_all();
        }
    }

    fn open_subtitle_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Load Subtitle File")
            .add_filter("Subtitle", SUBTITLE_EXTENSIONS)
            .add_filter("All Files", &["*"]);
        if let Some(cur) = self
            .state()
            .source_path
            .as_deref()
            .and_then(|p| p.parent())
        {
            dialog = dialog.set_directory(cur);
        }
        if let Some(sub_path) = dialog.pick_file() {
            if let Some(p) = self.player.as_mut() {
                match p.add_external_sub(&sub_path) {
                    Ok(()) => self.show_toast("Subtitle loaded"),
                    Err(e) => self.show_toast(format!("Failed: {}", e)),
                }
            }
        }
    }

    fn open_media_file(&mut self, path: PathBuf, populate_siblings: bool) {
        if is_subtitle_file(&path) {
            if let Some(p) = self.player.as_mut() {
                if p.state.is_loaded {
                    match p.add_external_sub(&path) {
                        Ok(()) => self.show_toast("Subtitle loaded"),
                        Err(e) => self.show_toast(format!("Failed: {}", e)),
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
        if !self.confirm_discard_image() {
            // Stay on the image being edited
            self.playlist_index = self
                .image
                .as_ref()
                .and_then(|v| self.playlist.iter().position(|p| p == &v.doc.path));
            return;
        }
        if is_image_file(&path) {
            self.open_image(path);
            return;
        }
        self.image = None;
        if !self.ensure_player() {
            return;
        }
        self.eof_handled = false;
        self.trim_loop_preview = false;
        self.trim_start = 0.0;
        self.trim_end = 0.0;
        if let Some(p) = self.player.as_mut() {
            p.load_file(&path);
        }
        self.sync_loop();
        self.last_interaction = Instant::now();
        self.recompute_layout();
        self.update_video_hwnd_bounds();
        self.sync_window_title();
        self.sync_timer();
        self.invalidate_all();
    }

    fn open_url(&mut self, url: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() || !self.confirm_discard_image() {
            return;
        }
        self.image = None;
        if !self.ensure_player() {
            return;
        }
        self.eof_handled = false;
        self.trim_loop_preview = false;
        self.trim_start = 0.0;
        self.trim_end = 0.0;
        if let Some(p) = self.player.as_mut() {
            p.load_url(trimmed);
        }
        self.sync_loop();
        self.last_interaction = Instant::now();
        self.recompute_layout();
        self.update_video_hwnd_bounds();
        self.sync_window_title();
        self.sync_timer();
        self.invalidate_all();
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

    fn play_next(&mut self) {
        if let Some(i) = self.playlist_index {
            if i + 1 < self.playlist.len() {
                self.playlist_index = Some(i + 1);
                let next = self.playlist[i + 1].clone();
                self.play_path_only(next);
            }
        }
    }

    fn play_prev(&mut self) {
        if let Some(i) = self.playlist_index {
            if i > 0 {
                self.playlist_index = Some(i - 1);
                let prev = self.playlist[i - 1].clone();
                self.play_path_only(prev);
            }
        }
    }

    fn take_screenshot(&mut self) {
        let Some(p) = self.player.as_ref() else {
            return;
        };
        if !p.state.is_loaded {
            return;
        }
        let base_dir = p
            .state
            .source_path
            .as_deref()
            .and_then(|d| d.parent())
            .map(|d| d.to_path_buf())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let stem = p
            .state
            .source_path
            .as_deref()
            .and_then(|d| d.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("hitam");
        let ts = format_time_compact(p.state.time_pos).replace(':', "-");
        let out_path = base_dir.join(format!("{}_snap_{}.png", stem, ts));
        match p.take_screenshot(&out_path) {
            Ok(()) => self.show_toast("PNG snapshot saved"),
            Err(e) => self.show_toast(format!("Snapshot failed: {}", e)),
        }
    }

    fn trigger_trim_export(&mut self) {
        let Some(p) = self.player.as_ref() else {
            return;
        };
        let Some(input_path) = p.state.source_path.clone() else {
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
            .add_filter("MP4 (.mp4)", &["mp4"])
            .add_filter("All Files", &["*"])
            .save_file();

        let Some(output_path) = save_path else {
            return;
        };
        if output_path == input_path {
            self.show_toast("The output can't overwrite the original file.");
            return;
        }

        let fallback_bps = if p.state.media_info.video_bitrate_bps > 100_000.0 {
            Some(p.state.media_info.video_bitrate_bps as u64)
        } else {
            let overall = p.state.media_info.overall_bitrate_bps(p.state.duration);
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
            fallback_video_codec: Some(p.state.media_info.video_codec.clone()),
        };

        self.show_trim = true;
        self.trimmer.start_trim(req, Arc::clone(&self.trim_wakeup));
        self.recompute_layout();
        self.update_video_hwnd_bounds();
        self.sync_timer();
        self.invalidate_all();
    }

    fn toggle_fullscreen(&mut self) {
        unsafe {
            if !self.fullscreen {
                self.saved_placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                GetWindowPlacement(self.hwnd, &mut self.saved_placement);
                self.saved_style = GetWindowLongW(self.hwnd, GWL_STYLE);

                let mon = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                GetMonitorInfoW(mon, &mut mi);

                SetWindowLongW(
                    self.hwnd,
                    GWL_STYLE,
                    self.saved_style & !(WS_OVERLAPPEDWINDOW as i32),
                );
                SetWindowPos(
                    self.hwnd,
                    HWND_TOP,
                    mi.rcMonitor.left,
                    mi.rcMonitor.top,
                    mi.rcMonitor.right - mi.rcMonitor.left,
                    mi.rcMonitor.bottom - mi.rcMonitor.top,
                    SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                );
                self.fullscreen = true;
            } else {
                SetWindowLongW(self.hwnd, GWL_STYLE, self.saved_style);
                SetWindowPlacement(self.hwnd, &self.saved_placement);
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
                );
                self.fullscreen = false;
                self.chrome_visible = true;
            }
        }
        self.last_interaction = Instant::now();
        self.recompute_layout();
        self.update_video_hwnd_bounds();
        self.sync_timer();
        self.invalidate_all();
    }

    fn toggle_always_on_top(&mut self) {
        self.always_on_top = !self.always_on_top;
        unsafe {
            SetWindowPos(
                self.hwnd,
                if self.always_on_top {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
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
        self.sync_timer();
    }

    fn prompt_update_dialog(&mut self, rel: ReleaseInfo) {
        let cur = effective_current_version();
        let size_str = if rel.msi_size > 0 {
            format!(" ({})", format_bytes(rel.msi_size))
        } else {
            String::new()
        };
        let notes = if rel.body.trim().is_empty() {
            String::new()
        } else {
            let trimmed: String = rel.body.trim().chars().take(600).collect();
            format!("\n\nRelease notes:\n{}", trimmed)
        };
        let prompt = format!(
            "A Hitam update is available: v{} -> v{}{}{}\n\nDownload and install it (.msi) now?",
            cur, rel.version, size_str, notes
        );
        let wide_msg = to_wide(&prompt);
        let wide_cap = to_wide("Hitam Update");
        let ans = unsafe {
            MessageBoxW(
                self.hwnd,
                wide_msg.as_ptr(),
                wide_cap.as_ptr(),
                MB_YESNO | MB_ICONINFORMATION,
            )
        };
        if ans == IDYES {
            self.update_install_launched = false;
            self.updater
                .download_msi(rel, Arc::clone(&self.update_wakeup));
            self.sync_timer();
            self.invalidate_rect(self.layout.top_bar);
        }
    }

    fn handle_update_wakeup(&mut self) {
        self.update_wakeup.clear();
        let st = self.updater.current_state();
        match st {
            UpdateState::UpdateAvailable(rel) => {
                if self.update_prompted_tag.as_deref() != Some(rel.tag_name.as_str()) {
                    self.update_prompted_tag = Some(rel.tag_name.clone());
                    self.recompute_layout();
                    self.invalidate_rect(self.layout.top_bar);
                    self.prompt_update_dialog(rel);
                }
            }
            UpdateState::Downloading { .. } => {
                self.recompute_layout();
                self.invalidate_rect(self.layout.top_bar);
            }
            UpdateState::ReadyToInstall { msi_path, .. } => {
                if !self.update_install_launched {
                    self.update_install_launched = true;
                    match launch_msi_installer(&msi_path) {
                        Ok(()) => unsafe {
                            PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
                        },
                        Err(e) => self.show_toast(e),
                    }
                }
            }
            UpdateState::UpToDate {
                current,
                manual: true,
            } => {
                if !self.update_feedback_handled {
                    self.update_feedback_handled = true;
                    self.show_toast(format!("Hitam v{} is up to date", current));
                }
            }
            UpdateState::Error {
                message,
                manual: true,
            } => {
                if !self.update_feedback_handled {
                    self.update_feedback_handled = true;
                    self.show_toast(format!("Update failed: {}", message));
                }
            }
            _ => {}
        }
        self.sync_timer();
    }

    fn handle_trim_wakeup(&mut self) {
        self.trim_wakeup.clear();
        self.recompute_layout();
        self.update_video_hwnd_bounds();
        self.sync_timer();
        self.invalidate_rect(self.layout.bottom_dock);
    }

    fn handle_mpv_wakeup(&mut self) {
        let Some(p) = self.player.as_mut() else {
            return;
        };
        let poll = p.poll_events();
        if self.image.is_some() {
            // Ignore leftover events from the previous video
            p.state.is_loaded = false;
            return;
        }

        if poll.newly_loaded {
            self.trim_start = 0.0;
            self.trim_end = p.state.duration;
            self.eof_handled = false;
            self.recompute_layout();
            self.update_video_hwnd_bounds();
            self.sync_window_title();
            self.sync_timer();
            self.invalidate_all();
            return;
        }

        if p.state.is_loaded && p.state.duration > 0.0 && self.trim_end <= 0.0 {
            self.trim_end = p.state.duration;
        }

        // Loop Work Area preview
        if self.trim_loop_preview
            && p.state.is_loaded
            && !p.state.paused
            && self.trim_end > self.trim_start + 0.1
        {
            if p.state.time_pos >= self.trim_end || p.state.time_pos < self.trim_start - 0.5 {
                p.seek_absolute(self.trim_start);
            }
        }

        // Auto-advance playlist at EOF
        let should_advance = self.auto_advance
            && !self.trim_loop_preview
            && p.state.is_loaded
            && p.state.eof_reached
            && !self.eof_handled;
        if should_advance {
            self.eof_handled = true;
            if self
                .playlist_index
                .is_some_and(|i| i + 1 < self.playlist.len())
            {
                self.play_next();
                return;
            }
        }

        if poll.ui_changed {
            self.sync_window_title();
            self.sync_timer();
            self.recompute_layout();
            self.update_video_hwnd_bounds();
            self.invalidate_rect(self.layout.top_bar);
            self.invalidate_rect(self.layout.bottom_dock);
            if self.show_right_dock {
                self.invalidate_rect(self.layout.right_dock);
            }
        } else if poll.time_changed && self.chrome_visible {
            // Throttle timecode/timeline redraws to ~12 Hz — keeps UI CPU < 0.05%!
            if self.last_time_paint.elapsed().as_millis() >= 80 {
                self.last_time_paint = Instant::now();
                self.invalidate_rect(self.layout.bottom_dock);
            }
        }
    }

    // ========================================================================
    // Layout Calculation (Exact Pixel Heights — Zero Stretching!)
    // ========================================================================
    fn recompute_layout(&mut self) {
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            GetClientRect(self.hwnd, &mut rc);
        }
        let w = (rc.right - rc.left).max(1);
        let h = (rc.bottom - rc.top).max(1);

        let mut l = LayoutCache::default();
        l.win_w = w;
        l.win_h = h;

        let loaded = self.state().is_loaded;
        let show_chrome = self.chrome_visible || !loaded;

        let top_h = if show_chrome { self.s(28) } else { 0 };
        let has_trim_status = !matches!(self.trimmer.current_status(), TrimStatus::Idle);
        let bottom_h = if !show_chrome {
            0
        } else if self.image.is_some() {
            self.s(40)
        } else if !self.show_trim {
            self.s(76)
        } else if has_trim_status {
            self.s(146)
        } else {
            self.s(118)
        };
        let right_w = if show_chrome && self.show_right_dock {
            self.s(250).min(w / 2)
        } else {
            0
        };

        l.top_bar = IRect::new(0, 0, w, top_h);
        l.bottom_dock = IRect::new(0, (h - bottom_h).max(top_h), w, bottom_h);
        let mid_h = (l.bottom_dock.y - top_h).max(0);
        l.right_dock = IRect::new(w - right_w, top_h, right_w, mid_h);
        l.video_rect = IRect::new(0, top_h, (w - right_w).max(0), mid_h);

        // --- Top bar hit rects ---
        if show_chrome {
            let pad = self.s(8);
            let btn_h = self.s(20);
            let btn_y = (top_h - btn_h) / 2;
            let mut x = pad + self.s(22);

            let m_file = IRect::new(x, btn_y, self.s(30), btn_h);
            l.hits.push((m_file, HitId::MenuFile));
            x += m_file.w + self.s(2);

            let m_vid = IRect::new(x, btn_y, self.s(38), btn_h);
            l.hits.push((m_vid, HitId::MenuVideo));
            x += m_vid.w + self.s(2);

            let m_help = IRect::new(x, btn_y, self.s(34), btn_h);
            l.hits.push((m_help, HitId::MenuHelp));

            // Right-aligned top bar buttons
            let mut rx = w - pad;
            let fs_w = self.s(24);
            rx -= fs_w;
            l.hits.push((IRect::new(rx, btn_y, fs_w, btn_h), HitId::FsBtn));
            rx -= self.s(4);

            let info_w = self.s(38);
            rx -= info_w;
            l.hits
                .push((IRect::new(rx, btn_y, info_w, btn_h), HitId::InfoBtn));
            rx -= self.s(4);

            let list_w = if self.playlist.len() > 1 {
                self.s(58)
            } else {
                self.s(40)
            };
            rx -= list_w;
            l.hits
                .push((IRect::new(rx, btn_y, list_w, btn_h), HitId::ListBtn));

            let has_upd_btn = matches!(
                self.updater.current_state(),
                UpdateState::UpdateAvailable(_)
                    | UpdateState::Downloading { .. }
                    | UpdateState::ReadyToInstall { .. }
            );
            if has_upd_btn {
                rx -= self.s(6);
                let uw = self.s(86);
                rx -= uw;
                l.hits
                    .push((IRect::new(rx, btn_y, uw, btn_h), HitId::UpdateBtn));
            }
        }

        // --- Right dock hit rects ---
        if right_w > 0 {
            let rd = l.right_dock;
            let tab_h = self.s(24);
            let t1 = IRect::new(rd.x + self.s(4), rd.y + 2, self.s(72), tab_h - 2);
            let t2 = IRect::new(t1.right() + 2, rd.y + 2, self.s(50), tab_h - 2);
            let close = IRect::new(rd.right() - self.s(22), rd.y + 2, self.s(20), tab_h - 4);
            l.hits.push((t1, HitId::TabList));
            l.hits.push((t2, HitId::TabInfo));
            l.hits.push((close, HitId::CloseDock));

            if self.right_tab == RightTab::List {
                let by = rd.y + tab_h + self.s(6);
                let bh = self.s(20);
                let b_add = IRect::new(rd.x + self.s(6), by, self.s(46), bh);
                let b_clr = IRect::new(b_add.right() + self.s(4), by, self.s(44), bh);
                let b_auto = IRect::new(rd.right() - self.s(76), by, self.s(70), bh);
                l.hits.push((b_add, HitId::ListAdd));
                l.hits.push((b_clr, HitId::ListClear));
                l.hits.push((b_auto, HitId::ListAutoNext));

                let list_top = by + bh + self.s(6);
                l.list_area = IRect::new(
                    rd.x + self.s(6),
                    list_top,
                    (rd.w - self.s(12)).max(0),
                    (rd.bottom() - list_top - self.s(6)).max(0),
                );
                let row_h = self.s(22);
                let del_w = self.s(18);
                for idx in 0..self.playlist.len() {
                    let ry = l.list_area.y + (idx as i32) * row_h - self.list_scroll;
                    if ry + row_h <= l.list_area.y || ry >= l.list_area.bottom() {
                        continue;
                    }
                    let row_r = IRect::new(l.list_area.x + 1, ry, (l.list_area.w - 2 - del_w).max(0), row_h);
                    let del_r = IRect::new(l.list_area.right() - 1 - del_w, ry, del_w, row_h);
                    l.hits.push((row_r, HitId::ListRow(idx)));
                    l.hits.push((del_r, HitId::ListDel(idx)));
                }
            }
        }

        // --- Bottom dock hit rects ---
        if self.image.is_some() {
            let hits = self.image_toolbar(l.bottom_dock);
            l.hits.extend(hits);
        } else if show_chrome && bottom_h > 0 {
            let bd = l.bottom_dock;
            let pad_x = self.s(10);
            let mut y = bd.y + self.s(6);

            // Row 1: Timeline
            let tl_h = if self.show_trim { self.s(48) } else { self.s(36) };
            l.timeline = IRect::new(pad_x, y, (w - pad_x * 2).max(40), tl_h);
            l.tl_inner_left = l.timeline.x + self.s(9);
            l.tl_inner_right = (l.timeline.right() - self.s(9)).max(l.tl_inner_left + 1);
            let ruler_h = self.s(17);
            l.ruler = IRect::new(l.timeline.x + 1, l.timeline.y + 1, l.timeline.w - 2, ruler_h);
            if self.show_trim {
                let wa_h = self.s(14);
                let wa = IRect::new(l.timeline.x + 1, l.ruler.bottom(), l.timeline.w - 2, wa_h);
                l.workarea = Some(wa);
                l.track = IRect::new(
                    l.timeline.x + 1,
                    wa.bottom() + 1,
                    l.timeline.w - 2,
                    (l.timeline.bottom() - 1 - (wa.bottom() + 1)).max(4),
                );
            } else {
                l.workarea = None;
                l.track = IRect::new(
                    l.timeline.x + 1,
                    l.ruler.bottom() + 1,
                    l.timeline.w - 2,
                    (l.timeline.bottom() - 1 - (l.ruler.bottom() + 1)).max(4),
                );
            }
            l.hits.push((l.timeline, HitId::Timeline));
            y += tl_h + self.s(6);

            // Row 2: Transport (exact 22px height)
            let row_h = self.s(22);
            let mut x = pad_x;
            let bw = self.s(23);
            let play_w = self.s(28);
            let gap = self.s(4);

            l.hits.push((IRect::new(x, y, bw, row_h), HitId::Prev));
            x += bw + gap;
            l.hits.push((IRect::new(x, y, bw, row_h), HitId::FrameBack));
            x += bw + gap;
            l.hits
                .push((IRect::new(x, y, play_w, row_h), HitId::PlayPause));
            x += play_w + gap;
            l.hits.push((IRect::new(x, y, bw, row_h), HitId::FrameFwd));
            x += bw + gap;
            l.hits.push((IRect::new(x, y, bw, row_h), HitId::Next));
            x += bw + gap;
            l.hits.push((IRect::new(x, y, bw, row_h), HitId::Loop));

            // Right side of transport row
            let mut rx = w - pad_x;
            let trim_w = self.s(56);
            rx -= trim_w;
            l.hits
                .push((IRect::new(rx, y, trim_w, row_h), HitId::TrimToggle));
            rx -= self.s(10);

            let sub_w = self.s(36);
            rx -= sub_w;
            l.hits
                .push((IRect::new(rx, y, sub_w, row_h), HitId::SubMenu));
            rx -= gap;

            let aud_count = self
                .state()
                .tracks
                .iter()
                .filter(|t| t.track_type == "audio")
                .count();
            if aud_count > 1 {
                let aud_w = self.s(36);
                rx -= aud_w;
                l.hits
                    .push((IRect::new(rx, y, aud_w, row_h), HitId::AudioMenu));
                rx -= gap;
            }

            let spd_w = self.s(42);
            rx -= spd_w;
            l.hits
                .push((IRect::new(rx, y, spd_w, row_h), HitId::SpeedMenu));
            rx -= self.s(10);

            let vol_w = self.s(76);
            rx -= vol_w;
            l.vol_track = IRect::new(rx, y, vol_w, row_h);
            l.hits.push((l.vol_track, HitId::VolumeTrack));
            rx -= gap;

            rx -= bw;
            l.hits.push((IRect::new(rx, y, bw, row_h), HitId::Mute));

            y += row_h + self.s(6);

            // Row 3: Compact 1-line Trim Strip (when show_trim)
            if self.show_trim {
                let ty = y + self.s(5);
                let mut tx = pad_x + self.s(6);

                let in_w = self.s(44);
                l.hits.push((IRect::new(tx, ty, in_w, row_h), HitId::TrimIn));
                tx += in_w + gap;

                let pill_w = self.s(54);
                l.hits
                    .push((IRect::new(tx, ty, pill_w, row_h), HitId::TrimInJump));
                tx += pill_w + self.s(6);

                let out_w = self.s(50);
                l.hits
                    .push((IRect::new(tx, ty, out_w, row_h), HitId::TrimOut));
                tx += out_w + gap;

                l.hits
                    .push((IRect::new(tx, ty, pill_w, row_h), HitId::TrimOutJump));
                tx += pill_w + self.s(70); // leaves room for (dur) + sep

                let loop_w = self.s(40);
                l.hits
                    .push((IRect::new(tx, ty, loop_w, row_h), HitId::TrimLoop));
                tx += loop_w + gap;

                let rst_w = self.s(44);
                l.hits
                    .push((IRect::new(tx, ty, rst_w, row_h), HitId::TrimReset));
                tx += rst_w + self.s(10);

                let mode_w = self.s(114);
                l.hits
                    .push((IRect::new(tx, ty, mode_w, row_h), HitId::TrimModeMenu));
                tx += mode_w + self.s(6);

                let sub_chk_w = self.s(42);
                l.hits
                    .push((IRect::new(tx, ty, sub_chk_w, row_h), HitId::TrimSubCheck));

                let exp_w = self.s(102);
                let exp_x = w - pad_x - self.s(6) - exp_w;
                l.hits
                    .push((IRect::new(exp_x, ty, exp_w, row_h), HitId::TrimExport));

                if has_trim_status {
                    let sy = ty + row_h + self.s(5);
                    let sh = self.s(20);
                    match self.trimmer.current_status() {
                        TrimStatus::Running { .. } => {
                            let sw = self.s(48);
                            l.hits.push((
                                IRect::new(w - pad_x - self.s(6) - sw, sy, sw, sh),
                                HitId::TrimStop,
                            ));
                        }
                        TrimStatus::Done { .. } => {
                            let mut sx = w - pad_x - self.s(6);
                            let xw = self.s(22);
                            sx -= xw;
                            l.hits.push((IRect::new(sx, sy, xw, sh), HitId::TrimDismiss));
                            sx -= gap;
                            let fw = self.s(52);
                            sx -= fw;
                            l.hits
                                .push((IRect::new(sx, sy, fw, sh), HitId::TrimOpenFolder));
                            sx -= gap;
                            let pw = self.s(46);
                            sx -= pw;
                            l.hits.push((IRect::new(sx, sy, pw, sh), HitId::TrimPlayOut));
                        }
                        TrimStatus::Failed { .. } | TrimStatus::Cancelled => {
                            let xw = self.s(22);
                            l.hits.push((
                                IRect::new(w - pad_x - self.s(6) - xw, sy, xw, sh),
                                HitId::TrimDismiss,
                            ));
                        }
                        TrimStatus::Idle => {}
                    }
                }
            }
        }

        self.layout = l;
    }

    // Double-buffered GDI dirty-rect painting (only allocates the dirty region — near-zero CPU!)
    fn paint(&mut self, hdc_screen: HDC, dirty: RECT) {
        let dx = dirty.left.max(0);
        let dy = dirty.top.max(0);
        let dw = (dirty.right.min(self.layout.win_w) - dx).max(0);
        let dh = (dirty.bottom.min(self.layout.win_h) - dy).max(0);
        if dw <= 0 || dh <= 0 {
            return;
        }

        unsafe {
            let mem_dc = CreateCompatibleDC(hdc_screen);
            let bmp = CreateCompatibleBitmap(hdc_screen, dw, dh);
            let old_bmp = SelectObject(mem_dc, bmp);
            SetViewportOrgEx(mem_dc, -dx, -dy, std::ptr::null_mut());

            self.paint_scene(mem_dc, IRect::new(dx, dy, dw, dh));

            SetViewportOrgEx(mem_dc, 0, 0, std::ptr::null_mut());
            BitBlt(hdc_screen, dx, dy, dw, dh, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(bmp);
            DeleteDC(mem_dc);
        }
    }

    fn paint_scene(&self, hdc: HDC, dirty: IRect) {
        let l = &self.layout;
        let st = self.state();

        let overlaps = |a: IRect, b: IRect| -> bool {
            a.w > 0 && a.h > 0 && a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
        };

        // Only paint panels intersecting the dirty rect!
        if self.image.is_some() {
            if overlaps(l.video_rect, dirty) {
                self.paint_image(hdc);
            }
        } else if !st.is_loaded && overlaps(l.video_rect, dirty) {
            fill_rect(hdc, l.video_rect, CS6_COMP_BG);
            if let Some(ref err) = self.init_error {
                let box_w = self.s(480).min(l.video_rect.w - 24);
                let box_h = self.s(90);
                let r = IRect::new(
                    l.video_rect.cx() - box_w / 2,
                    l.video_rect.cy() - box_h / 2,
                    box_w,
                    box_h,
                );
                fill_rect(hdc, r, rgb(44, 24, 24));
                stroke_rect(hdc, r, AE_RED);
                draw_text(
                    hdc,
                    IRect::new(r.x + 12, r.y + 8, r.w - 24, r.h - 16),
                    err,
                    self.fonts.mono,
                    CS6_TEXT_BRIGHT,
                    DT_CENTER | DT_VCENTER,
                );
            }
        } else if overlaps(l.video_rect, dirty) {
            fill_rect(hdc, l.video_rect, CS6_COMP_BG);
        }

        if l.top_bar.h > 0 && overlaps(l.top_bar, dirty) {
            self.paint_top_bar(hdc);
        }
        if l.right_dock.w > 0 && overlaps(l.right_dock, dirty) {
            self.paint_right_dock(hdc);
        }
        if l.bottom_dock.h > 0 && overlaps(l.bottom_dock, dirty) {
            if self.image.is_some() {
                self.paint_image_toolbar(hdc);
            } else {
                self.paint_bottom_dock(hdc);
            }
        }

        if let Some(ref toast) = self.toast {
            if Instant::now() < toast.until {
                let tw = measure_text_width(hdc, &toast.text, self.fonts.mono) + self.s(20);
                let th = self.s(22);
                let tr = IRect::new(l.win_w / 2 - tw / 2, l.top_bar.bottom() + self.s(8), tw, th);
                if overlaps(tr, dirty) {
                    fill_rect(hdc, tr, rgb(24, 24, 24));
                    stroke_rect(hdc, tr, AE_BLUE);
                    draw_text(
                        hdc,
                        tr,
                        &toast.text,
                        self.fonts.mono,
                        CS6_TEXT_BRIGHT,
                        DT_CENTER | DT_VCENTER,
                    );
                }
            }
        }
    }

    fn paint_top_bar(&self, hdc: HDC) {
        let l = &self.layout;
        let st = self.state();
        let bar = l.top_bar;

        fill_rect(hdc, bar, CS6_BAR);
        hline(hdc, bar.x, bar.right(), bar.bottom() - 1, CS6_GUTTER);

        // Classic AE purple [Ht] mini badge
        let badge = IRect::new(self.s(8), (bar.h - self.s(17)) / 2, self.s(18), self.s(17));
        fill_rect(hdc, badge, AE_PURPLE_BG);
        stroke_rect(hdc, badge, AE_PURPLE);
        draw_text(
            hdc,
            badge,
            "Ht",
            self.fonts.ui_small,
            AE_PURPLE,
            DT_CENTER | DT_VCENTER,
        );

        // Flat CS6 menus
        for (id, label) in [
            (HitId::MenuFile, "File"),
            (HitId::MenuVideo, "Video"),
            (HitId::MenuHelp, "Help"),
        ] {
            if let Some(r) = l.rect_of(id) {
                let hov = self.hover_id == id;
                if hov {
                    fill_rect(hdc, r, CS6_RAISED);
                }
                draw_text(
                    hdc,
                    r,
                    label,
                    self.fonts.ui,
                    if hov { CS6_TEXT_BRIGHT } else { CS6_TEXT },
                    DT_CENTER | DT_VCENTER,
                );
            }
        }

        // Clean concise media specs
        if let Some(help_r) = l.rect_of(HitId::MenuHelp) {
            let sx = help_r.right() + self.s(6);
            draw_cs6_vsep(hdc, sx, (bar.h - self.s(14)) / 2, self.s(14));

            if let Some(text) = self.image_specs() {
                let max_x = l
                    .rect_of(HitId::ListBtn)
                    .map(|r| r.x - self.s(8))
                    .unwrap_or(bar.right() - self.s(120));
                let spec_r = IRect::new(sx + self.s(8), bar.y, (max_x - sx - self.s(8)).max(0), bar.h);
                draw_text(
                    hdc,
                    spec_r,
                    &text,
                    self.fonts.mono,
                    CS6_TEXT_DIM,
                    DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                );
            } else if st.is_loaded {
                let info = &st.media_info;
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
                let bps = info.overall_bitrate_bps(st.duration);
                if bps > 10_000.0 {
                    parts.push(format_bitrate(bps));
                }
                if !info.hwdec_current.is_empty() && info.hwdec_current != "no" {
                    parts.push(info.hwdec_current.clone());
                }
                if !parts.is_empty() {
                    let max_x = l
                        .rect_of(HitId::UpdateBtn)
                        .or_else(|| l.rect_of(HitId::ListBtn))
                        .map(|r| r.x - self.s(8))
                        .unwrap_or(bar.right() - self.s(120));
                    let spec_r = IRect::new(sx + self.s(8), bar.y, (max_x - sx - self.s(8)).max(0), bar.h);
                    draw_text(
                        hdc,
                        spec_r,
                        &parts.join("  |  "),
                        self.fonts.mono,
                        CS6_TEXT_DIM,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                }
            }
        }

        // Right-aligned buttons
        if let Some(r) = l.rect_of(HitId::UpdateBtn) {
            let (lbl, accent) = match self.updater.current_state() {
                UpdateState::UpdateAvailable(rel) => (format!("Update v{}", rel.version), AE_GREEN),
                UpdateState::Downloading {
                    downloaded, total, ..
                } => {
                    let pct = if total > 0 {
                        (downloaded as f64 / total as f64 * 100.0) as u32
                    } else {
                        0
                    };
                    (format!("Update {}%", pct), AE_GOLD)
                }
                UpdateState::ReadyToInstall { .. } => ("Install Update".to_string(), AE_GREEN),
                _ => (String::new(), AE_GREEN),
            };
            if !lbl.is_empty() {
                draw_cs6_button(
                    hdc,
                    r,
                    &lbl,
                    self.fonts.ui_small,
                    true,
                    self.hover_id == HitId::UpdateBtn,
                    true,
                    accent,
                );
            }
        }

        if let Some(r) = l.rect_of(HitId::ListBtn) {
            let lbl = if self.playlist.len() > 1 {
                format!("List ({})", self.playlist.len())
            } else {
                "List".to_string()
            };
            let active = self.show_right_dock && self.right_tab == RightTab::List;
            draw_cs6_button(
                hdc,
                r,
                &lbl,
                self.fonts.ui_small,
                active,
                self.hover_id == HitId::ListBtn,
                true,
                AE_GOLD,
            );
        }

        if let Some(r) = l.rect_of(HitId::InfoBtn) {
            let active = self.show_right_dock && self.right_tab == RightTab::Info;
            draw_cs6_button(
                hdc,
                r,
                "Info",
                self.fonts.ui_small,
                active,
                self.hover_id == HitId::InfoBtn,
                true,
                AE_GOLD,
            );
        }

        if let Some(r) = l.rect_of(HitId::FsBtn) {
            let hov = self.hover_id == HitId::FsBtn;
            draw_cs6_button_bg(hdc, r, self.fullscreen, hov, true, AE_BLUE);
            let col = if self.fullscreen {
                AE_BLUE
            } else if hov {
                CS6_TEXT_BRIGHT
            } else {
                CS6_TEXT
            };
            draw_vec_icon(hdc, r.cx(), r.cy(), VecIcon::Fullscreen, col);
        }
    }

    fn paint_right_dock(&self, hdc: HDC) {
        let l = &self.layout;
        let rd = l.right_dock;
        fill_rect(hdc, rd, CS6_PANEL);
        vline(hdc, rd.x, rd.y, rd.bottom(), CS6_GUTTER);

        let tab_h = self.s(24);
        fill_rect(hdc, IRect::new(rd.x + 1, rd.y, rd.w - 1, tab_h), CS6_BAR);
        hline(hdc, rd.x + 1, rd.right(), rd.y + tab_h, CS6_GUTTER);

        for (id, title, active) in [
            (
                HitId::TabList,
                format!("List ({})", self.playlist.len()),
                self.right_tab == RightTab::List,
            ),
            (
                HitId::TabInfo,
                "Info".to_string(),
                self.right_tab == RightTab::Info,
            ),
        ] {
            if let Some(r) = l.rect_of(id) {
                fill_rect(hdc, r, if active { CS6_PANEL } else { CS6_BAR });
                if active {
                    fill_rect(hdc, IRect::new(r.x, r.y, r.w, 2), AE_GOLD);
                }
                draw_text(
                    hdc,
                    r,
                    &title,
                    self.fonts.ui_small,
                    if active { CS6_TEXT_BRIGHT } else { CS6_TEXT_DIM },
                    DT_CENTER | DT_VCENTER,
                );
            }
        }

        if let Some(r) = l.rect_of(HitId::CloseDock) {
            draw_text(
                hdc,
                r,
                "x",
                self.fonts.ui_small,
                if self.hover_id == HitId::CloseDock {
                    CS6_TEXT_BRIGHT
                } else {
                    CS6_TEXT_DIM
                },
                DT_CENTER | DT_VCENTER,
            );
        }

        match self.right_tab {
            RightTab::List => {
                if let Some(r) = l.rect_of(HitId::ListAdd) {
                    draw_cs6_button(
                        hdc,
                        r,
                        "+ File",
                        self.fonts.ui_small,
                        false,
                        self.hover_id == HitId::ListAdd,
                        true,
                        AE_BLUE,
                    );
                }
                if let Some(r) = l.rect_of(HitId::ListClear) {
                    draw_cs6_button(
                        hdc,
                        r,
                        "Clear",
                        self.fonts.ui_small,
                        false,
                        self.hover_id == HitId::ListClear,
                        true,
                        AE_RED,
                    );
                }
                if let Some(r) = l.rect_of(HitId::ListAutoNext) {
                    draw_cs6_button(
                        hdc,
                        r,
                        if self.auto_advance {
                            "[x] Next"
                        } else {
                            "[ ] Next"
                        },
                        self.fonts.ui_small,
                        self.auto_advance,
                        self.hover_id == HitId::ListAutoNext,
                        true,
                        AE_BLUE,
                    );
                }

                let area = l.list_area;
                fill_rect(hdc, area, CS6_WELL);
                stroke_rect(hdc, area, CS6_BEVEL_LO);

                if self.playlist.is_empty() {
                    draw_text(
                        hdc,
                        area,
                        "Playlist is empty",
                        self.fonts.ui_small,
                        CS6_TEXT_DIM,
                        DT_CENTER | DT_VCENTER,
                    );
                } else {
                    unsafe {
                        let rgn = CreateRectRgn(area.x + 1, area.y + 1, area.right() - 1, area.bottom() - 1);
                        SelectClipRgn(hdc, rgn);
                        let row_h = self.s(22);
                        let del_w = self.s(18);
                        for (idx, path) in self.playlist.iter().enumerate() {
                            let ry = area.y + (idx as i32) * row_h - self.list_scroll;
                            if ry + row_h <= area.y || ry >= area.bottom() {
                                continue;
                            }
                            let active = self.playlist_index == Some(idx);
                            let hov = self.hover_id == HitId::ListRow(idx);
                            let bg = if active {
                                rgb(50, 74, 96)
                            } else if hov {
                                rgb(52, 52, 52)
                            } else if idx % 2 == 0 {
                                CS6_WELL
                            } else {
                                CS6_PANEL_ALT
                            };
                            fill_rect(hdc, IRect::new(area.x + 1, ry, area.w - 2, row_h), bg);
                            let name = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            let label = format!("{:>2}. {}", idx + 1, name);
                            draw_text(
                                hdc,
                                IRect::new(area.x + 6, ry, (area.w - 10 - del_w).max(0), row_h),
                                &label,
                                self.fonts.ui_small,
                                if active { CS6_TEXT_BRIGHT } else { CS6_TEXT },
                                DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                            );
                            draw_text(
                                hdc,
                                IRect::new(area.right() - 1 - del_w, ry, del_w, row_h),
                                "x",
                                self.fonts.ui_small,
                                if self.hover_id == HitId::ListDel(idx) {
                                    AE_RED
                                } else {
                                    CS6_TEXT_DIM
                                },
                                DT_CENTER | DT_VCENTER,
                            );
                        }
                        SelectClipRgn(hdc, std::ptr::null_mut());
                        DeleteObject(rgn);
                    }
                }
            }
            RightTab::Info => {
                let st = self.state();
                let info = &st.media_info;
                let rows = self.image_info_rows().unwrap_or_else(|| vec![
                    ("File", st.title.clone()),
                    ("Resolution", info.resolution_label()),
                    ("FPS", format!("{:.2}", info.fps)),
                    ("Video", short_codec_name(&info.video_codec)),
                    ("Bitrate", format_bitrate(info.overall_bitrate_bps(st.duration))),
                    ("HW Decode", info.hwdec_current.clone()),
                    (
                        "Audio",
                        format!("{} {}ch", short_codec_name(&info.audio_codec), info.audio_channels),
                    ),
                    ("Size", format_bytes(info.file_size.max(0) as u64)),
                    ("Engine", "libmpv D3D11".to_string()),
                    ("Version", format!("v{}", CURRENT_VERSION)),
                ]);
                let mut iy = rd.y + tab_h + self.s(10);
                let rh = self.s(19);
                let kw = self.s(74);
                for (k, v) in rows {
                    draw_text(
                        hdc,
                        IRect::new(rd.x + self.s(8), iy, kw, rh),
                        k,
                        self.fonts.ui_small,
                        CS6_TEXT_DIM,
                        DT_LEFT | DT_VCENTER,
                    );
                    let display = if v.is_empty() { "-" } else { &v };
                    draw_text(
                        hdc,
                        IRect::new(rd.x + self.s(8) + kw, iy, (rd.w - self.s(14) - kw).max(0), rh),
                        display,
                        self.fonts.mono,
                        CS6_TEXT,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                    iy += rh;
                }
            }
        }
    }

    fn paint_bottom_dock(&self, hdc: HDC) {
        let l = &self.layout;
        let st = self.state();
        let bd = l.bottom_dock;

        fill_rect(hdc, bd, CS6_PANEL);
        hline(hdc, bd.x, bd.right(), bd.y, CS6_GUTTER);
        hline(hdc, bd.x, bd.right(), bd.y + 1, CS6_LINE_SUBTLE);

        // 1. AE CS6 Timeline
        self.paint_timeline(hdc);

        // 2. Transport row
        let has_prev = self.playlist_index.is_some_and(|i| i > 0);
        let has_next = self
            .playlist_index
            .is_some_and(|i| i + 1 < self.playlist.len());
        let loaded = st.is_loaded;
        let is_playing = loaded && !st.paused;

        for (id, icon, active, enabled, accent) in [
            (HitId::Prev, VecIcon::Prev, false, has_prev, AE_BLUE),
            (HitId::FrameBack, VecIcon::FrameBack, false, loaded, AE_BLUE),
            (
                HitId::PlayPause,
                if is_playing { VecIcon::Pause } else { VecIcon::Play },
                is_playing,
                loaded,
                AE_BLUE,
            ),
            (HitId::FrameFwd, VecIcon::FrameFwd, false, loaded, AE_BLUE),
            (HitId::Next, VecIcon::Next, false, has_next, AE_BLUE),
            (HitId::Loop, VecIcon::Loop, self.loop_video, true, AE_GOLD),
        ] {
            if let Some(r) = l.rect_of(id) {
                let hov = self.hover_id == id && enabled;
                draw_cs6_button_bg(hdc, r, active, hov, enabled, accent);
                let col = if !enabled {
                    CS6_TEXT_DISABLED
                } else if active {
                    accent
                } else if hov {
                    CS6_TEXT_BRIGHT
                } else {
                    CS6_TEXT
                };
                draw_vec_icon(hdc, r.cx(), r.cy(), icon, col);
            }
        }

        // Sunken AE CS6 Blue LCD Timecode
        if let Some(next_r) = l.rect_of(HitId::Loop) {
            let lcd_x = next_r.right() + self.s(8);
            let lcd_w = self.s(66);
            let lcd_r = IRect::new(lcd_x, next_r.y, lcd_w, next_r.h);
            fill_rect(hdc, lcd_r, CS6_WELL);
            stroke_rect(hdc, lcd_r, CS6_BEVEL_LO);
            let tc = if loaded {
                format_time_short_ms(st.time_pos)
            } else {
                "00:00.0".to_string()
            };
            draw_text(
                hdc,
                lcd_r,
                &tc,
                self.fonts.mono_lcd,
                AE_BLUE,
                DT_CENTER | DT_VCENTER,
            );

            let dur_r = IRect::new(lcd_r.right() + self.s(6), next_r.y, self.s(76), next_r.h);
            draw_text(
                hdc,
                dur_r,
                &format!("/ {}", format_time_compact(st.duration)),
                self.fonts.mono,
                CS6_TEXT_DIM,
                DT_LEFT | DT_VCENTER,
            );
        }

        // Volume icon & sleek CS6 volume bar
        if let Some(r) = l.rect_of(HitId::Mute) {
            let hov = self.hover_id == HitId::Mute;
            let icon = if st.muted || st.volume <= 0.1 {
                VecIcon::Muted
            } else {
                VecIcon::Speaker
            };
            draw_cs6_button_bg(hdc, r, st.muted, hov, true, AE_RED);
            let col = if st.muted {
                AE_RED
            } else if hov {
                CS6_TEXT_BRIGHT
            } else {
                CS6_TEXT
            };
            draw_vec_icon(hdc, r.cx(), r.cy(), icon, col);
        }

        let vr = l.vol_track;
        let bar_h = self.s(6);
        let track_r = IRect::new(vr.x + 2, vr.cy() - bar_h / 2, vr.w - 4, bar_h);
        fill_rect(hdc, track_r, CS6_WELL);
        stroke_rect(hdc, track_r, CS6_BEVEL_LO);
        let vfrac = (st.volume / 150.0).clamp(0.0, 1.0);
        let fill_w = ((track_r.w - 2) as f64 * vfrac).round() as i32;
        if fill_w > 0 {
            fill_rect(
                hdc,
                IRect::new(track_r.x + 1, track_r.y + 1, fill_w, track_r.h - 2),
                if st.muted { CS6_TEXT_DIM } else { AE_BLUE },
            );
        }
        let knob_x = track_r.x + 1 + fill_w;
        let knob = IRect::new(knob_x - 3, vr.cy() - self.s(6), 7, self.s(12));
        fill_rect(hdc, knob, CS6_RAISED_HOVER);
        stroke_rect(hdc, knob, CS6_BEVEL_LO);

        if let Some(r) = l.rect_of(HitId::SpeedMenu) {
            draw_cs6_button(
                hdc,
                r,
                &format!("{:.2}x", st.speed),
                self.fonts.mono,
                (st.speed - 1.0).abs() > 0.01,
                self.hover_id == HitId::SpeedMenu,
                true,
                AE_GOLD,
            );
        }
        if let Some(r) = l.rect_of(HitId::AudioMenu) {
            draw_cs6_button(
                hdc,
                r,
                "AUD",
                self.fonts.mono,
                false,
                self.hover_id == HitId::AudioMenu,
                true,
                AE_BLUE,
            );
        }
        if let Some(r) = l.rect_of(HitId::SubMenu) {
            let sub_on = st
                .tracks
                .iter()
                .any(|t| t.track_type == "sub" && t.selected && st.sub_visible);
            draw_cs6_button(
                hdc,
                r,
                "SUB",
                self.fonts.mono,
                sub_on,
                self.hover_id == HitId::SubMenu,
                true,
                AE_BLUE,
            );
        }

        if let Some(r) = l.rect_of(HitId::TrimToggle) {
            let hov = self.hover_id == HitId::TrimToggle && loaded;
            draw_cs6_button_bg(hdc, r, self.show_trim, hov, loaded, AE_GOLD);
            let col = if !loaded {
                CS6_TEXT_DISABLED
            } else if self.show_trim {
                AE_GOLD
            } else if hov {
                CS6_TEXT_BRIGHT
            } else {
                CS6_TEXT
            };
            draw_vec_icon(hdc, r.x + self.s(11), r.cy(), VecIcon::Trim, col);
            draw_text(
                hdc,
                IRect::new(r.x + self.s(20), r.y, r.w - self.s(22), r.h),
                "Trim",
                self.fonts.ui_small,
                col,
                DT_LEFT | DT_VCENTER,
            );
        }

        // 3. Compact 1-line Trim Strip (when show_trim)
        if self.show_trim {
            self.paint_trim_strip(hdc);
        }
    }

    fn paint_timeline(&self, hdc: HDC) {
        let l = &self.layout;
        let st = self.state();
        let tl = l.timeline;

        fill_rect(hdc, tl, CS6_WELL);
        stroke_rect(hdc, tl, CS6_BEVEL_LO);

        fill_rect(hdc, l.ruler, rgb(36, 36, 36));
        hline(hdc, l.ruler.x, l.ruler.right(), l.ruler.bottom() - 1, CS6_GUTTER);

        if let Some(wa) = l.workarea {
            fill_rect(hdc, wa, rgb(24, 24, 24));
            hline(hdc, wa.x, wa.right(), wa.bottom() - 1, CS6_GUTTER);
        }

        let duration = st.duration;
        if !st.is_loaded || duration <= 0.0 {
            return;
        }

        let inner_w = (l.tl_inner_right - l.tl_inner_left).max(1) as f64;
        let time_to_x = |t: f64| -> i32 {
            l.tl_inner_left + ((t / duration).clamp(0.0, 1.0) * inner_w).round() as i32
        };

        // Time Ruler ticks
        let major_step = choose_ruler_step(duration, inner_w as f32);
        let minor_sub = 5;
        let minor_step = major_step / minor_sub as f64;
        let mut t = 0.0;
        let mut idx: u64 = 0;
        while t <= duration + minor_step * 0.25 {
            let x = time_to_x(t.min(duration));
            if idx % (minor_sub as u64) == 0 {
                vline(hdc, x, l.ruler.bottom() - self.s(6), l.ruler.bottom() - 1, rgb(120, 120, 120));
                if x < l.tl_inner_right - self.s(32) {
                    draw_text(
                        hdc,
                        IRect::new(x + 3, l.ruler.y + 1, self.s(42), self.s(11)),
                        &format_time_compact((t + 0.001).min(duration)),
                        self.fonts.mono_small,
                        CS6_TEXT_DIM,
                        DT_LEFT | DT_TOP,
                    );
                }
            } else {
                vline(hdc, x, l.ruler.bottom() - self.s(3), l.ruler.bottom() - 1, rgb(70, 70, 70));
            }
            t += minor_step;
            idx += 1;
            if idx > 2000 {
                break;
            }
        }

        let wa_s = time_to_x(self.trim_start);
        let wa_e = time_to_x(self.trim_end).max(wa_s + 4);
        let cti_x = time_to_x(st.time_pos);

        // Steel-blue footage bar
        let clip_bar = IRect::new(
            l.tl_inner_left,
            l.track.y + 3,
            (l.tl_inner_right - l.tl_inner_left).max(1),
            (l.track.h - 6).max(4),
        );
        if self.show_trim {
            fill_rect(hdc, clip_bar, AE_FOOTAGE_DIM);
            let ax = wa_s.max(clip_bar.x);
            let ax2 = wa_e.min(clip_bar.right());
            if ax2 > ax {
                let ar = IRect::new(ax, clip_bar.y, ax2 - ax, clip_bar.h);
                fill_rect(hdc, ar, AE_FOOTAGE_BAR);
                hline(hdc, ar.x, ar.right(), ar.y + 1, AE_FOOTAGE_HI);
            }
        } else {
            fill_rect(hdc, clip_bar, rgb(44, 52, 60));
            let px2 = cti_x.clamp(clip_bar.x, clip_bar.right());
            if px2 > clip_bar.x {
                let pr = IRect::new(clip_bar.x, clip_bar.y, px2 - clip_bar.x, clip_bar.h);
                fill_rect(hdc, pr, AE_FOOTAGE_BAR);
                hline(hdc, pr.x, pr.right(), pr.y + 1, AE_FOOTAGE_HI);
            }
        }
        stroke_rect(hdc, clip_bar, CS6_BEVEL_LO);

        // Work Area brackets when Trim ON
        if let Some(wa) = l.workarea {
            let wa_bar = IRect::new(wa_s, wa.y + 2, (wa_e - wa_s).max(4), (wa.h - 4).max(4));
            fill_rect(hdc, wa_bar, AE_WORKAREA_BAR);
            stroke_rect(hdc, wa_bar, CS6_BEVEL_LO);
            let in_h = IRect::new(wa_s - 3, wa.y + 1, 8, (wa.h - 2).max(4));
            let out_h = IRect::new(wa_e - 5, wa.y + 1, 8, (wa.h - 2).max(4));
            for h in [in_h, out_h] {
                fill_rect(hdc, h, AE_GOLD);
                stroke_rect(hdc, h, CS6_BEVEL_LO);
            }
        }

        // Hover timestamp pill on ruler
        if self.hover_id == HitId::Timeline || matches!(self.drag_mode, DragMode::Playhead | DragMode::WorkAreaStart | DragMode::WorkAreaEnd | DragMode::WorkAreaSlide { .. }) {
            let mx = self.mouse_pos.0.clamp(l.tl_inner_left, l.tl_inner_right);
            let frac = ((mx - l.tl_inner_left) as f64 / inner_w).clamp(0.0, 1.0);
            let tip = if self.show_trim {
                format_time_short_ms(frac * duration)
            } else {
                format_time_compact(frac * duration)
            };
            let pw = self.s(46);
            let px = (mx - pw / 2).clamp(l.ruler.x + 2, l.ruler.right() - pw - 2);
            let pr = IRect::new(px, l.ruler.y + 1, pw, l.ruler.h - 2);
            fill_rect(hdc, pr, rgb(18, 18, 18));
            stroke_rect(hdc, pr, AE_BLUE);
            draw_text(
                hdc,
                pr,
                &tip,
                self.fonts.mono_small,
                CS6_TEXT_BRIGHT,
                DT_CENTER | DT_VCENTER,
            );
        }

        // AE CS6 Current Time Indicator (Blue Shield + Vertical Red Needle)
        fill_rect(
            hdc,
            IRect::new(cti_x, l.ruler.y + 8, 2, (tl.bottom() - (l.ruler.y + 8)).max(1)),
            AE_CTI_RED,
        );
        let pts = [
            POINT { x: cti_x - 5, y: l.ruler.y + 1 },
            POINT { x: cti_x + 5, y: l.ruler.y + 1 },
            POINT { x: cti_x + 5, y: l.ruler.y + 7 },
            POINT { x: cti_x, y: l.ruler.y + 12 },
            POINT { x: cti_x - 5, y: l.ruler.y + 7 },
        ];
        fill_poly(hdc, &pts, AE_BLUE, Some(CS6_BEVEL_LO));
    }

    fn paint_trim_strip(&self, hdc: HDC) {
        let l = &self.layout;
        let st = self.state();
        let pad_x = self.s(10);
        let has_status = !matches!(self.trimmer.current_status(), TrimStatus::Idle);
        let strip_h = if has_status { self.s(56) } else { self.s(32) };
        let strip_y = l.bottom_dock.bottom() - self.s(6) - strip_h;
        let strip = IRect::new(pad_x, strip_y, (l.win_w - pad_x * 2).max(40), strip_h);

        fill_rect(hdc, strip, CS6_BAR);
        stroke_rect(hdc, strip, CS6_BEVEL_LO);

        if let Some(r) = l.rect_of(HitId::TrimIn) {
            draw_cs6_button(
                hdc,
                r,
                "In [B]",
                self.fonts.ui_small,
                false,
                self.hover_id == HitId::TrimIn,
                true,
                AE_GOLD,
            );
        }
        if let Some(r) = l.rect_of(HitId::TrimInJump) {
            fill_rect(hdc, r, CS6_WELL);
            stroke_rect(
                hdc,
                r,
                if self.hover_id == HitId::TrimInJump {
                    AE_BLUE
                } else {
                    CS6_BEVEL_LO
                },
            );
            draw_text(
                hdc,
                r,
                &format_time_short_ms(self.trim_start),
                self.fonts.mono,
                AE_BLUE,
                DT_CENTER | DT_VCENTER,
            );
        }
        if let Some(r) = l.rect_of(HitId::TrimOut) {
            draw_cs6_button(
                hdc,
                r,
                "Out [N]",
                self.fonts.ui_small,
                false,
                self.hover_id == HitId::TrimOut,
                true,
                AE_GOLD,
            );
        }
        if let Some(r) = l.rect_of(HitId::TrimOutJump) {
            fill_rect(hdc, r, CS6_WELL);
            stroke_rect(
                hdc,
                r,
                if self.hover_id == HitId::TrimOutJump {
                    AE_BLUE
                } else {
                    CS6_BEVEL_LO
                },
            );
            draw_text(
                hdc,
                r,
                &format_time_short_ms(self.trim_end),
                self.fonts.mono,
                AE_BLUE,
                DT_CENTER | DT_VCENTER,
            );

            let clip_dur = (self.trim_end - self.trim_start).max(0.0);
            draw_text(
                hdc,
                IRect::new(r.right() + self.s(5), r.y, self.s(60), r.h),
                &format!("({})", format_time_short_ms(clip_dur)),
                self.fonts.mono,
                AE_GOLD,
                DT_LEFT | DT_VCENTER,
            );
        }

        if let Some(r) = l.rect_of(HitId::TrimLoop) {
            draw_cs6_button(
                hdc,
                r,
                "Loop",
                self.fonts.ui_small,
                self.trim_loop_preview,
                self.hover_id == HitId::TrimLoop,
                true,
                AE_GOLD,
            );
        }
        if let Some(r) = l.rect_of(HitId::TrimReset) {
            draw_cs6_button(
                hdc,
                r,
                "Reset",
                self.fonts.ui_small,
                false,
                self.hover_id == HitId::TrimReset,
                true,
                AE_BLUE,
            );
        }
        if let Some(r) = l.rect_of(HitId::TrimModeMenu) {
            let lbl = match self.trim_mode {
                TrimMode::LosslessCopy => "Lossless Copy v",
                TrimMode::FrameAccurateMatchBitrate => "Frame Accurate v",
            };
            draw_cs6_button(
                hdc,
                r,
                lbl,
                self.fonts.ui_small,
                false,
                self.hover_id == HitId::TrimModeMenu,
                true,
                AE_BLUE,
            );
        }
        if let Some(r) = l.rect_of(HitId::TrimSubCheck) {
            draw_cs6_button(
                hdc,
                r,
                if self.trim_include_subs { "[x] Sub" } else { "[ ] Sub" },
                self.fonts.ui_small,
                self.trim_include_subs,
                self.hover_id == HitId::TrimSubCheck,
                true,
                AE_BLUE,
            );
        }
        if let Some(r) = l.rect_of(HitId::TrimExport) {
            let can = !self.trimmer.is_running()
                && self.trimmer.ffmpeg_path.is_some()
                && st.source_path.is_some()
                && self.trim_end > self.trim_start + 0.05;
            draw_cs6_accent_button(
                hdc,
                r,
                "Save Trim...",
                self.fonts.ui_bold,
                AE_GOLD,
                rgb(18, 14, 8),
                self.hover_id == HitId::TrimExport,
                can,
            );
        }

        // Status row (running / done / failed)
        if has_status {
            let sy = strip.y + self.s(32);
            let sh = self.s(20);
            let sx = strip.x + self.s(6);
            match self.trimmer.current_status() {
                TrimStatus::Running {
                    progress,
                    speed,
                    elapsed_secs,
                } => {
                    let bar_w = (strip.w - self.s(66)).max(40);
                    let br = IRect::new(sx, sy, bar_w, sh);
                    fill_rect(hdc, br, CS6_WELL);
                    stroke_rect(hdc, br, CS6_BEVEL_LO);
                    let fw = ((bar_w - 2) as f32 * progress.clamp(0.0, 1.0)).round() as i32;
                    if fw > 0 {
                        fill_rect(hdc, IRect::new(br.x + 1, br.y + 1, fw, br.h - 2), AE_GOLD);
                    }
                    let txt = if speed.is_empty() {
                        format!("{:.0}% ({:.1}s)", progress * 100.0, elapsed_secs)
                    } else {
                        format!("{:.0}% · {} · {:.1}s", progress * 100.0, speed, elapsed_secs)
                    };
                    draw_text(
                        hdc,
                        br,
                        &txt,
                        self.fonts.mono,
                        CS6_TEXT_BRIGHT,
                        DT_CENTER | DT_VCENTER,
                    );
                    if let Some(r) = l.rect_of(HitId::TrimStop) {
                        draw_cs6_button(
                            hdc,
                            r,
                            "Stop",
                            self.fonts.ui_small,
                            false,
                            self.hover_id == HitId::TrimStop,
                            true,
                            AE_RED,
                        );
                    }
                }
                TrimStatus::Done {
                    elapsed_secs,
                    output_size_bytes,
                    probe,
                    ..
                } => {
                    let mut msg = format!(
                        "Done ({:.1}s) · {}",
                        elapsed_secs,
                        format_bytes(output_size_bytes)
                    );
                    if let Some(p) = probe {
                        if p.width > 0 && p.height > 0 {
                            msg.push_str(&format!(" · {}x{}", p.width, p.height));
                        }
                        let bps = if p.video_bitrate_bps > 0 {
                            p.video_bitrate_bps as f64
                        } else {
                            p.overall_bitrate_bps as f64
                        };
                        if bps > 10_000.0 {
                            msg.push_str(&format!(" · {}", format_bitrate(bps)));
                        }
                    }
                    draw_text(
                        hdc,
                        IRect::new(sx, sy, (strip.w - self.s(146)).max(0), sh),
                        &msg,
                        self.fonts.mono,
                        AE_GREEN,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                    if let Some(r) = l.rect_of(HitId::TrimPlayOut) {
                        draw_cs6_button(
                            hdc,
                            r,
                            "Play",
                            self.fonts.ui_small,
                            false,
                            self.hover_id == HitId::TrimPlayOut,
                            true,
                            AE_BLUE,
                        );
                    }
                    if let Some(r) = l.rect_of(HitId::TrimOpenFolder) {
                        draw_cs6_button(
                            hdc,
                            r,
                            "Folder",
                            self.fonts.ui_small,
                            false,
                            self.hover_id == HitId::TrimOpenFolder,
                            true,
                            AE_BLUE,
                        );
                    }
                    if let Some(r) = l.rect_of(HitId::TrimDismiss) {
                        draw_cs6_button(
                            hdc,
                            r,
                            "x",
                            self.fonts.ui_small,
                            false,
                            self.hover_id == HitId::TrimDismiss,
                            true,
                            AE_RED,
                        );
                    }
                }
                TrimStatus::Failed { error } => {
                    draw_text(
                        hdc,
                        IRect::new(sx, sy, (strip.w - self.s(40)).max(0), sh),
                        &format!("Failed: {}", error),
                        self.fonts.ui_small,
                        AE_RED,
                        DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS,
                    );
                    if let Some(r) = l.rect_of(HitId::TrimDismiss) {
                        draw_cs6_button(
                            hdc,
                            r,
                            "x",
                            self.fonts.ui_small,
                            false,
                            self.hover_id == HitId::TrimDismiss,
                            true,
                            AE_RED,
                        );
                    }
                }
                TrimStatus::Cancelled => {
                    draw_text(
                        hdc,
                        IRect::new(sx, sy, self.s(180), sh),
                        "Trim cancelled.",
                        self.fonts.ui_small,
                        CS6_TEXT_DIM,
                        DT_LEFT | DT_VCENTER,
                    );
                    if let Some(r) = l.rect_of(HitId::TrimDismiss) {
                        draw_cs6_button(
                            hdc,
                            r,
                            "x",
                            self.fonts.ui_small,
                            false,
                            self.hover_id == HitId::TrimDismiss,
                            true,
                            AE_BLUE,
                        );
                    }
                }
                TrimStatus::Idle => {}
            }
        }
    }

    // ========================================================================
    // Native Win32 Popup Menus (Zero Airspace Conflict Over D3D11 Video!)
    // ========================================================================
    fn show_popup_menu(&self, anchor: HitId, items: &[(u32, &str, bool, bool)]) -> u32 {
        unsafe {
            let hmenu = CreatePopupMenu();
            for &(id, text, enabled, checked) in items {
                if id == 0 {
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());
                } else {
                    let mut flags = MF_STRING;
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    if checked {
                        flags |= MF_CHECKED;
                    }
                    let wide = to_wide(text);
                    AppendMenuW(hmenu, flags, id as usize, wide.as_ptr());
                }
            }
            let r = self
                .layout
                .rect_of(anchor)
                .unwrap_or(IRect::new(self.mouse_pos.0, self.mouse_pos.1, 1, 1));
            let mut pt = POINT {
                x: r.x,
                y: r.bottom(),
            };
            ClientToScreen(self.hwnd, &mut pt);
            let cmd = TrackPopupMenuEx(
                hmenu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN,
                pt.x,
                pt.y,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(hmenu);
            cmd as u32
        }
    }

    fn open_file_menu(&mut self) {
        let loaded = self.state().is_loaded;
        let is_image = self.image.is_some();
        let path = self.current_path();
        let has_path = path.is_some();
        let has_source = self.state().source_path.is_some();
        let cmd = self.show_popup_menu(
            HitId::MenuFile,
            &[
                (1, "Open File...\tCtrl+O", true, false),
                (2, "Open URL...\tCtrl+U", true, false),
                (0, "", true, false),
                (8, "Save Image...\tCtrl+S", is_image, false),
                (3, "Load Subtitle...", loaded, false),
                (4, "Save Trim...\tCtrl+E", loaded && has_source, false),
                (5, "Snapshot PNG\tF12", loaded, false),
                (0, "", true, false),
                (6, "Open File Location", has_path, false),
                (7, "Exit", true, false),
            ],
        );
        match cmd {
            1 => self.open_file_dialog(),
            2 => self.prompt_url_dialog(),
            3 => self.open_subtitle_dialog(),
            4 => self.trigger_trim_export(),
            5 => self.take_screenshot(),
            6 => {
                if let Some(p) = path.as_deref() {
                    reveal_in_explorer(p);
                }
            }
            7 => unsafe {
                PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
            },
            8 => self.save_image(),
            _ => {}
        }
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

    fn open_video_menu(&mut self) {
        let loaded = self.state().is_loaded;
        let rot_lbl = format!("Rotate 90° ({}°)\tR", self.state().video_rotate);
        let hw_on = self.state().hwdec_enabled;
        let thumbs_on = is_explorer_video_thumbnails_enabled();
        let has_thumb_dll = find_thumb_provider_dll().is_some();
        let cmd = self.show_popup_menu(
            HitId::MenuVideo,
            &[
                (6, "Loop Video\tL", true, self.loop_video),
                (1, &rot_lbl, loaded, false),
                (2, "Hardware Decode (D3D11VA)", loaded, hw_on),
                (0, "", true, false),
                (3, "Auto-Hide Panels During Playback", true, self.autohide_in_window),
                (4, "Always on Top\tCtrl+T", true, self.always_on_top),
                (0, "", true, false),
                (7, "Explorer Video Thumbnails (MOV, MKV...)", has_thumb_dll || thumbs_on, thumbs_on),
                (5, "Set as Default Player...", true, false),
            ],
        );
        match cmd {
            1 => {
                if let Some(p) = self.player.as_mut() {
                    p.rotate_video_cw();
                }
            }
            2 => {
                if let Some(p) = self.player.as_mut() {
                    p.toggle_hwdec();
                }
            }
            3 => {
                self.autohide_in_window = !self.autohide_in_window;
                self.chrome_visible = true;
                self.sync_timer();
            }
            4 => self.toggle_always_on_top(),
            5 => self.open_default_apps_settings(),
            6 => self.toggle_loop_video(),
            7 => self.toggle_explorer_video_thumbnails(),
            _ => {}
        }
    }

    fn toggle_explorer_video_thumbnails(&mut self) {
        if is_explorer_video_thumbnails_enabled() {
            unregister_user_video_thumbnails();
            self.show_toast("Explorer video thumbnails disabled");
        } else if let Some(dll_path) = find_thumb_provider_dll() {
            if register_user_video_thumbnails(&dll_path) {
                self.show_toast("Explorer thumbnails enabled (MOV, MKV, WebM...)");
            } else {
                self.show_toast("Failed to register thumbnail provider");
            }
        } else {
            self.show_toast("hitam_thumb.dll not found next to hitam.exe");
        }
    }

    fn open_default_apps_settings(&mut self) {
        let Ok(exe) = std::env::current_exe() else {
            let _ = shell_open_uri(self.hwnd, "ms-settings:defaultapps");
            return;
        };
        let uri = if is_machine_default_app_registered(&exe) {
            "ms-settings:defaultapps?registeredAppMachine=Hitam"
        } else {
            let _ = register_user_default_app(&exe);
            "ms-settings:defaultapps?registeredAppUser=Hitam"
        };
        if !shell_open_uri(self.hwnd, uri) {
            let _ = shell_open_uri(self.hwnd, "ms-settings:defaultapps");
        }
        self.show_toast("Choose Hitam in Windows Default Apps");
    }

    fn open_help_menu(&mut self) {
        let upd_lbl = format!("Check GitHub for Updates (v{})", CURRENT_VERSION);
        let cmd = self.show_popup_menu(
            HitId::MenuHelp,
            &[
                (1, "Keyboard Shortcuts", true, false),
                (0, "", true, false),
                (2, &upd_lbl, !self.updater.is_busy(), false),
                (3, "Open GitHub (Kibo4aa/Hitam)", true, false),
            ],
        );
        match cmd {
            1 => {
                let text = "Space: Play / Pause\nLeft / Right: Seek 5s (Shift = 1s)\n, / . or PgUp / PgDn: Previous / Next Frame\nB / N (or I / O): Set Trim In / Out\nT: Trim panel\nL: Loop video (Trim open: loop the In-Out range)\nCtrl+E: Save Lossless Trim\nUp / Down / Scroll: Volume (M = Mute)\n[ / ] / Backspace: Playback Speed\nS / Z / X: Subtitle / Delay\nP / Tab / F: List / Info / Fullscreen\nF12 / R: PNG Snapshot / Rotate 90°\nCtrl+O / Ctrl+U / Ctrl+T: File / URL / Always on Top\n\nImages: Left / Right = previous / next, C = crop (Enter = apply),\nR = rotate, H / V = flip, 0 / 1 = fit / 100%, Ctrl+Z = undo, Ctrl+S = save";
                let wt = to_wide(text);
                let wc = to_wide("Keyboard Shortcuts — Hitam");
                unsafe {
                    MessageBoxW(self.hwnd, wt.as_ptr(), wc.as_ptr(), MB_OK | MB_ICONINFORMATION);
                }
            }
            2 => self.trigger_manual_update_check(),
            3 => open_url_in_browser(&releases_page_url()),
            _ => {}
        }
    }

    fn open_speed_menu(&mut self) {
        let cur = self.state().speed;
        let speeds = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];
        let labels: Vec<String> = speeds.iter().map(|s| format!("{:.2}x", s)).collect();
        let items: Vec<(u32, &str, bool, bool)> = speeds
            .iter()
            .enumerate()
            .map(|(i, &s)| ((i + 1) as u32, labels[i].as_str(), true, (cur - s).abs() < 0.01))
            .collect();
        let cmd = self.show_popup_menu(HitId::SpeedMenu, &items);
        if cmd >= 1 && (cmd as usize) <= speeds.len() {
            let sp = speeds[(cmd - 1) as usize];
            if let Some(p) = self.player.as_mut() {
                p.set_speed(sp);
            }
            self.invalidate_rect(self.layout.bottom_dock);
        }
    }

    fn open_audio_menu(&mut self) {
        let tracks: Vec<_> = self
            .state()
            .tracks
            .iter()
            .filter(|t| t.track_type == "audio")
            .cloned()
            .collect();
        let labels: Vec<String> = tracks.iter().map(|t| t.display_label()).collect();
        let mut items: Vec<(u32, &str, bool, bool)> = vec![(
            1,
            "Off",
            true,
            tracks.iter().all(|t| !t.selected),
        )];
        for (i, t) in tracks.iter().enumerate() {
            items.push(((i + 2) as u32, labels[i].as_str(), true, t.selected));
        }
        let cmd = self.show_popup_menu(HitId::AudioMenu, &items);
        if cmd == 1 {
            if let Some(p) = self.player.as_mut() {
                p.set_audio_track(None);
            }
        } else if cmd >= 2 && ((cmd - 2) as usize) < tracks.len() {
            let id = tracks[(cmd - 2) as usize].id;
            if let Some(p) = self.player.as_mut() {
                p.set_audio_track(Some(id));
            }
        }
    }

    fn open_sub_menu(&mut self) {
        let tracks: Vec<_> = self
            .state()
            .tracks
            .iter()
            .filter(|t| t.track_type == "sub")
            .cloned()
            .collect();
        let sub_vis = self.state().sub_visible;
        let delay = self.state().sub_delay;
        let labels: Vec<String> = tracks.iter().map(|t| t.display_label()).collect();
        let any_active = tracks.iter().any(|t| t.selected && sub_vis);

        let mut items: Vec<(u32, &str, bool, bool)> = vec![(1, "Off", true, !any_active)];
        for (i, t) in tracks.iter().enumerate() {
            items.push(((i + 10) as u32, labels[i].as_str(), true, t.selected && sub_vis));
        }
        let delay_lbl = format!("Current delay: {:+.1}s (Reset)", delay);
        items.push((0, "", true, false));
        items.push((2, "+ Load Subtitle File...", true, false));
        items.push((0, "", true, false));
        items.push((3, "Delay -0.1s\tZ", true, false));
        items.push((4, &delay_lbl, true, false));
        items.push((5, "Delay +0.1s\tX", true, false));

        let cmd = self.show_popup_menu(HitId::SubMenu, &items);
        match cmd {
            1 => {
                if let Some(p) = self.player.as_mut() {
                    p.set_sub_track(None);
                }
            }
            2 => self.open_subtitle_dialog(),
            3 => {
                if let Some(p) = self.player.as_mut() {
                    p.set_sub_delay(delay - 0.1);
                }
            }
            4 => {
                if let Some(p) = self.player.as_mut() {
                    p.set_sub_delay(0.0);
                }
            }
            5 => {
                if let Some(p) = self.player.as_mut() {
                    p.set_sub_delay(delay + 0.1);
                }
            }
            c if c >= 10 && ((c - 10) as usize) < tracks.len() => {
                let id = tracks[(c - 10) as usize].id;
                if let Some(p) = self.player.as_mut() {
                    p.set_sub_track(Some(id));
                }
            }
            _ => {}
        }
        self.invalidate_rect(self.layout.bottom_dock);
    }

    fn open_trim_mode_menu(&mut self) {
        let cmd = self.show_popup_menu(
            HitId::TrimModeMenu,
            &[
                (
                    1,
                    "Lossless Copy (Original Bitrate & Resolution · Instant)",
                    true,
                    self.trim_mode == TrimMode::LosslessCopy,
                ),
                (
                    2,
                    "Frame Accurate (Matches Resolution & Bitrate)",
                    true,
                    self.trim_mode == TrimMode::FrameAccurateMatchBitrate,
                ),
            ],
        );
        match cmd {
            1 => self.trim_mode = TrimMode::LosslessCopy,
            2 => self.trim_mode = TrimMode::FrameAccurateMatchBitrate,
            _ => {}
        }
        self.invalidate_rect(self.layout.bottom_dock);
    }

    fn prompt_url_dialog(&mut self) {
        if let Some(url) = show_url_input_modal(self.hwnd, self.hinstance) {
            self.open_url(&url);
        }
    }

    // ========================================================================
    // Pointer, Keyboard & Drag-and-Drop Handlers
    // ========================================================================
    fn x_to_time(&self, x: i32) -> f64 {
        let dur = self.state().duration;
        let w = (self.layout.tl_inner_right - self.layout.tl_inner_left).max(1) as f64;
        let frac = ((x - self.layout.tl_inner_left) as f64 / w).clamp(0.0, 1.0);
        frac * dur
    }

    fn time_to_x(&self, t: f64) -> i32 {
        let dur = self.state().duration.max(0.001);
        let w = (self.layout.tl_inner_right - self.layout.tl_inner_left).max(1) as f64;
        self.layout.tl_inner_left + ((t / dur).clamp(0.0, 1.0) * w).round() as i32
    }

    fn on_lbutton_down(&mut self, x: i32, y: i32) {
        self.last_interaction = Instant::now();
        let hit = self.layout.hit_test(x, y);

        match hit {
            HitId::Timeline if self.state().is_loaded && self.state().duration > 0.0 => {
                let in_wa = self
                    .layout
                    .workarea
                    .is_some_and(|wa| y >= wa.y - 2 && y <= wa.bottom() + 2);
                let ws = self.time_to_x(self.trim_start);
                let we = self.time_to_x(self.trim_end);

                if in_wa && (x - ws).abs() <= 10 {
                    self.drag_mode = DragMode::WorkAreaStart;
                } else if in_wa && (x - we).abs() <= 10 {
                    self.drag_mode = DragMode::WorkAreaEnd;
                } else if in_wa && x > ws + 10 && x < we - 10 {
                    let grab_t = self.x_to_time(x);
                    self.drag_mode = DragMode::WorkAreaSlide {
                        grab_offset_ms: ((grab_t - self.trim_start) * 1000.0) as i64,
                        span_ms: ((self.trim_end - self.trim_start) * 1000.0) as i64,
                    };
                } else {
                    self.drag_mode = DragMode::Playhead;
                    let t = self.x_to_time(x);
                    if let Some(p) = self.player.as_mut() {
                        p.seek_absolute(t);
                    }
                }
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::VolumeTrack => {
                self.drag_mode = DragMode::Volume;
                self.apply_volume_from_x(x);
                unsafe {
                    SetCapture(self.hwnd);
                }
            }
            HitId::MenuFile => self.open_file_menu(),
            HitId::MenuVideo => self.open_video_menu(),
            HitId::MenuHelp => self.open_help_menu(),
            HitId::UpdateBtn => match self.updater.current_state() {
                UpdateState::UpdateAvailable(rel) => self.prompt_update_dialog(rel),
                UpdateState::Downloading { .. } => {
                    let wt = to_wide("Cancel the update download?");
                    let wc = to_wide("Hitam");
                    if unsafe { MessageBoxW(self.hwnd, wt.as_ptr(), wc.as_ptr(), MB_YESNO) } == IDYES {
                        self.updater.cancel();
                    }
                }
                UpdateState::ReadyToInstall { msi_path, .. } => {
                    if launch_msi_installer(&msi_path).is_ok() {
                        unsafe {
                            PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
                        }
                    }
                }
                _ => {}
            },
            HitId::ListBtn => {
                if self.show_right_dock && self.right_tab == RightTab::List {
                    self.show_right_dock = false;
                } else {
                    self.show_right_dock = true;
                    self.right_tab = RightTab::List;
                }
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
            HitId::InfoBtn => {
                if self.show_right_dock && self.right_tab == RightTab::Info {
                    self.show_right_dock = false;
                } else {
                    self.show_right_dock = true;
                    self.right_tab = RightTab::Info;
                }
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
            HitId::FsBtn => self.toggle_fullscreen(),
            HitId::TabList => {
                self.right_tab = RightTab::List;
                self.recompute_layout();
                self.invalidate_rect(self.layout.right_dock);
            }
            HitId::TabInfo => {
                self.right_tab = RightTab::Info;
                self.recompute_layout();
                self.invalidate_rect(self.layout.right_dock);
            }
            HitId::CloseDock => {
                self.show_right_dock = false;
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
            HitId::ListAdd => self.add_files_dialog(),
            HitId::ListClear => {
                self.playlist.clear();
                self.playlist_index = None;
                self.list_scroll = 0;
                self.recompute_layout();
                self.invalidate_all();
            }
            HitId::ListAutoNext => {
                self.auto_advance = !self.auto_advance;
                self.invalidate_rect(self.layout.right_dock);
            }
            HitId::ListRow(idx) => {
                if let Some(p) = self.playlist.get(idx).cloned() {
                    self.playlist_index = Some(idx);
                    self.play_path_only(p);
                }
            }
            HitId::ListDel(idx) => {
                if idx < self.playlist.len() {
                    self.playlist.remove(idx);
                    if let Some(cur) = self.playlist_index {
                        if cur == idx {
                            self.playlist_index = None;
                        } else if cur > idx {
                            self.playlist_index = Some(cur - 1);
                        }
                    }
                    self.recompute_layout();
                    self.invalidate_all();
                }
            }
            HitId::Prev => self.play_prev(),
            HitId::Next => self.play_next(),
            HitId::Loop => self.toggle_loop_video(),
            HitId::FrameBack => {
                if let Some(p) = self.player.as_mut() {
                    p.frame_back_step();
                }
            }
            HitId::FrameFwd => {
                if let Some(p) = self.player.as_mut() {
                    p.frame_step();
                }
            }
            HitId::PlayPause => {
                if let Some(p) = self.player.as_mut() {
                    p.toggle_pause();
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::Mute => {
                if let Some(p) = self.player.as_mut() {
                    p.toggle_mute();
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::SpeedMenu => self.open_speed_menu(),
            HitId::AudioMenu => self.open_audio_menu(),
            HitId::SubMenu => self.open_sub_menu(),
            HitId::TrimToggle => {
                if self.state().is_loaded {
                    self.show_trim = !self.show_trim;
                    // The range preview belongs to the Trim panel
                    self.trim_loop_preview &= self.show_trim;
                    self.recompute_layout();
                    self.update_video_hwnd_bounds();
                    self.invalidate_all();
                }
            }
            HitId::TrimIn => {
                let dur = self.state().duration;
                self.trim_start = self.state().time_pos.clamp(0.0, dur);
                if self.trim_end <= self.trim_start + 0.05 {
                    self.trim_end = dur;
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::TrimInJump => {
                let t = self.trim_start;
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute(t);
                }
            }
            HitId::TrimOut => {
                let dur = self.state().duration;
                self.trim_end = self.state().time_pos.clamp(0.0, dur);
                if self.trim_start >= self.trim_end {
                    self.trim_start = 0.0;
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::TrimOutJump => {
                let t = self.trim_end;
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute(t);
                }
            }
            HitId::TrimLoop => {
                self.trim_loop_preview = !self.trim_loop_preview;
                if self.trim_loop_preview {
                    let s = self.trim_start;
                    if let Some(p) = self.player.as_mut() {
                        p.seek_absolute(s);
                        p.set_pause(false);
                    }
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::TrimReset => {
                self.trim_start = 0.0;
                self.trim_end = self.state().duration;
                self.trim_loop_preview = false;
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::TrimModeMenu => self.open_trim_mode_menu(),
            HitId::TrimSubCheck => {
                self.trim_include_subs = !self.trim_include_subs;
                self.invalidate_rect(self.layout.bottom_dock);
            }
            HitId::TrimExport => self.trigger_trim_export(),
            HitId::TrimStop => self.trimmer.cancel(),
            HitId::TrimPlayOut => {
                if let TrimStatus::Done { output_path, .. } = self.trimmer.current_status() {
                    self.open_media_file(output_path, false);
                }
            }
            HitId::TrimOpenFolder => {
                if let TrimStatus::Done { output_path, .. } = self.trimmer.current_status() {
                    reveal_in_explorer(&output_path);
                }
            }
            HitId::TrimDismiss => {
                self.trimmer.reset_status();
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
            HitId::Image(btn) => self.image_action(btn),
            HitId::VideoArea if self.image.is_some() => self.image_mouse_down(x, y),
            HitId::VideoArea => {
                if let Some(p) = self.player.as_mut() {
                    if p.state.is_loaded {
                        p.toggle_pause();
                        self.was_single_click_paused = true;
                        self.invalidate_rect(self.layout.bottom_dock);
                    }
                }
            }
            HitId::Timeline | HitId::None => {}
        }
    }

    fn on_lbutton_dblclk(&mut self, x: i32, y: i32) {
        // A quick second click on the image toolbar / while cropping still counts as a click
        if matches!(self.layout.hit_test(x, y), HitId::Image(_)) || self.is_cropping() {
            self.on_lbutton_down(x, y);
            return;
        }
        let viewable = self.state().is_loaded || self.image.is_some();
        if self.layout.hit_test(x, y) == HitId::VideoArea && viewable {
            if self.was_single_click_paused {
                if let Some(p) = self.player.as_mut() {
                    p.toggle_pause();
                }
                self.was_single_click_paused = false;
            }
            self.toggle_fullscreen();
        }
    }

    fn on_mouse_move(&mut self, x: i32, y: i32) {
        let moved = (x - self.mouse_pos.0).abs() > 1 || (y - self.mouse_pos.1).abs() > 1;
        self.mouse_pos = (x, y);
        if moved {
            self.last_interaction = Instant::now();
            if !self.chrome_visible {
                self.chrome_visible = true;
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
        }

        if !self.mouse_in_window {
            self.mouse_in_window = true;
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                TrackMouseEvent(&mut tme);
            }
        }

        if self.image_mouse_move(x, y) {
            return;
        }

        match self.drag_mode {
            DragMode::Playhead => {
                let t = self.x_to_time(x);
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute_fast(t);
                }
                self.invalidate_rect(self.layout.bottom_dock);
                return;
            }
            DragMode::WorkAreaStart => {
                let t = self.x_to_time(x);
                self.trim_start = t.clamp(0.0, (self.trim_end - 0.05).max(0.0));
                let s = self.trim_start;
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute_fast(s);
                }
                self.invalidate_rect(self.layout.bottom_dock);
                return;
            }
            DragMode::WorkAreaEnd => {
                let dur = self.state().duration;
                let t = self.x_to_time(x);
                self.trim_end = t.clamp((self.trim_start + 0.05).min(dur), dur);
                let e = self.trim_end;
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute_fast(e);
                }
                self.invalidate_rect(self.layout.bottom_dock);
                return;
            }
            DragMode::WorkAreaSlide {
                grab_offset_ms,
                span_ms,
            } => {
                let dur = self.state().duration;
                let span = (span_ms as f64 / 1000.0).clamp(0.05, dur);
                let t = self.x_to_time(x);
                let ns = (t - grab_offset_ms as f64 / 1000.0).clamp(0.0, (dur - span).max(0.0));
                self.trim_start = ns;
                self.trim_end = (ns + span).min(dur);
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute_fast(ns);
                }
                self.invalidate_rect(self.layout.bottom_dock);
                return;
            }
            DragMode::Volume => {
                self.apply_volume_from_x(x);
                return;
            }
            DragMode::None => {}
        }

        let new_hover = self.layout.hit_test(x, y);
        if new_hover != self.hover_id || new_hover == HitId::Timeline {
            self.hover_id = new_hover;
            if self.layout.top_bar.contains(x, y) {
                self.invalidate_rect(self.layout.top_bar);
            } else if self.layout.bottom_dock.contains(x, y) {
                self.invalidate_rect(self.layout.bottom_dock);
            } else if self.layout.right_dock.contains(x, y) {
                self.invalidate_rect(self.layout.right_dock);
            } else if !self.state().is_loaded {
                self.invalidate_rect(self.layout.video_rect);
            } else {
                self.invalidate_rect(self.layout.top_bar);
                self.invalidate_rect(self.layout.bottom_dock);
            }
        }
    }

    fn on_lbutton_up(&mut self, x: i32) {
        self.image_mouse_up();
        if self.drag_mode != DragMode::None {
            let mode = self.drag_mode;
            self.drag_mode = DragMode::None;
            unsafe {
                ReleaseCapture();
            }
            let target_time = match mode {
                DragMode::Playhead => Some(self.x_to_time(x)),
                DragMode::WorkAreaStart | DragMode::WorkAreaSlide { .. } => Some(self.trim_start),
                DragMode::WorkAreaEnd => Some(self.trim_end),
                _ => None,
            };
            if let (Some(t), Some(p)) = (target_time, self.player.as_mut()) {
                p.seek_absolute(t);
            }
            self.invalidate_rect(self.layout.bottom_dock);
        }
    }

    fn apply_volume_from_x(&mut self, x: i32) {
        let vr = self.layout.vol_track;
        let frac = ((x - (vr.x + 2)) as f64 / (vr.w - 4).max(1) as f64).clamp(0.0, 1.0);
        let vol = (frac * 150.0).round();
        if let Some(p) = self.player.as_mut() {
            p.set_volume(vol);
        }
        self.invalidate_rect(self.layout.bottom_dock);
    }

    fn on_mouse_wheel(&mut self, delta: i16) {
        if self.show_right_dock
            && self.right_tab == RightTab::List
            && self.layout.list_area.contains(self.mouse_pos.0, self.mouse_pos.1)
        {
            let row_h = self.s(22);
            let max_scroll = ((self.playlist.len() as i32 * row_h) - self.layout.list_area.h).max(0);
            self.list_scroll = (self.list_scroll - (delta as i32 / 120) * row_h * 2).clamp(0, max_scroll);
            self.recompute_layout();
            self.invalidate_rect(self.layout.right_dock);
            return;
        }

        if self.image.is_some() {
            self.image_wheel(delta);
            return;
        }

        let step = if delta > 0 { 5.0 } else { -5.0 };
        if let Some(p) = self.player.as_mut() {
            let v = (p.state.volume + step).clamp(0.0, 150.0);
            p.set_volume(v);
            self.invalidate_rect(self.layout.bottom_dock);
        }
    }

    fn on_key_down(&mut self, vk: u16) {
        self.last_interaction = Instant::now();
        let ctrl = unsafe { (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0 };
        let shift = unsafe { (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0 };

        if self.image_key(vk, ctrl, shift) {
            return;
        }

        if ctrl {
            match vk {
                0x4F => {
                    self.open_file_dialog();
                    return;
                } // Ctrl+O
                0x55 => {
                    self.prompt_url_dialog();
                    return;
                } // Ctrl+U
                0x54 => {
                    self.toggle_always_on_top();
                    return;
                } // Ctrl+T
                0x45 => {
                    self.trigger_trim_export();
                    return;
                } // Ctrl+E
                _ => {}
            }
        }

        match vk {
            VK_SPACE => {
                if let Some(p) = self.player.as_mut() {
                    p.toggle_pause();
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            VK_LEFT => {
                if let Some(p) = self.player.as_mut() {
                    if ctrl {
                        p.frame_back_step();
                    } else {
                        p.seek_relative(if shift { -1.0 } else { -5.0 });
                    }
                }
            }
            VK_RIGHT => {
                if let Some(p) = self.player.as_mut() {
                    if ctrl {
                        p.frame_step();
                    } else {
                        p.seek_relative(if shift { 1.0 } else { 5.0 });
                    }
                }
            }
            VK_OEM_COMMA | VK_PRIOR => {
                if let Some(p) = self.player.as_mut() {
                    p.frame_back_step();
                }
            }
            VK_OEM_PERIOD | VK_NEXT => {
                if let Some(p) = self.player.as_mut() {
                    p.frame_step();
                }
            }
            VK_UP => {
                if let Some(p) = self.player.as_mut() {
                    let v = (p.state.volume + 5.0).clamp(0.0, 150.0);
                    p.set_volume(v);
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            VK_DOWN => {
                if let Some(p) = self.player.as_mut() {
                    let v = (p.state.volume - 5.0).clamp(0.0, 150.0);
                    p.set_volume(v);
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            VK_HOME => {
                let target = if shift { self.trim_start } else { 0.0 };
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute(target);
                }
            }
            VK_END => {
                let target = if shift {
                    self.trim_end
                } else {
                    self.state().duration
                };
                if let Some(p) = self.player.as_mut() {
                    p.seek_absolute(target);
                }
            }
            0x4D => {
                // M
                if let Some(p) = self.player.as_mut() {
                    p.toggle_mute();
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            0x46 | VK_F11 => self.toggle_fullscreen(), // F / F11
            VK_ESCAPE => {
                if self.fullscreen {
                    self.toggle_fullscreen();
                }
            }
            VK_F12 => self.take_screenshot(),
            0x54 => {
                // T
                if self.state().is_loaded {
                    self.show_trim = !self.show_trim;
                    self.trim_loop_preview &= self.show_trim;
                    self.recompute_layout();
                    self.update_video_hwnd_bounds();
                    self.invalidate_all();
                }
            }
            0x42 | 0x49 => {
                // B / I
                if self.state().is_loaded {
                    self.show_trim = true;
                    let dur = self.state().duration;
                    self.trim_start = self.state().time_pos.clamp(0.0, dur);
                    if self.trim_end <= self.trim_start + 0.05 {
                        self.trim_end = dur;
                    }
                    self.recompute_layout();
                    self.update_video_hwnd_bounds();
                    self.invalidate_all();
                }
            }
            0x4E | 0x4F => {
                // N / O
                if self.state().is_loaded {
                    self.show_trim = true;
                    let dur = self.state().duration;
                    self.trim_end = self.state().time_pos.clamp(0.0, dur);
                    if self.trim_start >= self.trim_end {
                        self.trim_start = 0.0;
                    }
                    self.recompute_layout();
                    self.update_video_hwnd_bounds();
                    self.invalidate_all();
                }
            }
            0x4C => {
                // L: loop the video, or the In-Out range while the Trim panel is open
                if !self.show_trim {
                    self.toggle_loop_video();
                } else if self.state().is_loaded {
                    self.trim_loop_preview = !self.trim_loop_preview;
                    if self.trim_loop_preview {
                        let s = self.trim_start;
                        if let Some(p) = self.player.as_mut() {
                            p.seek_absolute(s);
                            p.set_pause(false);
                        }
                    }
                    self.invalidate_rect(self.layout.bottom_dock);
                }
            }
            0x50 => {
                // P
                if self.show_right_dock && self.right_tab == RightTab::List {
                    self.show_right_dock = false;
                } else {
                    self.show_right_dock = true;
                    self.right_tab = RightTab::List;
                }
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
            VK_TAB => {
                if self.show_right_dock && self.right_tab == RightTab::Info {
                    self.show_right_dock = false;
                } else {
                    self.show_right_dock = true;
                    self.right_tab = RightTab::Info;
                }
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
            0x53 => {
                // S
                if let Some(p) = self.player.as_mut() {
                    p.toggle_sub_visibility();
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            0x5A => {
                // Z
                if let Some(p) = self.player.as_mut() {
                    let d = p.state.sub_delay - 0.1;
                    p.set_sub_delay(d);
                }
            }
            0x58 => {
                // X
                if let Some(p) = self.player.as_mut() {
                    let d = p.state.sub_delay + 0.1;
                    p.set_sub_delay(d);
                }
            }
            0x52 => {
                // R
                if let Some(p) = self.player.as_mut() {
                    p.rotate_video_cw();
                }
            }
            VK_OEM_4 => {
                // [
                if let Some(p) = self.player.as_mut() {
                    let sp = ((p.state.speed - 0.25) * 4.0).round() / 4.0;
                    p.set_speed(sp.clamp(0.25, 4.0));
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            VK_OEM_6 => {
                // ]
                if let Some(p) = self.player.as_mut() {
                    let sp = ((p.state.speed + 0.25) * 4.0).round() / 4.0;
                    p.set_speed(sp.clamp(0.25, 4.0));
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            VK_BACK => {
                if let Some(p) = self.player.as_mut() {
                    p.set_speed(1.0);
                }
                self.invalidate_rect(self.layout.bottom_dock);
            }
            _ => {}
        }
    }

    fn on_drop_files(&mut self, hdrop: HDROP) {
        let mut paths = Vec::new();
        unsafe {
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0);
                if len > 0 {
                    let mut buf = vec![0u16; (len + 1) as usize];
                    DragQueryFileW(hdrop, i, buf.as_mut_ptr(), len + 1);
                    if let Some(s) = String::from_utf16(&buf[..len as usize]).ok() {
                        paths.push(PathBuf::from(s));
                    }
                }
            }
            DragFinish(hdrop);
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
            self.playlist = media_paths;
            self.playlist_index = Some(0);
            if let Some(first) = self.playlist.first().cloned() {
                self.play_path_only(first);
            }
        }
        for sub in sub_paths {
            if let Some(p) = self.player.as_mut() {
                if p.state.is_loaded && p.add_external_sub(&sub).is_ok() {
                    self.show_toast("Subtitle loaded");
                }
            }
        }
    }

    fn on_timer(&mut self) {
        if let Some(ref toast) = self.toast {
            if Instant::now() >= toast.until {
                self.toast = None;
                self.invalidate_all();
            }
        }

        let allow_hide = (self.fullscreen || self.autohide_in_window)
            && self.state().is_loaded
            && !self.state().paused
            && self.drag_mode == DragMode::None;
        if allow_hide && self.chrome_visible && self.last_interaction.elapsed().as_secs_f32() > 2.2 {
            // Don't hide if pointer is resting on top or bottom bar
            let on_chrome = self.layout.top_bar.contains(self.mouse_pos.0, self.mouse_pos.1)
                || self
                    .layout
                    .bottom_dock
                    .contains(self.mouse_pos.0, self.mouse_pos.1);
            if !on_chrome {
                self.chrome_visible = false;
                self.recompute_layout();
                self.update_video_hwnd_bounds();
                self.invalidate_all();
            }
        }
        self.sync_timer();
    }
}

// ============================================================================
// Win32 Entry Point & Window Procedures
// ============================================================================
pub fn run(initial_file: Option<PathBuf>) {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinstance = GetModuleHandleW(std::ptr::null());
        let main_class = to_wide("HitamMainWndClass");
        let video_class = to_wide("HitamVideoChildClass");

        let icon = LoadIconW(hinstance, 1 as *const u16);
        let arrow = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);

        let wc_main = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(main_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon,
            hCursor: arrow,
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: main_class.as_ptr(),
            hIconSm: icon,
        };
        RegisterClassExW(&wc_main);

        let wc_video = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(video_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: arrow,
            hbrBackground: CreateSolidBrush(CS6_COMP_BG),
            lpszMenuName: std::ptr::null(),
            lpszClassName: video_class.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc_video);

        // Center 1180x720 window on primary monitor
        let scr_w = GetSystemMetrics(SM_CXSCREEN);
        let scr_h = GetSystemMetrics(SM_CYSCREEN);
        let win_w = 1180.min(scr_w - 80);
        let win_h = 720.min(scr_h - 80);
        let pos_x = ((scr_w - win_w) / 2).max(0);
        let pos_y = ((scr_h - win_h) / 2).max(0);

        let title = to_wide("Hitam");
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            main_class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            pos_x,
            pos_y,
            win_w,
            win_h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }

        // Native Windows 10/11 dark titlebar
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );

        let video_hwnd = CreateWindowExW(
            0,
            video_class.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            28,
            win_w,
            win_h - 104,
            hwnd,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );

        DragAcceptFiles(hwnd, 1);

        let dpi = GetDpiForWindow(hwnd).max(96);
        let trim_wakeup = WakeupSignal::new(hwnd, WM_APP_TRIM_WAKEUP);
        let update_wakeup = WakeupSignal::new(hwnd, WM_APP_UPDATE_WAKEUP);

        let app = Box::new(App {
            hwnd,
            video_hwnd,
            hinstance,
            fonts: FontPack::new(dpi),
            dpi,
            player: None,
            init_error: None,
            idle_state: PlayerState::default(),
            trimmer: TrimController::new(),
            trim_wakeup,
            updater: UpdateController::new(),
            update_wakeup: Arc::clone(&update_wakeup),
            update_prompted_tag: None,
            update_feedback_handled: false,
            update_install_launched: false,
            image: None,
            playlist: Vec::new(),
            playlist_index: None,
            auto_advance: true,
            eof_handled: false,
            list_scroll: 0,
            show_right_dock: false,
            right_tab: RightTab::List,
            show_trim: false,
            fullscreen: false,
            saved_placement: std::mem::zeroed(),
            saved_style: 0,
            always_on_top: false,
            autohide_in_window: false,
            chrome_visible: true,
            trim_start: 0.0,
            trim_end: 0.0,
            trim_mode: TrimMode::LosslessCopy,
            trim_include_subs: true,
            trim_loop_preview: false,
            loop_video: crate::settings::loop_video(),
            drag_mode: DragMode::None,
            hover_id: HitId::None,
            mouse_pos: (0, 0),
            mouse_in_window: false,
            last_interaction: Instant::now(),
            last_time_paint: Instant::now(),
            was_single_click_paused: false,
            toast: None,
            pending_initial: initial_file,
            last_title: "Hitam".to_string(),
            layout: LayoutCache::default(),
        });

        let app_ptr = Box::into_raw(app);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize);

        (*app_ptr).recompute_layout();
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        // Open CLI file right after window is visible so startup feels instantaneous!
        if (*app_ptr).pending_initial.is_some() {
            PostMessageW(hwnd, WM_APP_OPEN_INITIAL, 0, 0);
        }

        // Silent background GitHub update check
        (*app_ptr).updater.check_for_updates(false, update_wakeup);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Clean teardown
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let mut boxed = Box::from_raw(app_ptr);
        if let Some(p) = boxed.player.as_mut() {
            p.shutdown();
        }
        drop(boxed);
    }
}

unsafe extern "system" fn video_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        // Route all mouse clicks, double-clicks, wheel, hover, and drag-drop straight to main window!
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_ERASEBKGND => 1,
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let app = unsafe { &mut *ptr };

    match msg {
        WM_APP_OPEN_INITIAL => {
            if let Some(path) = app.pending_initial.take() {
                app.open_media_file(path, true);
            }
            0
        }
        WM_APP_MPV_WAKEUP => {
            app.handle_mpv_wakeup();
            0
        }
        WM_APP_TRIM_WAKEUP => {
            app.handle_trim_wakeup();
            0
        }
        WM_APP_UPDATE_WAKEUP => {
            app.handle_update_wakeup();
            0
        }
        WM_TIMER => {
            if wparam == TIMER_HUD {
                app.on_timer();
            }
            0
        }
        WM_SIZE => {
            app.recompute_layout();
            app.update_video_hwnd_bounds();
            app.invalidate_all();
            0
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as u32;
            if new_dpi >= 96 && new_dpi != app.dpi {
                app.dpi = new_dpi;
                app.fonts = FontPack::new(new_dpi);
                app.recompute_layout();
                app.update_video_hwnd_bounds();
                app.invalidate_all();
            }
            0
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = app.s(640);
            mmi.ptMinTrackSize.y = app.s(380);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            app.paint(hdc, ps.rcPaint);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            app.on_mouse_move(x, y);
            0
        }
        WM_MOUSELEAVE_MSG => {
            app.mouse_in_window = false;
            if app.hover_id != HitId::None {
                app.hover_id = HitId::None;
                app.invalidate_rect(app.layout.top_bar);
                app.invalidate_rect(app.layout.bottom_dock);
                if app.show_right_dock {
                    app.invalidate_rect(app.layout.right_dock);
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            app.on_lbutton_down(x, y);
            app.sync_loop();
            0
        }
        WM_LBUTTONDBLCLK => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            app.on_lbutton_dblclk(x, y);
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            app.on_lbutton_up(x);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16;
            app.on_mouse_wheel(delta);
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT {
                let mut cur_id = IDC_ARROW;
                let (mx, my) = app.mouse_pos;
                if app.hover_id == HitId::Timeline && app.state().is_loaded {
                    let in_wa = app
                        .layout
                        .workarea
                        .is_some_and(|wa| my >= wa.y - 2 && my <= wa.bottom() + 2);
                    let ws = app.time_to_x(app.trim_start);
                    let we = app.time_to_x(app.trim_end);
                    if in_wa && ((mx - ws).abs() <= 9 || (mx - we).abs() <= 9) {
                        cur_id = IDC_SIZEWE;
                    } else {
                        cur_id = IDC_HAND;
                    }
                } else if !matches!(app.hover_id, HitId::None | HitId::VideoArea) {
                    cur_id = IDC_HAND;
                }
                unsafe {
                    SetCursor(LoadCursorW(std::ptr::null_mut(), cur_id));
                }
                return 1;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_KEYDOWN => {
            app.on_key_down((wparam & 0xFFFF) as u16);
            app.sync_loop();
            0
        }
        WM_DROPFILES => {
            app.on_drop_files(wparam as HDROP);
            0
        }
        WM_CLOSE => {
            if !app.confirm_discard_image() {
                return 0;
            }
            if let Some(p) = app.player.as_mut() {
                p.shutdown();
            }
            unsafe {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ============================================================================
// Lightweight Native Modal URL Input Dialog (Zero Airspace Conflict)
// ============================================================================
struct UrlDialogState {
    edit_hwnd: HWND,
    result: Option<String>,
    done: bool,
}

fn show_url_input_modal(owner: HWND, hinstance: HINSTANCE) -> Option<String> {
    unsafe {
        let cls = to_wide("HitamUrlDlgClass");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(url_dlg_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: CreateSolidBrush(CS6_PANEL),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);

        let mut owner_rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        GetWindowRect(owner, &mut owner_rc);
        let dw = 440;
        let dh = 128;
        let dx = owner_rc.left + (owner_rc.right - owner_rc.left - dw) / 2;
        let dy = owner_rc.top + (owner_rc.bottom - owner_rc.top - dh) / 2;

        let title = to_wide("Open Stream URL");
        let dlg = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            dx,
            dy,
            dw,
            dh,
            owner,
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if dlg.is_null() {
            return None;
        }
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            dlg,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const i32).cast(),
            4,
        );

        let edit_cls = to_wide("EDIT");
        let btn_cls = to_wide("BUTTON");
        let font = FontPack::new(96);

        let edit = CreateWindowExW(
            WS_EX_CLIENTEDGE,
            edit_cls.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32,
            14,
            18,
            dw - 42,
            24,
            dlg,
            101 as HMENU,
            hinstance,
            std::ptr::null(),
        );
        SendMessageW(edit, WM_SETFONT, font.ui as WPARAM, 1);

        let ok_txt = to_wide("Play");
        let ok_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            ok_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | BS_DEFPUSHBUTTON as u32,
            dw - 178,
            56,
            72,
            26,
            dlg,
            1 as HMENU,
            hinstance,
            std::ptr::null(),
        );
        SendMessageW(ok_btn, WM_SETFONT, font.ui as WPARAM, 1);

        let can_txt = to_wide("Cancel");
        let can_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            can_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE,
            dw - 100,
            56,
            72,
            26,
            dlg,
            2 as HMENU,
            hinstance,
            std::ptr::null(),
        );
        SendMessageW(can_btn, WM_SETFONT, font.ui as WPARAM, 1);

        let mut st = UrlDialogState {
            edit_hwnd: edit,
            result: None,
            done: false,
        };
        SetWindowLongPtrW(dlg, GWLP_USERDATA, (&mut st as *mut UrlDialogState) as isize);

        EnableWindow(owner, 0);
        ShowWindow(dlg, SW_SHOW);
        SetFocus(edit);

        let mut msg: MSG = std::mem::zeroed();
        while !st.done && GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN && msg.wParam == VK_RETURN as usize {
                SendMessageW(dlg, WM_COMMAND, 1, 0);
                continue;
            }
            if msg.message == WM_KEYDOWN && msg.wParam == VK_ESCAPE as usize {
                SendMessageW(dlg, WM_COMMAND, 2, 0);
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        EnableWindow(owner, 1);
        SetForegroundWindow(owner);
        DestroyWindow(dlg);
        st.result
    }
}

unsafe extern "system" fn url_dlg_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut UrlDialogState;
    if !ptr.is_null() {
        let st = unsafe { &mut *ptr };
        match msg {
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as u16;
                if id == 1 {
                    let len = unsafe { GetWindowTextLengthW(st.edit_hwnd) };
                    if len > 0 {
                        let mut buf = vec![0u16; (len + 1) as usize];
                        unsafe {
                            GetWindowTextW(st.edit_hwnd, buf.as_mut_ptr(), len + 1);
                        }
                        if let Ok(s) = String::from_utf16(&buf[..len as usize]) {
                            let t = s.trim().to_string();
                            if !t.is_empty() {
                                st.result = Some(t);
                            }
                        }
                    }
                    st.done = true;
                    return 0;
                } else if id == 2 {
                    st.done = true;
                    return 0;
                }
            }
            WM_CLOSE => {
                st.done = true;
                return 0;
            }
            _ => {}
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

// ============================================================================
// Windows Default Apps Registration (HKLM check + HKCU portable fallback)
// ============================================================================
fn reg_set_sz(root: HKEY, subkey: &str, value_name: Option<&str>, data: &str) -> bool {
    let subkey_w = to_wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe { RegCreateKeyW(root, subkey_w.as_ptr(), &mut hkey) };
    if status != ERROR_SUCCESS {
        return false;
    }
    let name_w = value_name.map(to_wide);
    let name_ptr = name_w
        .as_ref()
        .map_or(std::ptr::null(), |v| v.as_ptr());
    let data_w = to_wide(data);
    let cb_data = (data_w.len() * std::mem::size_of::<u16>()) as u32;
    let set_status = unsafe {
        RegSetValueExW(
            hkey,
            name_ptr,
            0,
            REG_SZ,
            data_w.as_ptr() as *const u8,
            cb_data,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    set_status == ERROR_SUCCESS
}

fn reg_read_sz(root: HKEY, subkey: &str, value_name: Option<&str>) -> Option<String> {
    let subkey_w = to_wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let name_w = value_name.map(to_wide);
    let name_ptr = name_w
        .as_ref()
        .map_or(std::ptr::null(), |v| v.as_ptr());
    let mut val_type: u32 = 0;
    let mut cb_data: u32 = 0;
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            name_ptr,
            std::ptr::null_mut(),
            &mut val_type,
            std::ptr::null_mut(),
            &mut cb_data,
        )
    };
    if q1 != ERROR_SUCCESS || cb_data == 0 {
        unsafe {
            RegCloseKey(hkey);
        }
        return None;
    }
    let mut buf = vec![0u16; (cb_data as usize).div_ceil(2)];
    let mut cb_read = (buf.len() * 2) as u32;
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            name_ptr,
            std::ptr::null_mut(),
            &mut val_type,
            buf.as_mut_ptr() as *mut u8,
            &mut cb_read,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if q2 != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16(&buf[..end]).ok()
}

fn is_machine_default_app_registered(exe_path: &Path) -> bool {
    let Some(caps) = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\RegisteredApplications",
        Some("Hitam"),
    ) else {
        return false;
    };
    if caps.trim().is_empty() {
        return false;
    }
    let Some(cmd) = reg_read_sz(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\Classes\Hitam.Media\shell\open\command",
        None,
    ) else {
        return false;
    };
    let exe_low = exe_path.to_string_lossy().to_ascii_lowercase();
    cmd.to_ascii_lowercase().contains(&exe_low)
}

fn register_user_default_app(exe_path: &Path) -> bool {
    let exe_str = exe_path.to_string_lossy();
    let icon = format!("{},0", exe_str);
    let open_cmd = format!("\"{}\" \"%1\"", exe_str);

    let mut ok = true;
    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Hitam.Media",
        None,
        "Hitam Media File",
    );
    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Hitam.Media",
        Some("FriendlyTypeName"),
        "Hitam Media File",
    );
    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Hitam.Media\DefaultIcon",
        None,
        &icon,
    );
    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Hitam.Media\shell\open",
        None,
        "Open with Hitam",
    );
    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Hitam.Media\shell\open\command",
        None,
        &open_cmd,
    );

    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Kibo4aa\Hitam\Capabilities",
        Some("ApplicationName"),
        "Hitam",
    );
    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Kibo4aa\Hitam\Capabilities",
        Some("ApplicationDescription"),
        "Lightweight Multi-Format Video Player & Lossless Trimmer",
    );
    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Kibo4aa\Hitam\Capabilities",
        Some("ApplicationIcon"),
        &icon,
    );

    for ext in MEDIA_EXTENSIONS.iter().chain(IMAGE_EXTENSIONS) {
        let dot_ext = format!(".{}", ext);
        ok &= reg_set_sz(
            HKEY_CURRENT_USER,
            r"Software\Kibo4aa\Hitam\Capabilities\FileAssociations",
            Some(&dot_ext),
            "Hitam.Media",
        );
        let owp_key = format!(r"Software\Classes\{}\OpenWithProgids", dot_ext);
        let _ = reg_set_sz(HKEY_CURRENT_USER, &owp_key, Some("Hitam.Media"), "");
    }

    ok &= reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\RegisteredApplications",
        Some("Hitam"),
        r"Software\Kibo4aa\Hitam\Capabilities",
    );
    let _ = reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Applications\hitam.exe",
        Some("FriendlyAppName"),
        "Hitam",
    );
    let _ = reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Applications\hitam.exe\DefaultIcon",
        None,
        &icon,
    );
    let _ = reg_set_sz(
        HKEY_CURRENT_USER,
        r"Software\Classes\Applications\hitam.exe\shell\open\command",
        None,
        &open_cmd,
    );

    if let Some(dll_path) = find_thumb_provider_dll() {
        let _ = register_user_video_thumbnails(&dll_path);
    }
    notify_shell_assoc_changed();
    ok
}

pub fn notify_shell_assoc_changed() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

fn find_thumb_provider_dll() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let candidate = dir.join("hitam_thumb.dll");
    if candidate.exists() {
        return Some(candidate);
    }
    None
}

fn is_explorer_video_thumbnails_enabled() -> bool {
    let key = format!(r"Software\Classes\.mkv\ShellEx\{}", THUMB_HANDLER_IID);
    reg_read_sz(HKEY_CURRENT_USER, &key, None)
        .is_some_and(|v| v.eq_ignore_ascii_case(THUMB_PROVIDER_CLSID))
}

fn register_user_video_thumbnails(dll_path: &Path) -> bool {
    let dll_str = dll_path.to_string_lossy();
    let clsid_key = format!(r"Software\Classes\CLSID\{}", THUMB_PROVIDER_CLSID);
    let inproc_key = format!(r"{}\InprocServer32", clsid_key);

    // Ensure CLSID is registered for current user if not already registered machine-wide
    let hklm_clsid = format!(r"SOFTWARE\Classes\CLSID\{}\InprocServer32", THUMB_PROVIDER_CLSID);
    let machine_matches = reg_read_sz(HKEY_LOCAL_MACHINE, &hklm_clsid, None)
        .is_some_and(|v| v.eq_ignore_ascii_case(&dll_str));
    if !machine_matches {
        let _ = reg_set_sz(
            HKEY_CURRENT_USER,
            &clsid_key,
            None,
            "Hitam Video Thumbnail Provider",
        );
        let _ = reg_set_sz(HKEY_CURRENT_USER, &inproc_key, None, &dll_str);
        let _ = reg_set_sz(
            HKEY_CURRENT_USER,
            &inproc_key,
            Some("ThreadingModel"),
            "Both",
        );
    }

    let mut ok = true;
    for ext in VIDEO_THUMB_EXTENSIONS {
        let key = format!(r"Software\Classes\.{}\ShellEx\{}", ext, THUMB_HANDLER_IID);
        ok &= reg_set_sz(HKEY_CURRENT_USER, &key, None, THUMB_PROVIDER_CLSID);
    }
    notify_shell_assoc_changed();
    ok
}

fn unregister_user_video_thumbnails() {
    for ext in VIDEO_THUMB_EXTENSIONS {
        let key = format!(r"Software\Classes\.{}\ShellEx\{}", ext, THUMB_HANDLER_IID);
        let key_w = to_wide(&key);
        unsafe {
            RegDeleteTreeW(HKEY_CURRENT_USER, key_w.as_ptr());
        }
    }
    let clsid_key = to_wide(&format!(r"Software\Classes\CLSID\{}", THUMB_PROVIDER_CLSID));
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, clsid_key.as_ptr());
    }
    notify_shell_assoc_changed();
}

fn shell_open_uri(hwnd: HWND, uri: &str) -> bool {
    let op = to_wide("open");
    let target = to_wide(uri);
    let res = unsafe {
        ShellExecuteW(
            hwnd,
            op.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    (res as isize) > 32
}

// ============================================================================
// Formatting Helpers
// ============================================================================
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
    let max_labels = (width_px / 72.0).max(2.0) as f64;
    let raw = duration / max_labels;
    const STEPS: &[f64] = &[
        1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0,
    ];
    for &s in STEPS {
        if s >= raw {
            return s;
        }
    }
    3600.0
}

fn media_dialog(title: &str) -> rfd::FileDialog {
    let all: Vec<&str> = MEDIA_EXTENSIONS.iter().chain(IMAGE_EXTENSIONS).copied().collect();
    rfd::FileDialog::new()
        .set_title(title)
        .add_filter("All Supported", &all)
        .add_filter("Video / Audio", MEDIA_EXTENSIONS)
        .add_filter("Images", IMAGE_EXTENSIONS)
        .add_filter("All Files", &["*"])
}

fn is_media_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| MEDIA_EXTENSIONS.contains(&s.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn is_subtitle_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| SUBTITLE_EXTENSIONS.contains(&s.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn format_time_compact(secs: f64) -> String {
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

fn format_time_short_ms(secs: f64) -> String {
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

fn format_bitrate(bps: f64) -> String {
    if bps <= 0.0 {
        "-".to_string()
    } else if bps >= 1_000_000.0 {
        format!("{:.1} Mbps", bps / 1_000_000.0)
    } else {
        format!("{:.0} kbps", bps / 1_000.0)
    }
}

fn format_bytes(bytes: u64) -> String {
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
