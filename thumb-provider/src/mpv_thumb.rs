use libloading::Library;
use std::ffi::{CString, c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;

const MPV_END_FILE_REASON_ERROR: c_int = 4;
const MPV_ERROR_UNSUPPORTED: i64 = -14;
const MPV_ERROR_LOADING_FAILED: c_int = -13;

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

type MpvRenderUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

type MpvStreamCbReadFn =
    unsafe extern "C" fn(cookie: *mut c_void, buf: *mut c_char, nbytes: u64) -> i64;
type MpvStreamCbSeekFn = unsafe extern "C" fn(cookie: *mut c_void, offset: i64) -> i64;
type MpvStreamCbSizeFn = unsafe extern "C" fn(cookie: *mut c_void) -> i64;
type MpvStreamCbCloseFn = unsafe extern "C" fn(cookie: *mut c_void);
type MpvStreamCbCancelFn = unsafe extern "C" fn(cookie: *mut c_void);
type MpvStreamCbOpenRoFn = unsafe extern "C" fn(
    user_data: *mut c_void,
    uri: *mut c_char,
    info: *mut MpvStreamCbInfo,
) -> c_int;

#[repr(C)]
struct MpvStreamCbInfo {
    cookie: *mut c_void,
    read_fn: Option<MpvStreamCbReadFn>,
    seek_fn: Option<MpvStreamCbSeekFn>,
    size_fn: Option<MpvStreamCbSizeFn>,
    close_fn: Option<MpvStreamCbCloseFn>,
    cancel_fn: Option<MpvStreamCbCancelFn>,
}

struct MpvThumbApi {
    _lib: Library,
    mpv_create: unsafe extern "C" fn() -> *mut MpvHandle,
    mpv_initialize: unsafe extern "C" fn(ctx: *mut MpvHandle) -> c_int,
    mpv_terminate_destroy: unsafe extern "C" fn(ctx: *mut MpvHandle),
    mpv_set_option_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int,
    mpv_get_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    mpv_command: unsafe extern "C" fn(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int,
    mpv_wait_event: unsafe extern "C" fn(ctx: *mut MpvHandle, timeout: c_double) -> *mut MpvEvent,
    mpv_render_context_create: unsafe extern "C" fn(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int,
    mpv_render_context_set_update_callback: unsafe extern "C" fn(
        ctx: *mut MpvRenderContext,
        callback: Option<MpvRenderUpdateFn>,
        callback_ctx: *mut c_void,
    ),
    mpv_render_context_update: unsafe extern "C" fn(ctx: *mut MpvRenderContext) -> u64,
    mpv_render_context_render:
        unsafe extern "C" fn(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int,
    mpv_render_context_free: unsafe extern "C" fn(ctx: *mut MpvRenderContext),
    mpv_stream_cb_add_ro: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        protocol: *const c_char,
        user_data: *mut c_void,
        open_fn: MpvStreamCbOpenRoFn,
    ) -> c_int,
}

unsafe impl Send for MpvThumbApi {}
unsafe impl Sync for MpvThumbApi {}

static MPV_API: OnceLock<Result<MpvThumbApi, String>> = OnceLock::new();

impl MpvThumbApi {
    fn get(dll_dir: Option<&Path>) -> Result<&'static Self, String> {
        let res = MPV_API.get_or_init(|| Self::load(dll_dir));
        match res {
            Ok(api) => Ok(api),
            Err(e) => Err(e.clone()),
        }
    }

    fn load(dll_dir: Option<&Path>) -> Result<Self, String> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(dir) = dll_dir {
            candidates.push(dir.join("libmpv-2.dll"));
            candidates.push(dir.join("mpv-2.dll"));
            // Dev / test layout: target/debug or target/release -> ../../libs/mpv/libmpv-2.dll
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join("libs").join("mpv").join("libmpv-2.dll"));
                if let Some(grand) = parent.parent() {
                    candidates.push(grand.join("libs").join("mpv").join("libmpv-2.dll"));
                    if let Some(great) = grand.parent() {
                        candidates.push(great.join("libs").join("mpv").join("libmpv-2.dll"));
                    }
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("libs").join("mpv").join("libmpv-2.dll"));
            candidates.push(cwd.join("libmpv-2.dll"));
        }
        candidates.push(PathBuf::from("libmpv-2.dll"));

        let mut errs = Vec::new();
        for path in candidates {
            if path.is_absolute() && !path.exists() {
                continue;
            }
            match unsafe { Library::new(&path) } {
                Ok(lib) => return unsafe { Self::from_library(lib) },
                Err(e) => errs.push(format!("{}: {}", path.display(), e)),
            }
        }
        Err(format!("Failed to load libmpv-2.dll: {}", errs.join("; ")))
    }

    unsafe fn from_library(lib: Library) -> Result<Self, String> {
        macro_rules! sym {
            ($name:ident, $ty:ty) => {{
                let s = unsafe {
                    lib.get::<$ty>(concat!(stringify!($name), "\0").as_bytes())
                        .map_err(|e| format!("{}: {}", stringify!($name), e))?
                };
                *s
            }};
        }

        Ok(Self {
            mpv_create: sym!(mpv_create, unsafe extern "C" fn() -> *mut MpvHandle),
            mpv_initialize: sym!(mpv_initialize, unsafe extern "C" fn(*mut MpvHandle) -> c_int),
            mpv_terminate_destroy: sym!(
                mpv_terminate_destroy,
                unsafe extern "C" fn(*mut MpvHandle)
            ),
            mpv_set_option_string: sym!(
                mpv_set_option_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            ),
            mpv_get_property: sym!(
                mpv_get_property,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_command: sym!(
                mpv_command,
                unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int
            ),
            mpv_wait_event: sym!(
                mpv_wait_event,
                unsafe extern "C" fn(*mut MpvHandle, c_double) -> *mut MpvEvent
            ),
            mpv_render_context_create: sym!(
                mpv_render_context_create,
                unsafe extern "C" fn(*mut *mut MpvRenderContext, *mut MpvHandle, *mut MpvRenderParam) -> c_int
            ),
            mpv_render_context_set_update_callback: sym!(
                mpv_render_context_set_update_callback,
                unsafe extern "C" fn(*mut MpvRenderContext, Option<MpvRenderUpdateFn>, *mut c_void)
            ),
            mpv_render_context_update: sym!(
                mpv_render_context_update,
                unsafe extern "C" fn(*mut MpvRenderContext) -> u64
            ),
            mpv_render_context_render: sym!(
                mpv_render_context_render,
                unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int
            ),
            mpv_render_context_free: sym!(
                mpv_render_context_free,
                unsafe extern "C" fn(*mut MpvRenderContext)
            ),
            mpv_stream_cb_add_ro: sym!(
                mpv_stream_cb_add_ro,
                unsafe extern "C" fn(
                    *mut MpvHandle,
                    *const c_char,
                    *mut c_void,
                    MpvStreamCbOpenRoFn,
                ) -> c_int
            ),
            _lib: lib,
        })
    }

    fn set_opt(&self, mpv: *mut MpvHandle, name: &str, val: &str) {
        if let (Ok(k), Ok(v)) = (CString::new(name), CString::new(val)) {
            unsafe {
                (self.mpv_set_option_string)(mpv, k.as_ptr(), v.as_ptr());
            }
        }
    }

    fn get_f64(&self, mpv: *mut MpvHandle, name: &str) -> Option<f64> {
        let k = CString::new(name).ok()?;
        let mut val: f64 = 0.0;
        let rc = unsafe {
            (self.mpv_get_property)(
                mpv,
                k.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut val as *mut f64).cast(),
            )
        };
        if rc >= 0 { Some(val) } else { None }
    }

    fn get_i64(&self, mpv: *mut MpvHandle, name: &str) -> Option<i64> {
        let k = CString::new(name).ok()?;
        let mut val: i64 = 0;
        let rc = unsafe {
            (self.mpv_get_property)(
                mpv,
                k.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut val as *mut i64).cast(),
            )
        };
        if rc >= 0 { Some(val) } else { None }
    }

    fn command(&self, mpv: *mut MpvHandle, args: &[&str]) -> bool {
        let Ok(cstrs) = args
            .iter()
            .map(|a| CString::new(*a))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        let mut ptrs: Vec<*const c_char> = cstrs.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe { (self.mpv_command)(mpv, ptrs.as_ptr()) >= 0 }
    }
}

