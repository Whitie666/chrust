//! Engine-independent browser logic for Chrust.
//!
//! Nothing here knows which page engine is running: everything talks to
//! [`chrust_engine::Engine`]. The UI crate draws this state and forwards
//! user input as [`Command`]s.

pub mod browser;
pub mod commands;
pub mod config;
pub mod lifecycle;
pub mod omnibox;
pub mod session;
pub mod tabs;

pub use browser::{Browser, UiRequest};
pub use commands::{Command, Keymap};
pub use config::Config;
pub use tabs::{Tab, TabId};
