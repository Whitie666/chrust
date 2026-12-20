//! The Settings page: a friendly face on `chrust.toml`.
//!
//! Every change applies at once and is saved to the same file power users
//! edit by hand, so the two never disagree.

use chrust_core::config::{Config, PageEngine, TabLayout, Theme};
use chrust_core::{Browser, Command};
use eframe::egui;

use crate::memory_meter::{Usage, format_bytes};

/// Search engines offered in the menu: name and URL template.
const SEARCH_ENGINES: &[(&str, &str)] = &[
    ("Google", "https://www.google.com/search?q={query}"),
    ("DuckDuckGo", "https://duckduckgo.com/?q={query}"),
    ("Bing", "https://www.bing.com/search?q={query}"),
    ("Brave Search", "https://search.brave.com/search?q={query}"),
    ("Ecosia", "https://www.ecosia.org/search?q={query}"),
];

#[derive(Debug)]
pub struct SettingsPage {
    pub draft: Config,
}

/// What the page asks the app to do after drawing.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The draft changed: apply and save it.
    pub changed: bool,
    pub close: bool,
    pub open_file: bool,
    pub unload_tabs: bool,
}

impl SettingsPage {
    pub fn new(config: &Config) -> Self {
        Self {
            draft: config.clone(),
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        browser: &Browser,
        config_path: &str,
        usage: Option<Usage>,
    ) -> Outcome {
        let mut out = Outcome::default();
        let c = &mut self.draft;

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add_space(24.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(640.0);
                        ui.horizontal(|ui| {
                            ui.heading("Settings");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Done").clicked() {
                                    out.close = true;
                                }
                            });
                        });
                        ui.add_space(8.0);

                        section(ui, "On startup and new tabs", |ui| {
                            out.changed |= ui
                                .checkbox(&mut c.general.restore_session, "Reopen the tabs from last time")
                                .changed();
                            out.changed |= text_row(ui, "Home page", &mut c.general.homepage);
                            out.changed |= text_row(ui, "New tab page", &mut c.general.new_tab_url);
                        });

                        section(ui, "Search engine", |ui| {
                            let current = SEARCH_ENGINES
                                .iter()
                                .find(|(_, url)| *url == c.general.search_url)
                                .map_or("Custom", |(name, _)| *name);
                            egui::ComboBox::from_id_salt("search-engine")
                                .selected_text(current)
                                .show_ui(ui, |ui| {
                                    for (name, url) in SEARCH_ENGINES {
                                        if ui.selectable_label(current == *name, *name).clicked() {
                                            c.general.search_url = (*url).to_owned();
                                            out.changed = true;
                                        }
                                    }
                                });
                            out.changed |= text_row(ui, "Search URL", &mut c.general.search_url);
                            ui.weak("{query} is replaced by what you type in the address bar.");
                        });