/// Extracted thumbnail image (top-down 32-bit BGRA with alpha=0xFF).
pub struct ThumbBitmap {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Request sent from mpv's demuxer thread to the COM apartment thread owning `IStream`.
pub enum StreamRequest {
    Read {
        max_bytes: usize,
        reply: mpsc::SyncSender<Result<Vec<u8>, ()>>,
    },
    Seek {
        offset: i64,
        reply: mpsc::SyncSender<Result<i64, ()>>,
    },
    Size {
        reply: mpsc::SyncSender<Option<i64>>,
    },
    Done,
}

struct StreamBridge {
    tx: mpsc::Sender<StreamRequest>,
    cancelled: AtomicBool,
}

struct StreamCookie {
    bridge: Arc<StreamBridge>,
    cancelled: AtomicBool,
}

unsafe extern "C" fn stream_open_cb(
    user_data: *mut c_void,
    _uri: *mut c_char,
    info: *mut MpvStreamCbInfo,
) -> c_int {
    if user_data.is_null() || info.is_null() {
        return MPV_ERROR_LOADING_FAILED;
    }
    let bridge = unsafe {
        Arc::increment_strong_count(user_data as *const StreamBridge);
        Arc::from_raw(user_data as *const StreamBridge)
    };
    let cookie = Box::new(StreamCookie {
        bridge,
        cancelled: AtomicBool::new(false),
    });
    unsafe {
        (*info).cookie = Box::into_raw(cookie).cast();
        (*info).read_fn = Some(stream_read_cb);
        (*info).seek_fn = Some(stream_seek_cb);
        (*info).size_fn = Some(stream_size_cb);
        (*info).close_fn = Some(stream_close_cb);
        (*info).cancel_fn = Some(stream_cancel_cb);
    }
    0
}

unsafe extern "C" fn stream_read_cb(cookie: *mut c_void, buf: *mut c_char, nbytes: u64) -> i64 {
    if cookie.is_null() || buf.is_null() {
        return -1;
    }
    let sc = unsafe { &*(cookie as *const StreamCookie) };
    if sc.cancelled.load(Ordering::Acquire) || sc.bridge.cancelled.load(Ordering::Acquire) {
        return -1;
    }
    let want = nbytes.min(1024 * 1024) as usize;
    if want == 0 {
        return 0;
    }
    let (rtx, rrx) = mpsc::sync_channel(1);
    if sc
        .bridge
        .tx
        .send(StreamRequest::Read {
            max_bytes: want,
            reply: rtx,
        })
        .is_err()
    {
        return -1;
    }
    match rrx.recv() {
        Ok(Ok(data)) => {
            let n = data.len().min(want);
            if n > 0 {
                unsafe {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), buf.cast::<u8>(), n);
                }
            }
            n as i64
        }
        _ => -1,
    }
}

