//! Chromium, embedded through CEF, behind Chrust's [`Engine`] interface.
//!
//! Each tab is a CEF browser in a native child window of the Chrust window.
//! On Windows and Linux, CEF's browser-process UI thread runs on its own
//! thread, so page rendering, input and video never wait for the shell's UI.
//!
//! Process model: Chromium starts helper processes (renderer, GPU, network)
//! by re-running this executable with a `--type=` switch. The executable must
//! call [`run_subprocess`] first thing in `main` and exit with its code when
//! it returns `Some`.

mod devtools;
mod handlers;
mod keys;
mod native;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cef::*;
use chrust_engine::{
    Engine, EngineConfig, EngineError, EngineEvent, KeyChord, ParentWindow, PumpResult,
    RawWindowHandle, Rect as EngineRect, ViewId, Waker,
};

/// Where CEF's browser-process UI thread runs.
///
/// On Windows and Linux CEF runs it on its own thread
/// (`multi_threaded_message_loop`), so Chromium's compositor, input and media
/// work never waits for the shell to redraw. macOS has no such mode, so
/// there the shell pumps CEF from its own loop.
const MULTI_THREADED: bool = !cfg!(target_os = "macos");

/// With the external pump (macOS), pump at least this often even when CEF
/// scheduled nothing, as CEF's own sample does.
const MAX_PUMP_INTERVAL: Duration = Duration::from_millis(1000 / 60);

/// How long [`Engine::shutdown`] waits for browsers to close.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);

/// State shared between the engine and CEF's callbacks, which run on CEF's
/// UI thread.
pub(crate) struct Shared {
    inner: Mutex<Inner>,
    waker: Waker,
}

/// The shell's wishes for a view, applied as soon as its browser exists.
#[derive(Debug, Clone)]
pub(crate) struct ViewState {
    pub bounds: EngineRect,
    pub visible: bool,
    pub focused: bool,
    /// A URL to load once the browser exists (navigation requested before
    /// creation finished).
    pub pending_url: Option<String>,
    /// The shell closed the view before its browser was created.
    pub closing: bool,
}

/// A CEF browser handle that may cross threads.
#[derive(Clone)]
pub(crate) struct SendBrowser(pub Browser);

// SAFETY: CEF browser objects are reference counted with atomic counts, and
// every method Chrust calls on them from a non-UI thread (load_url, go_back,
// go_forward, reload, stop_load, host, close_browser, set_focus,
// window_handle) is documented by CEF as callable from any browser-process
// thread.
unsafe impl Send for SendBrowser {}

/// Keeps a DevTools observer attached; dropping it detaches the observer.
pub(crate) struct SendRegistration(
    #[expect(dead_code, reason = "held only to be dropped")] pub Registration,
);

// SAFETY: a registration is only held and dropped; its reference count is
// atomic and CEF detaches the observer on whichever thread drops it.
unsafe impl Send for SendRegistration {}

#[derive(Default)]
pub(crate) struct Inner {
    pub events: Vec<EngineEvent>,
    /// CEF browser identifier to Chrust view id, for views Chrust created.
    pub views: HashMap<i32, ViewId>,
    /// Created browsers, by view.
    pub browsers: HashMap<ViewId, SendBrowser>,
    /// Views whose browser is still being created, oldest first. CEF creates
    /// browsers in request order, so `on_after_created` takes the front.
    pub pending: VecDeque<ViewId>,
    pub states: HashMap<ViewId, ViewState>,
    /// When CEF last asked to be pumped (external pump only).
    pub pump_at: Option<Instant>,
    pub shortcuts: Vec<KeyChord>,
    pub next_devtools_id: i32,
    /// DevTools calls awaiting an answer, by message id.
    pub devtools_pending: HashMap<i32, (ViewId, devtools::Purpose)>,
    pub devtools_observers: HashMap<ViewId, SendRegistration>,
}

