//! A native child window inside the browser window, for engines that draw
//! into a window they are handed (Servo) rather than creating their own
//! (Chromium). The window collects its own mouse and keyboard input, which
//! the engine reads with [`ChildWindow::take_input`] and passes to the page.
//!
//! Windows only for now; elsewhere [`ChildWindow::new`] returns an error.

use std::sync::Arc;

#[cfg(not(target_os = "windows"))]
use chrust_engine::RawWindowHandle;
use chrust_engine::Rect;

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

/// Modifier keys held during an input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

/// Input that arrived at a child window, in window pixels.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    MouseMove {
        x: f32,
        y: f32,
    },
    MouseButton {
        button: Button,
        down: bool,
        x: f32,
        y: f32,
    },
    /// Wheel motion in pixels; positive `dy` scrolls the page down.
    Wheel {
        dx: f32,
        dy: f32,
        x: f32,
        y: f32,
    },
    MouseLeft,
    /// A key went down or up. `vk` is the Windows virtual-key code.
    Key {
        vk: i32,
        down: bool,
        repeat: bool,
        mods: Mods,
    },
    /// A character typed, after keyboard layout and dead keys.
    Char {
        ch: char,
        mods: Mods,
    },
    Focus(bool),
    /// The window needs redrawing (uncovered, resized).
    Repaint,
}

/// Called whenever input arrives, so the shell pumps the engine.
pub type InputWaker = Arc<dyn Fn() + Send + Sync>;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::ChildWindow;

#[cfg(not(target_os = "windows"))]
mod other {
    use super::*;

    /// Not available on this platform.
    #[derive(Debug)]
    pub struct ChildWindow(());

    impl ChildWindow {
        pub fn new(_: RawWindowHandle, _: Rect, _: InputWaker) -> Result<Self, String> {
            Err("native page windows are only available on Windows for now".into())
        }
        pub fn set_bounds(&self, _: Rect) {}
        pub fn set_visible(&self, _: bool) {}
        pub fn focus(&self) {}
        pub fn take_input(&self) -> Vec<Input> {
            Vec::new()
        }
        pub fn size(&self) -> (u32, u32) {
            (1, 1)
        }
        pub fn scale_factor(&self) -> f32 {
            1.0
        }
        pub fn raw_window_handle(&self) -> RawWindowHandle {
            unreachable!("ChildWindow cannot be created on this platform")
        }
        pub fn raw_display_handle(&self) -> chrust_engine::raw_window_handle::RawDisplayHandle {
            unreachable!("ChildWindow cannot be created on this platform")
        }
    }

    use chrust_engine::raw_window_handle::{
        DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
    };

    impl HasWindowHandle for ChildWindow {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }

    impl HasDisplayHandle for ChildWindow {
        fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }
}
#[cfg(not(target_os = "windows"))]
pub use other::ChildWindow;
