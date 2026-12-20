use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrust_engine::{
    Engine, EngineError, EngineEvent, KeyChord, ParentWindow, PumpResult, RawWindowHandle, Rect,
    ViewId,
};
use chrust_engine_stub::StubEngine;

use super::*;
use crate::config::Config;

/// Lets a test keep a handle on the stub engine the browser owns.
#[derive(Clone)]
struct Shared(Rc<RefCell<StubEngine>>);

impl Engine for Shared {
    fn name(&self) -> String {
        self.0.borrow().name()
    }
    fn create_view(&mut self, p: ParentWindow, b: Rect, u: &str) -> Result<ViewId, EngineError> {
        self.0.borrow_mut().create_view(p, b, u)
    }
    fn close_view(&mut self, v: ViewId) {
        self.0.borrow_mut().close_view(v)
    }
    fn navigate(&mut self, v: ViewId, u: &str) {
        self.0.borrow_mut().navigate(v, u)
    }
    fn go_back(&mut self, v: ViewId) {
        self.0.borrow_mut().go_back(v)
    }
    fn go_forward(&mut self, v: ViewId) {
        self.0.borrow_mut().go_forward(v)
    }
    fn reload(&mut self, v: ViewId) {
        self.0.borrow_mut().reload(v)
    }
    fn stop(&mut self, v: ViewId) {
        self.0.borrow_mut().stop(v)
    }
    fn set_bounds(&mut self, v: ViewId, b: Rect) {
        self.0.borrow_mut().set_bounds(v, b)
    }
    fn set_visible(&mut self, v: ViewId, vis: bool) {
        self.0.borrow_mut().set_visible(v, vis)
    }
    fn set_focus(&mut self, v: ViewId, f: bool) {
        self.0.borrow_mut().set_focus(v, f)
    }
    fn freeze(&mut self, v: ViewId) {
        self.0.borrow_mut().freeze(v)
    }
    fn unfreeze(&mut self, v: ViewId) {
        self.0.borrow_mut().unfreeze(v)
    }
    fn set_shortcuts(&mut self, c: Vec<KeyChord>) {
        self.0.borrow_mut().set_shortcuts(c)
    }
    fn pump(&mut self) -> PumpResult {
        self.0.borrow_mut().pump()
    }
    fn drain_events(&mut self) -> Vec<EngineEvent> {
        self.0.borrow_mut().drain_events()
    }
    fn close_all(&mut self) {
        self.0.borrow_mut().close_all()
    }
    fn live_views(&self) -> usize {
        self.0.borrow().live_views()
    }
    fn shutdown(&mut self) {
        self.0.borrow_mut().shutdown()
    }
}

fn parent() -> ParentWindow {
    let handle = raw_window_handle::WebWindowHandle::new(1);
    ParentWindow {
        handle: RawWindowHandle::Web(handle),
    }
}

const CONTENT: Rect = Rect::new(0, 80, 1280, 640);

fn browser_with(config: Config) -> (Browser, Rc<RefCell<StubEngine>>, Instant) {
    let stub = Rc::new(RefCell::new(StubEngine::new()));
    let mut b = Browser::new(Box::new(Shared(stub.clone())), config);
    let now = Instant::now();
    b.open_startup_tabs(None, &[], now);
    b.attach(parent(), CONTENT, now);
    b.pump(now);
    (b, stub, now)
}

fn browser() -> (Browser, Rc<RefCell<StubEngine>>, Instant) {
    browser_with(Config::default())
}

fn view_of(b: &Browser, i: usize) -> ViewId {
    b.tabs()[i].view.expect("tab has a view")
}

#[test]
fn starts_with_home_page_visible() {
    let (b, stub, _) = browser();
    assert_eq!(b.tabs().len(), 1);
    let tab = &b.tabs()[0];
    assert_eq!(tab.url, "https://www.google.com/");
    assert_eq!(tab.title, "www.google.com");
    let stub = stub.borrow();
    let view = stub.view(tab.view.unwrap()).unwrap();
    assert!(view.visible);
    assert_eq!(view.bounds, CONTENT);
    assert!(!stub.shortcuts().is_empty());
}

