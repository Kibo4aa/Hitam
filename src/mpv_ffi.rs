#![allow(dead_code, non_camel_case_types)]

use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};

#[repr(C)]
pub struct MpvHandle {
    _private: [u8; 0],
}

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_AUDIO_RECONFIG: c_int = 18;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

pub const MPV_END_FILE_REASON_ERROR: c_int = 4;

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

pub type MpvWakeupFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

// Render API (OpenGL), dipakai tampilan Mac/Linux
#[repr(C)]
pub struct MpvRenderContext {
    _private: [u8; 0],
}

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

#[repr(C)]
pub struct MpvRenderParam {
    pub param_type: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlInitParams {
    pub get_proc_address: unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub type MpvRenderUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

pub struct MpvApi {
    _lib: Library,
    pub loaded_from: PathBuf,
    pub mpv_create: unsafe extern "C" fn() -> *mut MpvHandle,
    pub mpv_initialize: unsafe extern "C" fn(ctx: *mut MpvHandle) -> c_int,
    pub mpv_terminate_destroy: unsafe extern "C" fn(ctx: *mut MpvHandle),
    pub mpv_set_option: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    pub mpv_set_option_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int,
    pub mpv_set_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    pub mpv_set_property_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int,
    pub mpv_get_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    pub mpv_get_property_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char,
    pub mpv_command:
        unsafe extern "C" fn(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int,
    pub mpv_command_async: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        args: *const *const c_char,
    ) -> c_int,
    pub mpv_observe_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        name: *const c_char,
        format: c_int,
    ) -> c_int,
    pub mpv_wait_event:
        unsafe extern "C" fn(ctx: *mut MpvHandle, timeout: c_double) -> *mut MpvEvent,
    pub mpv_set_wakeup_callback: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        cb: Option<MpvWakeupFn>,
        d: *mut c_void,
    ),
    pub mpv_free: unsafe extern "C" fn(data: *mut c_void),
    pub mpv_error_string: unsafe extern "C" fn(error: c_int) -> *const c_char,
    pub mpv_render_context_create: unsafe extern "C" fn(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *mut MpvRenderParam,
    ) -> c_int,
    pub mpv_render_context_set_update_callback: unsafe extern "C" fn(
        ctx: *mut MpvRenderContext,
        callback: Option<MpvRenderUpdateFn>,
        callback_ctx: *mut c_void,
    ),
    pub mpv_render_context_update: unsafe extern "C" fn(ctx: *mut MpvRenderContext) -> u64,
    pub mpv_render_context_render:
        unsafe extern "C" fn(ctx: *mut MpvRenderContext, params: *mut MpvRenderParam) -> c_int,
    pub mpv_render_context_free: unsafe extern "C" fn(ctx: *mut MpvRenderContext),
}

unsafe impl Send for MpvApi {}
unsafe impl Sync for MpvApi {}

impl MpvApi {
    pub fn load() -> Result<Self, String> {
        // libmpv menolak berjalan bila format angka lokal bukan "C"
        #[cfg(unix)]
        unsafe {
            libc::setlocale(libc::LC_NUMERIC, c"C".as_ptr());
        }

        let candidates = candidate_dll_paths();
        let mut errors = Vec::new();

        for path in candidates {
            if path.is_absolute() && !path.exists() {
                continue;
            }
            match unsafe { Library::new(&path) } {
                Ok(lib) => return unsafe { Self::from_library(lib, path) },
                Err(e) => errors.push(format!("{}: {}", path.display(), e)),
            }
        }

        let hint = if cfg!(windows) {
            "Pastikan libmpv-2.dll ada di samping hitam.exe atau di libs/mpv/libmpv-2.dll."
        } else if cfg!(target_os = "macos") {
            "Pasang mpv dengan Homebrew: brew install mpv"
        } else {
            "Pasang libmpv, contoh di Ubuntu: sudo apt install libmpv2"
        };
        Err(format!(
            "Tidak dapat memuat libmpv.\n{}\nDetail:\n{}",
            hint,
            errors.join("\n")
        ))
    }

