//! The Chrust window: tab strip, toolbar, address bar and command palette,
//! drawn with egui on the GPU, with the page engine's views placed inside.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrust_core::config::{Config, ConfigWatcher, PageEngine, TabLayout, Theme};
use chrust_core::session::Session;
use chrust_core::{Browser, Command, UiRequest};
use chrust_engine::raw_window_handle::HasWindowHandle;
use chrust_engine::{Engine, ParentWindow, Rect, Waker};
use chrust_engine_stub::StubEngine;
use eframe::egui;

use crate::memory_meter::MemoryMeter;
use crate::palette::{self, Palette};
use crate::paths::Paths;
use crate::settings::SettingsPage;
use crate::{Args, EngineChoice};

const CONFIG_POLL: Duration = Duration::from_secs(1);
const LIFECYCLE_TICK: Duration = Duration::from_secs(30);
const SESSION_SAVE: Duration = Duration::from_secs(10);
const TAB_WIDTH: f32 = 180.0;
/// How long to wait for pages to close on exit before giving up on them.
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Where the app is in closing down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exit {
    Running,
    /// Pages are closing; the window is hidden but the event loop keeps
    /// running, which Chromium needs to tear its windows down.
    Closing(Instant),
    Done,
}

/// Something the user did this frame, applied after drawing.
#[derive(Debug, Clone)]
enum Action {
    Run(Command),
    Activate(usize),
    Close(usize),
    TogglePin(usize),
    Navigate(String),
    Palette(palette::Action),
    ClosePalette,
    CloseSettings,
}

#[derive(Debug, Default)]
struct Omnibox {
    text: String,
    editing: bool,
    request_focus: bool,
}

pub struct ChrustApp {
    browser: Browser,
    parent: Option<ParentWindow>,
    attached: bool,
    omnibox: Omnibox,
    palette: Option<Palette>,
    watcher: ConfigWatcher,
    config_error: Option<String>,
    paths: Paths,
    last_config_poll: Instant,
    last_tick: Instant,
    last_session_save: Instant,
    window_title: String,
    applied_appearance: Option<(Theme, f32)>,
    exit: Exit,
    settings: Option<SettingsPage>,
    is_stub: bool,
    memory: MemoryMeter,
}

type AppError = Box<dyn std::error::Error + Send + Sync>;