                        section(ui, "Appearance", |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Theme");
                                for (value, label) in
                                    [(Theme::System, "System"), (Theme::Dark, "Dark"), (Theme::Light, "Light")]
                                {
                                    out.changed |= ui
                                        .radio_value(&mut c.appearance.theme, value, label)
                                        .changed();
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("Tabs");
                                out.changed |= ui
                                    .radio_value(&mut c.tabs.layout, TabLayout::Horizontal, "Across the top")
                                    .changed();
                                out.changed |= ui
                                    .radio_value(&mut c.tabs.layout, TabLayout::Vertical, "Down the side")
                                    .changed();
                            });
                            let scale = ui.add(
                                egui::Slider::new(&mut c.appearance.ui_scale, 0.75..=2.0)
                                    .text("Toolbar and tab size")
                                    .fixed_decimals(2),
                            );
                            // Rescaling while dragging moves the slider under the
                            // mouse, so apply when the drag ends.
                            out.changed |= scale.drag_stopped() || (scale.changed() && !scale.dragged());
                        });

                        section(ui, "Memory", |ui| {
                            ui.horizontal(|ui| {
                                match &usage {
                                    Some(u) if u.processes == 1 => {
                                        ui.label(format!("Chrust is using {}.", u.short()))
                                    }
                                    Some(u) => ui.label(format!(
                                        "Chrust is using {} across {} processes.",
                                        u.short(),
                                        u.processes
                                    )),
                                    None => ui.label("Measuring memory use…"),
                                };
                                if ui.button("Unload background tabs").clicked() {
                                    out.unload_tabs = true;
                                }
                            });
                            if let Some(u) = usage.as_ref().filter(|u| u.groups.len() > 1) {
                                egui::Grid::new("memory-breakdown")
                                    .num_columns(3)
                                    .spacing([16.0, 2.0])
                                    .show(ui, |ui| {
                                        for g in &u.groups {
                                            ui.weak(g.kind.label());
                                            ui.weak(format_bytes(g.bytes));
                                            ui.weak(if g.processes == 1 {
                                                "1 process".to_owned()
                                            } else {
                                                format!("{} processes", g.processes)
                                            });
                                            ui.end_row();
                                        }
                                    });
                            }
                            ui.add_space(4.0);
                            out.changed |= ui
                                .checkbox(&mut c.memory.low_memory_mode, "Low memory mode")
                                .changed();
                            ui.weak(
                                "Uses much less memory, at some cost in speed: Chromium's mode for low-RAM devices, a smaller JavaScript engine, and at most 4 page processes unless you set a number below. Applies after a restart.",
                            );
                            ui.add_space(4.0);
                            let limit = &mut c.memory.max_page_processes;
                            ui.horizontal(|ui| {
                                ui.label("Most page processes");
                                out.changed |= ui
                                    .add(
                                        egui::DragValue::new(limit)
                                            .range(0..=64)
                                            .custom_formatter(|n, _| {
                                                if n == 0.0 { "Automatic".into() } else { format!("{n:.0}") }
                                            }),
                                    )
                                    .changed();
                            });
                            ui.weak(if *limit == 0 {
                                "Automatic: Chromium decides, usually one process per site.".to_owned()
                            } else {
                                format!(
                                    "Up to {limit} page processes; more tabs then share one. Lower saves memory, but one busy page can slow its neighbours. Applies after a restart."
                                )
                            });
                            ui.add_space(4.0);
                            let pause = &mut c.memory.pause_background_after_mins;
                            ui.horizontal(|ui| {
                                ui.label("Pause background tabs after");
                                out.changed |= ui
                                    .add(egui::DragValue::new(pause).range(0..=1440).suffix(" min"))
                                    .changed();
                            });
                            ui.weak(if *pause == 0 {
                                "Off: background tabs keep running.".to_owned()
                            } else {
                                format!(
                                    "Tabs you haven't looked at for {pause} minutes stop running scripts and timers, and show again instantly. Tabs playing sound or video and pinned tabs keep running."
                                )
                            });
                            ui.add_space(4.0);
                            let mins = &mut c.memory.discard_background_after_mins;
                            ui.horizontal(|ui| {
                                ui.label("Unload background tabs after");
                                out.changed |= ui
                                    .add(egui::DragValue::new(mins).range(0..=1440).suffix(" min"))
                                    .changed();
                            });
                            ui.weak(if *mins == 0 {
                                "Off: background tabs stay loaded.".to_owned()
                            } else {
                                format!(
                                    "Tabs you haven't looked at for {mins} minutes are unloaded and reload when you return. Tabs playing sound or video, pinned tabs and loading tabs stay."
                                )
                            });
                        });

                        if cfg!(all(feature = "servo", feature = "cef")) {
                            section(ui, "Page engine", |ui| {
                                ui.horizontal(|ui| {
                                    let e = &mut c.engine.page_engine;
                                    out.changed |= ui
                                        .radio_value(e, PageEngine::Chromium, "Chromium")
                                        .changed();
                                    out.changed |= ui
                                        .radio_value(e, PageEngine::Servo, "Servo (experimental)")
                                        .changed();
                                });
                                ui.weak(
                                    "Servo is a web engine written in Rust. It runs all pages in one process and uses far less memory, but many sites don't work yet, and it has no video, audio or extensions. Applies after a restart.",
                                );
                            });
                        }

                        section(ui, "Developer", |ui| {
                            ui.horizontal(|ui| {
                                ui.label("DevTools remote debugging port");
                                out.changed |= ui
                                    .add(egui::DragValue::new(&mut c.engine.remote_debugging_port).range(0..=65535))
                                    .changed();
                            });
                            ui.weak("0 is off. Takes effect after a restart.");
                        });

                        section(ui, "Keyboard shortcuts", |ui| {
                            egui::Grid::new("shortcuts").striped(true).show(ui, |ui| {
                                for &command in Command::PALETTE {
                                    ui.label(command.label());
                                    ui.weak(
                                        browser
                                            .keymap()
                                            .chord_for(command)
                                            .map(|k| k.to_string())
                                            .unwrap_or_else(|| "–".into()),
                                    );
                                    ui.end_row();
                                }
                            });
                            ui.weak("Change shortcuts in the [keys] section of the settings file.");
                        });

                        section(ui, "Settings file", |ui| {
                            ui.label(config_path);
                            ui.horizontal(|ui| {
                                if ui.button("Open settings file").clicked() {
                                    out.open_file = true;
                                }
                                if ui.button("Reset all settings").clicked() {
                                    *c = Config::default();
                                    out.changed = true;
                                }
                            });
                        });
                        ui.add_space(24.0);
                    });
                });
            });
        out
    }
}

fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(12.0);
    ui.strong(title);
    ui.add_space(4.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        body(ui);
    });
}

/// A labelled text box. Reports a change when editing finishes, so the
/// browser isn't reconfigured on every keystroke.
fn text_row(ui: &mut egui::Ui, label: &str, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        ui.label(label);
        let r = ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
        r.lost_focus()
    })
    .inner
}
