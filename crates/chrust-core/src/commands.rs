//! Every browser action, and the key bindings that trigger them.

use std::collections::HashMap;

use chrust_engine::{Key, KeyChord};
use serde::{Deserialize, Serialize};

/// A browser action. Everything the user can do goes through one of these,
/// so the same action is reachable from keys, menus and the command palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Command {
    NewTab,
    CloseTab,
    ReopenClosedTab,
    DuplicateTab,
    TogglePinTab,
    NextTab,
    PreviousTab,
    /// Selects tab 1 to 8; 9 selects the last tab, as in Chrome.
    SelectTab(u8),
    Back,
    Forward,
    Reload,
    Stop,
    Home,
    FocusAddressBar,
    CommandPalette,
    OpenSettings,
    ToggleTabLayout,
    /// Unloads every tab except the selected and pinned ones, to free memory.
    UnloadBackgroundTabs,
    Quit,
}

impl Command {
    /// Commands listed in the command palette, in display order.
    pub const PALETTE: &'static [Command] = &[
        Command::NewTab,
        Command::CloseTab,
        Command::ReopenClosedTab,
        Command::DuplicateTab,
        Command::TogglePinTab,
        Command::NextTab,
        Command::PreviousTab,
        Command::Back,
        Command::Forward,
        Command::Reload,
        Command::Stop,
        Command::Home,
        Command::FocusAddressBar,
        Command::OpenSettings,
        Command::ToggleTabLayout,
        Command::UnloadBackgroundTabs,
        Command::Quit,
    ];

    pub fn label(self) -> String {
        match self {
            Command::NewTab => "New tab".into(),
            Command::CloseTab => "Close tab".into(),
            Command::ReopenClosedTab => "Reopen closed tab".into(),
            Command::DuplicateTab => "Duplicate tab".into(),
            Command::TogglePinTab => "Pin or unpin tab".into(),
            Command::NextTab => "Next tab".into(),
            Command::PreviousTab => "Previous tab".into(),
            Command::SelectTab(9) => "Go to last tab".into(),
            Command::SelectTab(n) => format!("Go to tab {n}"),
            Command::Back => "Back".into(),
            Command::Forward => "Forward".into(),
            Command::Reload => "Reload".into(),
            Command::Stop => "Stop loading".into(),
            Command::Home => "Home page".into(),
            Command::FocusAddressBar => "Focus address bar".into(),
            Command::CommandPalette => "Command palette".into(),
            Command::OpenSettings => "Settings".into(),
            Command::ToggleTabLayout => "Switch between vertical and horizontal tabs".into(),
            Command::UnloadBackgroundTabs => "Unload background tabs to free memory".into(),
            Command::Quit => "Quit Chrust".into(),
        }
    }

    /// Parses the kebab-case name used in `chrust.toml`, such as `new-tab`
    /// or `select-tab-3`.
    pub fn from_name(name: &str) -> Option<Command> {
        if let Some(n) = name.strip_prefix("select-tab-") {
            return n
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=9).contains(n))
                .map(Command::SelectTab);
        }
        serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
    }
}

/// Maps key chords to commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    bindings: HashMap<KeyChord, Command>,
}

impl Default for Keymap {
    fn default() -> Self {
        let p = |k| KeyChord::new(k).primary();
        let mut bindings = HashMap::from([
            (p(Key::Char('T')), Command::NewTab),
            (p(Key::Char('W')), Command::CloseTab),
            (p(Key::F(4)), Command::CloseTab),
            (p(Key::Char('T')).shift(), Command::ReopenClosedTab),
            (p(Key::Tab), Command::NextTab),
            (p(Key::PageDown), Command::NextTab),
            (p(Key::Tab).shift(), Command::PreviousTab),
            (p(Key::PageUp), Command::PreviousTab),
            (KeyChord::new(Key::Left).alt(), Command::Back),
            (KeyChord::new(Key::Right).alt(), Command::Forward),
            (KeyChord::new(Key::F(5)), Command::Reload),
            (p(Key::Char('R')), Command::Reload),
            (KeyChord::new(Key::Escape), Command::Stop),
            (KeyChord::new(Key::Home).alt(), Command::Home),
            (p(Key::Char('L')), Command::FocusAddressBar),
            (
                KeyChord::new(Key::Char('D')).alt(),
                Command::FocusAddressBar,
            ),
            (KeyChord::new(Key::F(6)), Command::FocusAddressBar),
            (p(Key::Char('K')), Command::CommandPalette),
            (p(Key::Char('P')).shift(), Command::OpenSettings),
            (p(Key::Char('B')).shift(), Command::ToggleTabLayout),
            (p(Key::Char('Q')).shift(), Command::Quit),
        ]);
        for n in 1..=9u8 {
            let digit = char::from(b'0' + n);
            bindings.insert(p(Key::Char(digit)), Command::SelectTab(n));
        }
        Self { bindings }
    }
}