#[test]
fn new_tab_hides_old_and_focuses_address_bar() {
    let (mut b, stub, now) = browser();
    let first = view_of(&b, 0);
    assert_eq!(
        b.execute(Command::NewTab, now),
        Some(UiRequest::FocusAddressBar)
    );
    assert_eq!(b.tabs().len(), 2);
    assert_eq!(b.active_index(), 1);
    let second = view_of(&b, 1);
    assert!(!stub.borrow().view(first).unwrap().visible);
    assert!(stub.borrow().view(second).unwrap().visible);
}

#[test]
fn typing_in_address_bar_navigates_or_searches() {
    let (mut b, _, now) = browser();
    b.navigate_active("example.com", now);
    b.pump(now);
    assert_eq!(b.active_tab().unwrap().url, "https://example.com/");
    assert!(b.active_tab().unwrap().can_go_back);

    b.navigate_active("rust lang", now);
    b.pump(now);
    assert_eq!(
        b.active_tab().unwrap().url,
        "https://www.google.com/search?q=rust+lang"
    );

    b.execute(Command::Back, now);
    b.pump(now);
    assert_eq!(b.active_tab().unwrap().url, "https://example.com/");
    assert!(b.active_tab().unwrap().can_go_forward);
}

#[test]
fn closing_tabs_and_reopening() {
    let (mut b, stub, now) = browser();
    b.navigate_active("a.com", now);
    b.execute(Command::NewTab, now);
    b.navigate_active("b.com", now);
    b.pump(now);
    let b_view = view_of(&b, 1);

    assert_eq!(b.execute(Command::CloseTab, now), None);
    assert_eq!(b.tabs().len(), 1);
    assert!(stub.borrow().view(b_view).is_none(), "view was destroyed");
    assert!(stub.borrow().view(view_of(&b, 0)).unwrap().visible);

    b.execute(Command::ReopenClosedTab, now);
    b.pump(now);
    assert_eq!(b.tabs().len(), 2);
    assert_eq!(b.active_tab().unwrap().url, "https://b.com/");

    b.execute(Command::CloseTab, now);
    assert_eq!(b.execute(Command::CloseTab, now), Some(UiRequest::Quit));
}

#[test]
fn tab_cycling_and_select_last() {
    let (mut b, _, now) = browser();
    for _ in 0..3 {
        b.execute(Command::NewTab, now);
    }
    assert_eq!(b.active_index(), 3);
    b.execute(Command::NextTab, now);
    assert_eq!(b.active_index(), 0);
    b.execute(Command::PreviousTab, now);
    assert_eq!(b.active_index(), 3);
    b.execute(Command::SelectTab(2), now);
    assert_eq!(b.active_index(), 1);
    b.execute(Command::SelectTab(9), now);
    assert_eq!(b.active_index(), 3);
}

#[test]
fn links_open_next_to_their_opener_in_background() {
    let (mut b, stub, now) = browser();
    b.execute(Command::NewTab, now);
    b.execute(Command::SelectTab(1), now);
    let opener = view_of(&b, 0);
    stub.borrow_mut()
        .simulate_open_in_new_tab(opener, "https://news.example/", false);
    b.pump(now);
    assert_eq!(b.tabs().len(), 3);
    assert_eq!(b.active_index(), 0);
    let new_tab = &b.tabs()[1];
    assert_eq!(new_tab.url, "https://news.example/");
    let view = stub.borrow().view(new_tab.view.unwrap()).unwrap().clone();
    assert!(!view.visible, "background tab loads hidden");
}

#[test]
fn shortcuts_pressed_inside_pages_run_commands() {
    let (mut b, stub, now) = browser();
    let view = view_of(&b, 0);
    let ctrl_k: KeyChord = "Ctrl+K".parse().unwrap();
    stub.borrow_mut().simulate_shortcut(view, ctrl_k);
    let (_, requests) = b.pump(now);
    assert_eq!(requests, vec![UiRequest::OpenCommandPalette]);
}

