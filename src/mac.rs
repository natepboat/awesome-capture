//! What macOS needs beyond the cross-platform libraries: its permissions, the
//! mouse without one, and a window that follows the user between desktops.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

type Object = *mut c_void;

#[repr(C)]
struct Point {
    x: f64,
    y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGEventCreate(source: *const c_void) -> *const c_void;
    fn CGEventGetLocation(event: *const c_void) -> Point;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
}

#[link(name = "objc")]
unsafe extern "C" {
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_getClass(name: *const c_char) -> Object;
    fn objc_msgSend();
}

/// Whether macOS lets the app see other windows. If not, asks the user, which
/// macOS does only once for each app.
pub fn may_see_screen() -> bool {
    // SAFETY: neither function takes anything.
    unsafe { CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() }
}

/// Where the mouse is, in screen units.
pub fn mouse_position() -> Option<(i32, i32)> {
    // SAFETY: an event without a source is allowed. It is released once, and
    // only used before that.
    unsafe {
        let event = CGEventCreate(ptr::null());
        if event.is_null() {
            return None;
        }
        let Point { x, y } = CGEventGetLocation(event);
        CFRelease(event);
        Some((x as i32, y as i32))
    }
}

/// Opens a page of System Settings under Privacy & Security.
pub fn open_settings(page: &str) {
    let address = format!("x-apple.systempreferences:com.apple.preference.security?{page}");
    let _ = std::process::Command::new("/usr/bin/open")
        .arg(address)
        .spawn();
}

/// Shows the window on every desktop, also above apps in full screen, or only on
/// the one it is opened on. Must be called on the main thread.
pub fn show_on_every_desktop(window: &impl HasWindowHandle, every: bool) {
    // NSWindowCollectionBehavior
    const CAN_JOIN_ALL_SPACES: usize = 1 << 0;
    const MOVE_TO_ACTIVE_SPACE: usize = 1 << 1;
    const FULL_SCREEN_AUXILIARY: usize = 1 << 8;
    const FULL_SCREEN_NONE: usize = 1 << 9;
    // NSApplicationActivationPolicy
    const REGULAR: isize = 0;
    const ACCESSORY: isize = 1;

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let (behavior, policy) = if every {
        // Above an app in full screen, macOS shows only windows of apps that
        // have no icon in the Dock.
        (CAN_JOIN_ALL_SPACES | FULL_SCREEN_AUXILIARY, ACCESSORY)
    } else {
        // Without full screen, whose slow end would undo the changes a capture
        // makes to the window. The green button enlarges the window instead.
        (MOVE_TO_ACTIVE_SPACE | FULL_SCREEN_NONE, REGULAR)
    };
    // SAFETY: the view is alive while its handle is borrowed, the app lives as
    // long as the process, and all messages are sent with the types AppKit
    // declares for them.
    unsafe {
        let get: unsafe extern "C" fn(Object, *const c_void) -> Object =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let set: unsafe extern "C" fn(Object, *const c_void, usize) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let allow: unsafe extern "C" fn(Object, *const c_void, bool) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let change: unsafe extern "C" fn(Object, *const c_void, isize) -> bool =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let window = get(handle.ns_view.as_ptr(), selector(c"window"));
        let app = get(
            objc_getClass(c"NSApplication".as_ptr()),
            selector(c"sharedApplication"),
        );
        if window.is_null() || app.is_null() {
            return;
        }
        // Leaving the Dock would hide the window as well.
        allow(window, selector(c"setCanHide:"), !every);
        // Before the behavior: what the window may do depends on the kind of
        // app it belongs to at that time.
        change(app, selector(c"setActivationPolicy:"), policy);
        set(window, selector(c"setCollectionBehavior:"), behavior);
    }
}

fn selector(name: &CStr) -> *const c_void {
    // SAFETY: the name ends in a zero and is copied.
    unsafe { sel_registerName(name.as_ptr()) }
}