unsafe extern "C" fn stream_seek_cb(cookie: *mut c_void, offset: i64) -> i64 {
    if cookie.is_null() {
        return MPV_ERROR_UNSUPPORTED;
    }
    let sc = unsafe { &*(cookie as *const StreamCookie) };
    if sc.cancelled.load(Ordering::Acquire) || sc.bridge.cancelled.load(Ordering::Acquire) {
        return MPV_ERROR_UNSUPPORTED;
    }
    let (rtx, rrx) = mpsc::sync_channel(1);
    if sc
        .bridge
        .tx
        .send(StreamRequest::Seek { offset, reply: rtx })
        .is_err()
    {
        return MPV_ERROR_UNSUPPORTED;
    }
    match rrx.recv() {
        Ok(Ok(pos)) => pos,
        _ => MPV_ERROR_UNSUPPORTED,
    }
}

unsafe extern "C" fn stream_size_cb(cookie: *mut c_void) -> i64 {
    if cookie.is_null() {
        return MPV_ERROR_UNSUPPORTED;
    }
    let sc = unsafe { &*(cookie as *const StreamCookie) };
    if sc.cancelled.load(Ordering::Acquire) || sc.bridge.cancelled.load(Ordering::Acquire) {
        return MPV_ERROR_UNSUPPORTED;
    }
    let (rtx, rrx) = mpsc::sync_channel(1);
    if sc.bridge.tx.send(StreamRequest::Size { reply: rtx }).is_err() {
        return MPV_ERROR_UNSUPPORTED;
    }
    match rrx.recv() {
        Ok(Some(sz)) => sz,
        _ => MPV_ERROR_UNSUPPORTED,
    }
}

