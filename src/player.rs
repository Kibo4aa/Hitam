use crate::mpv_ffi::*;
use eframe::egui;
use eframe::egui_glow;
use eframe::glow::{self, HasContext as _};
use libloading::Library;
use serde::Deserialize;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub type GlGetProcFn = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

struct GlProcResolver {
    getter: GlGetProcFn,
    opengl32: Option<Library>,
}

unsafe extern "C" fn mpv_gl_get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if ctx.is_null() || name.is_null() {
        return std::ptr::null_mut();
    }
    let resolver = unsafe { &*(ctx as *const GlProcResolver) };
    let c_name = unsafe { CStr::from_ptr(name) };

    let ptr = (resolver.getter)(c_name);
    let addr = ptr as usize;
    // WGL can return 0, 1, 2, 3, or -1 for unresolved functions.
    if addr > 3 && addr != usize::MAX {
        return ptr as *mut c_void;
    }

    if let Some(ref ogl) = resolver.opengl32 {
        if let Ok(sym) = unsafe { ogl.get::<*mut c_void>(c_name.to_bytes_with_nul()) } {
            let fallback_ptr = *sym;
            if !fallback_ptr.is_null() {
                return fallback_ptr;
            }
        }
    }

    std::ptr::null_mut()
}

struct UpdateNotify {
    needs_update: AtomicBool,
    egui_ctx: egui::Context,
}

unsafe extern "C" fn on_mpv_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let notify = unsafe { &*(cb_ctx as *const UpdateNotify) };
    notify.needs_update.store(true, Ordering::Release);
    notify.egui_ctx.request_repaint();
}

unsafe extern "C" fn on_mpv_wakeup(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let notify = unsafe { &*(cb_ctx as *const UpdateNotify) };
    notify.egui_ctx.request_repaint();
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
    pub pixel_format: String,
    pub color_primaries: String,
    pub file_format: String,
    pub file_size: i64,
    pub audio_channels: i64,
    pub audio_sample_rate: i64,
    pub hwdec_current: String,
    pub video_bitrate_bps: f64,
    pub audio_bitrate_bps: f64,
}

impl MediaInfo {
    pub fn overall_bitrate_bps(&self, duration_secs: f64) -> f64 {
        if self.file_size > 0 && duration_secs > 0.1 {
            (self.file_size as f64 * 8.0) / duration_secs
        } else {
            self.video_bitrate_bps + self.audio_bitrate_bps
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
    pub source_uri: String,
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
    pub mpv_dll_path: String,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            is_loaded: false,
            source_path: None,
            source_uri: String::new(),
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
            mpv_dll_path: String::new(),
        }
    }
}

pub struct GlVideoRenderer {
    api: Arc<MpvApi>,
    render_ctx: *mut MpvRenderContext,
    fbo: Option<glow::Framebuffer>,
    tex: Option<glow::Texture>,
    fbo_w: i32,
    fbo_h: i32,
    has_rendered_frame: bool,
    force_redraw: bool,
    update_notify: Arc<UpdateNotify>,
    update_notify_raw: *const UpdateNotify,
    _resolver: Box<GlProcResolver>,
}

// Accessed only via Mutex on the UI/OpenGL thread.
unsafe impl Send for GlVideoRenderer {}

