#![allow(non_snake_case, clippy::missing_safety_doc)]

mod mpv_thumb;

use mpv_thumb::{StreamRequest, ThumbBitmap};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc;
use windows_sys::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOINTERFACE,
    E_OUTOFMEMORY, E_POINTER, HMODULE, S_FALSE, S_OK,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, HBITMAP,
};
use windows_sys::Win32::System::Com::{
    CoTaskMemFree, STATFLAG_DEFAULT, STATSTG, STREAM_SEEK_SET,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows_sys::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows_sys::core::{GUID, HRESULT};

// Hitam Video Thumbnail Provider CLSID: {B7A4E319-5C82-4F6E-9D1A-3E8C72F4B601}
const CLSID_HITAM_THUMBNAIL_PROVIDER: GUID =
    GUID::from_u128(0xB7A4E319_5C82_4F6E_9D1A_3E8C72F4B601);

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);
const IID_ICLASSFACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_C000_000000000046);
const IID_IINITIALIZEWITHSTREAM: GUID = GUID::from_u128(0xB824B49D_22AC_4161_AC8A_9916E8FA3F7F);
const IID_IINITIALIZEWITHFILE: GUID = GUID::from_u128(0xB7D14566_0509_4CCE_A71F_0A554233BD9B);
const IID_ITHUMBNAILPROVIDER: GUID = GUID::from_u128(0xE357FCCD_A995_4576_B01F_234630154E96);

const WTSAT_RGB: i32 = 1;
const HRESULT_ALREADY_INITIALIZED: HRESULT = 0x800704DFu32 as i32;

static DLL_MODULE: AtomicIsize = AtomicIsize::new(0);
static SERVER_LOCKS: AtomicU32 = AtomicU32::new(0);
static LIVE_OBJECTS: AtomicU32 = AtomicU32::new(0);

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn dll_directory() -> Option<PathBuf> {
    let hmod = DLL_MODULE.load(Ordering::Acquire) as HMODULE;
    if hmod.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(hmod, buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 || (len as usize) >= buf.len() {
        return None;
    }
    let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
    path.parent().map(|p| p.to_path_buf())
}

// ============================================================================
// Raw COM IStream wrapper (only called on the apartment thread that owns it)
// ============================================================================
#[repr(C)]
struct IStreamVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    read: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> HRESULT,
    write: unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut u32) -> HRESULT,
    seek: unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> HRESULT,
    set_size: unsafe extern "system" fn(*mut c_void, u64) -> HRESULT,
    copy_to:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u64, *mut u64, *mut u64) -> HRESULT,
    commit: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    revert: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    lock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> HRESULT,
    unlock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> HRESULT,
    stat: unsafe extern "system" fn(*mut c_void, *mut STATSTG, u32) -> HRESULT,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct RawIStream {
    vtbl: *const IStreamVtbl,
}

struct ComStreamPtr(*mut RawIStream);

// Only accessed while synchronized on the COM apartment thread.
unsafe impl Send for ComStreamPtr {}

impl ComStreamPtr {
    unsafe fn from_borrowed(ptr: *mut c_void) -> Option<Self> {
        if ptr.is_null() {
            return None;
        }
        let s = ptr as *mut RawIStream;
        unsafe {
            ((*(*s).vtbl).add_ref)(ptr);
        }
        Some(Self(s))
    }

    unsafe fn read_chunk(&self, max_bytes: usize) -> Result<Vec<u8>, ()> {
        let mut buf = vec![0u8; max_bytes];
        let mut read: u32 = 0;
        let hr = unsafe {
            ((*(*self.0).vtbl).read)(
                self.0.cast(),
                buf.as_mut_ptr().cast(),
                max_bytes as u32,
                &mut read,
            )
        };
        if hr < 0 {
            return Err(());
        }
        buf.truncate(read as usize);
        Ok(buf)
    }

    unsafe fn seek_abs(&self, offset: i64) -> Result<i64, ()> {
        let mut new_pos: u64 = 0;
        let hr = unsafe {
            ((*(*self.0).vtbl).seek)(self.0.cast(), offset, STREAM_SEEK_SET, &mut new_pos)
        };
        if hr < 0 {
            return Err(());
        }
        Ok(new_pos as i64)
    }

