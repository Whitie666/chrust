//! `chrust.toml`: every user setting in one plain-text file.
//!
//! Missing keys take their defaults, so an empty file is a valid config.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::commands::{Command, Keymap};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub tabs: Tabs,
    pub memory: Memory,
    pub appearance: Appearance,
    pub engine: EngineSettings,
    /// Extra key bindings, such as `"Ctrl+Shift+N" = "new-tab"`. Use the
    /// command `"none"` to remove a default binding.
    pub keys: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub homepage: String,
    pub new_tab_url: String,
    /// Search URL with `{query}` where the search terms go.
    pub search_url: String,
    pub restore_session: bool,
}

impl Default for General {
    fn default() -> Self {
        Self {
            homepage: "https://www.google.com/".into(),
            new_tab_url: "https://www.google.com/".into(),
            search_url: "https://www.google.com/search?q={query}".into(),
            restore_session: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum TabLayout {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tabs {
    pub layout: TabLayout,
    /// Width of the vertical tab sidebar, in points.
    pub vertical_width: f32,
}

impl Default for Tabs {
    fn default() -> Self {
        Self {
            layout: TabLayout::Horizontal,
            vertical_width: 240.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Memory {
    /// Background tabs untouched for this many minutes are paused: scripts
    /// and timers stop, but the page stays and shows again at once. Tabs
    /// playing sound or video, pinned tabs and loading tabs keep running.
    /// 0 turns it off.
    pub pause_background_after_mins: u32,
    /// Background tabs untouched for this many minutes are unloaded and
    /// reload when selected again. 0 turns it off. Pinned and loading tabs
    /// are never unloaded.
    pub discard_background_after_mins: u32,
    /// Most page processes Chromium may run (0 = Chromium decides). Applies
    /// after a restart.
    pub max_page_processes: u32,
    /// Trade some speed for much less memory. Applies after a restart.
    pub low_memory_mode: bool,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            pause_background_after_mins: 5,
            discard_background_after_mins: 30,
            max_page_processes: 0,
            low_memory_mode: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub theme: Theme,
    /// Multiplies the size of the browser's own UI; pages are not affected.
    pub ui_scale: f32,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            ui_scale: 1.0,
        }
    }
}

/// Which engine draws pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PageEngine {
    #[default]
    Chromium,
    /// Experimental: much lighter, but many sites don't work yet.
    Servo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct EngineSettings {
    /// Applies after a restart. Builds without Servo always use Chromium.
    pub page_engine: PageEngine,
    /// DevTools remote debugging port. 0 turns it off.
    pub remote_debugging_port: u16,
    /// Page language, such as `en-US`. Empty uses the system language.
    pub locale: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path} is not valid: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
}

/// A problem with one `[keys]` entry. The rest of the config still applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyWarning(pub String);

impl Config {
    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    /// Loads the config file, or the defaults if it does not exist.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text).map_err(|e| ConfigError::Parse {
                path: path.to_owned(),
                source: Box::new(e),
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(ConfigError::Read {
                path: path.to_owned(),
                source: e,
            }),
        }
    }

    /// Writes the config to `path` as TOML, as the Settings page does.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let body = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        let text = format!(
            "# Chrust settings, saved from the Settings page. You can edit this file;\n\
             # changes apply as soon as you save it.\n\n{body}"
        );
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    /// The default keymap with the user's `[keys]` applied.
    pub fn keymap(&self) -> (Keymap, Vec<KeyWarning>) {
        let mut keymap = Keymap::default();
        let mut warnings = Vec::new();
        for (chord_text, command_name) in &self.keys {
            let Ok(chord) = chord_text.parse() else {
                warnings.push(KeyWarning(format!("unknown key chord {chord_text:?}")));
                continue;
            };
            if command_name == "none" {
                keymap.unbind(&chord);
            } else if let Some(command) = Command::from_name(command_name) {
                keymap.bind(chord, command);
            } else {
                warnings.push(KeyWarning(format!(
                    "unknown command {command_name:?} for {chord_text}"
                )));
            }
        }
        (keymap, warnings)
    }
}

/// The commented config written on first run, so users can see every option.
pub const DEFAULT_CONFIG_FILE: &str = r#"# Chrust settings. Changes apply as soon as you save this file.
# Delete a line to go back to its default.

[general]
homepage = "https://www.google.com/"
new_tab_url = "https://www.google.com/"
# {query} is replaced by what you type in the address bar.
search_url = "https://www.google.com/search?q={query}"
restore_session = true

[tabs]
# "horizontal" or "vertical". Ctrl+Shift+B switches at any time.
layout = "horizontal"
vertical_width = 240.0

[memory]
# Pause background tabs untouched for this many minutes (0 = never): their
# scripts and timers stop, but they show again at once. Tabs playing sound
# or video, pinned tabs and loading tabs keep running.
pause_background_after_mins = 5
# Unload background tabs untouched for this many minutes (0 = never); they
# reload when selected. Tabs playing sound or video, pinned tabs and loading
# tabs are never unloaded.
discard_background_after_mins = 30
# Most page processes Chromium may run (0 = let Chromium decide). Lower
# saves memory, but tabs then share processes. Applies after a restart.
max_page_processes = 0
# Trade some speed for much less memory: Chromium's low-RAM device mode, a
# size-optimised JavaScript engine, and at most 4 page processes unless set
# above. Applies after a restart.
low_memory_mode = false

[appearance]
# "system", "dark" or "light".
theme = "system"
ui_scale = 1.0

[engine]
# "chromium", or "servo" for the experimental Servo engine (builds that
# include it). Applies after a restart.
page_engine = "chromium"
# DevTools remote debugging port (0 = off).
remote_debugging_port = 0
# Page language such as "en-US" (empty = system language).
locale = ""

[keys]
# Add or change shortcuts. "Ctrl" means Cmd on macOS. Use "none" to unbind.
# "Ctrl+Shift+N" = "new-tab"
# "Ctrl+Q" = "none"
"#;

/// Watches the config file and reports when it changed on disk.
#[derive(Debug)]
pub struct ConfigWatcher {
    path: PathBuf,
    last_modified: Option<SystemTime>,
}

impl ConfigWatcher {
    pub fn new(path: PathBuf) -> Self {
        let last_modified = modified(&path);
        Self {
            path,
            last_modified,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the new config if the file changed since the last call.
    pub fn poll(&mut self) -> Option<Result<Config, ConfigError>> {
        let now = modified(&self.path);
        if now == self.last_modified {
            return None;
        }
        self.last_modified = now;
        Some(Config::load(&self.path))
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(Config::from_toml("").unwrap(), Config::default());
    }

    #[test]
    fn default_file_matches_defaults() {
        assert_eq!(
            Config::from_toml(DEFAULT_CONFIG_FILE).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn partial_file_overrides_only_given_keys() {
        let c = Config::from_toml("[tabs]\nlayout = \"vertical\"\n").unwrap();
        assert_eq!(c.tabs.layout, TabLayout::Vertical);
        assert_eq!(c.tabs.vertical_width, 240.0);
        assert_eq!(c.general, General::default());
    }

    #[test]
    fn typos_are_errors() {
        assert!(Config::from_toml("[tabs]\nlayuot = \"vertical\"\n").is_err());
    }

    #[test]
    fn keys_section_rebinds_and_unbinds() {
        let c = Config::from_toml(
            "[keys]\n\"Ctrl+Shift+N\" = \"new-tab\"\n\"Ctrl+W\" = \"none\"\n\"Ctrl+J\" = \"fly\"\n",
        )
        .unwrap();
        let (km, warnings) = c.keymap();
        assert_eq!(
            km.lookup(&"Ctrl+Shift+N".parse().unwrap()),
            Some(Command::NewTab)
        );
        assert_eq!(km.lookup(&"Ctrl+W".parse().unwrap()), None);
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn save_round_trips() {
        let dir = std::env::temp_dir().join(format!("chrust-config-{}", std::process::id()));
        let path = dir.join("chrust.toml");
        let mut c = Config::default();
        c.tabs.layout = TabLayout::Vertical;
        c.keys.insert("Ctrl+Shift+N".into(), "new-tab".into());
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_file_gives_defaults() {
        let c = Config::load(Path::new("/definitely/not/here/chrust.toml")).unwrap();
        assert_eq!(c, Config::default());
    }
}
