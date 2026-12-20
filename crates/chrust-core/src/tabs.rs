//! The tab model.

use std::time::Instant;

use chrust_engine::ViewId;

use crate::lifecycle::LifecycleState;

/// Identifies a tab for the life of the browser process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TabId(pub u64);

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: TabId,
    /// The engine view showing this tab; `None` until the tab is first
    /// shown, and again after it is discarded.
    pub view: Option<ViewId>,
    pub url: String,
    pub title: String,
    pub is_loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub pinned: bool,
    /// The last load error, cleared by the next successful navigation.
    pub error: Option<String>,
    pub state: LifecycleState,
    /// When the user last looked at this tab.
    pub last_active: Instant,
    /// The engine was asked to pause this tab and hasn't answered yet.
    pub freeze_requested: bool,
    /// Unload this tab once the engine has paused it.
    pub unload_when_frozen: bool,
}

impl Tab {
    pub fn new(id: TabId, url: String, now: Instant) -> Self {
        Self {
            id,
            view: None,
            title: String::new(),
            url,
            is_loading: false,
            can_go_back: false,
            can_go_forward: false,
            pinned: false,
            error: None,
            state: LifecycleState::Discarded,
            freeze_requested: false,
            unload_when_frozen: false,
            last_active: now,
        }
    }

    /// The text to show on the tab: the title, else the URL.
    pub fn display_title(&self) -> &str {
        if self.title.trim().is_empty() {
            if self.url.is_empty() {
                "New tab"
            } else {
                &self.url
            }
        } else {
            &self.title
        }
    }
}