impl Shared {
    fn new(waker: Waker) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            waker,
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic inside a callback must not take the whole browser down
        // with a poisoned lock.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn wake(&self) {
        (self.waker)();
    }

    /// Maps a CEF browser to the view id Chrust knows it by.
    pub(crate) fn view_for(&self, browser: Option<&mut Browser>) -> Option<ViewId> {
        let id = browser?.identifier();
        self.lock().views.get(&id).copied()
    }

    pub(crate) fn push(&self, event: EngineEvent) {
        self.lock().events.push(event);
        self.wake();
    }

    /// Called on CEF's UI thread when a browser exists. Binds it to the
    /// oldest pending view and applies what the shell asked for meanwhile.
    pub(crate) fn on_browser_created(&self, browser: &Browser) {
        let (view, state) = {
            let mut inner = self.lock();
            let Some(view) = inner.pending.pop_front() else {
                return;
            };
            inner.views.insert(browser.identifier(), view);
            inner.browsers.insert(view, SendBrowser(browser.clone()));
            let state = inner.states.get_mut(&view).map(|s| {
                let copy = s.clone();
                s.pending_url = None;
                copy
            });
            (view, state)
        };
        let Some(state) = state else {
            return;
        };
        let Some(host) = browser.host() else {
            return;
        };
        if state.closing {
            host.close_browser(1);
            return;
        }
        let handle = host.window_handle();
        native::set_bounds(handle, state.bounds);
        native::set_visible(handle, state.visible);
        if state.focused {
            host.set_focus(1);
        }
        if let Some(url) = state.pending_url
            && let Some(frame) = browser.main_frame()
        {
            frame.load_url(Some(&CefString::from(url.as_str())));
        }
        tracing::debug!(?view, "page view created");
    }

    /// Called on CEF's UI thread just before a browser is destroyed.
    pub(crate) fn on_browser_closed(&self, browser: &Browser) {
        let view = {
            let mut inner = self.lock();
            let view = inner.views.remove(&browser.identifier());
            if let Some(view) = view {
                inner.browsers.remove(&view);
                inner.states.remove(&view);
                inner.devtools_observers.remove(&view);
                inner.devtools_pending.retain(|_, (v, _)| *v != view);
            }
            view
        };
        if let Some(view) = view {
            self.push(EngineEvent::ViewClosed { view });
        }
    }
}

fn load_library() {
    #[cfg(target_os = "macos")]
    {
        // The macOS framework is loaded at run time; keep it for the life of
        // the process.
        let exe = std::env::current_exe().expect("current executable path");
        let loader = library_loader::LibraryLoader::new(&exe, false);
        assert!(
            loader.load(),
            "could not load the Chromium Embedded Framework"
        );
        std::mem::forget(loader);
    }
    // Tell CEF which API version these bindings were generated for.
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
}

/// Runs a Chromium helper process if this process is one.
///
/// Call this first thing in `main`. It returns `Some(exit_code)` in a helper
/// process, which must then exit with that code, and `None` in the browser
/// process, which carries on starting the UI.
pub fn run_subprocess() -> Option<i32> {
    load_library();
    let args = args::Args::new();
    let shared = Shared::new(Arc::new(|| {}));
    let mut app = handlers::ChrustApp::new(shared, Arc::new(Vec::new()));
    let code = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    (code >= 0).then_some(code)
}

/// Chromium switches that cut memory use. Each one trades a little speed or
/// isolation for memory; see docs/architecture.md.
fn switches(config: &EngineConfig) -> Vec<(String, Option<String>)> {
    let mut list = vec![
        // Tabs on the same site share one page process instead of one each.
        ("process-per-site".to_owned(), None),
        // No spare page process kept warm for the next tab.
        (
            "disable-features".to_owned(),
            Some("SpareRendererForSitePerProcess".to_owned()),
        ),
        // No field trials, component updates or other background downloads,
        // which Chrome would use but an embedded Chromium doesn't need.
        ("disable-background-networking".to_owned(), None),
        ("disable-component-update".to_owned(), None),
    ];
    if config.low_memory {
        // Chromium's own mode for low-RAM devices: smaller caches and
        // buffers, fewer prefetches.
        list.push(("enable-low-end-device-mode".to_owned(), None));
        // V8 favours a smaller heap over peak speed.
        list.push((
            "js-flags".to_owned(),
            Some("--optimize-for-size".to_owned()),
        ));
    }
    if let Some(limit) = config.renderer_process_limit {
        list.push((
            "renderer-process-limit".to_owned(),
            Some(limit.max(1).to_string()),
        ));
    }
    list
}

/// The Chromium engine.
pub struct CefEngine {
    shared: Arc<Shared>,
    client: Client,
    parent: Option<ParentWindow>,
    next_view: u64,
    last_pump: Instant,
    running: bool,
}

impl std::fmt::Debug for CefEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CefEngine")
            .field("views", &self.shared.lock().states.len())
            .field("running", &self.running)
            .finish_non_exhaustive()
    }
}

