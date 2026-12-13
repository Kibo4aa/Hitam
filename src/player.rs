use crate::mpv_ffi::*;
use serde::Deserialize;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(all(windows, not(feature = "egui-ui")))]
use windows_sys::Win32::Foundation::HWND;
#[cfg(all(windows, not(feature = "egui-ui")))]
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Hardware decoder preference per platform.
const HWDEC: &str = if cfg!(windows) {
    "d3d11va,d3d11va-copy,auto-safe"
} else if cfg!(target_os = "macos") {
    "videotoolbox,auto-safe"
} else {
    "auto-safe"
};

/// Wakes the UI thread from other threads; notifications coalesce until `clear()`.
pub struct WakeupSignal {
    wake: Box<dyn Fn() + Send + Sync>,
    pending: AtomicBool,
}

impl WakeupSignal {
    pub fn from_fn(wake: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            wake: Box::new(wake),
            pending: AtomicBool::new(false),
        })
    }

    #[cfg(all(windows, not(feature = "egui-ui")))]
    pub fn new(hwnd: HWND, msg: u32) -> Arc<Self> {
        let hwnd = hwnd as isize;
        Self::from_fn(move || {
            if hwnd != 0 {
                unsafe {
                    PostMessageW(hwnd as HWND, msg, 0, 0);
                }
            }
        })
    }

    pub fn notify(&self) {
        if !self.pending.swap(true, Ordering::AcqRel) {
            (self.wake)();
        }
    }

    pub fn clear(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

unsafe extern "C" fn on_mpv_wakeup(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let sig = unsafe { &*(cb_ctx as *const WakeupSignal) };
    sig.notify();
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrackInfo {
    pub id: i64,
    #[serde(rename = "type")]
    pub track_type: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub external: bool,
    #[serde(rename = "demux-channel-count", default)]
    pub channels: Option<i64>,
}

impl TrackInfo {
    pub fn display_label(&self) -> String {
        let mut parts = Vec::new();
        parts.push(format!("#{}", self.id));
        if let Some(ref lang) = self.lang {
            if !lang.is_empty() {
                parts.push(lang.to_uppercase());
            }
        }
        if let Some(ref title) = self.title {
            if !title.is_empty() {
                parts.push(title.clone());
            }
        }
        if let Some(ref codec) = self.codec {
            if !codec.is_empty() {
                parts.push(format!("[{}]", codec));
            }
        }
        if let Some(ch) = self.channels {
            if ch > 0 {
                parts.push(format!("{}ch", ch));
            }
        }
        if self.external {
            parts.push("(ext)".to_string());
        }
        parts.join(" ")
    }
}

#[derive(Debug, Clone, Default)]
pub struct MediaInfo {
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    pub video_codec: String,
    pub audio_codec: String,
    pub file_size: i64,
    pub audio_channels: i64,
    pub hwdec_current: String,
    pub video_bitrate_bps: f64,
}

impl MediaInfo {
    pub fn overall_bitrate_bps(&self, duration_secs: f64) -> f64 {
        if self.file_size > 0 && duration_secs > 0.1 {
            (self.file_size as f64 * 8.0) / duration_secs
        } else {
            self.video_bitrate_bps
        }
    }

    pub fn resolution_label(&self) -> String {
        if self.width > 0 && self.height > 0 {
            format!("{}x{}", self.width, self.height)
        } else {
            "-".to_string()
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlayerState {
    pub is_loaded: bool,
    pub source_path: Option<PathBuf>,
    pub title: String,
    pub paused: bool,
    pub eof_reached: bool,
    pub time_pos: f64,
    pub duration: f64,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub sub_delay: f64,
    pub sub_visible: bool,
    pub video_rotate: i32,
    pub hwdec_enabled: bool,
    pub tracks: Vec<TrackInfo>,
    pub media_info: MediaInfo,
    pub last_error: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            is_loaded: false,
            source_path: None,
            title: String::new(),
            paused: false,
            eof_reached: false,
            time_pos: 0.0,
            duration: 0.0,
            volume: 100.0,
            muted: false,
            speed: 1.0,
            sub_delay: 0.0,
            sub_visible: true,
            video_rotate: 0,
            hwdec_enabled: true,
            tracks: Vec::new(),
            media_info: MediaInfo::default(),
            last_error: None,
        }
    }
}

pub struct PollResult {
    pub newly_loaded: bool,
    pub time_changed: bool,
    pub ui_changed: bool,
}

pub struct MpvPlayer {
    api: Arc<MpvApi>,
    handle: *mut MpvHandle,
    wakeup_signal: Arc<WakeupSignal>,
    wakeup_raw: *const WakeupSignal,
    pub state: PlayerState,
    looping: bool,
    destroyed: bool,
}

impl MpvPlayer {
    /// Windows: libmpv draws into a child window itself through Direct3D 11 (zero-copy).
    #[cfg(all(windows, not(feature = "egui-ui")))]
    pub fn new(video_hwnd: HWND, notify_hwnd: HWND, wakeup_msg: u32) -> Result<Self, String> {
        Self::create(WakeupSignal::new(notify_hwnd, wakeup_msg), |api, handle| {
            // Embed directly into native Win32 child HWND via Direct3D 11 zero-copy flip model!
            // Zero OpenGL driver, zero CUDA context, ~0.1-0.5% CPU, ~45-65 MB RAM, zero stutter!
            api.set_option_i64(handle, "wid", video_hwnd as isize as i64)?;
            let _ = api.set_option_str(handle, "vo", "gpu");
            let _ = api.set_option_str(handle, "gpu-api", "d3d11");
            let _ = api.set_option_str(handle, "d3d11-flip", "yes");

            // Fast, ultra-lean GPU pipeline (instant startup, minimal VRAM & RAM)
            let _ = api.set_option_str(handle, "gpu-dumb-mode", "yes");
            let _ = api.set_option_str(handle, "dither", "no");
            Ok(())
        })
    }

    #[cfg(any(not(windows), feature = "egui-ui"))]
    /// macOS/Linux: the app draws the frames through libmpv's render API (OpenGL).
    pub fn new_render(wakeup: Arc<WakeupSignal>) -> Result<Self, String> {
        Self::create(wakeup, |api, handle| {
            let _ = api.set_option_str(handle, "vo", "libmpv");
            let _ = api.set_option_str(handle, "video-timing-offset", "0");
            Ok(())
        })
    }

    #[cfg(any(not(windows), feature = "egui-ui"))]
    /// Used by the OpenGL renderer. Free the render context before `shutdown()`.
    pub fn api(&self) -> Arc<MpvApi> {
        Arc::clone(&self.api)
    }

    #[cfg(any(not(windows), feature = "egui-ui"))]
    pub fn raw_handle(&self) -> *mut MpvHandle {
        self.handle
    }

    fn create(
        wakeup_signal: Arc<WakeupSignal>,
        configure: impl FnOnce(&MpvApi, *mut MpvHandle) -> Result<(), String>,
    ) -> Result<Self, String> {
        let api = Arc::new(MpvApi::load()?);
        let handle = unsafe { (api.mpv_create)() };
        if handle.is_null() {
            return Err("mpv_create() returned NULL".to_string());
        }

        configure(&api, handle)?;
        let _ = api.set_option_str(handle, "hwdec", HWDEC);
        let _ = api.set_option_str(handle, "video-sync", "audio");

        // Disable unneeded mpv scripts/OSC/CLI overhead for instant startup & minimal RAM
        let _ = api.set_option_str(handle, "load-scripts", "no");
        let _ = api.set_option_str(handle, "ytdl", "no");
        let _ = api.set_option_str(handle, "osc", "no");
        let _ = api.set_option_str(handle, "osd-level", "0");
        let _ = api.set_option_str(handle, "terminal", "no");
        let _ = api.set_option_str(handle, "input-default-bindings", "no");
        let _ = api.set_option_str(handle, "input-vo-keyboard", "no");
        let _ = api.set_option_str(handle, "input-cursor", "no");
        let _ = api.set_option_str(handle, "cursor-autohide", "no");
        let _ = api.set_option_str(handle, "keep-open", "yes");
        let _ = api.set_option_str(handle, "sub-auto", "fuzzy");
        let _ = api.set_option_str(handle, "audio-file-auto", "fuzzy");
        let _ = api.set_option_str(handle, "hr-seek", "yes");
        let _ = api.set_option_str(handle, "hr-seek-framedrop", "yes");
        let _ = api.set_option_str(handle, "volume-max", "150");
        let _ = api.set_option_str(handle, "screenshot-format", "png");
        let _ = api.set_option_str(handle, "screenshot-png-compression", "6");

        // The demuxer reads about a second ahead, so memory follows the bitrate. The byte cap must
        // still fit that second of a 4K or ProRes file, otherwise audio starves and stutters.
        let _ = api.set_option_str(handle, "demuxer-max-bytes", "512MiB");
        let _ = api.set_option_str(handle, "demuxer-max-back-bytes", "2MiB");
        let _ = api.set_option_str(handle, "cache-secs", "4");

        let init_res = unsafe { (api.mpv_initialize)(handle) };
        if let Err(e) = api.check(init_res) {
            unsafe { (api.mpv_terminate_destroy)(handle) };
            return Err(format!("Failed to initialize libmpv: {}", e));
        }

        // Observe only essential properties
        let _ = api.observe_property(handle, "time-pos", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "duration", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "pause", MPV_FORMAT_FLAG);
        let _ = api.observe_property(handle, "eof-reached", MPV_FORMAT_FLAG);
        let _ = api.observe_property(handle, "volume", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "mute", MPV_FORMAT_FLAG);
        let _ = api.observe_property(handle, "speed", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "hwdec-current", MPV_FORMAT_STRING);

        let wakeup_raw = Arc::into_raw(Arc::clone(&wakeup_signal));
        unsafe {
            (api.mpv_set_wakeup_callback)(handle, Some(on_mpv_wakeup), wakeup_raw as *mut c_void);
        }

        Ok(Self {
            api,
            handle,
            wakeup_signal,
            wakeup_raw,
            state: PlayerState::default(),
            looping: false,
            destroyed: false,
        })
    }

    pub fn load_file(&mut self, path: &Path) {
        let uri = path.to_string_lossy().to_string();
        self.state.source_path = Some(path.to_path_buf());
        self.state.title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| uri.clone());
        self.state.last_error = None;
        self.state.eof_reached = false;
        self.state.time_pos = 0.0;
        self.state.paused = false;

        let _ = self.api.set_property_flag(self.handle, "pause", false);
        if let Err(e) = self.api.command_async(self.handle, &["loadfile", &uri, "replace"]) {
            self.state.last_error = Some(format!("Failed to load file: {}", e));
        }
    }

    pub fn load_url(&mut self, url: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        self.state.source_path = None;
        self.state.title = trimmed.to_string();
        self.state.last_error = None;
        self.state.eof_reached = false;
        self.state.time_pos = 0.0;
        self.state.paused = false;

        let _ = self.api.set_property_flag(self.handle, "pause", false);
        if let Err(e) = self
            .api
            .command_async(self.handle, &["loadfile", trimmed, "replace"])
        {
            self.state.last_error = Some(format!("Failed to load URL: {}", e));
        }
    }

    /// Stop playback (when switching to the image viewer).
    pub fn stop(&mut self) {
        // Asynchronous: a synchronous command from the UI thread can deadlock with the video window
        let _ = self.api.command_async(self.handle, &["stop"]);
        self.state.is_loaded = false;
        self.state.source_path = None;
        self.state.title.clear();
        self.state.tracks.clear();
        self.state.time_pos = 0.0;
        self.state.duration = 0.0;
        self.state.eof_reached = false;
    }

    pub fn toggle_pause(&mut self) {
        if !self.state.is_loaded {
            return;
        }
        if self.state.eof_reached && self.state.paused {
            self.seek_absolute(0.0);
            self.set_pause(false);
            return;
        }
        self.set_pause(!self.state.paused);
    }

    pub fn set_pause(&mut self, paused: bool) {
        if self.api.set_property_flag(self.handle, "pause", paused).is_ok() {
            self.state.paused = paused;
        }
    }

    /// Repeat the file without a gap, including files opened later, until switched off.
    pub fn set_loop(&mut self, on: bool) {
        let value = if on { "inf" } else { "no" };
        if on != self.looping && self.api.set_property_str(self.handle, "loop-file", value).is_ok() {
            self.looping = on;
        }
    }

    pub fn seek_absolute(&mut self, secs: f64) {
        if !self.state.is_loaded {
            return;
        }
        let clamped = secs.clamp(0.0, self.state.duration.max(0.0));
        let s = format!("{:.3}", clamped);
        let _ = self
            .api
            .command_async(self.handle, &["seek", &s, "absolute", "exact"]);
        self.state.time_pos = clamped;
    }

    pub fn seek_absolute_fast(&mut self, secs: f64) {
        if !self.state.is_loaded {
            return;
        }
        let clamped = secs.clamp(0.0, self.state.duration.max(0.0));
        let s = format!("{:.3}", clamped);
        let _ = self
            .api
            .command_async(self.handle, &["seek", &s, "absolute", "keyframes"]);
        self.state.time_pos = clamped;
    }

    pub fn seek_relative(&mut self, delta: f64) {
        if !self.state.is_loaded {
            return;
        }
        let target = (self.state.time_pos + delta).clamp(0.0, self.state.duration.max(0.0));
        self.seek_absolute(target);
    }

    pub fn frame_step(&mut self) {
        if self.state.is_loaded {
            let _ = self.api.command_async(self.handle, &["frame-step"]);
        }
    }

    pub fn frame_back_step(&mut self) {
        if self.state.is_loaded {
            let _ = self.api.command_async(self.handle, &["frame-back-step"]);
        }
    }

    pub fn set_volume(&mut self, vol: f64) {
        let clamped = vol.clamp(0.0, 150.0);
        if self.api.set_property_f64(self.handle, "volume", clamped).is_ok() {
            self.state.volume = clamped;
            if clamped > 0.0 && self.state.muted {
                self.set_mute(false);
            }
        }
    }

    pub fn set_mute(&mut self, muted: bool) {
        if self.api.set_property_flag(self.handle, "mute", muted).is_ok() {
            self.state.muted = muted;
        }
    }

    pub fn toggle_mute(&mut self) {
        self.set_mute(!self.state.muted);
    }

    pub fn set_speed(&mut self, speed: f64) {
        let clamped = speed.clamp(0.25, 4.0);
        if self.api.set_property_f64(self.handle, "speed", clamped).is_ok() {
            self.state.speed = clamped;
        }
    }

    pub fn set_audio_track(&mut self, id: Option<i64>) {
        let val = id.map(|i| i.to_string()).unwrap_or_else(|| "no".to_string());
        let _ = self.api.set_property_str(self.handle, "aid", &val);
        self.refresh_tracks();
    }

    pub fn set_sub_track(&mut self, id: Option<i64>) {
        let val = id.map(|i| i.to_string()).unwrap_or_else(|| "no".to_string());
        let _ = self.api.set_property_str(self.handle, "sid", &val);
        self.state.sub_visible = id.is_some();
        let _ = self
            .api
            .set_property_flag(self.handle, "sub-visibility", self.state.sub_visible);
        self.refresh_tracks();
    }

    pub fn toggle_sub_visibility(&mut self) {
        self.state.sub_visible = !self.state.sub_visible;
        let _ = self
            .api
            .set_property_flag(self.handle, "sub-visibility", self.state.sub_visible);
    }

    pub fn set_sub_delay(&mut self, secs: f64) {
        let clamped = secs.clamp(-60.0, 60.0);
        if self.api.set_property_f64(self.handle, "sub-delay", clamped).is_ok() {
            self.state.sub_delay = clamped;
        }
    }

    pub fn add_external_sub(&mut self, path: &Path) -> Result<(), String> {
        let s = path.to_string_lossy().to_string();
        self.api.command(self.handle, &["sub-add", &s, "select"])?;
        self.state.sub_visible = true;
        self.refresh_tracks();
        Ok(())
    }

    pub fn rotate_video_cw(&mut self) {
        self.state.video_rotate = (self.state.video_rotate + 90) % 360;
        let val = self.state.video_rotate.to_string();
        let _ = self.api.set_property_str(self.handle, "video-rotate", &val);
    }

    pub fn toggle_hwdec(&mut self) {
        self.state.hwdec_enabled = !self.state.hwdec_enabled;
        let val = if self.state.hwdec_enabled {
            HWDEC
        } else {
            "no"
        };
        let _ = self.api.set_property_str(self.handle, "hwdec", val);
    }

    pub fn take_screenshot(&self, save_path: &Path) -> Result<(), String> {
        let s = save_path.to_string_lossy().to_string();
        self.api
            .command(self.handle, &["screenshot-to-file", &s, "subtitles"])
    }

    pub fn poll_events(&mut self) -> PollResult {
        self.wakeup_signal.clear();
        let mut res = PollResult {
            newly_loaded: false,
            time_changed: false,
            ui_changed: false,
        };
        if self.destroyed {
            return res;
        }

        loop {
            let ev_ptr = unsafe { (self.api.mpv_wait_event)(self.handle, 0.0) };
            if ev_ptr.is_null() {
                break;
            }
            let ev = unsafe { &*ev_ptr };
            match ev.event_id {
                MPV_EVENT_NONE => break,
                MPV_EVENT_FILE_LOADED => {
                    self.state.is_loaded = true;
                    self.state.eof_reached = false;
                    self.state.last_error = None;
                    self.refresh_media_info();
                    self.refresh_tracks();
                    res.newly_loaded = true;
                    res.ui_changed = true;
                }
                MPV_EVENT_VIDEO_RECONFIG | MPV_EVENT_AUDIO_RECONFIG => {
                    self.refresh_media_info();
                    self.refresh_tracks();
                    res.ui_changed = true;
                }
                MPV_EVENT_END_FILE => {
                    if !ev.data.is_null() {
                        let end = unsafe { &*(ev.data as *const MpvEventEndFile) };
                        if end.reason == MPV_END_FILE_REASON_ERROR {
                            let msg = self.api.error_string(end.error);
                            self.state.last_error = Some(format!("Playback failed: {}", msg));
                            self.state.is_loaded = false;
                            res.ui_changed = true;
                        }
                    }
                }
                MPV_EVENT_PROPERTY_CHANGE => {
                    if !ev.data.is_null() {
                        let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                        if !prop.name.is_null() {
                            let name = unsafe { CStr::from_ptr(prop.name).to_string_lossy() };
                            self.handle_property_change(&name, prop.format, prop.data, &mut res);
                        }
                    }
                }
                _ => {}
            }
        }

        res
    }

    fn handle_property_change(
        &mut self,
        name: &str,
        format: c_int,
        data: *mut c_void,
        res: &mut PollResult,
    ) {
        if data.is_null() || format == MPV_FORMAT_NONE {
            return;
        }
        match (name, format) {
            ("time-pos", MPV_FORMAT_DOUBLE) => {
                self.state.time_pos = unsafe { *(data as *const f64) }.max(0.0);
                res.time_changed = true;
            }
            ("duration", MPV_FORMAT_DOUBLE) => {
                self.state.duration = unsafe { *(data as *const f64) }.max(0.0);
                res.ui_changed = true;
            }
            ("pause", MPV_FORMAT_FLAG) => {
                self.state.paused = unsafe { *(data as *const c_int) } != 0;
                res.ui_changed = true;
            }
            ("eof-reached", MPV_FORMAT_FLAG) => {
                self.state.eof_reached = unsafe { *(data as *const c_int) } != 0;
                res.ui_changed = true;
            }
            ("volume", MPV_FORMAT_DOUBLE) => {
                self.state.volume = unsafe { *(data as *const f64) };
                res.ui_changed = true;
            }
            ("mute", MPV_FORMAT_FLAG) => {
                self.state.muted = unsafe { *(data as *const c_int) } != 0;
                res.ui_changed = true;
            }
            ("speed", MPV_FORMAT_DOUBLE) => {
                self.state.speed = unsafe { *(data as *const f64) };
                res.ui_changed = true;
            }
            ("hwdec-current", MPV_FORMAT_STRING) => {
                let str_ptr = unsafe { *(data as *const *const c_char) };
                if !str_ptr.is_null() {
                    self.state.media_info.hwdec_current =
                        unsafe { CStr::from_ptr(str_ptr).to_string_lossy().into_owned() };
                    res.ui_changed = true;
                }
            }
            _ => {}
        }
    }

    pub fn refresh_media_info(&mut self) {
        if let Some(d) = self.api.get_property_f64(self.handle, "duration") {
            self.state.duration = d.max(0.0);
        }
        if let Some(t) = self.api.get_property_str(self.handle, "media-title") {
            if !t.is_empty() {
                self.state.title = t;
            }
        }
        let info = &mut self.state.media_info;
        info.width = self
            .api
            .get_property_i64(self.handle, "video-params/w")
            .or_else(|| self.api.get_property_i64(self.handle, "width"))
            .unwrap_or(0);
        info.height = self
            .api
            .get_property_i64(self.handle, "video-params/h")
            .or_else(|| self.api.get_property_i64(self.handle, "height"))
            .unwrap_or(0);
        info.fps = self
            .api
            .get_property_f64(self.handle, "container-fps")
            .or_else(|| self.api.get_property_f64(self.handle, "estimated-vf-fps"))
            .unwrap_or(0.0);
        info.video_codec = self
            .api
            .get_property_str(self.handle, "video-codec")
            .unwrap_or_default();
        info.audio_codec = self
            .api
            .get_property_str(self.handle, "audio-codec-name")
            .unwrap_or_default();
        info.file_size = self
            .api
            .get_property_i64(self.handle, "file-size")
            .unwrap_or(0);
        info.audio_channels = self
            .api
            .get_property_i64(self.handle, "audio-params/channel-count")
            .unwrap_or(0);
        info.hwdec_current = self
            .api
            .get_property_str(self.handle, "hwdec-current")
            .unwrap_or_else(|| "no".to_string());
        if let Some(vb) = self.api.get_property_f64(self.handle, "video-bitrate") {
            if vb > 0.0 {
                info.video_bitrate_bps = vb;
            }
        }
    }

    pub fn refresh_tracks(&mut self) {
        if let Some(json) = self.api.get_property_str(self.handle, "track-list") {
            if let Ok(tracks) = serde_json::from_str::<Vec<TrackInfo>>(&json) {
                self.state.tracks = tracks;
            }
        }
    }

    pub fn shutdown(&mut self) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;
        unsafe {
            (self.api.mpv_set_wakeup_callback)(self.handle, None, std::ptr::null_mut());
            (self.api.mpv_terminate_destroy)(self.handle);
        }
        if !self.wakeup_raw.is_null() {
            unsafe {
                let _ = Arc::from_raw(self.wakeup_raw);
            }
            self.wakeup_raw = std::ptr::null();
        }
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        self.shutdown();
    }
}