impl GlVideoRenderer {
    fn new(
        api: Arc<MpvApi>,
        mpv_handle: *mut MpvHandle,
        gl: &glow::Context,
        get_proc_address: GlGetProcFn,
        egui_ctx: egui::Context,
    ) -> Result<Self, String> {
        let opengl32 = unsafe { Library::new("opengl32.dll").ok() };
        let mut resolver = Box::new(GlProcResolver {
            getter: get_proc_address,
            opengl32,
        });

        let api_type_c = CString::new("opengl").unwrap();
        let renderer_gpu_c = CString::new("gpu").unwrap();
        let mut init_params = MpvOpenGlInitParams {
            get_proc_address: mpv_gl_get_proc_address,
            get_proc_address_ctx: (&mut *resolver as *mut GlProcResolver).cast(),
        };
        let mut adv_control: c_int = 0;

        let mut params_gpu = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: api_type_c.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut init_params as *mut MpvOpenGlInitParams).cast(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_RENDERER,
                data: renderer_gpu_c.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_ADVANCED_CONTROL,
                data: (&mut adv_control as *mut c_int).cast(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];

        let mut render_ctx: *mut MpvRenderContext = std::ptr::null_mut();
        let mut res = unsafe {
            (api.mpv_render_context_create)(&mut render_ctx, mpv_handle, params_gpu.as_mut_ptr())
        };

        // Fallback to default renderer if explicit "gpu" isn't supported.
        if res < 0 {
            let mut params_default = [
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_API_TYPE,
                    data: api_type_c.as_ptr() as *mut c_void,
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                    data: (&mut init_params as *mut MpvOpenGlInitParams).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_ADVANCED_CONTROL,
                    data: (&mut adv_control as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];
            res = unsafe {
                (api.mpv_render_context_create)(
                    &mut render_ctx,
                    mpv_handle,
                    params_default.as_mut_ptr(),
                )
            };
        }

        api.check(res)
            .map_err(|e| format!("Gagal membuat OpenGL render context libmpv: {}", e))?;

        let update_notify = Arc::new(UpdateNotify {
            needs_update: AtomicBool::new(true),
            egui_ctx,
        });
        let update_notify_raw = Arc::into_raw(Arc::clone(&update_notify));
        unsafe {
            (api.mpv_render_context_set_update_callback)(
                render_ctx,
                Some(on_mpv_render_update),
                update_notify_raw as *mut c_void,
            );
        }

        let (fbo, tex) = unsafe {
            let fbo = gl
                .create_framebuffer()
                .map_err(|e| format!("Gagal membuat OpenGL FBO: {}", e))?;
            let tex = gl
                .create_texture()
                .map_err(|e| format!("Gagal membuat OpenGL texture: {}", e))?;

            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                16,
                16,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );

            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);

            (Some(fbo), Some(tex))
        };

        Ok(Self {
            api,
            render_ctx,
            fbo,
            tex,
            fbo_w: 16,
            fbo_h: 16,
            has_rendered_frame: false,
            force_redraw: true,
            update_notify,
            update_notify_raw,
            _resolver: resolver,
        })
    }

    pub fn request_redraw(&mut self) {
        self.force_redraw = true;
    }

    pub fn paint(&mut self, info: egui::PaintCallbackInfo, painter: &egui_glow::Painter) {
        if self.render_ctx.is_null() {
            return;
        }
        let (Some(fbo), Some(tex)) = (self.fbo, self.tex) else {
            return;
        };

        let gl = painter.gl();
        let vp = info.viewport_in_pixels();
        let w = vp.width_px.max(16);
        let h = vp.height_px.max(16);

        let mut need_mpv_render = self.force_redraw || !self.has_rendered_frame;

        if w != self.fbo_w || h != self.fbo_h {
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    w,
                    h,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            self.fbo_w = w;
            self.fbo_h = h;
            need_mpv_render = true;
        }

        if self.update_notify.needs_update.swap(false, Ordering::AcqRel) {
            let flags = unsafe { (self.api.mpv_render_context_update)(self.render_ctx) };
            if (flags & MPV_RENDER_UPDATE_FRAME) != 0 {
                need_mpv_render = true;
            }
        }

        if need_mpv_render {
            // Reset GL state to standard defaults expected by libmpv.
            unsafe {
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);
                gl.bind_vertex_array(None);
                gl.use_program(None);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }

            let mut fbo_param = MpvOpenGlFbo {
                fbo: fbo.0.get() as c_int,
                w,
                h,
                internal_format: glow::RGBA8 as c_int,
            };
            // FLIP_Y = 1 puts top of video at y = h-1 (matching OpenGL framebuffer orientation for glBlitFramebuffer).
            let mut flip_y: c_int = 1;
            let mut block_for_target_time: c_int = 0;

            let mut render_params = [
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_OPENGL_FBO,
                    data: (&mut fbo_param as *mut MpvOpenGlFbo).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_FLIP_Y,
                    data: (&mut flip_y as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                    data: (&mut block_for_target_time as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];

            let _ = unsafe {
                (self.api.mpv_render_context_render)(self.render_ctx, render_params.as_mut_ptr())
            };
            self.has_rendered_frame = true;
            self.force_redraw = false;
        }

        // Blit offscreen video FBO to the target rect on egui's framebuffer.
        let clip = info.clip_rect_in_pixels();
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, painter.intermediate_fbo());
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(clip.left_px, clip.from_bottom_px, clip.width_px, clip.height_px);
            gl.blit_framebuffer(
                0,
                0,
                self.fbo_w,
                self.fbo_h,
                vp.left_px,
                vp.from_bottom_px,
                vp.left_px + vp.width_px,
                vp.from_bottom_px + vp.height_px,
                glow::COLOR_BUFFER_BIT,
                glow::LINEAR,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, painter.intermediate_fbo());
        }
    }

    pub fn destroy(&mut self, gl: Option<&glow::Context>) {
        if !self.render_ctx.is_null() {
            unsafe {
                (self.api.mpv_render_context_set_update_callback)(
                    self.render_ctx,
                    None,
                    std::ptr::null_mut(),
                );
                (self.api.mpv_render_context_free)(self.render_ctx);
            }
            self.render_ctx = std::ptr::null_mut();
        }
        if !self.update_notify_raw.is_null() {
            unsafe {
                let _ = Arc::from_raw(self.update_notify_raw);
            }
            self.update_notify_raw = std::ptr::null();
        }
        if let Some(gl) = gl {
            unsafe {
                if let Some(fbo) = self.fbo.take() {
                    gl.delete_framebuffer(fbo);
                }
                if let Some(tex) = self.tex.take() {
                    gl.delete_texture(tex);
                }
            }
        }
    }
}

