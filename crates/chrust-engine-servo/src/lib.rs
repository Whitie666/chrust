//! Servo, the Rust web engine, behind Chrust's engine interface.
//!
//! Experimental. Servo runs every page in this one process, so it uses far
//! less memory than Chromium, but many sites don't work yet, and this build
//! has no video or audio and no extensions.
//!
//! Each page view is a native child window (see `chrust-native-view`) with
//! its own OpenGL context. The window collects mouse and keyboard input,
//! which [`ServoEngine::pump`] hands to the page. Windows only for now.

mod input;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use chrust_engine::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use chrust_engine::{
    Engine, EngineConfig, EngineError, EngineEvent, KeyChord, ParentWindow, PumpResult, Rect,
    ViewId, Waker,
};
use chrust_native_view::{ChildWindow, Input};
use dpi::PhysicalSize;
use euclid::Scale;
use servo::{
    CreateNewWebViewRequest, EventLoopWaker, LoadStatus, NavigationRequest, Opts, RenderingContext,
    Servo, ServoBuilder, WebView, WebViewBuilder, WebViewDelegate, WebViewId,
    WindowRenderingContext,
};
use url::Url;

/// Wakes the shell when Servo has work for its main thread.
#[derive(Clone)]
struct ShellWaker(Waker);

impl EventLoopWaker for ShellWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        (self.0)();
    }
}

/// What Servo told us, gathered during `spin_event_loop` and acted on
/// afterwards, so no Servo call happens from inside a Servo callback.
#[derive(Default)]
struct Notes {
    events: Vec<EngineEvent>,
    ids: HashMap<WebViewId, ViewId>,
    /// Views with a new frame to paint.
    dirty: HashSet<ViewId>,
    /// `window.open` and `target=_blank` requests, with their opener.
    popups: Vec<(ViewId, CreateNewWebViewRequest)>,
    /// Popup webviews waiting for their first URL, by webview id.
    popup_openers: HashMap<WebViewId, ViewId>,
    /// Popups that reported a URL and can be closed.
    finished_popups: Vec<WebViewId>,
}

struct Delegate {
    notes: RefCell<Notes>,
    waker: Waker,
}

impl Delegate {
    fn view(&self, webview: &WebView) -> Option<ViewId> {
        self.notes.borrow().ids.get(&webview.id()).copied()
    }

    fn push(&self, event: EngineEvent) {
        self.notes.borrow_mut().events.push(event);
        (self.waker)();
    }

    fn loading_state(&self, webview: &WebView) {
        if let Some(view) = self.view(webview) {
            self.push(EngineEvent::LoadingStateChanged {
                view,
                is_loading: webview.load_status() != LoadStatus::Complete,
                can_go_back: webview.can_go_back(),
                can_go_forward: webview.can_go_forward(),
            });
        }
    }

    /// A popup's first real URL becomes a new tab, as Chrust opens links.
    fn popup_url(&self, webview: &WebView, url: &Url) -> bool {
        let mut notes = self.notes.borrow_mut();
        let Some(&opener) = notes.popup_openers.get(&webview.id()) else {
            return false;
        };
        if url.as_str() == "about:blank" {
            return true;
        }
        notes.popup_openers.remove(&webview.id());
        notes.finished_popups.push(webview.id());
        notes.events.push(EngineEvent::OpenInNewTab {
            opener,
            url: url.to_string(),
            foreground: true,
        });
        drop(notes);
        (self.waker)();
        true
    }
}

impl WebViewDelegate for Delegate {
    fn notify_url_changed(&self, webview: WebView, url: Url) {
        if self.popup_url(&webview, &url) {
            return;
        }
        if let Some(view) = self.view(&webview) {
            self.push(EngineEvent::AddressChanged {
                view,
                url: url.to_string(),
            });
        }
    }

    fn notify_page_title_changed(&self, webview: WebView, title: Option<String>) {
        if let Some(view) = self.view(&webview) {
            self.push(EngineEvent::TitleChanged {
                view,
                title: title.unwrap_or_default(),
            });
        }
    }

    fn notify_load_status_changed(&self, webview: WebView, _status: LoadStatus) {
        self.loading_state(&webview);
    }

    fn notify_history_changed(&self, webview: WebView, _entries: Vec<Url>, _current: usize) {
        self.loading_state(&webview);
    }

    fn notify_new_frame_ready(&self, webview: WebView) {
        if let Some(view) = self.view(&webview) {
            self.notes.borrow_mut().dirty.insert(view);
            (self.waker)();
        }
    }

    fn notify_crashed(&self, webview: WebView, reason: String, _backtrace: Option<String>) {
        tracing::warn!(%reason, "Servo page crashed");
        if let Some(view) = self.view(&webview) {
            self.push(EngineEvent::Crashed { view });
        }
    }

    fn request_navigation(&self, webview: WebView, request: NavigationRequest) {
        if self.popup_url(&webview, &request.url) {
            request.deny();
        } else {
            request.allow();
        }
    }

    fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        if let Some(opener) = self.view(&parent) {
            self.notes.borrow_mut().popups.push((opener, request));
            (self.waker)();
        }
    }
}

struct View {
    // Field order matters: the webview must go before its context, and the
    // context before the window it draws into.
    webview: WebView,
    context: Rc<WindowRenderingContext>,
    window: ChildWindow,
    visible: bool,
}

/// A popup kept just long enough to learn its URL.
struct Popup {
    _webview: WebView,
    _context: Rc<WindowRenderingContext>,
    _window: ChildWindow,
}

/// The Servo engine.
pub struct ServoEngine {
    // Views drop before Servo.
    views: HashMap<ViewId, View>,
    popups: HashMap<WebViewId, Popup>,
    delegate: Rc<Delegate>,
    servo: Servo,
    waker: Waker,
    parent: Option<ParentWindow>,
    next_view: u64,
    shortcuts: Vec<KeyChord>,
}

impl std::fmt::Debug for ServoEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServoEngine")
            .field("views", &self.views.len())
            .finish_non_exhaustive()
    }
}

impl ServoEngine {
    pub fn start(config: EngineConfig) -> Result<Self, EngineError> {
        if !cfg!(target_os = "windows") {
            return Err(EngineError::Startup(
                "the Servo engine is only available on Windows for now".into(),
            ));
        }
        // Servo's network stack uses rustls; it needs a process-wide
        // crypto provider. Another part of the process may have set one.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let dir: PathBuf = config.profile_dir.join("servo");
        std::fs::create_dir_all(&dir)
            .map_err(|e| EngineError::Startup(format!("cannot create profile folder: {e}")))?;
        let opts = Opts {
            config_dir: Some(dir),
            ..Default::default()
        };
        let servo = ServoBuilder::default()
            .opts(opts)
            .event_loop_waker(Box::new(ShellWaker(config.waker.clone())))
            .build();
        Ok(Self {
            views: HashMap::new(),
            popups: HashMap::new(),
            delegate: Rc::new(Delegate {
                notes: RefCell::default(),
                waker: config.waker.clone(),
            }),
            servo,
            waker: config.waker,
            parent: None,
            next_view: 1,
            shortcuts: Vec::new(),
        })
    }

    /// A native window plus an OpenGL context drawing into it.
    fn surface(
        &self,
        parent: ParentWindow,
        bounds: Rect,
    ) -> Result<(ChildWindow, Rc<WindowRenderingContext>), EngineError> {
        let window = ChildWindow::new(parent.handle, bounds, self.waker.clone())
            .map_err(EngineError::UnsupportedWindow)?;
        let (w, h) = window.size();
        let handles = window
            .display_handle()
            .and_then(|d| Ok((d, window.window_handle()?)));
        let (display, handle) =
            handles.map_err(|e| EngineError::UnsupportedWindow(e.to_string()))?;
        let context = WindowRenderingContext::new(display, handle, PhysicalSize::new(w, h))
            .map_err(|e| EngineError::Startup(format!("OpenGL setup failed: {e:?}")))?;
        Ok((window, Rc::new(context)))
    }

    fn view(&self, view: ViewId) -> Option<&View> {
        self.views.get(&view)
    }

    fn paint(&self, view: &View) {
        if !view.visible {
            return;
        }
        if let Err(e) = view.context.make_current() {
            tracing::warn!("could not make the page's GL context current: {e:?}");
            return;
        }
        view.webview.paint();
        view.context.present();
    }

    fn open_popups(&mut self) {
        let requests = std::mem::take(&mut self.delegate.notes.borrow_mut().popups);
        let Some(parent) = self.parent else {
            return;
        };
        for (opener, request) in requests {
            let Ok((window, context)) = self.surface(parent, Rect::new(0, 0, 1, 1)) else {
                continue; // dropping the request refuses the popup
            };
            window.set_visible(false);
            let webview = request
                .builder(context.clone())
                .delegate(self.delegate.clone())
                .build();
            self.delegate
                .notes
                .borrow_mut()
                .popup_openers
                .insert(webview.id(), opener);
            self.popups.insert(
                webview.id(),
                Popup {
                    _webview: webview,
                    _context: context,
                    _window: window,
                },
            );
        }
        let finished = std::mem::take(&mut self.delegate.notes.borrow_mut().finished_popups);
        for id in finished {
            self.popups.remove(&id);
        }
    }