impl ChrustApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        args: Args,
        paths: Paths,
        config: Config,
        config_error: Option<String>,
    ) -> Result<Self, AppError> {
        let ctx = cc.egui_ctx.clone();
        let waker: Waker = Arc::new(move || ctx.request_repaint());
        let choice = args.engine.unwrap_or(match config.engine.page_engine {
            PageEngine::Servo if cfg!(feature = "servo") => EngineChoice::Servo,
            _ if cfg!(feature = "cef") => EngineChoice::Chromium,
            _ if cfg!(feature = "servo") => EngineChoice::Servo,
            _ => EngineChoice::Stub,
        });
        let engine = start_engine(choice, &paths, &config, waker)?;
        tracing::info!(engine = %engine.name(), "engine ready");

        let parent = cc
            .window_handle()
            .ok()
            .map(|h| ParentWindow { handle: h.as_raw() });

        let now = Instant::now();
        let mut browser = Browser::new(engine, config);
        browser.open_startup_tabs(Session::load(&paths.session_file), &args.urls, now);

        Ok(Self {
            browser,
            parent,
            attached: false,
            omnibox: Omnibox::default(),
            palette: None,
            watcher: ConfigWatcher::new(paths.config_file.clone()),
            config_error,
            paths,
            last_config_poll: now,
            last_tick: now,
            last_session_save: now,
            window_title: String::new(),
            applied_appearance: None,
            exit: Exit::Running,
            settings: None,
            is_stub: choice == EngineChoice::Stub,
            memory: MemoryMeter::start(cc.egui_ctx.clone()),
        })
    }

    fn handle_request(&mut self, request: UiRequest, ctx: &egui::Context) {
        match request {
            UiRequest::FocusAddressBar => {
                self.palette = None;
                self.omnibox.request_focus = true;
                self.browser.focus_page(false);
            }
            UiRequest::OpenCommandPalette => {
                self.palette = Some(Palette::open());
                self.browser.focus_page(false);
            }
            UiRequest::OpenSettings => {
                self.palette = None;
                self.settings = Some(SettingsPage::new(self.browser.config()));
                self.browser.set_overlay(true);
            }
            UiRequest::Quit => self.start_exit(ctx),
        }
        ctx.request_repaint();
    }

    fn apply(&mut self, action: Action, ctx: &egui::Context) {
        let now = Instant::now();
        let request = match action {
            Action::Run(command) => self.browser.execute(command, now),
            Action::Activate(i) => {
                self.browser.activate(i, now);
                None
            }
            Action::Close(i) => self.browser.close_tab(i, now),
            Action::TogglePin(i) => {
                self.browser.toggle_pin(i);
                None
            }
            Action::Navigate(input) => {
                self.close_settings();
                self.browser.navigate_active(&input, now);
                self.omnibox.editing = false;
                self.browser.focus_page(true);
                None
            }
            Action::Palette(palette_action) => {
                self.palette = None;
                if !matches!(palette_action, palette::Action::Run(_)) {
                    self.close_settings();
                }
                match palette_action {
                    palette::Action::Run(command) => self.browser.execute(command, now),
                    palette::Action::SwitchToTab(i) => {
                        self.browser.activate(i, now);
                        self.browser.focus_page(true);
                        None
                    }
                    palette::Action::Open(input) => {
                        self.browser.navigate_active(&input, now);
                        self.browser.focus_page(true);
                        None
                    }
                }
            }
            Action::ClosePalette => {
                self.palette = None;
                self.browser.focus_page(true);
                None
            }
            Action::CloseSettings => {
                self.close_settings();
                None
            }
        };
        if let Some(request) = request {
            self.handle_request(request, ctx);
        }
    }

    fn apply_appearance(&mut self, ctx: &egui::Context) {
        let appearance = &self.browser.config().appearance;
        let wanted = (appearance.theme, appearance.ui_scale.clamp(0.5, 3.0));
        if self.applied_appearance == Some(wanted) {
            return;
        }
        ctx.set_theme(match wanted.0 {
            Theme::System => egui::ThemePreference::System,
            Theme::Dark => egui::ThemePreference::Dark,
            Theme::Light => egui::ThemePreference::Light,
        });
        ctx.set_zoom_factor(wanted.1);
        self.applied_appearance = Some(wanted);
    }

    /// Browser shortcuts typed while Chrust's own UI has keyboard focus.
    /// (Shortcuts typed inside a page come from the engine instead.)
    fn handle_keys(&mut self, ctx: &egui::Context, text_focused: bool) -> Vec<UiRequest> {
        let mut requests = Vec::new();
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            if key == egui::Key::Escape && (text_focused || self.palette.is_some()) {
                // Escape belongs to the text field or palette.
                continue;
            }
            let Some(chord) = crate::input::chord(key, modifiers) else {
                continue;
            };
            if text_focused
                && !chord.primary
                && !chord.alt
                && !matches!(chord.key, chrust_engine::Key::F(_))
            {
                // Plain keys are typing, not shortcuts.
                continue;
            }
            if let Some(request) = self.browser.handle_key(chord, Instant::now()) {
                ctx.input_mut(|i| i.consume_key(modifiers, key));
                requests.extend(request);
            }
        }
        requests
    }

    fn periodic(&mut self, now: Instant) {
        if now.duration_since(self.last_config_poll) >= CONFIG_POLL {
            self.last_config_poll = now;
            match self.watcher.poll() {
                Some(Ok(config)) => {
                    tracing::info!("chrust.toml changed; applying");
                    self.browser.set_config(config);
                    self.config_error = None;
                }
                Some(Err(e)) => self.config_error = Some(e.to_string()),
                None => {}
            }
        }
        if now.duration_since(self.last_tick) >= LIFECYCLE_TICK {
            self.last_tick = now;
            self.browser.tick(now);
        }
        if now.duration_since(self.last_session_save) >= SESSION_SAVE {
            self.last_session_save = now;
            self.save_session_if_dirty();
        }
    }

    fn save_session_if_dirty(&mut self) {
        if self.browser.take_session_dirty()
            && let Err(e) = self.browser.session().save(&self.paths.session_file)
        {
            tracing::warn!("could not save open tabs: {e}");
        }
    }

    fn close_settings(&mut self) {
        if self.settings.take().is_some() {
            self.browser.set_overlay(false);
        }
    }

    fn settings_page(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let Some(page) = self.settings.as_mut() else {
            return Vec::new();
        };
        let path = self.paths.config_file.display().to_string();
        let outcome = page.ui(ui, &self.browser, &path, self.memory.latest());
        if outcome.changed {
            let config = page.draft.clone();
            if let Err(e) = config.save(&self.paths.config_file) {
                self.config_error = Some(format!("Could not save settings: {e}"));
            }
            self.browser.set_config(config);
        }
        if outcome.open_file {
            open_in_os(&self.paths.config_file);
        }
        if outcome.unload_tabs {
            self.browser
                .execute(Command::UnloadBackgroundTabs, Instant::now());
        }
        if outcome.close {
            vec![Action::CloseSettings]
        } else {
            Vec::new()
        }
    }

    /// Starts closing: saves the tabs, hides the window and asks every page
    /// to close. The event loop keeps running until they have, because
    /// Chromium tears its windows down with messages to this thread; waiting
    /// here instead is what froze the browser when closing during a video.
    fn start_exit(&mut self, ctx: &egui::Context) {
        if self.exit != Exit::Running {
            return;
        }
        if let Err(e) = self.browser.session().save(&self.paths.session_file) {
            tracing::warn!("could not save open tabs: {e}");
        }
        self.browser.begin_shutdown();
        self.exit = Exit::Closing(Instant::now());
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        ctx.request_repaint();
    }

    fn finish_exit(&mut self) {
        if self.exit == Exit::Done {
            return;
        }
        self.exit = Exit::Done;
        self.browser.shutdown();
    }

    // ----- drawing -----------------------------------------------------------

    fn tab_strip(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::ScrollArea::horizontal()
            .id_salt("tab-strip")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, tab) in self.browser.tabs().iter().enumerate() {
                        self.tab_button(ui, i, TAB_WIDTH, actions);
                        let _ = tab;
                    }
                    if ui
                        .button("+")
                        .on_hover_text(self.hint(Command::NewTab))
                        .clicked()
                    {
                        actions.push(Action::Run(Command::NewTab));
                    }
                });
            });
    }

    fn tab_list(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::ScrollArea::vertical()
            .id_salt("tab-list")
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    let width = ui.available_width();
                    for i in 0..self.browser.tabs().len() {
                        self.tab_button(ui, i, width, actions);
                    }
                    if ui.button("+  New tab").clicked() {
                        actions.push(Action::Run(Command::NewTab));
                    }
                });
            });
    }

    fn tab_button(&self, ui: &mut egui::Ui, i: usize, width: f32, actions: &mut Vec<Action>) {
        let tab = &self.browser.tabs()[i];
        let selected = i == self.browser.active_index();
        let mut title = String::new();
        if tab.pinned {
            title.push_str("📌 ");
        }
        if tab.is_loading {
            title.push_str("… ");
        }
        title.push_str(tab.display_title());
        ui.horizontal(|ui| {
            let close_width = 22.0;
            let label = egui::Button::selectable(selected, truncate(&title, 40))
                .min_size(egui::vec2((width - close_width).max(40.0), 0.0))
                .truncate();
            let response = ui.add(label).on_hover_text(&tab.url);
            if response.clicked() {
                actions.push(Action::Activate(i));
            }
            if response.middle_clicked() {
                actions.push(Action::Close(i));
            }
            if response.double_clicked() {
                actions.push(Action::TogglePin(i));
            }
            if ui.small_button("×").on_hover_text("Close tab").clicked() {
                actions.push(Action::Close(i));
            }
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let (can_back, can_forward, loading, url) = self
            .browser
            .active_tab()
            .map(|t| (t.can_go_back, t.can_go_forward, t.is_loading, t.url.clone()))
            .unwrap_or_default();
        let back_hint = self.hint(Command::Back);
        let forward_hint = self.hint(Command::Forward);
        let reload_hint = self.hint(Command::Reload);
        let palette_hint = self.hint(Command::CommandPalette);
        let settings_hint = self.hint(Command::OpenSettings);

        ui.horizontal(|ui| {
            if ui
                .add_enabled(can_back, egui::Button::new("⬅"))
                .on_hover_text(back_hint)
                .clicked()
            {
                actions.push(Action::Run(Command::Back));
            }
            if ui
                .add_enabled(can_forward, egui::Button::new("➡"))
                .on_hover_text(forward_hint)
                .clicked()
            {
                actions.push(Action::Run(Command::Forward));
            }
            if loading {
                if ui.button("✖").on_hover_text("Stop").clicked() {
                    actions.push(Action::Run(Command::Stop));
                }
            } else if ui.button("⟳").on_hover_text(reload_hint).clicked() {
                actions.push(Action::Run(Command::Reload));
            }
            if ui.button("🏠").on_hover_text("Home page").clicked() {
                actions.push(Action::Run(Command::Home));
            }

            let usage = self.memory.latest();
            let menu_width = if usage.is_some() { 64.0 + 76.0 } else { 64.0 };
            if !self.omnibox.editing {
                self.omnibox.text = url;
            }
            let id = egui::Id::unique("omnibox");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.omnibox.text)
                    .id(id)
                    .hint_text("Search or type a web address")
                    .desired_width(ui.available_width() - menu_width),
            );
            if std::mem::take(&mut self.omnibox.request_focus) {
                response.request_focus();
                select_all(ui.ctx(), id, &self.omnibox.text);
            }
            if response.gained_focus() {
                self.omnibox.editing = true;
                select_all(ui.ctx(), id, &self.omnibox.text);
                actions.push(Action::Run(Command::FocusAddressBar));
            }
            if response.lost_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    actions.push(Action::Navigate(self.omnibox.text.clone()));
                } else {
                    // Escape or a click elsewhere: drop the edit.
                    self.omnibox.editing = false;
                }
            }

            if let Some(usage) = usage {
                let hint = match usage.processes.saturating_sub(1) {
                    0 => "Memory used by Chrust.".to_owned(),
                    n => format!("Memory used by Chrust and its {n} Chromium processes."),
                } + "\nClick to unload background tabs.";
                let button = egui::Button::new(egui::RichText::new(usage.short()).small().weak())
                    .frame(false)
                    .min_size(egui::vec2(68.0, 0.0));
                if ui.add(button).on_hover_text(hint).clicked() {
                    actions.push(Action::Run(Command::UnloadBackgroundTabs));
                }
            }
            if ui.button("☰").on_hover_text(palette_hint).clicked() {
                actions.push(Action::Run(Command::CommandPalette));
            }
            if ui.button("⚙").on_hover_text(settings_hint).clicked() {
                actions.push(Action::Run(Command::OpenSettings));
            }
        });
    }

    fn palette_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(palette) = self.palette.as_mut() else {
            return;
        };
        let id = egui::Id::unique("palette-query");
        let response = ui.add(
            egui::TextEdit::singleline(&mut palette.query)
                .id(id)
                .hint_text("Type a command, a tab name, or an address")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut palette.needs_focus) {
            response.request_focus();
        }
        if response.changed() {
            palette.selected = 0;
        }
        let entries = palette.entries(&self.browser);
        let (down, up, enter, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        if down {
            palette.selected = (palette.selected + 1).min(entries.len().saturating_sub(1));
        }
        if up {
            palette.selected = palette.selected.saturating_sub(1);
        }
        if escape {
            actions.push(Action::ClosePalette);
            return;
        }
        if enter {
            if let Some(entry) = entries.get(palette.selected) {
                actions.push(Action::Palette(entry.action.clone()));
            }
            return;
        }
        if !response.has_focus() && !response.lost_focus() && !palette.needs_focus {
            response.request_focus();
        }
        egui::ScrollArea::vertical()
            .max_height(260.0)
            .id_salt("palette-entries")
            .show(ui, |ui| {
                for (i, entry) in entries.iter().enumerate().take(60) {
                    ui.horizontal(|ui| {
                        let r = ui.add(egui::Button::selectable(
                            i == palette.selected,
                            truncate(&entry.label, 80),
                        ));
                        ui.weak(truncate(&entry.hint, 60));
                        if r.clicked() {
                            actions.push(Action::Palette(entry.action.clone()));
                        }
                        if i == palette.selected && (up || down) {
                            r.scroll_to_me(None);
                        }
                    });
                }
            });
    }

    fn hint(&self, command: Command) -> String {
        match self.browser.keymap().chord_for(command) {
            Some(chord) => format!("{} ({chord})", command.label()),
            None => command.label(),
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match self.browser.active_tab() {
            Some(tab) => format!("{} - Chrust", tab.display_title()),
            None => "Chrust".to_owned(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }
}

impl eframe::App for ChrustApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        match self.exit {
            Exit::Running => {}
            Exit::Closing(since) => {
                self.browser.pump(Instant::now());
                if self.browser.shutdown_ready() || since.elapsed() >= EXIT_TIMEOUT {
                    self.finish_exit();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(15));
                }
                return;
            }
            Exit::Done => return,
        }
        let now = Instant::now();
        let (pump, requests) = self.browser.pump(now);
        for request in requests {
            self.handle_request(request, ctx);
        }
        self.periodic(now);
        let next = pump.next_pump_in.unwrap_or(CONFIG_POLL).min(CONFIG_POLL);
        ctx.request_repaint_after(next);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && self.exit != Exit::Done {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.start_exit(&ctx);
        }
        if self.exit != Exit::Running {
            return;
        }
        self.apply_appearance(&ctx);

        let text_focused = ctx.memory(|m| m.focused().is_some());
        for request in self.handle_keys(&ctx, text_focused) {
            self.handle_request(request, &ctx);
        }

        let mut actions = Vec::new();
        let layout = self.browser.config().tabs.layout;

        if layout == TabLayout::Horizontal {
            egui::Panel::top("tabs").show(ui, |ui| self.tab_strip(ui, &mut actions));
        }
        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui, &mut actions));
        if self.palette.is_some() {
            egui::Panel::top("palette").show(ui, |ui| self.palette_panel(ui, &mut actions));
        }
        let error = self
            .browser
            .active_tab()
            .and_then(|t| t.error.clone())
            .or_else(|| self.config_error.clone());
        if let Some(error) = error {
            egui::Panel::bottom("error").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(ui.visuals().warn_fg_color, error);
                    if ui.button("Retry").clicked() {
                        actions.push(Action::Run(Command::Reload));
                    }
                });
            });
        }
        if layout == TabLayout::Vertical {
            let width = self.browser.config().tabs.vertical_width;
            egui::Panel::left("tab-list")
                .default_size(width)
                .resizable(true)
                .show(ui, |ui| self.tab_list(ui, &mut actions));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let area = ui.max_rect();
                let rect = to_physical(area, ctx.pixels_per_point());
                if !self.attached {
                    if let Some(parent) = self.parent {
                        self.browser.attach(parent, rect, Instant::now());
                        self.attached = true;
                    }
                } else {
                    self.browser.set_content_rect(rect);
                }
                if self.settings.is_some() {
                    egui::Frame::central_panel(ui.style()).show(ui, |ui| {
                        actions.extend(self.settings_page(ui));
                    });
                } else if self.is_stub {
                    ui.centered_and_justified(|ui| {
                        let url = self.browser.active_tab().map(|t| t.url.as_str()).unwrap_or("");
                        ui.label(format!(
                            "Stub engine: no pages are drawn.\n\n{url}\n\nRun without --engine stub to browse with Chromium."
                        ));
                    });
                }
            });

        for action in actions {
            self.apply(action, &ctx);
        }
        self.update_title(&ctx);
    }

    fn on_exit(&mut self) {
        if self.exit == Exit::Running {
            let _ = self.browser.session().save(&self.paths.session_file);
            self.browser.begin_shutdown();
        }
        self.finish_exit();
    }
}