impl CefEngine {
    /// Starts Chromium. Call [`run_subprocess`] earlier in `main`.
    pub fn start(config: EngineConfig) -> Result<Self, EngineError> {
        let shared = Shared::new(config.waker.clone());
        let mut app = handlers::ChrustApp::new(shared.clone(), Arc::new(switches(&config)));

        std::fs::create_dir_all(&config.profile_dir)
            .map_err(|e| EngineError::Startup(format!("cannot create profile folder: {e}")))?;
        let cache = config.profile_dir.join("Default");
        let settings = Settings {
            no_sandbox: (!cfg!(feature = "sandbox")).into(),
            multi_threaded_message_loop: MULTI_THREADED.into(),
            external_message_pump: (!MULTI_THREADED).into(),
            root_cache_path: CefString::from(config.profile_dir.to_string_lossy().as_ref()),
            cache_path: CefString::from(cache.to_string_lossy().as_ref()),
            persist_session_cookies: 1,
            log_file: CefString::from(
                config
                    .profile_dir
                    .join("chromium.log")
                    .to_string_lossy()
                    .as_ref(),
            ),
            remote_debugging_port: config.remote_debugging_port.map_or(0, i32::from),
            locale: CefString::from(config.locale.as_deref().unwrap_or("")),
            ..Default::default()
        };

        let args = args::Args::new();
        let ok = initialize(
            Some(args.as_main_args()),
            Some(&settings),
            Some(&mut app),
            std::ptr::null_mut(),
        );
        if ok != 1 {
            return Err(EngineError::Startup(
                "CefInitialize failed; see chromium.log in the profile folder".into(),
            ));
        }
        tracing::info!(
            version = %String::from_utf8_lossy(sys::CEF_VERSION).trim_end_matches('\0'),
            multi_threaded = MULTI_THREADED,
            "Chromium started"
        );

        Ok(Self {
            client: handlers::ChrustClient::new(shared.clone()),
            shared,
            parent: None,
            next_view: 1,
            last_pump: Instant::now(),
            running: true,
        })
    }

    fn browser(&self, view: ViewId) -> Option<Browser> {
        self.shared.lock().browsers.get(&view).map(|b| b.0.clone())
    }

    fn host(&self, view: ViewId) -> Option<BrowserHost> {
        self.browser(view)?.host()
    }

    fn do_work(&mut self) {
        self.shared.lock().pump_at = None;
        self.last_pump = Instant::now();
        do_message_loop_work();
    }

    fn update_state(&self, view: ViewId, f: impl FnOnce(&mut ViewState)) {
        if let Some(state) = self.shared.lock().states.get_mut(&view) {
            f(state);
        }
    }
}

impl Engine for CefEngine {
    fn name(&self) -> String {
        format!("Chromium {}", sys::CHROME_VERSION_MAJOR)
    }

    fn create_view(
        &mut self,
        parent: ParentWindow,
        bounds: EngineRect,
        url: &str,
    ) -> Result<ViewId, EngineError> {
        let handle = native::parent_handle(parent.handle)?;
        self.parent = Some(parent);

        let rect = Rect {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width.max(1),
            height: bounds.height.max(1),
        };
        // Alloy style: a bare page view with no Chrome UI of its own, which is
        // what an embedding shell wants. See docs/architecture.md for why
        // extensions need Chrome style later.
        let window_info = WindowInfo {
            runtime_style: RuntimeStyle::ALLOY,
            ..Default::default()
        }
        .set_as_child(handle, &rect);

        let view = ViewId(self.next_view);
        self.next_view += 1;
        {
            let mut inner = self.shared.lock();
            inner.pending.push_back(view);
            inner.states.insert(
                view,
                ViewState {
                    bounds,
                    visible: true,
                    focused: false,
                    pending_url: None,
                    closing: false,
                },
            );
        }

        // Asynchronous: the browser is created on CEF's UI thread and bound
        // to this view in `on_after_created`.
        let ok = browser_host_create_browser(
            Some(&window_info),
            Some(&mut self.client),
            Some(&CefString::from(url)),
            Some(&BrowserSettings::default()),
            None,
            None,
        );
        if ok != 1 {
            let mut inner = self.shared.lock();
            inner.pending.retain(|v| *v != view);
            inner.states.remove(&view);
            return Err(EngineError::CreateView(
                "CEF refused to create a browser".into(),
            ));
        }
        Ok(view)
    }