    unsafe fn stat_size_and_name(&self) -> (Option<i64>, Option<String>) {
        let mut st: STATSTG = unsafe { std::mem::zeroed() };
        let hr = unsafe { ((*(*self.0).vtbl).stat)(self.0.cast(), &mut st, STATFLAG_DEFAULT as u32) };
        if hr < 0 {
            return (None, None);
        }
        let name = if !st.pwcsName.is_null() {
            let mut len = 0usize;
            unsafe {
                while *st.pwcsName.add(len) != 0 && len < 512 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(st.pwcsName, len);
                let s = String::from_utf16_lossy(slice);
                CoTaskMemFree(st.pwcsName.cast());
                Some(s)
            }
        } else {
            None
        };
        let size = i64::try_from(st.cbSize).ok();
        (size, name)
    }
}

impl Drop for ComStreamPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                ((*(*self.0).vtbl).release)(self.0.cast());
            }
            self.0 = std::ptr::null_mut();
        }
    }
}

// ============================================================================
// HitamThumbnailProvider COM Object
// ============================================================================
enum ThumbSource {
    Stream(ComStreamPtr),
    File(PathBuf),
}

#[repr(C)]
struct IInitializeWithStreamVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    initialize: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> HRESULT,
}

#[repr(C)]
struct IInitializeWithFileVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    initialize: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HRESULT,
}

#[repr(C)]
struct IThumbnailProviderVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_thumbnail:
        unsafe extern "system" fn(*mut c_void, u32, *mut HBITMAP, *mut i32) -> HRESULT,
}

#[repr(C)]
struct HitamThumbnailProvider {
    vtbl_stream: *const IInitializeWithStreamVtbl,
    vtbl_file: *const IInitializeWithFileVtbl,
    vtbl_thumb: *const IThumbnailProviderVtbl,
    ref_count: AtomicU32,
    source: Mutex<Option<ThumbSource>>,
}

static STREAM_VTBL: IInitializeWithStreamVtbl = IInitializeWithStreamVtbl {
    query_interface: stream_qi,
    add_ref: stream_add_ref,
    release: stream_release,
    initialize: stream_initialize,
};

static FILE_VTBL: IInitializeWithFileVtbl = IInitializeWithFileVtbl {
    query_interface: file_qi,
    add_ref: file_add_ref,
    release: file_release,
    initialize: file_initialize,
};

static THUMB_VTBL: IThumbnailProviderVtbl = IThumbnailProviderVtbl {
    query_interface: thumb_qi,
    add_ref: thumb_add_ref,
    release: thumb_release,
    get_thumbnail: thumb_get_thumbnail,
};

impl HitamThumbnailProvider {
    fn new_raw() -> *mut Self {
        LIVE_OBJECTS.fetch_add(1, Ordering::AcqRel);
        Box::into_raw(Box::new(Self {
            vtbl_stream: &STREAM_VTBL,
            vtbl_file: &FILE_VTBL,
            vtbl_thumb: &THUMB_VTBL,
            ref_count: AtomicU32::new(1),
            source: Mutex::new(None),
        }))
    }

    unsafe fn from_stream_iface(this: *mut c_void) -> *mut Self {
        this.cast()
    }

    unsafe fn from_file_iface(this: *mut c_void) -> *mut Self {
        let offset = std::mem::offset_of!(Self, vtbl_file);
        unsafe { (this as *mut u8).sub(offset).cast() }
    }

    unsafe fn from_thumb_iface(this: *mut c_void) -> *mut Self {
        let offset = std::mem::offset_of!(Self, vtbl_thumb);
        unsafe { (this as *mut u8).sub(offset).cast() }
    }

