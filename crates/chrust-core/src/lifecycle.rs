//! When background tabs are paused, and when they are unloaded, to save
//! CPU and memory.

use std::time::{Duration, Instant};

use crate::tabs::Tab;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleState {
    /// The selected tab; its view is visible.
    Active,
    /// Not selected; its view is loaded but hidden.
    Background,
    /// Not selected, and paused: scripts and timers stop until selected.
    Frozen,
    /// No view; it reloads from its URL when selected.
    Discarded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LifecyclePolicy {
    /// Pause background tabs untouched for this long. `None` never pauses.
    pub freeze_after: Option<Duration>,
    /// Unload background tabs untouched for this long. `None` never unloads.
    pub discard_after: Option<Duration>,
}

fn minutes(mins: u32) -> Option<Duration> {
    (mins > 0).then(|| Duration::from_secs(u64::from(mins) * 60))
}

impl LifecyclePolicy {
    pub fn from_minutes(freeze_after_mins: u32, discard_after_mins: u32) -> Self {
        Self {
            freeze_after: minutes(freeze_after_mins),
            discard_after: minutes(discard_after_mins),
        }
    }

    fn idle_and_movable(tab: &Tab, limit: Duration, now: Instant) -> bool {
        tab.view.is_some()
            && !tab.pinned
            && !tab.is_loading
            && now.saturating_duration_since(tab.last_active) >= limit
    }

    /// Whether to ask the engine to pause a background tab now.
    pub fn should_freeze(&self, tab: &Tab, now: Instant) -> bool {
        self.freeze_after.is_some_and(|limit| {
            tab.state == LifecycleState::Background
                && !tab.freeze_requested
                && Self::idle_and_movable(tab, limit, now)
        })
    }

    /// Whether a background tab should be unloaded now. With pausing on,
    /// only paused tabs qualify: the engine refuses to pause a tab playing
    /// sound or video, which keeps it from being unloaded too.
    pub fn should_discard(&self, tab: &Tab, now: Instant) -> bool {
        let state_ok = match self.freeze_after {
            Some(_) => tab.state == LifecycleState::Frozen,
            None => tab.state == LifecycleState::Background,
        };
        self.discard_after
            .is_some_and(|limit| state_ok && Self::idle_and_movable(tab, limit, now))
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
        let policy = LifecyclePolicy::from_minutes(0, 30);
        let tab = background_tab(start);
        assert!(!policy.should_discard(&tab, start + Duration::from_secs(29 * 60)));
        assert!(policy.should_discard(&tab, start + Duration::from_secs(30 * 60)));
    }

    #[test]
    fn never_discards_pinned_loading_or_active_tabs() {
        let start = Instant::now();
        let later = start + Duration::from_secs(3600);
        let policy = LifecyclePolicy::from_minutes(0, 1);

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
        let policy = LifecyclePolicy::from_minutes(0, 0);
        assert!(
            !policy.should_discard(&background_tab(start), start + Duration::from_secs(1 << 20))
        );
    }
}
