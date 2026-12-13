//! macOS only: receive files from Finder (double-click, "Open With", drop on the Dock icon).

use eframe::egui;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::NSApplication;
use objc2_foundation::{NSArray, NSURL};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

/// Called when the app is created, so files sent later wake the UI.
pub fn set_context(ctx: &egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
}

pub fn take_opened_files() -> Vec<PathBuf> {
    std::mem::take(&mut *OPENED.lock().unwrap_or_else(|e| e.into_inner()))
}

unsafe extern "C-unwind" fn open_urls(
    _this: *mut AnyObject,
    _cmd: Sel,
    _app: *mut NSApplication,
    urls: *mut NSArray<NSURL>,
) {
    let Some(urls) = (unsafe { urls.as_ref() }) else {
        return;
    };
    let paths = urls
        .iter()
        .filter_map(|url| url.path())
        .map(|p| PathBuf::from(p.to_string()));
    OPENED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend(paths);
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
}

/// winit installs its own delegate without `application:openURLs:`; the method is added
/// to its class, so the rest of winit's behaviour stays the same.
fn install_open_handler() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(delegate) = app.delegate() else {
        return;
    };
    let object: &AnyObject = delegate.as_ref();
    let class: *const AnyClass = object.class();
    unsafe {
        let handler: unsafe extern "C-unwind" fn(
            *mut AnyObject,
            Sel,
            *mut NSApplication,
            *mut NSArray<NSURL>,
        ) = open_urls;
        objc2::ffi::class_addMethod(
            class.cast_mut(),
            sel!(application:openURLs:),
            std::mem::transmute::<_, Imp>(handler),
            c"v@:@@".as_ptr(),
        );
    }
    // Set it again so AppKit notices the new method
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
}

/// Like `eframe::run_native`, but the event loop is created here so the delegate
/// can be completed before macOS sends the opening file.
pub fn run(options: eframe::NativeOptions, creator: eframe::AppCreator<'_>) -> eframe::Result {
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event().build()?;
    install_open_handler();
    let mut app = eframe::create_native("Hitam", options, creator, &event_loop);
    event_loop.run_app(&mut app)?;
    Ok(())
}
