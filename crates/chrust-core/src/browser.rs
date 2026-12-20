//! The browser controller: owns the tabs and drives the engine.

use std::time::Instant;

use chrust_engine::{Engine, EngineEvent, KeyChord, ParentWindow, PumpResult, Rect, ViewId};

use crate::commands::{Command, Keymap};
use crate::config::{Config, TabLayout};
use crate::lifecycle::{LifecyclePolicy, LifecycleState};
use crate::omnibox;
use crate::session::{SavedTab, Session};
use crate::tabs::{Tab, TabId};

/// How many closed tabs Ctrl+Shift+T can bring back.
const CLOSED_TAB_MEMORY: usize = 25;

/// Something only the UI can do, asked for by a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiRequest {
    FocusAddressBar,
    OpenCommandPalette,
    OpenSettings,
    Quit,
}

pub struct Browser {
    engine: Box<dyn Engine>,
    parent: Option<ParentWindow>,
    content: Rect,
    tabs: Vec<Tab>,
    active: usize,
    next_tab_id: u64,
    closed: Vec<SavedTab>,
    config: Config,
    keymap: Keymap,
    policy: LifecyclePolicy,
    session_dirty: bool,
    /// The browser's own full-window UI (Settings) covers the page area, so
    /// pages stay hidden.
    overlay: bool,
}

impl std::fmt::Debug for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
            .field("engine", &self.engine.name())
            .field("tabs", &self.tabs.len())
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

impl Browser {
    pub fn new(engine: Box<dyn Engine>, config: Config) -> Self {
        let (keymap, warnings) = config.keymap();
        for w in warnings {
            tracing::warn!("chrust.toml [keys]: {}", w.0);
        }
        let policy = LifecyclePolicy::from_minutes(
            config.memory.pause_background_after_mins,
            config.memory.discard_background_after_mins,
        );
        Self {
            engine,
            parent: None,
            content: Rect::default(),
            tabs: Vec::new(),
            active: 0,
            next_tab_id: 1,
            closed: Vec::new(),
            config,
            keymap,
            policy,
            session_dirty: false,
            overlay: false,
        }
    }

    // ----- accessors -------------------------------------------------------

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    pub fn engine_name(&self) -> String {
        self.engine.name()
    }

    pub fn engine(&self) -> &dyn Engine {
        self.engine.as_ref()
    }

    // ----- setup -----------------------------------------------------------

    /// Opens the saved session (if enabled and present) plus `urls`. Falls
    /// back to the home page. Restored tabs load lazily: only the selected
    /// one loads now, the rest load when first selected.
    pub fn open_startup_tabs(&mut self, session: Option<Session>, urls: &[String], now: Instant) {
        if let Some(session) = session.filter(|_| self.config.general.restore_session) {
            for saved in &session.tabs {
                let id = self.alloc_id();
                let mut tab = Tab::new(id, saved.url.clone(), now);
                tab.title = saved.title.clone();
                tab.pinned = saved.pinned;
                self.tabs.push(tab);
            }
            self.active = session.active.min(self.tabs.len().saturating_sub(1));
        }
        for url in urls {
            let url = self.resolve_input(url).unwrap_or_else(|| url.clone());
            let id = self.alloc_id();
            self.tabs.push(Tab::new(id, url, now));
            self.active = self.tabs.len() - 1;
        }
        if self.tabs.is_empty() {
            let home = self.config.general.homepage.clone();
            let id = self.alloc_id();
            self.tabs.push(Tab::new(id, home, now));
            self.active = 0;
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.state = LifecycleState::Active;
        }
        self.session_dirty = true;
    }

    /// Connects the browser to its window. Views are created from here on.
    pub fn attach(&mut self, parent: ParentWindow, content: Rect, now: Instant) {
        self.parent = Some(parent);
        self.content = content;
        self.engine.set_shortcuts(self.keymap.engine_shortcuts());
        self.show_active(now);
    }

