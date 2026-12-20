//! Win32 child windows. Each one is created, used and destroyed on the
//! shell's UI thread, which also runs their window procedure, so their
//! input queues live in thread-local storage.

use std::cell::RefCell;
use std::collections::HashMap;
use std::num::NonZeroIsize;
use std::sync::Once;

use chrust_engine::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle,
    RawWindowHandle, Win32WindowHandle, WindowHandle, WindowsDisplayHandle,
};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{ScreenToClient, ValidateRect};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_OWNDC, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, IDC_ARROW,
    LoadCursorW, MA_ACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetWindowPos, ShowWindow, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETFOCUS, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP, WNDCLASSW,
    WS_CHILD, WS_CLIPSIBLINGS,
};

use crate::{Button, Input, InputWaker, Mods, Rect};

const CLASS_NAME: &[u16] = &[
    b'C' as u16,
    b'h' as u16,
    b'r' as u16,
    b'u' as u16,
    b's' as u16,
    b't' as u16,
    b'P' as u16,
    b'a' as u16,
    b'g' as u16,
    b'e' as u16,
    0,
];
/// Pixels per wheel notch, as browsers scroll.
const WHEEL_PIXELS_PER_NOTCH: f32 = 100.0;

struct Queue {
    input: Vec<Input>,
    waker: InputWaker,
    /// High surrogate of a character that arrives as two WM_CHARs.
    pending_surrogate: Option<u16>,
    mouse_tracked: bool,
}

thread_local! {
    static QUEUES: RefCell<HashMap<isize, Queue>> = RefCell::new(HashMap::new());
}

/// A child window of the browser window.
#[derive(Debug)]
pub struct ChildWindow {
    hwnd: HWND,
}

impl ChildWindow {
    pub fn new(parent: RawWindowHandle, bounds: Rect, waker: InputWaker) -> Result<Self, String> {
        let RawWindowHandle::Win32(parent) = parent else {
            return Err(format!("unsupported parent window {parent:?}"));
        };
        register_class();
        // SAFETY: the class is registered, `parent` is the shell's live
        // top-level window, and every pointer argument is valid or null.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                CLASS_NAME.as_ptr(),
                std::ptr::null(),
                WS_CHILD | WS_CLIPSIBLINGS,
                bounds.x,
                bounds.y,
                bounds.width.max(1),
                bounds.height.max(1),
                parent.hwnd.get() as HWND,
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(format!(
                "could not create a page window: {}",
                std::io::Error::last_os_error()
            ));
        }
        QUEUES.with_borrow_mut(|q| {
            q.insert(
                hwnd as isize,
                Queue {
                    input: Vec::new(),
                    waker,
                    pending_surrogate: None,
                    mouse_tracked: false,
                },
            )
        });
        let window = Self { hwnd };
        window.set_visible(true);
        Ok(window)
    }

    pub fn raw_window_handle(&self) -> RawWindowHandle {
        let hwnd = NonZeroIsize::new(self.hwnd as isize).expect("window handle is not null");
        RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))
    }

    pub fn raw_display_handle(&self) -> RawDisplayHandle {
        RawDisplayHandle::Windows(WindowsDisplayHandle::new())
    }

    /// Inner size in pixels, at least 1×1.
    pub fn size(&self) -> (u32, u32) {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `self.hwnd` is alive until drop; `r` is a valid out pointer.
        unsafe { GetClientRect(self.hwnd, &mut r) };
        (
            (r.right - r.left).max(1).unsigned_abs(),
            (r.bottom - r.top).max(1).unsigned_abs(),
        )
    }

    /// Physical pixels per logical pixel for the monitor the window is on.
    pub fn scale_factor(&self) -> f32 {
        // SAFETY: `self.hwnd` is alive until drop.
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
    }

    pub fn set_bounds(&self, r: Rect) {
        // SAFETY: `self.hwnd` is alive and owned by this thread.
        unsafe {
            SetWindowPos(
                self.hwnd,
                std::ptr::null_mut(),
                r.x,
                r.y,
                r.width.max(1),
                r.height.max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_visible(&self, visible: bool) {
        let cmd = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
        // SAFETY: `self.hwnd` is alive and owned by this thread.
        unsafe { ShowWindow(self.hwnd, cmd) };
    }

    pub fn focus(&self) {
        // SAFETY: `self.hwnd` is alive and owned by this thread.
        unsafe { SetFocus(self.hwnd) };
    }

    /// Input received since the last call, oldest first.
    pub fn take_input(&self) -> Vec<Input> {
        QUEUES.with_borrow_mut(|q| {
            q.get_mut(&(self.hwnd as isize))
                .map(|queue| std::mem::take(&mut queue.input))
                .unwrap_or_default()
        })
    }
}

impl HasWindowHandle for ChildWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the window lives as long as `self`, which the returned
        // handle borrows.
        Ok(unsafe { WindowHandle::borrow_raw(self.raw_window_handle()) })
    }
}

impl HasDisplayHandle for ChildWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

impl Drop for ChildWindow {
    fn drop(&mut self) {
        QUEUES.with_borrow_mut(|q| q.remove(&(self.hwnd as isize)));
        // SAFETY: we created this window on this thread and destroy it once.
        unsafe { DestroyWindow(self.hwnd) };
    }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: all pointers are valid for the call; the class name is a
        // static null-terminated UTF-16 string.
        unsafe {
            let class = WNDCLASSW {
                style: CS_OWNDC,
                lpfnWndProc: Some(window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: GetModuleHandleW(std::ptr::null()),
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: CLASS_NAME.as_ptr(),
            };
            RegisterClassW(&class);
        }
    });
}

