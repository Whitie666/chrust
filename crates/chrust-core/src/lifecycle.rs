//! When tabs live and when they are unloaded to save memory.
//!
//! Phase 1 has three states. `Frozen` (renderer kept, script paused) comes
//! with the engine's freeze support in Phase 2.

use std::time::{Duration, Instant};

use crate::tabs::Tab;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleState {
    /// The selected tab; its view is visible.
    Active,
    /// Not selected; its view is loaded but hidden.
    Background,
    /// No view; it reloads from its URL when selected.
    Discarded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LifecyclePolicy {
    /// Unload background tabs untouched for this long. `None` never unloads.
    pub discard_after: Option<Duration>,
}

impl LifecyclePolicy {
    pub fn from_minutes(discard_after_mins: u32) -> Self {
        Self {
            discard_after: (discard_after_mins > 0)
                .then(|| Duration::from_secs(u64::from(discard_after_mins) * 60)),
        }
    }

    /// Whether a background tab should be unloaded now.
    pub fn should_discard(&self, tab: &Tab, now: Instant) -> bool {
        let Some(limit) = self.discard_after else {
            return false;
        };
        tab.state == LifecycleState::Background
            && tab.view.is_some()
            && !tab.pinned
            && !tab.is_loading
            && now.saturating_duration_since(tab.last_active) >= limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::TabId;
    use chrust_engine::ViewId;

    fn background_tab(last_active: Instant) -> Tab {
        let mut t = Tab::new(TabId(1), "https://example.com/".into(), last_active);
        t.view = Some(ViewId(1));
        t.state = LifecycleState::Background;
        t
    }

    #[test]
    fn discards_only_old_background_tabs() {
        let start = Instant::now();
        let policy = LifecyclePolicy::from_minutes(30);
        let tab = background_tab(start);
        assert!(!policy.should_discard(&tab, start + Duration::from_secs(29 * 60)));
        assert!(policy.should_discard(&tab, start + Duration::from_secs(30 * 60)));
    }

    #[test]
    fn never_discards_pinned_loading_or_active_tabs() {
        let start = Instant::now();
        let later = start + Duration::from_secs(3600);
        let policy = LifecyclePolicy::from_minutes(1);

        let mut pinned = background_tab(start);
        pinned.pinned = true;
        assert!(!policy.should_discard(&pinned, later));

        let mut loading = background_tab(start);
        loading.is_loading = true;
        assert!(!policy.should_discard(&loading, later));

        let mut active = background_tab(start);
        active.state = LifecycleState::Active;
        assert!(!policy.should_discard(&active, later));
    }

    #[test]
    fn zero_minutes_means_off() {
        let start = Instant::now();
        let policy = LifecyclePolicy::from_minutes(0);
        assert!(
            !policy.should_discard(&background_tab(start), start + Duration::from_secs(1 << 20))
        );
    }
}
