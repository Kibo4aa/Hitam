use libloading::Library;
use std::ffi::{CString, c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_START_FILE: c_int = 6;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;

const MPV_END_FILE_REASON_EOF: c_int = 0;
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

// Cap concurrent mpv workers inside dllhost.exe so opening a folder with 50+ videos
// never thrashes CPU/RAM or hits Explorer's extraction timeout.
const MAX_POOLED_WORKERS: usize = 3;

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
    mpv_set_property_string:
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
static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);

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
            mpv_set_property_string: sym!(
                mpv_set_property_string,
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

    fn set_prop(&self, mpv: *mut MpvHandle, name: &str, val: &str) {
        if let (Ok(k), Ok(v)) = (CString::new(name), CString::new(val)) {
            unsafe {
                (self.mpv_set_property_string)(mpv, k.as_ptr(), v.as_ptr());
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

    fn get_flag(&self, mpv: *mut MpvHandle, name: &str) -> Option<bool> {
        let k = CString::new(name).ok()?;
        let mut val: c_int = 0;
        let rc = unsafe {
            (self.mpv_get_property)(
                mpv,
                k.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut val as *mut c_int).cast(),
            )
        };
        if rc >= 0 { Some(val != 0) } else { None }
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

struct BridgeSlot {
    active: Mutex<Option<Arc<StreamBridge>>>,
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
    let slot = unsafe { &*(user_data as *const BridgeSlot) };
    let bridge = {
        let Ok(guard) = slot.active.lock() else {
            return MPV_ERROR_LOADING_FAILED;
        };
        match guard.as_ref() {
            Some(b) => b.clone(),
            None => return MPV_ERROR_LOADING_FAILED,
        }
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

// ============================================================================
// Reusable Pooled mpv Workers (eliminates ~250ms init/teardown cost per file)
// ============================================================================
struct MpvWorker {
    api: &'static MpvThumbApi,
    mpv: *mut MpvHandle,
    rctx: *mut MpvRenderContext,
    // Heap-pinned pointers passed to libmpv callbacks; freed only after mpv_terminate_destroy
    bridge_slot: Box<BridgeSlot>,
    frame_ready: Box<AtomicBool>,
}

unsafe impl Send for MpvWorker {}

impl MpvWorker {
    fn new(api: &'static MpvThumbApi) -> Result<Self, String> {
        let mpv = unsafe { (api.mpv_create)() };
        if mpv.is_null() {
            return Err("mpv_create failed".to_string());
        }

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
        api.set_opt(mpv, "sub-auto", "no");
        api.set_opt(mpv, "audio-file-auto", "no");
        api.set_opt(mpv, "autoload-files", "no");
        api.set_opt(mpv, "cover-art-auto", "no");
        api.set_opt(mpv, "ao", "null");
        api.set_opt(mpv, "aid", "no");
        api.set_opt(mpv, "sid", "no");
        api.set_opt(mpv, "vo", "libmpv");
        api.set_opt(mpv, "hwdec", "no");
        api.set_opt(mpv, "vd-lavc-threads", "2");
        api.set_opt(mpv, "vd-lavc-fast", "yes");
        api.set_opt(mpv, "idle", "yes");
        api.set_opt(mpv, "pause", "yes");
        api.set_opt(mpv, "keep-open", "yes");
        api.set_opt(mpv, "video-timing-offset", "0");
        api.set_opt(mpv, "sws-fast", "yes");
        api.set_opt(mpv, "sws-scaler", "bilinear");
        api.set_opt(mpv, "demuxer-max-bytes", "64MiB");
        api.set_opt(mpv, "demuxer-readahead-secs", "0.5");
        api.set_opt(mpv, "cache", "no");
        api.set_opt(mpv, "image-display-duration", "inf");
        api.set_opt(mpv, "hr-seek", "no");

        let init_rc = unsafe { (api.mpv_initialize)(mpv) };
        if init_rc < 0 {
            unsafe { (api.mpv_terminate_destroy)(mpv) };
            return Err(format!("mpv_initialize failed ({})", init_rc));
        }

        let bridge_slot = Box::new(BridgeSlot {
            active: Mutex::new(None),
        });
        let slot_ptr = (&*bridge_slot as *const BridgeSlot) as *mut c_void;
        let proto = c"hitamthumb";
        let rc_cb =
            unsafe { (api.mpv_stream_cb_add_ro)(mpv, proto.as_ptr(), slot_ptr, stream_open_cb) };
        if rc_cb < 0 {
            unsafe { (api.mpv_terminate_destroy)(mpv) };
            return Err(format!("mpv_stream_cb_add_ro failed ({})", rc_cb));
        }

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
        let ready_ptr = (&*frame_ready as *const AtomicBool) as *mut c_void;
        unsafe {
            (api.mpv_render_context_set_update_callback)(rctx, Some(render_update_cb), ready_ptr);
        }

        Ok(Self {
            api,
            mpv,
            rctx,
            bridge_slot,
            frame_ready,
        })
    }

    fn drain_events(&self) {
        loop {
            let ev_ptr = unsafe { (self.api.mpv_wait_event)(self.mpv, 0.0) };
            if ev_ptr.is_null() || unsafe { (*ev_ptr).event_id } == MPV_EVENT_NONE {
                break;
            }
        }
    }

    fn stop_and_wait_idle(&self) -> bool {
        let _ = self.api.command(self.mpv, &["stop"]);
        let deadline = Instant::now() + Duration::from_millis(600);
        while Instant::now() < deadline {
            if self.api.get_flag(self.mpv, "idle-active") == Some(true) {
                self.drain_events();
                let _ = unsafe { (self.api.mpv_render_context_update)(self.rctx) };
                self.frame_ready.store(false, Ordering::Release);
                return true;
            }
            let ev_ptr = unsafe { (self.api.mpv_wait_event)(self.mpv, 0.005) };
            if !ev_ptr.is_null() && unsafe { (*ev_ptr).event_id } == MPV_EVENT_END_FILE {
                if self.api.get_flag(self.mpv, "idle-active") == Some(true) {
                    self.drain_events();
                    let _ = unsafe { (self.api.mpv_render_context_update)(self.rctx) };
                    self.frame_ready.store(false, Ordering::Release);
                    return true;
                }
            }
        }
        false
    }

    /// Returns `(extraction_result, worker_still_healthy)`.
    fn extract(
        &mut self,
        uri: &str,
        stream_bridge: Option<Arc<StreamBridge>>,
        max_cx: u32,
    ) -> (Result<ThumbBitmap, String>, bool) {
        if let Ok(mut g) = self.bridge_slot.active.lock() {
            *g = stream_bridge.clone();
        }

        // First try at 10% (fast keyframe jump skips black fade-in intros).
        // If a short/unindexed video immediately hits EOF at 10%, retry at 0%.
        let mut res = self.extract_once(uri, "10%", max_cx, true);
        if matches!(res, Err(ExtractErr::HitEofBeforeFrame)) {
            let _ = self.stop_and_wait_idle();
            res = self.extract_once(uri, "0", max_cx, false);
        }

        // Stop playback BEFORE cancelling/releasing stream bridge so mpv cleanly closes stream
        let healthy = self.stop_and_wait_idle();
        if let Some(b) = &stream_bridge {
            b.cancelled.store(true, Ordering::Release);
        }
        if let Ok(mut g) = self.bridge_slot.active.lock() {
            *g = None;
        }

        let mapped = res.map_err(|e| match e {
            ExtractErr::HitEofBeforeFrame => "EOF before first frame".to_string(),
            ExtractErr::Other(s) => s,
        });
        (mapped, healthy)
    }

    fn extract_once(
        &self,
        uri: &str,
        start_pos: &str,
        max_cx: u32,
        allow_black_retry: bool,
    ) -> Result<ThumbBitmap, ExtractErr> {
        self.drain_events();
        let _ = unsafe { (self.api.mpv_render_context_update)(self.rctx) };
        self.frame_ready.store(false, Ordering::Release);
        self.api.set_prop(self.mpv, "start", start_pos);
        self.api.set_prop(self.mpv, "pause", "yes");

        if !self.api.command(self.mpv, &["loadfile", uri, "replace"]) {
            return Err(ExtractErr::Other("loadfile command failed".into()));
        }

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut started = false;
        let mut file_loaded = false;
        let mut loaded_at: Option<Instant> = None;
        let mut video_dims: Option<(i64, i64)> = None;
        let mut fallback_bmp: Option<ThumbBitmap> = None;
        let mut exact_retry_issued = false;
        let mut exact_retry_at: Option<Instant> = None;
        let mut exact_retry_restarted = false;

        while Instant::now() < deadline {
            let ev_ptr = unsafe { (self.api.mpv_wait_event)(self.mpv, 0.002) };
            if !ev_ptr.is_null() {
                let ev = unsafe { &*ev_ptr };
                match ev.event_id {
                    MPV_EVENT_NONE => {}
                    MPV_EVENT_START_FILE => {
                        started = true;
                    }
                    MPV_EVENT_END_FILE => {
                        if !started {
                            // Stale END_FILE from previous stop; ignore
                            continue;
                        }
                        let reason = if !ev.data.is_null() {
                            unsafe { (*(ev.data as *const MpvEventEndFile)).reason }
                        } else {
                            MPV_END_FILE_REASON_ERROR
                        };
                        if let Some(bmp) = fallback_bmp.take() {
                            return Ok(bmp);
                        }
                        if reason == MPV_END_FILE_REASON_EOF {
                            return Err(ExtractErr::HitEofBeforeFrame);
                        }
                        return Err(ExtractErr::Other("mpv failed to decode media".into()));
                    }
                    MPV_EVENT_FILE_LOADED => {
                        started = true;
                        file_loaded = true;
                        loaded_at = Some(Instant::now());
                        if let (Some(w), Some(h)) = (
                            self.api
                                .get_i64(self.mpv, "dwidth")
                                .or_else(|| self.api.get_i64(self.mpv, "width")),
                            self.api
                                .get_i64(self.mpv, "dheight")
                                .or_else(|| self.api.get_i64(self.mpv, "height")),
                        ) {
                            if w > 0 && h > 0 {
                                video_dims = Some((w, h));
                            }
                        }
                    }
                    MPV_EVENT_VIDEO_RECONFIG => {
                        if let (Some(w), Some(h)) = (
                            self.api
                                .get_i64(self.mpv, "dwidth")
                                .or_else(|| self.api.get_i64(self.mpv, "width")),
                            self.api
                                .get_i64(self.mpv, "dheight")
                                .or_else(|| self.api.get_i64(self.mpv, "height")),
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

            if file_loaded && video_dims.is_none() {
                if let (Some(w), Some(h)) = (
                    self.api
                        .get_i64(self.mpv, "dwidth")
                        .or_else(|| self.api.get_i64(self.mpv, "width")),
                    self.api
                        .get_i64(self.mpv, "dheight")
                        .or_else(|| self.api.get_i64(self.mpv, "height")),
                ) {
                    if w > 0 && h > 0 {
                        video_dims = Some((w, h));
                    }
                } else if loaded_at.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) {
                    let has_vid = self.api.get_i64(self.mpv, "current-tracks/video/id").is_some();
                    if !has_vid {
                        return Err(ExtractErr::Other("File has no video track".into()));
                    }
                }
            }

            if exact_retry_issued
                && exact_retry_at.is_some_and(|t| t.elapsed() > Duration::from_millis(1200))
            {
                if let Some(bmp) = fallback_bmp.take() {
                    return Ok(bmp);
                }
            }

            let ready_to_render = file_loaded
                && video_dims.is_some()
                && self.frame_ready.load(Ordering::Acquire)
                && (!exact_retry_issued || exact_retry_restarted);

            if ready_to_render {
                let flags = unsafe { (self.api.mpv_render_context_update)(self.rctx) };
                if (flags & MPV_RENDER_UPDATE_FRAME) != 0 {
                    self.frame_ready.store(false, Ordering::Release);
                    let (sw, sh) = video_dims.unwrap();
                    let (tw, th) = fit_thumbnail_dims(sw, sh, max_cx);
                    match render_sw_frame(self.api, self.rctx, tw, th) {
                        Ok(bmp) => {
                            let dur = self.api.get_f64(self.mpv, "duration").unwrap_or(0.0);
                            if allow_black_retry
                                && !exact_retry_issued
                                && dur > 2.0
                                && is_nearly_black(&bmp)
                            {
                                let target = (dur * 0.15).clamp(1.0, 3.0);
                                let target_s = format!("{:.3}", target);
                                fallback_bmp = Some(bmp);
                                exact_retry_issued = true;
                                exact_retry_at = Some(Instant::now());
                                if !self
                                    .api
                                    .command(self.mpv, &["seek", &target_s, "absolute+exact"])
                                {
                                    return Ok(fallback_bmp.take().unwrap());
                                }
                            } else {
                                return Ok(bmp);
                            }
                        }
                        Err(e) => {
                            return fallback_bmp.take().ok_or(ExtractErr::Other(e));
                        }
                    }
                }
            }
        }

        if let Some(bmp) = fallback_bmp.take() {
            Ok(bmp)
        } else {
            Err(ExtractErr::Other("Timed out waiting for video frame".into()))
        }
    }
}

impl Drop for MpvWorker {
    fn drop(&mut self) {
        unsafe {
            (self.api.mpv_render_context_set_update_callback)(
                self.rctx,
                None,
                std::ptr::null_mut(),
            );
            (self.api.mpv_render_context_free)(self.rctx);
            (self.api.mpv_terminate_destroy)(self.mpv);
        }
    }
}

enum ExtractErr {
    HitEofBeforeFrame,
    Other(String),
}

struct PoolState {
    idle: Vec<MpvWorker>,
    in_use: usize,
}

struct WorkerPool {
    state: Mutex<PoolState>,
    cv: Condvar,
}

static WORKER_POOL: OnceLock<WorkerPool> = OnceLock::new();

impl WorkerPool {
    fn global() -> &'static Self {
        WORKER_POOL.get_or_init(|| Self {
            state: Mutex::new(PoolState {
                idle: Vec::with_capacity(MAX_POOLED_WORKERS),
                in_use: 0,
            }),
            cv: Condvar::new(),
        })
    }

    fn acquire(&self, api: &'static MpvThumbApi) -> Result<MpvWorker, String> {
        let existing = {
            let mut guard = self.state.lock().map_err(|_| "Worker pool poisoned")?;
            while guard.idle.is_empty() && guard.in_use >= MAX_POOLED_WORKERS {
                guard = self.cv.wait(guard).map_err(|_| "Worker pool poisoned")?;
            }
            guard.in_use += 1;
            guard.idle.pop()
        };

        if let Some(w) = existing {
            return Ok(w);
        }

        match MpvWorker::new(api) {
            Ok(w) => Ok(w),
            Err(e) => {
                if let Ok(mut guard) = self.state.lock() {
                    guard.in_use = guard.in_use.saturating_sub(1);
                    self.cv.notify_one();
                }
                Err(e)
            }
        }
    }

    fn release(&self, worker: Option<MpvWorker>) {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(w) = worker {
                if guard.idle.len() < MAX_POOLED_WORKERS {
                    guard.idle.push(w);
                }
            }
            guard.in_use = guard.in_use.saturating_sub(1);
            self.cv.notify_one();
        }
    }
}

/// Extract a thumbnail from a file path directly.
pub fn extract_from_path(
    dll_dir: Option<&Path>,
    file_path: &Path,
    max_cx: u32,
) -> Result<ThumbBitmap, String> {
    let uri = file_path.to_string_lossy().into_owned();
    extract_pooled(dll_dir, &uri, None, max_cx)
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
    let job_id = NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed);
    let uri = format!("hitamthumb://{}/{}", job_id, safe_name);
    let res = extract_pooled(dll_dir, &uri, Some(bridge.clone()), max_cx);
    bridge.cancelled.store(true, Ordering::Release);
    let _ = tx.send(StreamRequest::Done);
    res
}

fn extract_pooled(
    dll_dir: Option<&Path>,
    uri: &str,
    stream_bridge: Option<Arc<StreamBridge>>,
    max_cx: u32,
) -> Result<ThumbBitmap, String> {
    let api = MpvThumbApi::get(dll_dir)?;
    let pool = WorkerPool::global();
    let mut worker = pool.acquire(api)?;
    let (res, healthy) = worker.extract(uri, stream_bridge, max_cx);
    if healthy {
        pool.release(Some(worker));
    } else {
        // Drop unhealthy worker outside lock, then release slot
        drop(worker);
        pool.release(None);
    }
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
