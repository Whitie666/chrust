//! A fake [`Engine`] that renders nothing.
//!
//! It keeps a per-view history and reports the same events a real engine
//! would, so the shell's tab logic can be tested, and the shell can run on
//! machines without Chromium (`chrust --engine stub`).

use std::collections::HashMap;

use chrust_engine::{
    Engine, EngineError, EngineEvent, KeyChord, ParentWindow, PumpResult, Rect, ViewId,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StubView {
    pub history: Vec<String>,
    pub index: usize,
    pub bounds: Rect,
    pub visible: bool,
    pub focused: bool,
    pub frozen: bool,
    /// Simulated sound or video; such pages refuse to freeze.
    pub playing_media: bool,
}

impl StubView {
    pub fn url(&self) -> &str {
        &self.history[self.index]
    }
}

#[derive(Debug, Default)]
pub struct StubEngine {
    next_id: u64,
    views: HashMap<ViewId, StubView>,
    events: Vec<EngineEvent>,
    shortcuts: Vec<KeyChord>,
}

impl StubEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn view(&self, view: ViewId) -> Option<&StubView> {
        self.views.get(&view)
    }

    pub fn view_count(&self) -> usize {
        self.views.len()
    }

    pub fn shortcuts(&self) -> &[KeyChord] {
        &self.shortcuts
    }

    /// Simulates the page opening a link in a new tab.
    pub fn simulate_open_in_new_tab(&mut self, opener: ViewId, url: &str, foreground: bool) {
        self.events.push(EngineEvent::OpenInNewTab {
            opener,
            url: url.to_owned(),
            foreground,
        });
    }

    /// Simulates the user pressing a registered shortcut inside a page.
    pub fn simulate_media(&mut self, view: ViewId, playing: bool) {
        if let Some(v) = self.views.get_mut(&view) {
            v.playing_media = playing;
        }
    }

    pub fn simulate_crash(&mut self, view: ViewId) {
        self.events.push(EngineEvent::Crashed { view });
    }

    pub fn simulate_shortcut(&mut self, view: ViewId, chord: KeyChord) {
        if self.shortcuts.contains(&chord) {
            self.events.push(EngineEvent::Shortcut { view, chord });
        }
    }

    fn load(&mut self, view: ViewId) {
        let Some(v) = self.views.get(&view) else {
            return;
        };
        let url = v.url().to_owned();
        let can_go_back = v.index > 0;
        let can_go_forward = v.index + 1 < v.history.len();
        self.events.push(EngineEvent::AddressChanged {
            view,
            url: url.clone(),
        });
        self.events.push(EngineEvent::LoadingStateChanged {
            view,
            is_loading: true,
            can_go_back,
            can_go_forward,
        });
        self.events.push(EngineEvent::TitleChanged {
            view,
            title: title_for(&url),
        });
        self.events.push(EngineEvent::LoadingStateChanged {
            view,
            is_loading: false,
            can_go_back,
            can_go_forward,
        });
    }
}

fn title_for(url: &str) -> String {
    let without_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = without_scheme.split('/').next().unwrap_or(without_scheme);
    if host.is_empty() {
        url.to_owned()
    } else {
        host.to_owned()
    }
}

impl Engine for StubEngine {
    fn name(&self) -> String {
        "Stub engine".to_owned()
    }

    fn create_view(
        &mut self,
        _parent: ParentWindow,
        bounds: Rect,
        url: &str,
    ) -> Result<ViewId, EngineError> {
        self.next_id += 1;
        let id = ViewId(self.next_id);
        self.views.insert(
            id,
            StubView {
                history: vec![url.to_owned()],
                index: 0,
                bounds,
                visible: true,
                focused: false,
                frozen: false,
                playing_media: false,
            },
        );
        self.load(id);
        Ok(id)
    }

    fn close_view(&mut self, view: ViewId) {
        if self.views.remove(&view).is_some() {
            self.events.push(EngineEvent::ViewClosed { view });
        }
    }

    fn navigate(&mut self, view: ViewId, url: &str) {
        if let Some(v) = self.views.get_mut(&view) {
            v.history.truncate(v.index + 1);
            v.history.push(url.to_owned());
            v.index += 1;
            self.load(view);
        }
    }

    fn go_back(&mut self, view: ViewId) {
        if let Some(v) = self.views.get_mut(&view).filter(|v| v.index > 0) {
            v.index -= 1;
            self.load(view);
        }
    }

    fn go_forward(&mut self, view: ViewId) {
        if let Some(v) = self
            .views
            .get_mut(&view)
            .filter(|v| v.index + 1 < v.history.len())
        {
            v.index += 1;
            self.load(view);
        }
    }

    fn reload(&mut self, view: ViewId) {
        self.load(view);
    }

    fn stop(&mut self, _view: ViewId) {}

    fn set_bounds(&mut self, view: ViewId, bounds: Rect) {
        if let Some(v) = self.views.get_mut(&view) {
            v.bounds = bounds;
        }
    }

    fn set_visible(&mut self, view: ViewId, visible: bool) {
        if let Some(v) = self.views.get_mut(&view) {
            v.visible = visible;
        }
    }

    fn set_focus(&mut self, view: ViewId, focused: bool) {
        if let Some(v) = self.views.get_mut(&view) {
            v.focused = focused;
        }
    }

    fn freeze(&mut self, view: ViewId) {
        if let Some(v) = self.views.get_mut(&view) {
            v.frozen = !v.playing_media;
            let frozen = v.frozen;
            self.events.push(EngineEvent::FreezeResult { view, frozen });
        }
    }

    fn unfreeze(&mut self, view: ViewId) {
        if let Some(v) = self.views.get_mut(&view) {
            v.frozen = false;
        }
    }

    fn set_shortcuts(&mut self, chords: Vec<KeyChord>) {
        self.shortcuts = chords;
    }

    fn pump(&mut self) -> PumpResult {
        PumpResult::default()
    }

    fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events)
    }

    fn close_all(&mut self) {
        let ids: Vec<ViewId> = self.views.keys().copied().collect();
        for id in ids {
            self.close_view(id);
        }
    }

    fn live_views(&self) -> usize {
        self.views.len()
    }

    fn shutdown(&mut self) {
        let ids: Vec<ViewId> = self.views.keys().copied().collect();
        for id in ids {
            self.close_view(id);
        }
    }
}