fn mods() -> Mods {
    // SAFETY: GetKeyState only reads the calling thread's keyboard state.
    let down = |vk: u16| unsafe { GetKeyState(i32::from(vk)) } < 0;
    Mods {
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        meta: down(VK_LWIN) || down(VK_RWIN),
    }
}

fn point(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam & 0xFFFF) as u16 as i16;
    let y = ((lparam >> 16) & 0xFFFF) as u16 as i16;
    (f32::from(x), f32::from(y))
}

/// Turns a window message into input, or `None` for messages left to
/// Windows. Pure apart from reading modifier keys, so it is easy to follow.
fn translate(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Input> {
    let button = |b: Button, down: bool| {
        let (x, y) = point(lparam);
        Some(Input::MouseButton {
            button: b,
            down,
            x,
            y,
        })
    };
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = point(lparam);
            Some(Input::MouseMove { x, y })
        }
        WM_MOUSELEAVE => Some(Input::MouseLeft),
        WM_LBUTTONDOWN => button(Button::Left, true),
        WM_LBUTTONUP => button(Button::Left, false),
        WM_MBUTTONDOWN => button(Button::Middle, true),
        WM_MBUTTONUP => button(Button::Middle, false),
        WM_RBUTTONDOWN => button(Button::Right, true),
        WM_RBUTTONUP => button(Button::Right, false),
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            let which = if (wparam >> 16) & 0xFFFF == 1 {
                Button::Back
            } else {
                Button::Forward
            };
            button(which, msg == WM_XBUTTONDOWN)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let notches = f32::from(((wparam >> 16) & 0xFFFF) as u16 as i16) / 120.0;
            // Wheel messages carry screen coordinates.
            let (sx, sy) = point(lparam);
            let mut p = POINT {
                x: sx as i32,
                y: sy as i32,
            };
            // SAFETY: `hwnd` is the live window receiving this message.
            unsafe { ScreenToClient(hwnd, &mut p) };
            let (dx, dy) = if msg == WM_MOUSEWHEEL {
                (0.0, -notches * WHEEL_PIXELS_PER_NOTCH)
            } else {
                (notches * WHEEL_PIXELS_PER_NOTCH, 0.0)
            };
            Some(Input::Wheel {
                dx,
                dy,
                x: p.x as f32,
                y: p.y as f32,
            })
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => Some(Input::Key {
            vk: (wparam & 0xFFFF) as i32,
            down: msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN,
            repeat: lparam & (1 << 30) != 0 && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN),
            mods: mods(),
        }),
        WM_SETFOCUS => Some(Input::Focus(true)),
        WM_KILLFOCUS => Some(Input::Focus(false)),
        WM_PAINT | WM_SIZE => Some(Input::Repaint),
        _ => None,
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Clicking a page gives it keyboard focus, like any text field.
    if msg == WM_MOUSEACTIVATE {
        // SAFETY: `hwnd` is the live window receiving this message.
        unsafe { SetFocus(hwnd) };
        return MA_ACTIVATE as LRESULT;
    }
    if msg == WM_ERASEBKGND {
        return 1; // the engine paints every pixel; erasing would flicker
    }
    match msg {
        // Keep receiving mouse-up when the pointer leaves mid-drag.
        WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN => {
            // SAFETY: `hwnd` is live and belongs to this thread.
            unsafe { SetCapture(hwnd) };
        }
        WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => {
            // SAFETY: releasing capture has no preconditions.
            unsafe { ReleaseCapture() };
        }
        _ => {}
    }

    let input = if msg == WM_CHAR {
        char_input(hwnd, wparam)
    } else {
        translate(hwnd, msg, wparam, lparam)
    };
    let mut track = false;
    if let Some(input) = input {
        QUEUES.with_borrow_mut(|q| {
            if let Some(queue) = q.get_mut(&(hwnd as isize)) {
                if matches!(input, Input::MouseMove { .. }) && !queue.mouse_tracked {
                    queue.mouse_tracked = true;
                    track = true;
                }
                if matches!(input, Input::MouseLeft) {
                    queue.mouse_tracked = false;
                }
                queue.input.push(input);
                (queue.waker)();
            }
        });
    }
    if track {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `tme` is a valid, fully initialised struct for this call.
        unsafe { TrackMouseEvent(&mut tme) };
    }
    if msg == WM_PAINT {
        // The engine repaints on its own schedule; mark the area as drawn.
        // SAFETY: `hwnd` is live; a null rect validates the whole window.
        unsafe { ValidateRect(hwnd, std::ptr::null()) };
        return 0;
    }
    // Alt+key and F10 still reach Windows, so Alt+F4 and system menus work.
    // SAFETY: forwarding the message unchanged to the default procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// WM_CHAR carries UTF-16 units; characters outside the BMP arrive as two.
fn char_input(hwnd: HWND, wparam: WPARAM) -> Option<Input> {
    let unit = (wparam & 0xFFFF) as u16;
    let mods = mods();
    QUEUES.with_borrow_mut(|q| {
        let queue = q.get_mut(&(hwnd as isize))?;
        let text = if (0xD800..0xDC00).contains(&unit) {
            queue.pending_surrogate = Some(unit);
            return None;
        } else if let Some(high) = queue.pending_surrogate.take() {
            char::decode_utf16([high, unit]).next()?.ok()?
        } else {
            char::from_u32(u32::from(unit))?
        };
        // Control characters (Enter, Backspace, Ctrl+letter) come as keys.
        (!text.is_control()).then_some(Input::Char { ch: text, mods })
    })
}