pub struct MpvPlayer {
    api: Arc<MpvApi>,
    handle: *mut MpvHandle,
    renderer: Arc<Mutex<GlVideoRenderer>>,
    wakeup_notify_raw: *const UpdateNotify,
    pub state: PlayerState,
    destroyed: bool,
}

impl MpvPlayer {
    pub fn new(
        gl: &glow::Context,
        get_proc_address: GlGetProcFn,
        egui_ctx: egui::Context,
    ) -> Result<Self, String> {
        let api = Arc::new(MpvApi::load()?);
        let handle = unsafe { (api.mpv_create)() };
        if handle.is_null() {
            return Err("mpv_create() mengembalikan NULL".to_string());
        }

        // Core lightweight libmpv options (set before mpv_initialize)
        let _ = api.set_option_str(handle, "vo", "libmpv");
        let _ = api.set_option_str(handle, "hwdec", "auto-safe");
        let _ = api.set_option_str(handle, "keep-open", "yes");
        let _ = api.set_option_str(handle, "osd-level", "0");
        let _ = api.set_option_str(handle, "sub-auto", "fuzzy");
        let _ = api.set_option_str(handle, "audio-file-auto", "fuzzy");
        let _ = api.set_option_str(handle, "video-timing-offset", "0");
        let _ = api.set_option_str(handle, "input-default-bindings", "no");
        let _ = api.set_option_str(handle, "input-vo-keyboard", "no");
        let _ = api.set_option_str(handle, "terminal", "no");
        let _ = api.set_option_str(handle, "screenshot-format", "png");
        let _ = api.set_option_str(handle, "screenshot-png-compression", "6");
        let _ = api.set_option_str(handle, "volume-max", "150");
        let _ = api.set_option_str(handle, "demuxer-max-bytes", "24MiB");
        let _ = api.set_option_str(handle, "demuxer-max-back-bytes", "8MiB");
        let _ = api.set_option_str(handle, "cache-secs", "10");

        let init_res = unsafe { (api.mpv_initialize)(handle) };
        if let Err(e) = api.check(init_res) {
            unsafe { (api.mpv_terminate_destroy)(handle) };
            return Err(format!("Gagal inisialisasi libmpv: {}", e));
        }

        // Observe live playback properties
        let _ = api.observe_property(handle, "time-pos", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "duration", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "pause", MPV_FORMAT_FLAG);
        let _ = api.observe_property(handle, "eof-reached", MPV_FORMAT_FLAG);
        let _ = api.observe_property(handle, "volume", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "mute", MPV_FORMAT_FLAG);
        let _ = api.observe_property(handle, "speed", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "video-bitrate", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "audio-bitrate", MPV_FORMAT_DOUBLE);
        let _ = api.observe_property(handle, "hwdec-current", MPV_FORMAT_STRING);

        let wakeup_notify = Arc::new(UpdateNotify {
            needs_update: AtomicBool::new(false),
            egui_ctx: egui_ctx.clone(),
        });
        let wakeup_notify_raw = Arc::into_raw(wakeup_notify);
        unsafe {
            (api.mpv_set_wakeup_callback)(handle, Some(on_mpv_wakeup), wakeup_notify_raw as *mut c_void);
        }

        let renderer = match GlVideoRenderer::new(
            Arc::clone(&api),
            handle,
            gl,
            get_proc_address,
            egui_ctx,
        ) {
            Ok(r) => Arc::new(Mutex::new(r)),
            Err(e) => {
                unsafe {
                    (api.mpv_set_wakeup_callback)(handle, None, std::ptr::null_mut());
                    (api.mpv_terminate_destroy)(handle);
                    let _ = Arc::from_raw(wakeup_notify_raw);
                }
                return Err(e);
            }
        };

        let mut state = PlayerState::default();
        state.mpv_dll_path = api.loaded_from.display().to_string();

        Ok(Self {
            api,
            handle,
            renderer,
            wakeup_notify_raw,
            state,
            destroyed: false,
        })
    }