fn engine_config(paths: &Paths, config: &Config, waker: Waker) -> chrust_engine::EngineConfig {
    chrust_engine::EngineConfig {
        profile_dir: paths.engine_dir.clone(),
        waker,
        remote_debugging_port: (config.engine.remote_debugging_port != 0)
            .then_some(config.engine.remote_debugging_port),
        locale: (!config.engine.locale.is_empty()).then(|| config.engine.locale.clone()),
        renderer_process_limit: match config.memory.max_page_processes {
            0 if config.memory.low_memory_mode => Some(4),
            0 => None,
            n => Some(n),
        },
        low_memory: config.memory.low_memory_mode,
    }
}

fn start_engine(
    choice: EngineChoice,
    paths: &Paths,
    config: &Config,
    waker: Waker,
) -> Result<Box<dyn Engine>, AppError> {
    match choice {
        EngineChoice::Stub => Ok(Box::new(StubEngine::new())),
        #[cfg(feature = "cef")]
        EngineChoice::Chromium => Ok(Box::new(chrust_engine_cef::CefEngine::start(
            engine_config(paths, config, waker),
        )?)),
        #[cfg(not(feature = "cef"))]
        EngineChoice::Chromium => {
            let _ = engine_config(paths, config, waker);
            Err("this build has no Chromium engine".into())
        }
        #[cfg(feature = "servo")]
        EngineChoice::Servo => Ok(Box::new(chrust_engine_servo::ServoEngine::start(
            engine_config(paths, config, waker),
        )?)),
        #[cfg(not(feature = "servo"))]
        EngineChoice::Servo => Err("this build has no Servo engine".into()),
    }
}

/// Opens a file with the program the OS associates with it.
fn open_in_os(path: &std::path::Path) {
    let result = if cfg!(target_os = "windows") {
        std::process::Command::new("notepad.exe").arg(path).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .arg("-t")
            .arg(path)
            .spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path).spawn()
    };
    if let Err(e) = result {
        tracing::warn!("could not open {}: {e}", path.display());
    }
}

fn to_physical(r: egui::Rect, pixels_per_point: f32) -> Rect {
    let px = |v: f32| (v * pixels_per_point).round() as i32;
    let (x, y) = (px(r.min.x), px(r.min.y));
    Rect::new(x, y, px(r.max.x) - x, px(r.max.y) - y)
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let range = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text.chars().count()),
        );
        state.cursor.set_char_range(Some(range));
        state.store(ctx, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_rect_scales_and_rounds() {
        let r = egui::Rect::from_min_max(egui::pos2(0.0, 70.5), egui::pos2(640.0, 400.0));
        assert_eq!(to_physical(r, 1.5), Rect::new(0, 106, 960, 494));
    }

    #[test]
    fn truncates_long_titles() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdefgh", 5), "abcd…");
    }
}