    unsafe fn from_library(lib: Library, loaded_from: PathBuf) -> Result<Self, String> {
        macro_rules! load_sym {
            ($name:ident, $ty:ty) => {{
                let sym = unsafe {
                    lib.get::<$ty>(concat!(stringify!($name), "\0").as_bytes())
                        .map_err(|e| format!("Simbol {} tidak ditemukan: {}", stringify!($name), e))?
                };
                *sym
            }};
        }

        Ok(Self {
            mpv_create: load_sym!(mpv_create, unsafe extern "C" fn() -> *mut MpvHandle),
            mpv_initialize: load_sym!(mpv_initialize, unsafe extern "C" fn(*mut MpvHandle) -> c_int),
            mpv_terminate_destroy: load_sym!(
                mpv_terminate_destroy,
                unsafe extern "C" fn(*mut MpvHandle)
            ),
            mpv_set_option: load_sym!(
                mpv_set_option,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_set_option_string: load_sym!(
                mpv_set_option_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            ),
            mpv_set_property: load_sym!(
                mpv_set_property,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_set_property_string: load_sym!(
                mpv_set_property_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            ),
            mpv_get_property: load_sym!(
                mpv_get_property,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_get_property_string: load_sym!(
                mpv_get_property_string,
                unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char
            ),
            mpv_command: load_sym!(
                mpv_command,
                unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int
            ),
            mpv_command_async: load_sym!(
                mpv_command_async,
                unsafe extern "C" fn(*mut MpvHandle, u64, *const *const c_char) -> c_int
            ),
            mpv_observe_property: load_sym!(
                mpv_observe_property,
                unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int) -> c_int
            ),
            mpv_wait_event: load_sym!(
                mpv_wait_event,
                unsafe extern "C" fn(*mut MpvHandle, c_double) -> *mut MpvEvent
            ),
            mpv_set_wakeup_callback: load_sym!(
                mpv_set_wakeup_callback,
                unsafe extern "C" fn(*mut MpvHandle, Option<MpvWakeupFn>, *mut c_void)
            ),
            mpv_free: load_sym!(mpv_free, unsafe extern "C" fn(*mut c_void)),
            mpv_error_string: load_sym!(
                mpv_error_string,
                unsafe extern "C" fn(c_int) -> *const c_char
            ),
            mpv_render_context_create: load_sym!(
                mpv_render_context_create,
                unsafe extern "C" fn(*mut *mut MpvRenderContext, *mut MpvHandle, *mut MpvRenderParam) -> c_int
            ),
            mpv_render_context_set_update_callback: load_sym!(
                mpv_render_context_set_update_callback,
                unsafe extern "C" fn(*mut MpvRenderContext, Option<MpvRenderUpdateFn>, *mut c_void)
            ),
            mpv_render_context_update: load_sym!(
                mpv_render_context_update,
                unsafe extern "C" fn(*mut MpvRenderContext) -> u64
            ),
            mpv_render_context_render: load_sym!(
                mpv_render_context_render,
                unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int
            ),
            mpv_render_context_free: load_sym!(
                mpv_render_context_free,
                unsafe extern "C" fn(*mut MpvRenderContext)
            ),
            _lib: lib,
            loaded_from,
        })
    }

    pub fn error_string(&self, err: c_int) -> String {
        unsafe {
            let ptr = (self.mpv_error_string)(err);
            if ptr.is_null() {
                format!("mpv error {}", err)
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    pub fn check(&self, err: c_int) -> Result<(), String> {
        if err >= 0 {
            Ok(())
        } else {
            Err(self.error_string(err))
        }
    }

    pub fn set_option_i64(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        mut value: i64,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let res = unsafe {
            (self.mpv_set_option)(
                handle,
                c_name.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut value as *mut i64).cast(),
            )
        };
        self.check(res)
    }

    pub fn set_option_str(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let c_val = CString::new(value).map_err(|e| e.to_string())?;
        let res = unsafe { (self.mpv_set_option_string)(handle, c_name.as_ptr(), c_val.as_ptr()) };
        self.check(res)
    }

    pub fn set_property_str(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: &str,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let c_val = CString::new(value).map_err(|e| e.to_string())?;
        let res =
            unsafe { (self.mpv_set_property_string)(handle, c_name.as_ptr(), c_val.as_ptr()) };
        self.check(res)
    }

    pub fn set_property_flag(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        value: bool,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let mut flag: c_int = if value { 1 } else { 0 };
        let res = unsafe {
            (self.mpv_set_property)(
                handle,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast(),
            )
        };
        self.check(res)
    }

    pub fn set_property_f64(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        mut value: f64,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let res = unsafe {
            (self.mpv_set_property)(
                handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut value as *mut f64).cast(),
            )
        };
        self.check(res)
    }

    pub fn get_property_str(&self, handle: *mut MpvHandle, name: &str) -> Option<String> {
        let c_name = CString::new(name).ok()?;
        let ptr = unsafe { (self.mpv_get_property_string)(handle, c_name.as_ptr()) };
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { (self.mpv_free)(ptr.cast()) };
        Some(s)
    }

    pub fn get_property_f64(&self, handle: *mut MpvHandle, name: &str) -> Option<f64> {
        let c_name = CString::new(name).ok()?;
        let mut val: f64 = 0.0;
        let res = unsafe {
            (self.mpv_get_property)(
                handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut val as *mut f64).cast(),
            )
        };
        if res >= 0 { Some(val) } else { None }
    }

    pub fn get_property_i64(&self, handle: *mut MpvHandle, name: &str) -> Option<i64> {
        let c_name = CString::new(name).ok()?;
        let mut val: i64 = 0;
        let res = unsafe {
            (self.mpv_get_property)(
                handle,
                c_name.as_ptr(),
                MPV_FORMAT_INT64,
                (&mut val as *mut i64).cast(),
            )
        };
        if res >= 0 { Some(val) } else { None }
    }

    pub fn command(&self, handle: *mut MpvHandle, args: &[&str]) -> Result<(), String> {
        let c_strings: Vec<CString> = args
            .iter()
            .map(|a| CString::new(*a).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = c_strings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let res = unsafe { (self.mpv_command)(handle, ptrs.as_ptr()) };
        self.check(res)
    }

    pub fn command_async(&self, handle: *mut MpvHandle, args: &[&str]) -> Result<(), String> {
        let c_strings: Vec<CString> = args
            .iter()
            .map(|a| CString::new(*a).map_err(|e| e.to_string()))
            .collect::<Result<_, _>>()?;
        let mut ptrs: Vec<*const c_char> = c_strings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let res = unsafe { (self.mpv_command_async)(handle, 0, ptrs.as_ptr()) };
        self.check(res)
    }

    pub fn observe_property(
        &self,
        handle: *mut MpvHandle,
        name: &str,
        format: c_int,
    ) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|e| e.to_string())?;
        let res = unsafe { (self.mpv_observe_property)(handle, 0, c_name.as_ptr(), format) };
        self.check(res)
    }
}

fn candidate_dll_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let names: &[&str] = if cfg!(windows) {
        &["libmpv-2.dll", "mpv-2.dll"]
    } else if cfg!(target_os = "macos") {
        &["libmpv.2.dylib", "libmpv.dylib"]
    } else {
        &["libmpv.so.2", "libmpv.so.1", "libmpv.so"]
    };

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // Di dalam Hitam.app: Contents/MacOS/hitam -> Contents/Frameworks
            #[cfg(target_os = "macos")]
            for n in names {
                paths.push(dir.join("../Frameworks").join(n));
            }
            for n in names {
                paths.push(dir.join(n));
                paths.push(dir.join("libs").join("mpv").join(n));
            }
            if let Some(target_dir) = dir.parent() {
                if let Some(project_root) = target_dir.parent() {
                    for n in names {
                        paths.push(project_root.join("libs").join("mpv").join(n));
                        paths.push(project_root.join(n));
                    }
                }
            }
        }
    }

    if let Ok(cwd) = std::env::current_dir() {
        for n in names {
            paths.push(cwd.join("libs").join("mpv").join(n));
            paths.push(cwd.join(n));
        }
    }

    // Aplikasi GUI di Mac tidak mewarisi PATH/pencarian library Homebrew
    #[cfg(target_os = "macos")]
    for n in names {
        paths.push(Path::new("/opt/homebrew/lib").join(n));
    }

    for n in names {
        paths.push(Path::new(n).to_path_buf());
    }

    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_and_init_libmpv_dll() {
        let api = MpvApi::load().expect("gagal memuat libmpv-2.dll");
        let handle = unsafe { (api.mpv_create)() };
        assert!(!handle.is_null(), "mpv_create gagal");
        api.set_option_str(handle, "vo", "null").unwrap();
        api.set_option_str(handle, "ao", "null").unwrap();
        let res = unsafe { (api.mpv_initialize)(handle) };
        api.check(res).expect("mpv_initialize gagal");
        let ver = api
            .get_property_str(handle, "mpv-version")
            .expect("gagal membaca mpv-version");
        assert!(ver.contains("mpv"));
        unsafe { (api.mpv_terminate_destroy)(handle) };
    }
}