unsafe extern "C" fn stream_cancel_cb(cookie: *mut c_void) {
    if !cookie.is_null() {
        let sc = unsafe { &*(cookie as *const StreamCookie) };
        sc.cancelled.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn stream_close_cb(cookie: *mut c_void) {
    if !cookie.is_null() {
        unsafe {
            drop(Box::from_raw(cookie as *mut StreamCookie));
        }
    }
}

unsafe extern "C" fn render_update_cb(cb_ctx: *mut c_void) {
    if !cb_ctx.is_null() {
        let flag = unsafe { &*(cb_ctx as *const AtomicBool) };
        flag.store(true, Ordering::Release);
    }
}

/// Extract a thumbnail from a file path directly.
pub fn extract_from_path(
    dll_dir: Option<&Path>,
    file_path: &Path,
    max_cx: u32,
) -> Result<ThumbBitmap, String> {
    let uri = file_path.to_string_lossy().into_owned();
    extract_internal(dll_dir, &uri, None, max_cx)
}

/// Extract a thumbnail via a channel-bridged `IStream` (invoked on a worker thread while the
/// COM STA thread pumps `StreamRequest` messages).
pub fn extract_from_stream_bridge(
    dll_dir: Option<&Path>,
    name_hint: Option<&str>,
    tx: mpsc::Sender<StreamRequest>,
    max_cx: u32,
) -> Result<ThumbBitmap, String> {
    let bridge = Arc::new(StreamBridge {
        tx: tx.clone(),
        cancelled: AtomicBool::new(false),
    });
    let safe_name = name_hint
        .and_then(|n| {
            let clean: String = n
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_' || *c == '-')
                .collect();
            if clean.is_empty() { None } else { Some(clean) }
        })
        .unwrap_or_else(|| "video".to_string());
    let uri = format!("hitamthumb://{}", safe_name);
    let res = extract_internal(dll_dir, &uri, Some(bridge.clone()), max_cx);
    bridge.cancelled.store(true, Ordering::Release);
    let _ = tx.send(StreamRequest::Done);
    res
}

fn fit_thumbnail_dims(src_w: i64, src_h: i64, max_cx: u32) -> (u32, u32) {
    let cx = max_cx.clamp(16, 1024) as f64;
    let sw = (src_w.max(1)) as f64;
    let sh = (src_h.max(1)) as f64;
    let scale = (cx / sw).min(cx / sh);
    let tw = (sw * scale).round().clamp(1.0, cx) as u32;
    let th = (sh * scale).round().clamp(1.0, cx) as u32;
    (tw, th)
}

fn is_nearly_black(thumb: &ThumbBitmap) -> bool {
    if thumb.bgra.is_empty() {
        return true;
    }
    let step = (thumb.bgra.len() / 4 / 256).max(1) * 4;
    let mut sum: u64 = 0;
    let mut count: u64 = 0;
    let mut i = 0;
    while i + 2 < thumb.bgra.len() {
        let b = thumb.bgra[i] as u64;
        let g = thumb.bgra[i + 1] as u64;
        let r = thumb.bgra[i + 2] as u64;
        sum += (r * 3 + g * 6 + b) / 10;
        count += 1;
        i += step;
    }
    count > 0 && (sum / count) < 14
}

fn extract_internal(
    dll_dir: Option<&Path>,
    uri: &str,
    stream_bridge: Option<Arc<StreamBridge>>,
    max_cx: u32,
) -> Result<ThumbBitmap, String> {
    let api = MpvThumbApi::get(dll_dir)?;

    let mpv = unsafe { (api.mpv_create)() };
    if mpv.is_null() {
        return Err("mpv_create failed".to_string());
    }

    // Minimal headless options for fast single-frame extraction
    api.set_opt(mpv, "config", "no");
    api.set_opt(mpv, "load-scripts", "no");
    api.set_opt(mpv, "load-osd-console", "no");
    api.set_opt(mpv, "load-stats-overlay", "no");
    api.set_opt(mpv, "load-auto-profiles", "no");
    api.set_opt(mpv, "osc", "no");
    api.set_opt(mpv, "osd-level", "0");
    api.set_opt(mpv, "input-default-bindings", "no");
    api.set_opt(mpv, "input-vo-keyboard", "no");
    api.set_opt(mpv, "terminal", "no");
    api.set_opt(mpv, "ytdl", "no");
    api.set_opt(mpv, "audio-display", "no");
    api.set_opt(mpv, "ao", "null");
    api.set_opt(mpv, "aid", "no");
    api.set_opt(mpv, "sid", "no");
    api.set_opt(mpv, "vo", "libmpv");
    api.set_opt(mpv, "hwdec", "no");
    api.set_opt(mpv, "pause", "yes");
    api.set_opt(mpv, "keep-open", "yes");
    api.set_opt(mpv, "video-timing-offset", "0");
    api.set_opt(mpv, "sws-fast", "yes");
    api.set_opt(mpv, "sws-scaler", "bilinear");
    api.set_opt(mpv, "demuxer-max-bytes", "32MiB");
    api.set_opt(mpv, "demuxer-readahead-secs", "0.5");
    api.set_opt(mpv, "cache", "no");
    api.set_opt(mpv, "image-display-duration", "inf");
    // Instant keyframe jump to 10% so longer videos skip black fade-in intros cheaply
    api.set_opt(mpv, "hr-seek", "no");
    api.set_opt(mpv, "start", "10%");

    let init_rc = unsafe { (api.mpv_initialize)(mpv) };
    if init_rc < 0 {
        unsafe { (api.mpv_terminate_destroy)(mpv) };
        return Err(format!("mpv_initialize failed ({})", init_rc));
    }

    // Keep Arc alive until after mpv_terminate_destroy returns
    let _bridge_guard: Option<Arc<StreamBridge>> = if let Some(bridge) = stream_bridge {
        let proto = c"hitamthumb";
        let ptr = Arc::as_ptr(&bridge) as *mut c_void;
        let rc = unsafe { (api.mpv_stream_cb_add_ro)(mpv, proto.as_ptr(), ptr, stream_open_cb) };
        if rc < 0 {
            unsafe { (api.mpv_terminate_destroy)(mpv) };
            return Err(format!("mpv_stream_cb_add_ro failed ({})", rc));
        }
        Some(bridge)
    } else {
        None
    };

    // Create software render context (zero GPU/OpenGL/D3D11 init overhead)
    let mut rctx: *mut MpvRenderContext = std::ptr::null_mut();
    let api_type = c"sw";
    let mut create_params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_API_TYPE,
            data: api_type.as_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];
    let rc_create =
        unsafe { (api.mpv_render_context_create)(&mut rctx, mpv, create_params.as_mut_ptr()) };
    if rc_create < 0 || rctx.is_null() {
        unsafe { (api.mpv_terminate_destroy)(mpv) };
        return Err(format!("mpv_render_context_create(sw) failed ({})", rc_create));
    }

    let frame_ready = Box::new(AtomicBool::new(false));
    let frame_ready_ptr = (&*frame_ready as *const AtomicBool) as *mut c_void;
    unsafe {
        (api.mpv_render_context_set_update_callback)(rctx, Some(render_update_cb), frame_ready_ptr);
    }

    let mut result: Result<ThumbBitmap, String> = Err("Timed out waiting for video frame".into());

    if api.command(mpv, &["loadfile", uri, "replace"]) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut file_loaded = false;
        let mut loaded_at: Option<Instant> = None;
        let mut video_dims: Option<(i64, i64)> = None;
        let mut fallback_bmp: Option<ThumbBitmap> = None;
        let mut exact_retry_issued = false;
        let mut exact_retry_at: Option<Instant> = None;
        let mut exact_retry_restarted = false;

        while Instant::now() < deadline {
            let ev_ptr = unsafe { (api.mpv_wait_event)(mpv, 0.015) };
            if !ev_ptr.is_null() {
                let ev = unsafe { &*ev_ptr };
                match ev.event_id {
                    MPV_EVENT_NONE => {}
                    MPV_EVENT_END_FILE => {
                        let reason = if !ev.data.is_null() {
                            unsafe { (*(ev.data as *const MpvEventEndFile)).reason }
                        } else {
                            MPV_END_FILE_REASON_ERROR
                        };
                        if reason == MPV_END_FILE_REASON_ERROR || !file_loaded {
                            result = Err("mpv failed to decode media".into());
                            break;
                        }
                    }
                    MPV_EVENT_FILE_LOADED => {
                        file_loaded = true;
                        loaded_at = Some(Instant::now());
                        if let (Some(w), Some(h)) = (
                            api.get_i64(mpv, "dwidth").or_else(|| api.get_i64(mpv, "width")),
                            api.get_i64(mpv, "dheight").or_else(|| api.get_i64(mpv, "height")),
                        ) {
                            if w > 0 && h > 0 {
                                video_dims = Some((w, h));
                            }
                        }
                    }
                    MPV_EVENT_VIDEO_RECONFIG => {
                        if let (Some(w), Some(h)) = (
                            api.get_i64(mpv, "dwidth").or_else(|| api.get_i64(mpv, "width")),
                            api.get_i64(mpv, "dheight").or_else(|| api.get_i64(mpv, "height")),
                        ) {
                            if w > 0 && h > 0 {
                                video_dims = Some((w, h));
                            }
                        }
                    }
                    MPV_EVENT_PLAYBACK_RESTART => {
                        if exact_retry_issued {
                            exact_retry_restarted = true;
                        }
                    }
                    _ => {}
                }
            }

            // Bail quickly on audio-only files (no video dimensions after file loaded)
            if file_loaded && video_dims.is_none() {
                if let (Some(w), Some(h)) = (
                    api.get_i64(mpv, "dwidth").or_else(|| api.get_i64(mpv, "width")),
                    api.get_i64(mpv, "dheight").or_else(|| api.get_i64(mpv, "height")),
                ) {
                    if w > 0 && h > 0 {
                        video_dims = Some((w, h));
                    }
                } else if loaded_at.is_some_and(|t| t.elapsed() > Duration::from_millis(500)) {
                    let has_vid = api.get_i64(mpv, "current-tracks/video/id").is_some();
                    if !has_vid {
                        result = Err("File has no video track".into());
                        break;
                    }
                }
            }

            // If we already have a fallback frame and an exact-seek retry took too long, return fallback
            if exact_retry_issued
                && exact_retry_at.is_some_and(|t| t.elapsed() > Duration::from_millis(1200))
            {
                if let Some(bmp) = fallback_bmp.take() {
                    result = Ok(bmp);
                    break;
                }
            }

            let ready_to_render = file_loaded
                && video_dims.is_some()
                && frame_ready.load(Ordering::Acquire)
                && (!exact_retry_issued || exact_retry_restarted);

            if ready_to_render {
                let flags = unsafe { (api.mpv_render_context_update)(rctx) };
                if (flags & MPV_RENDER_UPDATE_FRAME) != 0 {
                    frame_ready.store(false, Ordering::Release);
                    let (sw, sh) = video_dims.unwrap();
                    let (tw, th) = fit_thumbnail_dims(sw, sh, max_cx);
                    match render_sw_frame(api, rctx, tw, th) {
                        Ok(bmp) => {
                            // If a long single-GOP video landed on a black fade-in at t≈0,
                            // do one quick exact seek to skip past the black intro.
                            let dur = api.get_f64(mpv, "duration").unwrap_or(0.0);
                            if !exact_retry_issued && dur > 2.0 && is_nearly_black(&bmp) {
                                let target = (dur * 0.15).clamp(1.0, 3.0);
                                let target_s = format!("{:.3}", target);
                                fallback_bmp = Some(bmp);
                                exact_retry_issued = true;
                                exact_retry_at = Some(Instant::now());
                                if !api.command(mpv, &["seek", &target_s, "absolute+exact"]) {
                                    result = Ok(fallback_bmp.take().unwrap());
                                    break;
                                }
                            } else {
                                result = Ok(bmp);
                                break;
                            }
                        }
                        Err(e) => {
                            result = fallback_bmp.take().ok_or(e);
                            break;
                        }
                    }
                }
            }
        }

        if result.is_err() {
            if let Some(bmp) = fallback_bmp.take() {
                result = Ok(bmp);
            }
        }
    } else {
        result = Err("loadfile command failed".into());
    }

    // Strict teardown order required by libmpv render.h & stream_cb.h:
    // 1. clear callback & free render context before destroying mpv core
    // 2. terminate_destroy mpv core before dropping _bridge_guard
    unsafe {
        (api.mpv_render_context_set_update_callback)(rctx, None, std::ptr::null_mut());
        (api.mpv_render_context_free)(rctx);
        (api.mpv_terminate_destroy)(mpv);
    }

    result
}