    /// Applies a new config, such as after `chrust.toml` was edited.
    pub fn set_config(&mut self, config: Config) {
        let (keymap, warnings) = config.keymap();
        for w in warnings {
            tracing::warn!("chrust.toml [keys]: {}", w.0);
        }
        self.keymap = keymap;
        self.policy = LifecyclePolicy::from_minutes(
            config.memory.pause_background_after_mins,
            config.memory.discard_background_after_mins,
        );
        self.config = config;
        if self.parent.is_some() {
            self.engine.set_shortcuts(self.keymap.engine_shortcuts());
        }
    }

    /// The area of the window where pages are shown, in physical pixels.
    pub fn set_content_rect(&mut self, rect: Rect) {
        if rect == self.content {
            return;
        }
        self.content = rect;
        if let Some(view) = self.active_tab().and_then(|t| t.view) {
            self.engine.set_bounds(view, rect);
        }
    }

    /// Gives keyboard focus to the selected page, or takes it back for the
    /// browser's own UI (address bar, command palette).
    pub fn focus_page(&mut self, focused: bool) {
        if let Some(view) = self.active_tab().and_then(|t| t.view) {
            self.engine.set_focus(view, focused);
        }
    }

    pub fn content_rect(&self) -> Rect {
        self.content
    }

    // ----- tabs ------------------------------------------------------------

    /// Opens a tab after `after` (or at the end) and returns its id.
    pub fn open_tab(
        &mut self,
        url: &str,
        foreground: bool,
        after: Option<usize>,
        now: Instant,
    ) -> TabId {
        let id = self.alloc_id();
        let index = after
            .map(|i| (i + 1).min(self.tabs.len()))
            .unwrap_or(self.tabs.len())
            .max(self.pinned_count());
        self.tabs.insert(index, Tab::new(id, url.to_owned(), now));
        if !self.tabs.is_empty() && index <= self.active && self.tabs.len() > 1 {
            self.active += 1;
        }
        if foreground || self.tabs.len() == 1 {
            self.activate(index, now);
        } else {
            // Background tabs from links start loading at once, as in Chrome.
            self.tabs[index].state = LifecycleState::Background;
            self.ensure_view(index);
            if let Some(view) = self.tabs[index].view {
                self.engine.set_visible(view, false);
            }
        }
        self.session_dirty = true;
        id
    }

    /// Selects a tab.
    pub fn activate(&mut self, index: usize, now: Instant) {
        if index >= self.tabs.len() {
            return;
        }
        if index != self.active {
            if let Some(old) = self.tabs.get_mut(self.active) {
                old.last_active = now;
                if old.state == LifecycleState::Active {
                    old.state = LifecycleState::Background;
                }
                if let Some(view) = old.view {
                    self.engine.set_visible(view, false);
                }
            }
            self.active = index;
            self.session_dirty = true;
        }
        self.show_active(now);
    }

    /// Closes a tab. Returns [`UiRequest::Quit`] when the last tab closes.
    pub fn close_tab(&mut self, index: usize, now: Instant) -> Option<UiRequest> {
        if index >= self.tabs.len() {
            return None;
        }
        let tab = self.tabs.remove(index);
        if let Some(view) = tab.view {
            self.engine.close_view(view);
        }
        self.closed.push(SavedTab {
            url: tab.url,
            title: tab.title,
            pinned: tab.pinned,
        });
        if self.closed.len() > CLOSED_TAB_MEMORY {
            self.closed.remove(0);
        }
        self.session_dirty = true;

        if self.tabs.is_empty() {
            self.active = 0;
            return Some(UiRequest::Quit);
        }
        if index < self.active {
            self.active -= 1;
        } else if index == self.active {
            self.active = index.min(self.tabs.len() - 1);
            self.show_active(now);
        }
        None
    }

    pub fn reopen_closed_tab(&mut self, now: Instant) {
        if let Some(saved) = self.closed.pop() {
            let after = Some(self.active);
            let id = self.open_tab(&saved.url, true, after, now);
            if saved.pinned
                && let Some(i) = self.index_of(id)
            {
                self.toggle_pin(i);
            }
        }
    }