    unsafe fn query_interface(
        this: *mut Self,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        unsafe {
            *ppv = std::ptr::null_mut();
        }
        if riid.is_null() {
            return E_INVALIDARG;
        }
        let iid = unsafe { &*riid };
        let out_ptr: *mut c_void = if guid_eq(iid, &IID_IUNKNOWN)
            || guid_eq(iid, &IID_IINITIALIZEWITHSTREAM)
        {
            unsafe { (&raw mut (*this).vtbl_stream).cast() }
        } else if guid_eq(iid, &IID_IINITIALIZEWITHFILE) {
            unsafe { (&raw mut (*this).vtbl_file).cast() }
        } else if guid_eq(iid, &IID_ITHUMBNAILPROVIDER) {
            unsafe { (&raw mut (*this).vtbl_thumb).cast() }
        } else {
            return E_NOINTERFACE;
        };

        unsafe {
            (*this).ref_count.fetch_add(1, Ordering::Relaxed);
            *ppv = out_ptr;
        }
        S_OK
    }

    unsafe fn add_ref(this: *mut Self) -> u32 {
        unsafe { (*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe fn release(this: *mut Self) -> u32 {
        let prev = unsafe { (*this).ref_count.fetch_sub(1, Ordering::Release) };
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            unsafe {
                drop(Box::from_raw(this));
            }
            LIVE_OBJECTS.fetch_sub(1, Ordering::AcqRel);
            0
        } else {
            prev - 1
        }
    }
}

unsafe extern "system" fn stream_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HitamThumbnailProvider::query_interface(HitamThumbnailProvider::from_stream_iface(this), riid, ppv) }
}
unsafe extern "system" fn stream_add_ref(this: *mut c_void) -> u32 {
    unsafe { HitamThumbnailProvider::add_ref(HitamThumbnailProvider::from_stream_iface(this)) }
}
unsafe extern "system" fn stream_release(this: *mut c_void) -> u32 {
    unsafe { HitamThumbnailProvider::release(HitamThumbnailProvider::from_stream_iface(this)) }
}
unsafe extern "system" fn stream_initialize(
    this: *mut c_void,
    pstream: *mut c_void,
    _grf_mode: u32,
) -> HRESULT {
    let obj = unsafe { &*HitamThumbnailProvider::from_stream_iface(this) };
    let Ok(mut slot) = obj.source.lock() else {
        return E_FAIL;
    };
    if slot.is_some() {
        return HRESULT_ALREADY_INITIALIZED;
    }
    let Some(com_stream) = (unsafe { ComStreamPtr::from_borrowed(pstream) }) else {
        return E_INVALIDARG;
    };
    *slot = Some(ThumbSource::Stream(com_stream));
    S_OK
}

unsafe extern "system" fn file_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HitamThumbnailProvider::query_interface(HitamThumbnailProvider::from_file_iface(this), riid, ppv) }
}
unsafe extern "system" fn file_add_ref(this: *mut c_void) -> u32 {
    unsafe { HitamThumbnailProvider::add_ref(HitamThumbnailProvider::from_file_iface(this)) }
}
unsafe extern "system" fn file_release(this: *mut c_void) -> u32 {
    unsafe { HitamThumbnailProvider::release(HitamThumbnailProvider::from_file_iface(this)) }
}
unsafe extern "system" fn file_initialize(
    this: *mut c_void,
    psz_file_path: *const u16,
    _grf_mode: u32,
) -> HRESULT {
    if psz_file_path.is_null() {
        return E_INVALIDARG;
    }
    let obj = unsafe { &*HitamThumbnailProvider::from_file_iface(this) };
    let Ok(mut slot) = obj.source.lock() else {
        return E_FAIL;
    };
    if slot.is_some() {
        return HRESULT_ALREADY_INITIALIZED;
    }
    let mut len = 0usize;
    unsafe {
        while *psz_file_path.add(len) != 0 && len < 32768 {
            len += 1;
        }
    }
    let path = PathBuf::from(String::from_utf16_lossy(unsafe {
        std::slice::from_raw_parts(psz_file_path, len)
    }));
    *slot = Some(ThumbSource::File(path));
    S_OK
}

unsafe extern "system" fn thumb_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    unsafe { HitamThumbnailProvider::query_interface(HitamThumbnailProvider::from_thumb_iface(this), riid, ppv) }
}
unsafe extern "system" fn thumb_add_ref(this: *mut c_void) -> u32 {
    unsafe { HitamThumbnailProvider::add_ref(HitamThumbnailProvider::from_thumb_iface(this)) }
}
unsafe extern "system" fn thumb_release(this: *mut c_void) -> u32 {
    unsafe { HitamThumbnailProvider::release(HitamThumbnailProvider::from_thumb_iface(this)) }
}

