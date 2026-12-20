//! Where Chrust keeps its files.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Paths {
    /// `chrust.toml`.
    pub config_file: PathBuf,
    /// Engine data: cookies, cache, local storage.
    #[cfg_attr(not(feature = "cef"), allow(dead_code))]
    pub engine_dir: PathBuf,
    /// Open tabs, saved for the next start.
    pub session_file: PathBuf,
}

impl Paths {
    /// Uses `profile` if given, else the platform's usual folders
    /// (on Windows, `%APPDATA%\Chrust` and `%LOCALAPPDATA%\Chrust`).
    pub fn resolve(profile: Option<&Path>) -> Result<Self, String> {
        if let Some(dir) = profile {
            return Ok(Self {
                config_file: dir.join("chrust.toml"),
                engine_dir: dir.join("engine"),
                session_file: dir.join("session.json"),
            });
        }
        let dirs = directories::ProjectDirs::from("", "", "Chrust")
            .ok_or("could not find a home folder for Chrust's settings")?;
        Ok(Self {
            config_file: dirs.config_dir().join("chrust.toml"),
            engine_dir: dirs.data_local_dir().join("engine"),
            session_file: dirs.data_local_dir().join("session.json"),
        })
    }
}