#[test]
fn pinned_tabs_move_to_the_front() {
    let (mut b, _, now) = browser();
    b.execute(Command::NewTab, now);
    b.execute(Command::NewTab, now);
    let pinned_id = b.tabs()[2].id;
    b.execute(Command::TogglePinTab, now);
    assert_eq!(b.tabs()[0].id, pinned_id);
    assert!(b.tabs()[0].pinned);
    assert_eq!(b.active_index(), 0, "selection follows the pinned tab");

    // New tabs never land inside the pinned block.
    b.open_tab("https://x.com/", true, Some(0), now);
    assert!(b.tabs()[0].pinned);
    assert!(!b.tabs()[1].pinned);
}

#[test]
fn restored_sessions_load_lazily() {
    let stub = Rc::new(RefCell::new(StubEngine::new()));
    let mut b = Browser::new(Box::new(Shared(stub.clone())), Config::default());
    let now = Instant::now();
    let session = Session::new(
        (0..5)
            .map(|i| SavedTab {
                url: format!("https://site{i}.com/"),
                title: format!("Site {i}"),
                pinned: false,
            })
            .collect(),
        2,
    );
    b.open_startup_tabs(Some(session), &[], now);
    b.attach(parent(), CONTENT, now);
    assert_eq!(b.tabs().len(), 5);
    assert_eq!(b.active_index(), 2);
    assert_eq!(stub.borrow().view_count(), 1, "only the selected tab loads");
    b.execute(Command::SelectTab(4), now);
    assert_eq!(stub.borrow().view_count(), 2);
}

#[test]
fn old_background_tabs_are_unloaded_and_come_back() {
    let mut config = Config::default();
    config.memory.discard_background_after_mins = 30;
    let (mut b, stub, now) = browser_with(config);
    b.navigate_active("old.com", now);
    b.execute(Command::NewTab, now);
    b.pump(now);
    assert_eq!(stub.borrow().view_count(), 2);

    b.tick(now + Duration::from_secs(29 * 60));
    b.pump(now);
    assert_eq!(stub.borrow().view_count(), 2);
    assert_eq!(b.tabs()[0].state, LifecycleState::Frozen, "paused first");
    b.tick(now + Duration::from_secs(31 * 60));
    assert_eq!(stub.borrow().view_count(), 1);
    assert!(b.tabs()[0].view.is_none());
    assert_eq!(b.tabs()[0].url, "https://old.com/");

    b.execute(Command::SelectTab(1), now + Duration::from_secs(32 * 60));
    b.pump(now);
    assert_eq!(stub.borrow().view_count(), 2);
    assert_eq!(b.active_tab().unwrap().url, "https://old.com/");
}

#[test]
fn idle_background_tabs_pause_and_resume_when_selected() {
    let (mut b, stub, now) = browser();
    b.navigate_active("idle.com", now);
    let idle = view_of(&b, 0);
    b.execute(Command::NewTab, now);
    b.pump(now);

    b.tick(now + Duration::from_secs(4 * 60));
    b.pump(now);
    assert!(!stub.borrow().view(idle).unwrap().frozen);
    b.tick(now + Duration::from_secs(6 * 60));
    b.pump(now);
    assert!(stub.borrow().view(idle).unwrap().frozen);
    assert_eq!(b.tabs()[0].state, LifecycleState::Frozen);

    b.activate(0, now + Duration::from_secs(7 * 60));
    assert!(!stub.borrow().view(idle).unwrap().frozen);
    assert_eq!(b.tabs()[0].state, LifecycleState::Active);
}

#[test]
fn tabs_playing_media_are_never_paused_or_unloaded() {
    let mut config = Config::default();
    config.memory.discard_background_after_mins = 10;
    let (mut b, stub, now) = browser_with(config);
    b.navigate_active("music.com", now);
    let music = view_of(&b, 0);
    stub.borrow_mut().simulate_media(music, true);
    b.execute(Command::NewTab, now);
    b.pump(now);

    for mins in [6, 12, 30, 60] {
        b.tick(now + Duration::from_secs(mins * 60));
        b.pump(now + Duration::from_secs(mins * 60));
    }
    b.execute(Command::UnloadBackgroundTabs, now);
    b.pump(now);
    assert!(b.tabs()[0].view.is_some(), "still loaded");
    assert!(!stub.borrow().view(music).unwrap().frozen);
}