fn render_sw_frame(
    api: &MpvThumbApi,
    rctx: *mut MpvRenderContext,
    tw: u32,
    th: u32,
) -> Result<ThumbBitmap, String> {
    // 64-byte aligned stride and pointer for libmpv SW renderer SIMD fast path
    let stride: usize = (((tw as usize) * 4) + 63) & !63;
    let total_bytes = stride * (th as usize);
    let mut raw = vec![0u8; total_bytes + 64];
    let base_addr = raw.as_mut_ptr() as usize;
    let aligned_offset = (64 - (base_addr & 63)) & 63;
    let aligned_ptr = unsafe { raw.as_mut_ptr().add(aligned_offset) };

    let mut size_arr: [c_int; 2] = [tw as c_int, th as c_int];
    let fmt = c"bgr0";
    let mut stride_param: usize = stride;
    let mut block_target: c_int = 0;

    let mut params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_SIZE,
            data: size_arr.as_mut_ptr().cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_FORMAT,
            data: fmt.as_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_STRIDE,
            data: (&mut stride_param as *mut usize).cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_POINTER,
            data: aligned_ptr.cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: (&mut block_target as *mut c_int).cast(),
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];

    let rc = unsafe { (api.mpv_render_context_render)(rctx, params.as_mut_ptr()) };
    if rc < 0 {
        return Err(format!("mpv_render_context_render failed ({})", rc));
    }

    // Pack rows to tight tw*4 BGRA and force opaque alpha (0xFF)
    let row_bytes = (tw as usize) * 4;
    let mut bgra = vec![0u8; row_bytes * (th as usize)];
    let aligned_slice = &raw[aligned_offset..aligned_offset + total_bytes];
    for y in 0..(th as usize) {
        let src_row = &aligned_slice[y * stride..y * stride + row_bytes];
        let dst_row = &mut bgra[y * row_bytes..(y + 1) * row_bytes];
        dst_row.copy_from_slice(src_row);
        for px in dst_row.chunks_exact_mut(4) {
            px[3] = 0xFF;
        }
    }

    Ok(ThumbBitmap {
        width: tw,
        height: th,
        bgra,
    })
}