    /// Pins or unpins a tab. Pinned tabs sit together at the start.
    pub fn toggle_pin(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let active_id = self.tabs[self.active].id;
        let mut tab = self.tabs.remove(index);
        tab.pinned = !tab.pinned;
        // After removal, pinned_count() is where the pinned block ends.
        let target = self.pinned_count();
        self.tabs.insert(target, tab);
        self.active = self.index_of(active_id).unwrap_or(0);
        self.session_dirty = true;
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    // ----- navigation ------------------------------------------------------

    /// Resolves address-bar input into a URL (or a search URL).
    pub fn resolve_input(&self, input: &str) -> Option<String> {
        omnibox::resolve(input, &self.config.general.search_url).map(|r| r.into_url())
    }

    /// Loads what the user typed into the address bar in the selected tab.
    pub fn navigate_active(&mut self, input: &str, now: Instant) {
        let Some(url) = self.resolve_input(input) else {
            return;
        };
        let index = self.active;
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        tab.url = url.clone();
        tab.error = None;
        match tab.view {
            Some(view) => self.engine.navigate(view, &url),
            None => self.show_active(now),
        }
        self.session_dirty = true;
    }

    // ----- commands and keys -----------------------------------------------

    pub fn execute(&mut self, command: Command, now: Instant) -> Option<UiRequest> {
        let active_view = self.active_tab().and_then(|t| t.view);
        match command {
            Command::NewTab => {
                let url = self.config.general.new_tab_url.clone();
                self.open_tab(&url, true, None, now);
                return Some(UiRequest::FocusAddressBar);
            }
            Command::CloseTab => return self.close_tab(self.active, now),
            Command::ReopenClosedTab => self.reopen_closed_tab(now),
            Command::DuplicateTab => {
                if let Some(url) = self.active_tab().map(|t| t.url.clone()) {
                    self.open_tab(&url, true, Some(self.active), now);
                }
            }
            Command::TogglePinTab => self.toggle_pin(self.active),
            Command::NextTab if !self.tabs.is_empty() => {
                self.activate((self.active + 1) % self.tabs.len(), now);
            }
            Command::PreviousTab if !self.tabs.is_empty() => {
                let n = self.tabs.len();
                self.activate((self.active + n - 1) % n, now);
            }
            Command::NextTab | Command::PreviousTab => {}
            Command::SelectTab(n) => {
                let index = if n >= 9 {
                    self.tabs.len().saturating_sub(1)
                } else {
                    usize::from(n.saturating_sub(1))
                };
                self.activate(index, now);
            }
            Command::Back => active_view.into_iter().for_each(|v| self.engine.go_back(v)),
            Command::Forward => active_view
                .into_iter()
                .for_each(|v| self.engine.go_forward(v)),
            Command::Reload => match active_view {
                Some(v) => self.engine.reload(v),
                None => self.show_active(now),
            },
            Command::Stop => active_view.into_iter().for_each(|v| self.engine.stop(v)),
            Command::Home => {
                let home = self.config.general.homepage.clone();
                self.navigate_active(&home, now);
            }
            Command::FocusAddressBar => return Some(UiRequest::FocusAddressBar),
            Command::CommandPalette => return Some(UiRequest::OpenCommandPalette),
            Command::OpenSettings => return Some(UiRequest::OpenSettings),
            Command::ToggleTabLayout => {
                self.config.tabs.layout = match self.config.tabs.layout {
                    TabLayout::Horizontal => TabLayout::Vertical,
                    TabLayout::Vertical => TabLayout::Horizontal,
                };
            }
            Command::UnloadBackgroundTabs => {
                // Pause each tab first: the engine refuses for tabs playing
                // sound or video, so those keep playing.
                for index in 0..self.tabs.len() {
                    let tab = &mut self.tabs[index];
                    if index == self.active || tab.pinned {
                        continue;
                    }
                    match (tab.state, tab.view) {
                        (LifecycleState::Frozen, _) => self.unload(index),
                        (LifecycleState::Background, Some(view)) => {
                            tab.unload_when_frozen = true;
                            if !std::mem::replace(&mut tab.freeze_requested, true) {
                                self.engine.freeze(view);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Command::Quit => return Some(UiRequest::Quit),
        }
        None
    }

    /// Handles a key chord. Returns `None` if no command is bound to it.
    pub fn handle_key(&mut self, chord: KeyChord, now: Instant) -> Option<Option<UiRequest>> {
        let command = self.keymap.lookup(&chord)?;
        Some(self.execute(command, now))
    }

    // ----- engine ----------------------------------------------------------

    /// Lets the engine work and applies what it reports.
    pub fn pump(&mut self, now: Instant) -> (PumpResult, Vec<UiRequest>) {
        let result = self.engine.pump();
        let mut requests = Vec::new();
        for event in self.engine.drain_events() {
            if let Some(r) = self.apply_event(event, now) {
                requests.push(r);
            }
        }
        (result, requests)
    }

    fn apply_event(&mut self, event: EngineEvent, now: Instant) -> Option<UiRequest> {
        match event {
            EngineEvent::AddressChanged { view, url } => {
                let tab = self.tab_for_view(view)?;
                tab.url = url;
                tab.error = None;
                self.session_dirty = true;
            }
            EngineEvent::TitleChanged { view, title } => {
                self.tab_for_view(view)?.title = title;
                self.session_dirty = true;
            }
            EngineEvent::LoadingStateChanged {
                view,
                is_loading,
                can_go_back,
                can_go_forward,
            } => {
                let tab = self.tab_for_view(view)?;
                tab.is_loading = is_loading;
                tab.can_go_back = can_go_back;
                tab.can_go_forward = can_go_forward;
            }
            EngineEvent::LoadFailed {
                view,
                url,
                code,
                message,
            } => {
                self.tab_for_view(view)?.error =
                    Some(format!("Could not load {url}: {message} ({code})"));
            }
            EngineEvent::OpenInNewTab {
                opener,
                url,
                foreground,
            } => {
                let after = self.tabs.iter().position(|t| t.view == Some(opener));
                self.open_tab(&url, foreground, after, now);
            }
            EngineEvent::Shortcut { chord, .. } => {
                return self.handle_key(chord, now).flatten();
            }
            EngineEvent::FreezeResult { view, frozen } => {
                let index = self.tabs.iter().position(|t| t.view == Some(view))?;
                let tab = &mut self.tabs[index];
                tab.freeze_requested = false;
                if !frozen {
                    // Playing sound or video: leave it, and ask again later.
                    tab.last_active = now;
                    tab.unload_when_frozen = false;
                } else if tab.state != LifecycleState::Background {
                    // Selected again while the engine was pausing it.
                    self.engine.unfreeze(view);
                } else {
                    tab.state = LifecycleState::Frozen;
                    if tab.unload_when_frozen {
                        self.unload(index);
                    }
                }
            }
            EngineEvent::Crashed { view } => {
                let index = self.tabs.iter().position(|t| t.view == Some(view))?;
                if index == self.active {
                    let tab = &mut self.tabs[index];
                    tab.is_loading = false;
                    tab.error = Some(
                        "This page stopped working: its process crashed or ran out of memory. Reload to try again."
                            .into(),
                    );
                } else {
                    // Reloads when selected, like an unloaded tab.
                    self.unload(index);
                }
            }
            EngineEvent::ViewClosed { view } => {
                // The page closed itself (window.close()). Views the shell
                // closed are already gone from the tab list.
                if let Some(index) = self.tabs.iter().position(|t| t.view == Some(view)) {
                    self.tabs[index].view = None;
                    return self.close_tab(index, now);
                }
            }
        }
        None
    }

    /// Applies the tab lifecycle policy. Call about once a minute.
    pub fn tick(&mut self, now: Instant) {
        for index in 0..self.tabs.len() {
            if index == self.active {
                continue;
            }
            if self.policy.should_discard(&self.tabs[index], now) {
                self.unload(index);
            } else if self.policy.should_freeze(&self.tabs[index], now) {
                let tab = &mut self.tabs[index];
                if let Some(view) = tab.view {
                    tab.freeze_requested = true;
                    self.engine.freeze(view);
                }
            }
        }
    }

    /// Closes a tab's page to free its memory. The tab stays, and its page
    /// loads again when the tab is selected.
    fn unload(&mut self, index: usize) {
        let tab = &mut self.tabs[index];
        if let Some(view) = tab.view.take() {
            tracing::info!(url = %tab.url, "unloading background tab to save memory");
            tab.state = LifecycleState::Discarded;
            tab.is_loading = false;
            tab.freeze_requested = false;
            tab.unload_when_frozen = false;
            self.engine.close_view(view);
        }
    }

    // ----- session -----------------------------------------------------------

    pub fn session(&self) -> Session {
        Session::new(
            self.tabs
                .iter()
                .map(|t| SavedTab {
                    url: t.url.clone(),
                    title: t.title.clone(),
                    pinned: t.pinned,
                })
                .collect(),
            self.active,
        )
    }

    /// True once after the tabs changed in a way worth saving.
    pub fn take_session_dirty(&mut self) -> bool {
        std::mem::take(&mut self.session_dirty)
    }

    /// Shows or hides the browser's own full-window UI over the pages.
    pub fn set_overlay(&mut self, overlay: bool) {
        if self.overlay == overlay {
            return;
        }
        self.overlay = overlay;
        if let Some(view) = self.active_tab().and_then(|t| t.view) {
            self.engine.set_visible(view, !overlay);
        }
    }

    pub fn overlay(&self) -> bool {
        self.overlay
    }

    /// Starts closing every page without waiting; see
    /// [`Engine::close_all`]. Poll [`Browser::shutdown_ready`] from the event
    /// loop, then call [`Browser::shutdown`].
    pub fn begin_shutdown(&mut self) {
        self.engine.close_all();
        for tab in &mut self.tabs {
            tab.view = None;
        }
    }

    pub fn shutdown_ready(&self) -> bool {
        self.engine.live_views() == 0
    }

    pub fn shutdown(&mut self) {
        self.engine.shutdown();
        for tab in &mut self.tabs {
            tab.view = None;
        }
    }

    // ----- internals ---------------------------------------------------------

    fn alloc_id(&mut self) -> TabId {
        let id = TabId(self.next_tab_id);
        self.next_tab_id += 1;
        id
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    fn tab_for_view(&mut self, view: ViewId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.view == Some(view))
    }

    /// Creates the engine view for a tab if it has none.
    fn ensure_view(&mut self, index: usize) {
        let Some(parent) = self.parent else {
            return;
        };
        let content = self.content;
        let tab = &mut self.tabs[index];
        if tab.view.is_some() {
            return;
        }
        match self.engine.create_view(parent, content, &tab.url) {
            Ok(view) => {
                tab.view = Some(view);
                tab.error = None;
            }
            Err(e) => {
                tracing::error!("could not create a page view: {e}");
                tab.error = Some(e.to_string());
            }
        }
    }

    fn show_active(&mut self, now: Instant) {
        if self.tabs.is_empty() {
            return;
        }
        let index = self.active;
        self.ensure_view(index);
        let content = self.content;
        let tab = &mut self.tabs[index];
        let was_frozen = tab.state == LifecycleState::Frozen;
        tab.state = LifecycleState::Active;
        tab.last_active = now;
        tab.unload_when_frozen = false;
        if let Some(view) = tab.view {
            if was_frozen {
                self.engine.unfreeze(view);
            }
            self.engine.set_bounds(view, content);
            self.engine.set_visible(view, !self.overlay);
        }
    }
}

#[cfg(test)]
mod tests;
