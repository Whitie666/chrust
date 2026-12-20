//! Chromium, embedded through CEF, behind Chrust's [`Engine`] interface.
//!
//! Each tab is a CEF browser in a native child window of the Chrust window.
//! Chrust drives CEF's message loop itself (`external_message_pump`), so
//! the shell's event loop stays in charge and CEF only runs when it asked to.
//!
//! Process model: Chromium starts helper processes (renderer, GPU, network)
//! by re-running this executable with a `--type=` switch. The executable must
//! call [`run_subprocess`] first thing in `main` and exit with its code when
//! it returns `Some`.

mod handlers;
mod keys;
mod native;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use cef::*;
use chrust_engine::{
    Engine, EngineConfig, EngineError, EngineEvent, KeyChord, ParentWindow, PumpResult,
    RawWindowHandle, Rect as EngineRect, ViewId, Waker,
};

/// CEF's own advice: pump at least this often, even when it scheduled
/// nothing, so timers inside Chromium are not starved.
const MAX_PUMP_INTERVAL: Duration = Duration::from_millis(1000 / 30);

/// How long [`Engine::shutdown`] waits for browsers to close.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// State shared between the engine and CEF's callbacks, which CEF may call
/// on other threads.
pub(crate) struct Shared {
    inner: Mutex<Inner>,
    waker: Waker,
}

#[derive(Default)]
pub(crate) struct Inner {
    pub events: Vec<EngineEvent>,
    /// CEF browser identifier to Chrust view id, for views Chrust created.
    pub views: HashMap<i32, ViewId>,
    /// When CEF last asked to be pumped.
    pub pump_at: Option<Instant>,
    pub shortcuts: Vec<KeyChord>,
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
    let mut app = handlers::ChrustApp::new(shared);
    let code = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    (code >= 0).then_some(code)
}

/// The Chromium engine.
pub struct CefEngine {
    shared: Arc<Shared>,
    client: Client,
    browsers: HashMap<ViewId, Browser>,
    parent: Option<ParentWindow>,
    next_view: u64,
    last_pump: Instant,
    running: bool,
}

impl std::fmt::Debug for CefEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CefEngine")
            .field("views", &self.browsers.len())
            .field("running", &self.running)
            .finish_non_exhaustive()
    }
}

impl CefEngine {
    /// Starts Chromium. Call [`run_subprocess`] earlier in `main`.
    pub fn start(config: EngineConfig) -> Result<Self, EngineError> {
        let shared = Shared::new(config.waker.clone());
        let mut app = handlers::ChrustApp::new(shared.clone());

        std::fs::create_dir_all(&config.profile_dir)
            .map_err(|e| EngineError::Startup(format!("cannot create profile folder: {e}")))?;
        let cache = config.profile_dir.join("Default");
        let settings = Settings {
            no_sandbox: (!cfg!(feature = "sandbox")).into(),
            external_message_pump: 1,
            multi_threaded_message_loop: 0,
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
            "Chromium started"
        );

        Ok(Self {
            client: handlers::ChrustClient::new(shared.clone()),
            shared,
            browsers: HashMap::new(),
            parent: None,
            next_view: 1,
            last_pump: Instant::now(),
            running: true,
        })
    }

    fn browser(&self, view: ViewId) -> Option<&Browser> {
        self.browsers.get(&view)
    }

    fn host(&self, view: ViewId) -> Option<BrowserHost> {
        self.browser(view)?.host()
    }

    fn do_work(&mut self) {
        self.shared.lock().pump_at = None;
        self.last_pump = Instant::now();
        do_message_loop_work();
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

        let browser = browser_host_create_browser_sync(
            Some(&window_info),
            Some(&mut self.client),
            Some(&CefString::from(url)),
            Some(&BrowserSettings::default()),
            None,
            None,
        )
        .ok_or_else(|| EngineError::CreateView("CEF returned no browser".into()))?;

        let view = ViewId(self.next_view);
        self.next_view += 1;
        self.shared.lock().views.insert(browser.identifier(), view);
        self.browsers.insert(view, browser);
        Ok(view)
    }

    fn close_view(&mut self, view: ViewId) {
        if let Some(host) = self.host(view) {
            // Force: Chrust already decided to close the tab, so unload
            // prompts are skipped. `do_close` then tears the window down.
            host.close_browser(1);
        }
        self.browsers.remove(&view);
    }

    fn navigate(&mut self, view: ViewId, url: &str) {
        if let Some(frame) = self.browser(view).and_then(|b| b.main_frame()) {
            frame.load_url(Some(&CefString::from(url)));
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
        if let Some(host) = self.host(view) {
            native::set_bounds(host.window_handle(), bounds);
            host.was_resized();
        }
    }

    fn set_visible(&mut self, view: ViewId, visible: bool) {
        if let Some(host) = self.host(view) {
            native::set_visible(host.window_handle(), visible);
            host.was_hidden((!visible).into());
        }
    }

    fn set_focus(&mut self, view: ViewId, focused: bool) {
        if let Some(host) = self.host(view) {
            host.set_focus(focused.into());
            if !focused && let Some(parent) = self.parent {
                native::focus_parent(parent.handle);
            }
        }
    }

    fn set_shortcuts(&mut self, chords: Vec<KeyChord>) {
        self.shared.lock().shortcuts = chords;
    }

    fn pump(&mut self) -> PumpResult {
        if !self.running {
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
        let events = std::mem::take(&mut self.shared.lock().events);
        for event in &events {
            if let EngineEvent::ViewClosed { view } = event {
                self.browsers.remove(view);
            }
        }
        events
    }

    fn shutdown(&mut self) {
        if !self.running {
            return;
        }
        let views: Vec<ViewId> = self.browsers.keys().copied().collect();
        for view in views {
            self.close_view(view);
        }
        // Let every browser finish closing before CEF shuts down.
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        while !self.shared.lock().views.is_empty() && Instant::now() < deadline {
            self.do_work();
            std::thread::sleep(Duration::from_millis(10));
        }
        self.running = false;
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