    pub fn renderer(&self) -> Arc<Mutex<GlVideoRenderer>> {
        Arc::clone(&self.renderer)
    }

    pub fn load_file(&mut self, path: &Path) {
        let uri = path.to_string_lossy().to_string();
        self.state.source_path = Some(path.to_path_buf());
        self.state.source_uri = uri.clone();
        self.state.title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| uri.clone());
        self.state.last_error = None;
        self.state.eof_reached = false;
        self.state.time_pos = 0.0;
        self.state.paused = false;

        let _ = self.api.set_property_flag(self.handle, "pause", false);
        if let Err(e) = self.api.command(self.handle, &["loadfile", &uri, "replace"]) {
            self.state.last_error = Some(format!("Gagal memuat file: {}", e));
        }
        if let Ok(mut r) = self.renderer.lock() {
            r.request_redraw();
        }
    }

    pub fn load_url(&mut self, url: &str) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return;
        }
        self.state.source_path = None;
        self.state.source_uri = trimmed.to_string();
        self.state.title = trimmed.to_string();
        self.state.last_error = None;
        self.state.eof_reached = false;
        self.state.time_pos = 0.0;
        self.state.paused = false;

        let _ = self.api.set_property_flag(self.handle, "pause", false);
        if let Err(e) = self.api.command(self.handle, &["loadfile", trimmed, "replace"]) {
            self.state.last_error = Some(format!("Gagal memuat URL: {}", e));
        }
        if let Ok(mut r) = self.renderer.lock() {
            r.request_redraw();
        }
    }

    pub fn toggle_pause(&mut self) {
        if !self.state.is_loaded {
            return;
        }
        // If at EOF and user presses play, restart from beginning.
        if self.state.eof_reached && self.state.paused {
            self.seek_absolute(0.0);
            self.set_pause(false);
            return;
        }
        let next = !self.state.paused;
        self.set_pause(next);
    }

    pub fn set_pause(&mut self, paused: bool) {
        if self.api.set_property_flag(self.handle, "pause", paused).is_ok() {
            self.state.paused = paused;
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
        if !self.state.is_loaded {
            return;
        }
        let _ = self.api.command_async(self.handle, &["frame-step"]);
    }

    pub fn frame_back_step(&mut self) {
        if !self.state.is_loaded {
            return;
        }
        let _ = self.api.command_async(self.handle, &["frame-back-step"]);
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
        if let Ok(mut r) = self.renderer.lock() {
            r.request_redraw();
        }
    }

    pub fn toggle_hwdec(&mut self) {
        self.state.hwdec_enabled = !self.state.hwdec_enabled;
        let val = if self.state.hwdec_enabled {
            "auto-safe"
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

    /// Polls all queued mpv events. Returns `true` if a new file just finished loading.
    pub fn poll_events(&mut self) -> bool {
        if self.destroyed {
            return false;
        }
        let mut newly_loaded = false;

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
                    newly_loaded = true;
                    if let Ok(mut r) = self.renderer.lock() {
                        r.request_redraw();
                    }
                }
                MPV_EVENT_VIDEO_RECONFIG | MPV_EVENT_AUDIO_RECONFIG => {
                    self.refresh_media_info();
                    self.refresh_tracks();
                    if let Ok(mut r) = self.renderer.lock() {
                        r.request_redraw();
                    }
                }
                MPV_EVENT_END_FILE => {
                    if !ev.data.is_null() {
                        let end = unsafe { &*(ev.data as *const MpvEventEndFile) };
                        if end.reason == MPV_END_FILE_REASON_ERROR {
                            let msg = self.api.error_string(end.error);
                            self.state.last_error = Some(format!("Gagal memutar media: {}", msg));
                            self.state.is_loaded = false;
                        }
                    }
                }
                MPV_EVENT_PROPERTY_CHANGE => {
                    if !ev.data.is_null() {
                        let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                        if !prop.name.is_null() {
                            let name = unsafe { CStr::from_ptr(prop.name).to_string_lossy() };
                            self.handle_property_change(&name, prop.format, prop.data);
                        }
                    }
                }
                _ => {}
            }
        }

        newly_loaded
    }

    fn handle_property_change(&mut self, name: &str, format: c_int, data: *mut c_void) {
        if data.is_null() || format == MPV_FORMAT_NONE {
            return;
        }
        match (name, format) {
            ("time-pos", MPV_FORMAT_DOUBLE) => {
                self.state.time_pos = unsafe { *(data as *const f64) }.max(0.0);
            }
            ("duration", MPV_FORMAT_DOUBLE) => {
                self.state.duration = unsafe { *(data as *const f64) }.max(0.0);
            }
            ("pause", MPV_FORMAT_FLAG) => {
                self.state.paused = unsafe { *(data as *const c_int) } != 0;
            }
            ("eof-reached", MPV_FORMAT_FLAG) => {
                self.state.eof_reached = unsafe { *(data as *const c_int) } != 0;
            }
            ("volume", MPV_FORMAT_DOUBLE) => {
                self.state.volume = unsafe { *(data as *const f64) };
            }
            ("mute", MPV_FORMAT_FLAG) => {
                self.state.muted = unsafe { *(data as *const c_int) } != 0;
            }
            ("speed", MPV_FORMAT_DOUBLE) => {
                self.state.speed = unsafe { *(data as *const f64) };
            }
            ("video-bitrate", MPV_FORMAT_DOUBLE) => {
                let v = unsafe { *(data as *const f64) };
                if v > 0.0 {
                    self.state.media_info.video_bitrate_bps = v;
                }
            }
            ("audio-bitrate", MPV_FORMAT_DOUBLE) => {
                let v = unsafe { *(data as *const f64) };
                if v > 0.0 {
                    self.state.media_info.audio_bitrate_bps = v;
                }
            }
            ("hwdec-current", MPV_FORMAT_STRING) => {
                let str_ptr = unsafe { *(data as *const *const c_char) };
                if !str_ptr.is_null() {
                    let s = unsafe { CStr::from_ptr(str_ptr).to_string_lossy().into_owned() };
                    self.state.media_info.hwdec_current = s;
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
        info.pixel_format = self
            .api
            .get_property_str(self.handle, "video-params/pixelformat")
            .unwrap_or_default();
        info.color_primaries = self
            .api
            .get_property_str(self.handle, "video-params/primaries")
            .unwrap_or_default();
        info.file_format = self
            .api
            .get_property_str(self.handle, "file-format")
            .unwrap_or_default();
        info.file_size = self
            .api
            .get_property_i64(self.handle, "file-size")
            .unwrap_or(0);
        info.audio_channels = self
            .api
            .get_property_i64(self.handle, "audio-params/channel-count")
            .unwrap_or(0);
        info.audio_sample_rate = self
            .api
            .get_property_i64(self.handle, "audio-params/samplerate")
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
        if let Some(ab) = self.api.get_property_f64(self.handle, "audio-bitrate") {
            if ab > 0.0 {
                info.audio_bitrate_bps = ab;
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

    pub fn shutdown(&mut self, gl: Option<&glow::Context>) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;

        // 1. Free render context BEFORE terminating mpv core (required by libmpv).
        if let Ok(mut r) = self.renderer.lock() {
            r.destroy(gl);
        }

        // 2. Detach wakeup callback and terminate mpv core.
        unsafe {
            (self.api.mpv_set_wakeup_callback)(self.handle, None, std::ptr::null_mut());
            (self.api.mpv_terminate_destroy)(self.handle);
        }

        // 3. Reclaim wakeup callback Arc.
        if !self.wakeup_notify_raw.is_null() {
            unsafe {
                let _ = Arc::from_raw(self.wakeup_notify_raw);
            }
            self.wakeup_notify_raw = std::ptr::null();
        }
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        self.shutdown(None);
    }
}