unsafe extern "system" fn thumb_get_thumbnail(
    this: *mut c_void,
    cx: u32,
    phbmp: *mut HBITMAP,
    pdw_alpha: *mut i32,
) -> HRESULT {
    if phbmp.is_null() || pdw_alpha.is_null() {
        return E_POINTER;
    }
    unsafe {
        *phbmp = std::ptr::null_mut();
        *pdw_alpha = WTSAT_RGB;
    }

    let obj = unsafe { &*HitamThumbnailProvider::from_thumb_iface(this) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let guard = obj.source.lock().ok()?;
        let source = guard.as_ref()?;
        let dir = dll_directory();

        let thumb: ThumbBitmap = match source {
            ThumbSource::File(path) => mpv_thumb::extract_from_path(dir.as_deref(), path, cx).ok()?,
            ThumbSource::Stream(com_stream) => {
                let (cached_size, name_hint) = unsafe { com_stream.stat_size_and_name() };
                let _ = unsafe { com_stream.seek_abs(0) };

                let (tx, rx) = mpsc::channel::<StreamRequest>();
                let worker = std::thread::spawn(move || {
                    mpv_thumb::extract_from_stream_bridge(
                        dir.as_deref(),
                        name_hint.as_deref(),
                        tx,
                        cx,
                    )
                });

                // Pump all IStream calls strictly on this COM apartment thread
                while let Ok(req) = rx.recv() {
                    match req {
                        StreamRequest::Read { max_bytes, reply } => {
                            let res = unsafe { com_stream.read_chunk(max_bytes) };
                            let _ = reply.send(res);
                        }
                        StreamRequest::Seek { offset, reply } => {
                            let res = unsafe { com_stream.seek_abs(offset) };
                            let _ = reply.send(res);
                        }
                        StreamRequest::Size { reply } => {
                            let _ = reply.send(cached_size);
                        }
                        StreamRequest::Done => break,
                    }
                }

                worker.join().ok()?.ok()?
            }
        };

        create_hbitmap_from_bgra(&thumb)
    }));

    match result {
        Ok(Some(hbmp)) => {
            unsafe {
                *phbmp = hbmp;
                *pdw_alpha = WTSAT_RGB;
            }
            S_OK
        }
        _ => E_FAIL,
    }
}

fn create_hbitmap_from_bgra(thumb: &ThumbBitmap) -> Option<HBITMAP> {
    if thumb.width == 0 || thumb.height == 0 {
        return None;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: thumb.width as i32,
            biHeight: -(thumb.height as i32), // top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [unsafe { std::mem::zeroed() }],
    };

    let mut bits: *mut c_void = std::ptr::null_mut();
    let hbmp = unsafe {
        CreateDIBSection(
            std::ptr::null_mut(),
            &bmi,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        )
    };
    if hbmp.is_null() || bits.is_null() {
        return None;
    }
    let expected = (thumb.width as usize) * (thumb.height as usize) * 4;
    if thumb.bgra.len() < expected {
        return None;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(thumb.bgra.as_ptr(), bits.cast::<u8>(), expected);
    }
    Some(hbmp)
}

// ============================================================================
// IClassFactory Singleton
// ============================================================================
#[repr(C)]
struct IClassFactoryVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    create_instance: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
    lock_server: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
}

#[repr(C)]
struct StaticClassFactory {
    vtbl: *const IClassFactoryVtbl,
}

unsafe impl Sync for StaticClassFactory {}

static CLASS_FACTORY_VTBL: IClassFactoryVtbl = IClassFactoryVtbl {
    query_interface: cf_qi,
    add_ref: cf_add_ref,
    release: cf_release,
    create_instance: cf_create_instance,
    lock_server: cf_lock_server,
};

static CLASS_FACTORY: StaticClassFactory = StaticClassFactory {
    vtbl: &CLASS_FACTORY_VTBL,
};

