//! Files handed to the app by Finder: double-clicking an image, "Open With",
//! or dropping onto the Dock icon.
//!
//! macOS delivers these as an `application:openURLs:` message to the app
//! delegate rather than as command-line arguments. winit owns the delegate and
//! doesn't implement that method, so we add it to winit's delegate class at
//! runtime and queue the paths for the viewer to pick up on its next frame.

use std::ffi::{CStr, OsStr, c_char, c_void};
use std::mem::transmute;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use eframe::egui;

type Id = *mut c_void;
type Sel = *const c_void;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn object_getClass(object: Id) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn class_addMethod(class: Id, name: Sel, imp: *const c_void, types: *const c_char) -> u8;
    fn objc_msgSend();
}

static PENDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static WAKER: OnceLock<egui::Context> = OnceLock::new();

/// Start accepting files from Finder. Call once on the main thread, after the
/// winit event loop has been created and before it starts running.
pub fn install() {
    // SAFETY: plain Objective-C messaging on the main thread. Each `objc_msgSend`
    // is cast to the exact signature of the method it calls, and the method we
    // add matches its declared type encoding (`v@:@@`).
    unsafe {
        let send: unsafe extern "C" fn(Id, Sel) -> Id = transmute(objc_msgSend as *const c_void);
        let set: unsafe extern "C" fn(Id, Sel, Id) = transmute(objc_msgSend as *const c_void);

        let app = send(
            objc_getClass(c"NSApplication".as_ptr()),
            sel_registerName(c"sharedApplication".as_ptr()),
        );
        let delegate = send(app, sel_registerName(c"delegate".as_ptr()));
        if delegate.is_null() {
            return;
        }
        class_addMethod(
            object_getClass(delegate),
            sel_registerName(c"application:openURLs:".as_ptr()),
            open_urls as *const c_void,
            c"v@:@@".as_ptr(),
        );
        // Re-assign the delegate so AppKit notices the new method.
        set(app, sel_registerName(c"setDelegate:".as_ptr()), delegate);
    }
}

/// Repaint this context whenever Finder sends a file.
pub fn set_waker(ctx: egui::Context) {
    let _ = WAKER.set(ctx);
}

/// The most recent path Finder asked us to open, if any.
pub fn take() -> Option<PathBuf> {
    PENDING.lock().ok()?.drain(..).next_back()
}

/// `-[NSApplicationDelegate application:openURLs:]`
extern "C" fn open_urls(_this: Id, _cmd: Sel, _app: Id, urls: Id) {
    let mut paths = Vec::new();
    // SAFETY: `urls` is the `NSArray<NSURL *>` AppKit passes to this method; the
    // casts match `-count`, `-objectAtIndex:` and `-fileSystemRepresentation`.
    unsafe {
        let count: unsafe extern "C" fn(Id, Sel) -> usize =
            transmute(objc_msgSend as *const c_void);
        let at: unsafe extern "C" fn(Id, Sel, usize) -> Id =
            transmute(objc_msgSend as *const c_void);
        let fs_path: unsafe extern "C" fn(Id, Sel) -> *const c_char =
            transmute(objc_msgSend as *const c_void);

        for i in 0..count(urls, sel_registerName(c"count".as_ptr())) {
            let url = at(urls, sel_registerName(c"objectAtIndex:".as_ptr()), i);
            let path = fs_path(url, sel_registerName(c"fileSystemRepresentation".as_ptr()));
            if !path.is_null() {
                paths.push(PathBuf::from(OsStr::from_bytes(
                    CStr::from_ptr(path).to_bytes(),
                )));
            }
        }
    }

    if let Ok(mut pending) = PENDING.lock() {
        pending.extend(paths);
    }
    if let Some(ctx) = WAKER.get() {
        ctx.request_repaint();
    }
}
