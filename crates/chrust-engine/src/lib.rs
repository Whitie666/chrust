//! The contract between the Chrust shell and a page engine.
//!
//! The shell owns the window, the tab model and every policy decision
//! (which tab lives, sleeps or dies). An engine only knows how to show web
//! content in rectangles of that window and reports back what happened.
//!
//! Every engine (Chromium through CEF today, Servo later, the stub engine in
//! tests) implements [`Engine`]. Nothing in the shell may depend on a
//! specific engine crate, so swapping engines is a one-line change at startup.

mod keys;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub use keys::{Key, KeyChord, key_from_windows_vk};
pub use raw_window_handle::{self, RawWindowHandle};

/// Identifies one page view (one tab's content) inside an engine.
///
/// Ids are assigned by the engine and never reused within a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewId(pub u64);

/// A rectangle in physical pixels, relative to the top-left corner of the
/// parent window's client area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }
}

/// The native window that page views are placed in.
#[derive(Debug, Clone, Copy)]
pub struct ParentWindow {
    pub handle: RawWindowHandle,
}

/// Wakes the shell's event loop from any thread, so it calls
/// [`Engine::pump`] soon.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Settings shared by every engine.
#[derive(Clone)]
pub struct EngineConfig {
    /// Root folder for this profile's engine data (cookies, cache, storage).
    pub profile_dir: PathBuf,
    /// Called whenever the engine wants [`Engine::pump`] to run.
    pub waker: Waker,
    /// Port for remote DevTools debugging; `None` disables it.
    pub remote_debugging_port: Option<u16>,
    /// Locale such as `en-US`; `None` uses the system locale.
    pub locale: Option<String>,
    /// Most page (renderer) processes the engine may start; `None` lets the
    /// engine decide. Lower saves memory, but more tabs share a process, so
    /// one busy page can slow the others down.
    pub renderer_process_limit: Option<u32>,
    /// Trade some speed for much less memory: smaller caches and a
    /// size-optimised JavaScript engine.
    pub low_memory: bool,
}

impl std::fmt::Debug for EngineConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineConfig")
            .field("profile_dir", &self.profile_dir)
            .field("remote_debugging_port", &self.remote_debugging_port)
            .field("locale", &self.locale)
            .finish_non_exhaustive()
    }
}

/// Something that happened inside the engine that the shell may care about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    /// The main frame's URL changed (navigation, redirect, history push).
    AddressChanged { view: ViewId, url: String },
    /// The page title changed.
    TitleChanged { view: ViewId, title: String },
    /// Loading started or stopped, or history availability changed.
    LoadingStateChanged {
        view: ViewId,
        is_loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    },
    /// The main frame failed to load.
    LoadFailed {
        view: ViewId,
        url: String,
        code: i32,
        message: String,
    },
    /// The page asked to open a URL in a new tab (link with
    /// `target=_blank`, middle click, `window.open` without features).
    OpenInNewTab {
        opener: ViewId,
        url: String,
        foreground: bool,
    },
    /// A key chord the shell registered with [`Engine::set_shortcuts`] was
    /// pressed while a page had keyboard focus. The engine has already
    /// stopped the page from seeing it.
    Shortcut { view: ViewId, chord: KeyChord },
    /// A page view was destroyed and its id is no longer valid.
    ViewClosed { view: ViewId },
    /// The answer to [`Engine::freeze`]: `frozen` is false when the page
    /// was left running, because it is playing sound or video or the
    /// engine could not pause it.
    FreezeResult { view: ViewId, frozen: bool },
    /// The page's process crashed or was killed; the view shows nothing
    /// until it reloads.
    Crashed { view: ViewId },
}

/// What the shell should do after [`Engine::pump`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PumpResult {
    /// Call [`Engine::pump`] again within this delay even if nothing else
    /// happens. `None` means the engine will wake the shell through its
    /// [`Waker`] when it needs to.
    pub next_pump_in: Option<Duration>,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("the engine failed to start: {0}")]
    Startup(String),
    #[error("this engine does not support the window system in use: {0}")]
    UnsupportedWindow(String),
    #[error("unknown view {0:?}")]
    UnknownView(ViewId),
    #[error("the engine could not create a page view: {0}")]
    CreateView(String),
}

/// A page engine.
///
/// All methods are called on the shell's UI thread. Engines are not `Send`:
/// native engines are bound to the thread that started them.
pub trait Engine {
    /// A short, human-readable engine name, such as `Chromium 143`.
    fn name(&self) -> String;

    /// Creates a page view inside `parent`, placed at `bounds`, and starts
    /// loading `url`. The view starts visible.
    fn create_view(
        &mut self,
        parent: ParentWindow,
        bounds: Rect,
        url: &str,
    ) -> Result<ViewId, EngineError>;

    /// Destroys a view and frees its renderer. A [`EngineEvent::ViewClosed`]
    /// follows once the engine has released it.
    fn close_view(&mut self, view: ViewId);

    fn navigate(&mut self, view: ViewId, url: &str);
    fn go_back(&mut self, view: ViewId);
    fn go_forward(&mut self, view: ViewId);
    fn reload(&mut self, view: ViewId);
    fn stop(&mut self, view: ViewId);

    /// Moves or resizes a view.
    fn set_bounds(&mut self, view: ViewId, bounds: Rect);

    /// Shows or hides a view. Hidden views keep their renderer but should
    /// throttle work, as background tabs do in Chrome.
    fn set_visible(&mut self, view: ViewId, visible: bool);

    /// Gives keyboard focus to a view, or takes it away.
    fn set_focus(&mut self, view: ViewId, focused: bool);

    /// Pauses a hidden page: its scripts, timers and network polling stop
    /// until [`Engine::unfreeze`], but it stays in memory and shows again
    /// at once. Pages playing sound or video are left running. Answers
    /// with [`EngineEvent::FreezeResult`].
    fn freeze(&mut self, view: ViewId);

    /// Resumes a page paused by [`Engine::freeze`]. Harmless on a page
    /// that is not paused.
    fn unfreeze(&mut self, view: ViewId);

    /// Key chords the shell handles itself, even when a page has focus.
    fn set_shortcuts(&mut self, chords: Vec<KeyChord>);

    /// Lets the engine do pending work. Call it from the UI thread whenever
    /// the [`Waker`] fires, and again after [`PumpResult::next_pump_in`].
    fn pump(&mut self) -> PumpResult;

    /// Takes every event that happened since the last call.
    fn drain_events(&mut self) -> Vec<EngineEvent>;

    /// Starts closing every view without waiting. The shell keeps its event
    /// loop running until [`Engine::live_views`] reaches 0, then calls
    /// [`Engine::shutdown`]. Native engines need this: their windows are
    /// torn down with messages the shell's UI thread must keep handling.
    fn close_all(&mut self);

    /// Views that exist or are still closing.
    fn live_views(&self) -> usize;

    /// Stops the engine. Called once, before exit, ideally after
    /// [`Engine::close_all`] has finished.
    fn shutdown(&mut self);
}