    fn handle_input(&mut self) {
        let mut shortcut_events = Vec::new();
        for (&id, view) in &self.views {
            for input in view.window.take_input() {
                match input {
                    Input::Repaint => {
                        self.delegate.notes.borrow_mut().dirty.insert(id);
                    }
                    Input::Focus(focused) => view.webview.set_focused(focused),
                    Input::Key {
                        vk,
                        down: true,
                        mods,
                        ..
                    } if input::chord(vk, mods).is_some_and(|c| self.shortcuts.contains(&c)) => {
                        let chord = input::chord(vk, mods).expect("checked above");
                        shortcut_events.push(EngineEvent::Shortcut { view: id, chord });
                    }
                    other => {
                        for event in input::to_servo(&other) {
                            view.webview.notify_input_event(event);
                        }
                    }
                }
            }
        }
        if !shortcut_events.is_empty() {
            self.delegate
                .notes
                .borrow_mut()
                .events
                .extend(shortcut_events);
        }
    }
}

impl Engine for ServoEngine {
    fn name(&self) -> String {
        "Servo (experimental)".into()
    }

    fn create_view(
        &mut self,
        parent: ParentWindow,
        bounds: Rect,
        url: &str,
    ) -> Result<ViewId, EngineError> {
        let url = Url::parse(url).map_err(|e| EngineError::Startup(format!("bad URL: {e}")))?;
        self.parent = Some(parent);
        let (window, context) = self.surface(parent, bounds)?;
        let scale = window.scale_factor();
        let webview = WebViewBuilder::new(&self.servo, context.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(scale))
            .delegate(self.delegate.clone())
            .build();
        let id = ViewId(self.next_view);
        self.next_view += 1;
        self.delegate
            .notes
            .borrow_mut()
            .ids
            .insert(webview.id(), id);
        self.views.insert(
            id,
            View {
                webview,
                context,
                window,
                visible: true,
            },
        );
        Ok(id)
    }

    fn close_view(&mut self, view: ViewId) {
        if let Some(v) = self.views.remove(&view) {
            let mut notes = self.delegate.notes.borrow_mut();
            notes.ids.remove(&v.webview.id());
            notes.dirty.remove(&view);
            notes.events.push(EngineEvent::ViewClosed { view });
        }
    }

    fn navigate(&mut self, view: ViewId, url: &str) {
        if let (Some(v), Ok(url)) = (self.view(view), Url::parse(url)) {
            v.webview.load(url);
        }
    }

    fn go_back(&mut self, view: ViewId) {
        if let Some(v) = self.view(view) {
            v.webview.go_back(1);
        }
    }

    fn go_forward(&mut self, view: ViewId) {
        if let Some(v) = self.view(view) {
            v.webview.go_forward(1);
        }
    }

    fn reload(&mut self, view: ViewId) {
        if let Some(v) = self.view(view) {
            v.webview.reload();
        }
    }

    fn stop(&mut self, _view: ViewId) {
        // Servo's embedding API has no "stop loading" yet.
    }

    fn set_bounds(&mut self, view: ViewId, bounds: Rect) {
        if let Some(v) = self.views.get(&view) {
            v.window.set_bounds(bounds);
            let (w, h) = v.window.size();
            v.context.resize(PhysicalSize::new(w, h));
            v.webview.resize(PhysicalSize::new(w, h));
            v.webview
                .set_hidpi_scale_factor(Scale::new(v.window.scale_factor()));
            self.delegate.notes.borrow_mut().dirty.insert(view);
        }
    }

    fn set_visible(&mut self, view: ViewId, visible: bool) {
        if let Some(v) = self.views.get_mut(&view) {
            v.visible = visible;
            v.window.set_visible(visible);
            if visible {
                v.webview.show();
                self.delegate.notes.borrow_mut().dirty.insert(view);
            } else {
                v.webview.hide();
            }
        }
    }

    fn set_focus(&mut self, view: ViewId, focused: bool) {
        if let Some(v) = self.view(view) {
            if focused {
                v.window.focus();
            }
            v.webview.set_focused(focused);
        }
    }

    fn freeze(&mut self, view: ViewId) {
        // Hidden Servo pages already stop painting, and this build plays no
        // media, so a hidden page counts as paused.
        let frozen = self.views.get(&view).is_some_and(|v| !v.visible);
        self.delegate
            .push(EngineEvent::FreezeResult { view, frozen });
    }

    fn unfreeze(&mut self, _view: ViewId) {}

    fn set_shortcuts(&mut self, chords: Vec<KeyChord>) {
        self.shortcuts = chords;
    }

    fn pump(&mut self) -> PumpResult {
        self.handle_input();
        self.servo.spin_event_loop();
        self.open_popups();
        let dirty = std::mem::take(&mut self.delegate.notes.borrow_mut().dirty);
        for id in dirty {
            if let Some(view) = self.views.get(&id) {
                self.paint(view);
            }
        }
        PumpResult::default()
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.delegate.notes.borrow_mut().events)
    }

    fn close_all(&mut self) {
        let ids: Vec<ViewId> = self.views.keys().copied().collect();
        for id in ids {
            self.close_view(id);
        }
        self.popups.clear();
    }

    fn live_views(&self) -> usize {
        self.views.len()
    }

    fn shutdown(&mut self) {
        self.close_all();
    }
}
