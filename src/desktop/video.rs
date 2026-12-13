//! libmpv renders into an OpenGL FBO, which is then copied into the egui window.

use crate::mpv_ffi::*;
use crate::player::MpvPlayer;
use eframe::egui;
use eframe::egui_glow;
use eframe::glow::{self, HasContext as _};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub type GlGetProcFn = Arc<dyn Fn(&CStr) -> *const c_void + Send + Sync>;

struct GlProcResolver {
    getter: GlGetProcFn,
    // WGL doesn't return OpenGL 1.1 functions; take them straight from opengl32.dll
    #[cfg(windows)]
    opengl32: Option<libloading::Library>,
}

unsafe extern "C" fn get_proc_address(ctx: *mut c_void, name: *const c_char) -> *mut c_void {
    if ctx.is_null() || name.is_null() {
        return std::ptr::null_mut();
    }
    let resolver = unsafe { &*(ctx as *const GlProcResolver) };
    let c_name = unsafe { CStr::from_ptr(name) };
    let ptr = (resolver.getter)(c_name);
    // WGL may return 1, 2, 3 or -1 for missing functions
    let addr = ptr as usize;
    if addr > 3 && addr != usize::MAX {
        return ptr as *mut c_void;
    }
    #[cfg(windows)]
    if let Some(lib) = resolver.opengl32.as_ref() {
        if let Ok(sym) = unsafe { lib.get::<*mut c_void>(c_name.to_bytes_with_nul()) } {
            return *sym;
        }
    }
    std::ptr::null_mut()
}

struct UpdateNotify {
    needs_update: AtomicBool,
    ctx: egui::Context,
}

unsafe extern "C" fn on_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let notify = unsafe { &*(cb_ctx as *const UpdateNotify) };
    notify.needs_update.store(true, Ordering::Release);
    notify.ctx.request_repaint();
}

pub struct VideoRenderer {
    api: Arc<MpvApi>,
    render_ctx: *mut MpvRenderContext,
    fbo: glow::Framebuffer,
    tex: glow::Texture,
    size: (i32, i32),
    rendered: bool,
    notify: Arc<UpdateNotify>,
    notify_raw: *const UpdateNotify,
    _resolver: Box<GlProcResolver>,
}

// Only accessed through a Mutex on the UI/OpenGL thread.
unsafe impl Send for VideoRenderer {}

unsafe fn allocate(gl: &glow::Context, tex: glow::Texture, w: i32, h: i32) {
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
}

impl VideoRenderer {
    pub fn new(
        player: &MpvPlayer,
        gl: &glow::Context,
        getter: GlGetProcFn,
        ctx: egui::Context,
    ) -> Result<Self, String> {
        let api = player.api();
        let mut resolver = Box::new(GlProcResolver {
            getter,
            #[cfg(windows)]
            opengl32: unsafe { libloading::Library::new("opengl32.dll").ok() },
        });

        let (fbo, tex) = unsafe {
            let fbo = gl.create_framebuffer()?;
            let tex = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            allocate(gl, tex, 16, 16);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            (fbo, tex)
        };

        let mut init_params = MpvOpenGlInitParams {
            get_proc_address,
            get_proc_address_ctx: (&mut *resolver as *mut GlProcResolver).cast(),
        };
        let mut params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: c"opengl".as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: (&mut init_params as *mut MpvOpenGlInitParams).cast(),
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        let mut render_ctx: *mut MpvRenderContext = std::ptr::null_mut();
        let res = unsafe {
            (api.mpv_render_context_create)(&mut render_ctx, player.raw_handle(), params.as_mut_ptr())
        };
        api.check(res)
            .map_err(|e| format!("Failed to create libmpv's OpenGL render context: {}", e))?;

        let notify = Arc::new(UpdateNotify {
            needs_update: AtomicBool::new(true),
            ctx,
        });
        let notify_raw = Arc::into_raw(Arc::clone(&notify));
        unsafe {
            (api.mpv_render_context_set_update_callback)(
                render_ctx,
                Some(on_render_update),
                notify_raw as *mut c_void,
            );
        }

        Ok(Self {
            api,
            render_ctx,
            fbo,
            tex,
            size: (16, 16),
            rendered: false,
            notify,
            notify_raw,
            _resolver: resolver,
        })
    }

    pub fn paint(&mut self, info: egui::PaintCallbackInfo, painter: &egui_glow::Painter) {
        if self.render_ctx.is_null() {
            return;
        }
        let gl = painter.gl();
        let vp = info.viewport_in_pixels();
        let (w, h) = (vp.width_px.max(16), vp.height_px.max(16));

        let mut redraw = !self.rendered;
        if (w, h) != self.size {
            unsafe { allocate(gl, self.tex, w, h) };
            self.size = (w, h);
            redraw = true;
        }
        if self.notify.needs_update.swap(false, Ordering::AcqRel) {
            let flags = unsafe { (self.api.mpv_render_context_update)(self.render_ctx) };
            redraw |= flags & MPV_RENDER_UPDATE_FRAME != 0;
        }

        if redraw {
            // Restore the GL state libmpv expects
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

            let mut target = MpvOpenGlFbo {
                fbo: self.fbo.0.get() as c_int,
                w,
                h,
                internal_format: glow::RGBA8 as c_int,
            };
            let mut flip_y: c_int = 1;
            let mut block: c_int = 0;
            let mut params = [
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_OPENGL_FBO,
                    data: (&mut target as *mut MpvOpenGlFbo).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_FLIP_Y,
                    data: (&mut flip_y as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                    data: (&mut block as *mut c_int).cast(),
                },
                MpvRenderParam {
                    param_type: MPV_RENDER_PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];
            unsafe {
                (self.api.mpv_render_context_render)(self.render_ctx, params.as_mut_ptr());
            }
            self.rendered = true;
        }

        // Copy the video FBO into the target area of egui's framebuffer
        let clip = info.clip_rect_in_pixels();
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, painter.intermediate_fbo());
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(clip.left_px, clip.from_bottom_px, clip.width_px, clip.height_px);
            gl.blit_framebuffer(
                0,
                0,
                self.size.0,
                self.size.1,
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

    /// Must be called before `MpvPlayer::shutdown`.
    pub fn destroy(&mut self, gl: Option<&glow::Context>) {
        if self.render_ctx.is_null() {
            return;
        }
        unsafe {
            (self.api.mpv_render_context_set_update_callback)(self.render_ctx, None, std::ptr::null_mut());
            (self.api.mpv_render_context_free)(self.render_ctx);
            drop(Arc::from_raw(self.notify_raw));
            if let Some(gl) = gl {
                gl.delete_framebuffer(self.fbo);
                gl.delete_texture(self.tex);
            }
        }
        self.render_ctx = std::ptr::null_mut();
    }
}

impl Drop for VideoRenderer {
    fn drop(&mut self) {
        self.destroy(None);
    }
}
