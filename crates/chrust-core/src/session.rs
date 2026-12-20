//! Saving and restoring open tabs between runs.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    pub tabs: Vec<SavedTab>,
    pub active: usize,
}

impl Session {
    pub fn new(tabs: Vec<SavedTab>, active: usize) -> Self {
        Self {
            version: VERSION,
            tabs,
            active,
        }
    }

    /// Loads a saved session. A missing, damaged or newer file gives `None`,
    /// so a bad session file never stops the browser from starting.
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let session: Session = serde_json::from_str(&text).ok()?;
        (session.version <= VERSION && !session.tabs.is_empty()).then_some(session)
    }

    /// Writes the session atomically: a crash mid-write keeps the old file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("chrust-session-test-{}", std::process::id()));
        let path = dir.join("session.json");
        let session = Session::new(
            vec![
                SavedTab {
                    url: "https://example.com/".into(),
                    title: "Example".into(),
                    pinned: true,
                },
                SavedTab {
                    url: "https://docs.rs/".into(),
                    title: String::new(),
                    pinned: false,
                },
            ],
            1,
        );
        session.save(&path).unwrap();
        assert_eq!(Session::load(&path), Some(session));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_file_is_ignored() {
        let dir = std::env::temp_dir().join(format!("chrust-session-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Session::load(&path), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