    fn close_view(&mut self, view: ViewId) {
        match self.host(view) {
            // Force: Chrust already decided to close the tab, so unload
            // prompts are skipped. `do_close` then tears the window down.
            Some(host) => host.close_browser(1),
            None => self.update_state(view, |s| s.closing = true),
        }
    }

    fn navigate(&mut self, view: ViewId, url: &str) {
        match self.browser(view).and_then(|b| b.main_frame()) {
            Some(frame) => frame.load_url(Some(&CefString::from(url))),
            None => self.update_state(view, |s| s.pending_url = Some(url.to_owned())),
        }
    }

    fn go_back(&mut self, view: ViewId) {
        if let Some(b) = self.browser(view) {
            b.go_back();
        }
    }

    fn go_forward(&mut self, view: ViewId) {
        if let Some(b) = self.browser(view) {
            b.go_forward();
        }
    }

    fn reload(&mut self, view: ViewId) {
        if let Some(b) = self.browser(view) {
            b.reload();
        }
    }

    fn stop(&mut self, view: ViewId) {
        if let Some(b) = self.browser(view) {
            b.stop_load();
        }
    }

    fn set_bounds(&mut self, view: ViewId, bounds: EngineRect) {
        self.update_state(view, |s| s.bounds = bounds);
        if let Some(host) = self.host(view) {
            native::set_bounds(host.window_handle(), bounds);
        }
    }

    fn set_visible(&mut self, view: ViewId, visible: bool) {
        self.update_state(view, |s| s.visible = visible);
        if let Some(host) = self.host(view) {
            native::set_visible(host.window_handle(), visible);
        }
    }

    fn set_focus(&mut self, view: ViewId, focused: bool) {
        self.update_state(view, |s| s.focused = focused);
        if let Some(host) = self.host(view) {
            host.set_focus(focused.into());
            if !focused && let Some(parent) = self.parent {
                native::focus_parent(parent.handle);
            }
        }
    }

    fn freeze(&mut self, view: ViewId) {
        devtools::freeze(&self.shared, view);
    }

    fn unfreeze(&mut self, view: ViewId) {
        devtools::unfreeze(&self.shared, view);
    }

    fn set_shortcuts(&mut self, chords: Vec<KeyChord>) {
        self.shared.lock().shortcuts = chords;
    }

    fn pump(&mut self) -> PumpResult {
        if MULTI_THREADED || !self.running {
            // CEF runs on its own thread and wakes the shell only when it
            // has events, so the UI does not redraw while a video plays.
            return PumpResult::default();
        }
        let now = Instant::now();
        let scheduled = self.shared.lock().pump_at;
        let due = scheduled.is_some_and(|at| at <= now)
            || now.duration_since(self.last_pump) >= MAX_PUMP_INTERVAL;
        if due {
            self.do_work();
        }
        let now = Instant::now();
        let fallback = MAX_PUMP_INTERVAL.saturating_sub(now.duration_since(self.last_pump));
        let next = match self.shared.lock().pump_at {
            Some(at) => at.saturating_duration_since(now).min(fallback),
            None => fallback,
        };
        PumpResult {
            next_pump_in: Some(next),
        }
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.shared.lock().events)
    }

    fn close_all(&mut self) {
        let views: Vec<ViewId> = self.shared.lock().states.keys().copied().collect();
        for view in views {
            self.close_view(view);
        }
    }

    fn live_views(&self) -> usize {
        self.shared.lock().states.len()
    }

    fn shutdown(&mut self) {
        if !self.running {
            return;
        }
        self.running = false;
        self.close_all();
        // Normally the shell has already waited for close_all() while its
        // event loop kept running. If not, wait briefly; on Windows, closing
        // a page window needs the shell's UI thread, so this can only finish
        // with the external pump.
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        while self.live_views() > 0 && Instant::now() < deadline {
            if !MULTI_THREADED {
                self.do_work();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.live_views() > 0 {
            // CefShutdown with live browsers can hang; the OS ends Chromium's
            // helper processes when Chrust exits.
            tracing::warn!(
                views = self.live_views(),
                "pages did not close in time; exiting without CEF shutdown"
            );
            return;
        }
        cef::shutdown();
    }
}

impl Drop for CefEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Re-exported so the shell can match window kinds without depending on
/// `raw-window-handle` directly.
pub fn supports_window(handle: RawWindowHandle) -> bool {
    native::parent_handle(handle).is_ok()
}