#[test]
fn a_crashed_background_tab_reloads_when_selected() {
    let (mut b, stub, now) = browser();
    b.navigate_active("crashy.com", now);
    let crashy = view_of(&b, 0);
    b.execute(Command::NewTab, now);
    b.pump(now);
    stub.borrow_mut().simulate_crash(crashy);
    b.pump(now);
    assert!(b.tabs()[0].view.is_none());
    b.activate(0, now);
    b.pump(now);
    assert!(b.tabs()[0].view.is_some());
    assert_eq!(b.tabs()[0].url, "https://crashy.com/");
}

#[test]
fn a_crashed_selected_tab_says_so() {
    let (mut b, stub, now) = browser();
    let view = view_of(&b, 0);
    stub.borrow_mut().simulate_crash(view);
    b.pump(now);
    assert!(
        b.active_tab()
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains("stopped working")
    );
}

#[test]
fn unload_command_frees_all_but_selected_and_pinned_tabs() {
    let (mut b, stub, now) = browser();
    b.navigate_active("pinned.com", now);
    b.execute(Command::TogglePinTab, now);
    for site in ["a.com", "b.com"] {
        b.execute(Command::NewTab, now);
        b.navigate_active(site, now);
    }
    b.pump(now);
    assert_eq!(stub.borrow().view_count(), 3);

    b.execute(Command::UnloadBackgroundTabs, now);
    b.pump(now);
    assert_eq!(stub.borrow().view_count(), 2, "pinned and selected stay");
    assert_eq!(b.tabs().len(), 3);
    assert!(
        b.tabs()
            .iter()
            .any(|t| t.url == "https://a.com/" && t.view.is_none())
    );

    let a = b
        .tabs()
        .iter()
        .position(|t| t.url == "https://a.com/")
        .unwrap();
    b.activate(a, now);
    b.pump(now);
    assert_eq!(stub.borrow().view_count(), 3, "it reloads when selected");
}

#[test]
fn page_closing_itself_closes_its_tab() {
    let (mut b, stub, now) = browser();
    b.execute(Command::NewTab, now);
    let view = view_of(&b, 1);
    stub.borrow_mut().close_view(view);
    b.pump(now);
    assert_eq!(b.tabs().len(), 1);
}

#[test]
fn resizing_moves_the_active_view() {
    let (mut b, stub, _) = browser();
    let rect = Rect::new(240, 40, 1000, 700);
    b.set_content_rect(rect);
    assert_eq!(stub.borrow().view(view_of(&b, 0)).unwrap().bounds, rect);
}

#[test]
fn session_reflects_tabs() {
    let (mut b, _, now) = browser();
    b.navigate_active("a.com", now);
    b.pump(now);
    assert!(b.take_session_dirty());
    assert!(!b.take_session_dirty());
    let s = b.session();
    assert_eq!(s.tabs[0].url, "https://a.com/");
}

#[test]
fn shutdown_closes_views_without_blocking() {
    let (mut b, stub, now) = browser();
    b.execute(Command::NewTab, now);
    assert_eq!(stub.borrow().view_count(), 2);
    b.begin_shutdown();
    assert!(b.shutdown_ready());
    assert_eq!(stub.borrow().view_count(), 0);
}

#[test]
fn overlay_hides_pages_until_closed() {
    let (mut b, stub, now) = browser();
    let first = view_of(&b, 0);
    b.set_overlay(true);
    assert!(!stub.borrow().view(first).unwrap().visible);
    // Switching tabs under the overlay keeps pages hidden.
    b.execute(Command::NewTab, now);
    let second = view_of(&b, 1);
    assert!(!stub.borrow().view(second).unwrap().visible);
    b.set_overlay(false);
    assert!(stub.borrow().view(second).unwrap().visible);
}
