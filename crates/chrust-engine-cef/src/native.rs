//! Native window calls for page views: placing, showing, hiding and
//! destroying the child windows CEF creates.
//!
//! This is the only `unsafe` code in Chrust. Every call takes a window handle
//! that CEF or the windowing library gave us and that is still alive.

use cef::sys::cef_window_handle_t;
use chrust_engine::{EngineError, RawWindowHandle, Rect};

pub(crate) use imp::*;

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, SW_HIDE, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOZORDER, SetWindowPos, ShowWindowAsync,
    };

    fn hwnd(handle: cef_window_handle_t) -> HWND {
        handle.0.cast()
    }

    pub(crate) fn parent_handle(
        handle: RawWindowHandle,
    ) -> Result<cef_window_handle_t, EngineError> {
        match handle {
            RawWindowHandle::Win32(h) => Ok(cef::sys::HWND(h.hwnd.get() as *mut _)),
            other => Err(EngineError::UnsupportedWindow(format!("{other:?}"))),
        }
    }

    pub(crate) fn set_bounds(handle: cef_window_handle_t, r: Rect) {
        if handle.0.is_null() {
            return;
        }
        // SAFETY: `handle` is the live child window CEF created for a browser
        // we still hold; SetWindowPos only moves and sizes it. The window
        // belongs to CEF's UI thread, so the change is posted to that thread
        // (SWP_ASYNCWINDOWPOS) instead of waiting on it.
        unsafe {
            SetWindowPos(
                hwnd(handle),
                std::ptr::null_mut(),
                r.x,
                r.y,
                r.width.max(0),
                r.height.max(0),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
    }

    pub(crate) fn set_visible(handle: cef_window_handle_t, visible: bool) {
        if handle.0.is_null() {
            return;
        }
        // SAFETY: as in `set_bounds`.
        unsafe {
            ShowWindowAsync(
                hwnd(handle),
                if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
        }
    }

    pub(crate) fn destroy(handle: cef_window_handle_t) {
        if handle.0.is_null() {
            return;
        }
        // SAFETY: called from CEF's DoClose on CEF's UI thread, which created
        // the window, for a browser that is closing; CEF expects the host window
        // to be destroyed here.
        unsafe {
            DestroyWindow(hwnd(handle));
        }
    }

    pub(crate) fn focus_parent(parent: RawWindowHandle) {
        if let RawWindowHandle::Win32(h) = parent {
            // SAFETY: the parent is Chrust's own top-level window, alive for
            // the life of the engine, and we are on its UI thread.
            unsafe {
                SetFocus(h.hwnd.get() as HWND);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::os::raw::c_ulong;
    use x11_dl::xlib::{CurrentTime, Display, RevertToParent, Xlib};

    struct X {
        lib: Xlib,
        display: *mut Display,
    }

    thread_local! {
        // Page views are only touched from the UI thread, so one connection
        // per thread is enough.
        static X11: Option<X> = open();
    }

    fn open() -> Option<X> {
        let lib = Xlib::open().ok()?;
        // SAFETY: XOpenDisplay with a null name opens $DISPLAY; a null result
        // is handled below.
        let display = unsafe { (lib.XOpenDisplay)(std::ptr::null()) };
        (!display.is_null()).then_some(X { lib, display })
    }

    fn with_x(f: impl FnOnce(&Xlib, *mut Display)) {
        X11.with(|x| {
            if let Some(x) = x {
                f(&x.lib, x.display);
                // SAFETY: the display connection is open for the thread's life.
                unsafe {
                    (x.lib.XFlush)(x.display);
                }
            }
        });
    }

    pub(crate) fn parent_handle(
        handle: RawWindowHandle,
    ) -> Result<cef_window_handle_t, EngineError> {
        match handle {
            RawWindowHandle::Xlib(h) => Ok(h.window as c_ulong),
            RawWindowHandle::Xcb(h) => Ok(c_ulong::from(h.window.get())),
            other => Err(EngineError::UnsupportedWindow(format!(
                "{other:?}; Chromium page views need X11 (run Chrust under X11 or XWayland)"
            ))),
        }
    }

    pub(crate) fn set_bounds(window: cef_window_handle_t, r: Rect) {
        if window == 0 {
            return;
        }
        with_x(|lib, display| {
            // SAFETY: `window` is the live X window CEF created for a browser
            // we still hold.
            unsafe {
                (lib.XMoveResizeWindow)(
                    display,
                    window,
                    r.x,
                    r.y,
                    r.width.max(1).unsigned_abs(),
                    r.height.max(1).unsigned_abs(),
                );
            }
        });
    }

    pub(crate) fn set_visible(window: cef_window_handle_t, visible: bool) {
        if window == 0 {
            return;
        }
        with_x(|lib, display| {
            // SAFETY: as in `set_bounds`.
            unsafe {
                if visible {
                    (lib.XMapWindow)(display, window);
                } else {
                    (lib.XUnmapWindow)(display, window);
                }
            }
        });
    }

    pub(crate) fn destroy(window: cef_window_handle_t) {
        if window == 0 {
            return;
        }
        with_x(|lib, display| {
            // SAFETY: called from CEF's DoClose for a closing browser.
            unsafe {
                (lib.XDestroyWindow)(display, window);
            }
        });
    }

    pub(crate) fn focus_parent(parent: RawWindowHandle) {
        let Ok(window) = parent_handle(parent) else {
            return;
        };
        with_x(|lib, display| {
            // SAFETY: the parent is Chrust's own top-level window.
            unsafe {
                (lib.XSetInputFocus)(display, window, RevertToParent, CurrentTime);
            }
        });
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;

    pub(crate) fn parent_handle(
        handle: RawWindowHandle,
    ) -> Result<cef_window_handle_t, EngineError> {
        Err(EngineError::UnsupportedWindow(format!(
            "{handle:?}; macOS page views come after the Windows build"
        )))
    }

    pub(crate) fn set_bounds(_: cef_window_handle_t, _: Rect) {}
    pub(crate) fn set_visible(_: cef_window_handle_t, _: bool) {}
    pub(crate) fn destroy(_: cef_window_handle_t) {}
    pub(crate) fn focus_parent(_: RawWindowHandle) {}
}