unsafe extern "system" fn cf_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
    }
    if riid.is_null() {
        return E_INVALIDARG;
    }
    let iid = unsafe { &*riid };
    if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_ICLASSFACTORY) {
        unsafe {
            *ppv = this;
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn cf_add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn cf_release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn cf_create_instance(
    _this: *mut c_void,
    punk_outer: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
    }
    if !punk_outer.is_null() {
        return CLASS_E_NOAGGREGATION;
    }
    let obj = HitamThumbnailProvider::new_raw();
    if obj.is_null() {
        return E_OUTOFMEMORY;
    }
    let hr = unsafe { HitamThumbnailProvider::query_interface(obj, riid, ppv) };
    unsafe {
        HitamThumbnailProvider::release(obj);
    }
    hr
}

unsafe extern "system" fn cf_lock_server(_this: *mut c_void, lock: i32) -> HRESULT {
    if lock != 0 {
        SERVER_LOCKS.fetch_add(1, Ordering::AcqRel);
    } else {
        SERVER_LOCKS.fetch_sub(1, Ordering::AcqRel);
    }
    S_OK
}

// ============================================================================
// Standard COM DLL Entry Points
// ============================================================================
#[unsafe(no_mangle)]
pub extern "system" fn DllMain(hinst_dll: HMODULE, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == DLL_PROCESS_ATTACH {
        DLL_MODULE.store(hinst_dll as isize, Ordering::Release);
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
    }
    if rclsid.is_null() || riid.is_null() {
        return E_INVALIDARG;
    }
    let clsid = unsafe { &*rclsid };
    if !guid_eq(clsid, &CLSID_HITAM_THUMBNAIL_PROVIDER) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    unsafe { cf_qi((&raw const CLASS_FACTORY as *mut StaticClassFactory).cast(), riid, ppv) }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if LIVE_OBJECTS.load(Ordering::Acquire) == 0 && SERVER_LOCKS.load(Ordering::Acquire) == 0 {
        // Keep the DLL resident while libmpv is loaded in this surrogate process so
        // libmpv's worker threads are never torn down mid-process; dllhost.exe exits
        // cleanly on its own idle timeout.
        S_FALSE
    } else {
        S_FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dll_get_class_object_validates_clsid_and_creates_provider() {
        let bad_clsid = GUID::from_u128(0x11111111_2222_3333_4444_555555555555);
        let mut out: *mut c_void = std::ptr::null_mut();
        let hr_bad = unsafe { DllGetClassObject(&bad_clsid, &IID_ICLASSFACTORY, &mut out) };
        assert_eq!(hr_bad, CLASS_E_CLASSNOTAVAILABLE);
        assert!(out.is_null());

        let hr_ok = unsafe {
            DllGetClassObject(&CLSID_HITAM_THUMBNAIL_PROVIDER, &IID_ICLASSFACTORY, &mut out)
        };
        assert_eq!(hr_ok, S_OK);
        assert!(!out.is_null());

        // Create instance requesting IInitializeWithStream, then QI for IThumbnailProvider
        let mut init_stream: *mut c_void = std::ptr::null_mut();
        let hr_create = unsafe {
            cf_create_instance(out, std::ptr::null_mut(), &IID_IINITIALIZEWITHSTREAM, &mut init_stream)
        };
        assert_eq!(hr_create, S_OK);
        assert!(!init_stream.is_null());

        let mut thumb_iface: *mut c_void = std::ptr::null_mut();
        let hr_qi = unsafe { stream_qi(init_stream, &IID_ITHUMBNAILPROVIDER, &mut thumb_iface) };
        assert_eq!(hr_qi, S_OK);
        assert!(!thumb_iface.is_null());

        unsafe {
            assert_eq!(thumb_release(thumb_iface), 1);
            assert_eq!(stream_release(init_stream), 0);
        }
        assert_eq!(LIVE_OBJECTS.load(Ordering::Acquire), 0);
    }

    #[test]
    fn create_hbitmap_produces_valid_handle() {
        let thumb = ThumbBitmap {
            width: 32,
            height: 18,
            bgra: vec![0xFF; 32 * 18 * 4],
        };
        let hbmp = create_hbitmap_from_bgra(&thumb).expect("CreateDIBSection failed");
        assert!(!hbmp.is_null());
        unsafe {
            windows_sys::Win32::Graphics::Gdi::DeleteObject(hbmp);
        }
    }
}