impl Keymap {
    pub fn empty() -> Self {
        Self {
            bindings: HashMap::new(),
        }
    }

    pub fn bind(&mut self, chord: KeyChord, command: Command) {
        self.bindings.insert(chord, command);
    }

    pub fn unbind(&mut self, chord: &KeyChord) {
        self.bindings.remove(chord);
    }

    pub fn lookup(&self, chord: &KeyChord) -> Option<Command> {
        self.bindings.get(chord).copied()
    }

    /// The first chord bound to `command`, for showing in menus.
    pub fn chord_for(&self, command: Command) -> Option<KeyChord> {
        let mut chords: Vec<KeyChord> = self
            .bindings
            .iter()
            .filter(|(_, c)| **c == command)
            .map(|(k, _)| *k)
            .collect();
        // Prefer the simplest, best-known chord, so menus show Ctrl+T rather
        // than Ctrl+Shift+T, and Ctrl+W rather than Ctrl+F4.
        chords.sort_by_key(|k| {
            (
                u8::from(k.shift) + u8::from(k.alt),
                !matches!(k.key, Key::Char(_)),
                k.to_string(),
            )
        });
        chords.into_iter().next()
    }

    /// Chords that must reach the shell even while a page has focus.
    /// Escape is left to pages, which use it for dialogs and full screen.
    pub fn engine_shortcuts(&self) -> Vec<KeyChord> {
        self.bindings
            .keys()
            .filter(|k| k.key != Key::Escape || k.primary || k.alt)
            .copied()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_keymap_has_chrome_shortcuts() {
        let km = Keymap::default();
        assert_eq!(km.lookup(&"Ctrl+T".parse().unwrap()), Some(Command::NewTab));
        assert_eq!(
            km.lookup(&"Ctrl+Shift+T".parse().unwrap()),
            Some(Command::ReopenClosedTab)
        );
        assert_eq!(
            km.lookup(&"Ctrl+9".parse().unwrap()),
            Some(Command::SelectTab(9))
        );
        assert_eq!(
            km.lookup(&"Ctrl+K".parse().unwrap()),
            Some(Command::CommandPalette)
        );
    }

    #[test]
    fn command_names_parse() {
        assert_eq!(Command::from_name("new-tab"), Some(Command::NewTab));
        assert_eq!(
            Command::from_name("select-tab-3"),
            Some(Command::SelectTab(3))
        );
        assert_eq!(Command::from_name("select-tab-0"), None);
        assert_eq!(Command::from_name("explode"), None);
    }

    #[test]
    fn chord_for_prefers_simple_chords() {
        let km = Keymap::default();
        assert_eq!(
            km.chord_for(Command::Reload).unwrap().to_string(),
            if cfg!(target_os = "macos") {
                "Cmd+R"
            } else {
                "Ctrl+R"
            }
        );
    }

    #[test]
    fn chord_for_prefers_letters_over_function_keys() {
        let km = Keymap::default();
        let close = km.chord_for(Command::CloseTab).unwrap();
        assert_eq!(close.key, Key::Char('W'));
    }

    #[test]
    fn plain_escape_stays_with_pages() {
        let km = Keymap::default();
        assert!(!km.engine_shortcuts().contains(&KeyChord::new(Key::Escape)));
    }
}
