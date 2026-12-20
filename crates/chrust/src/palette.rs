//! The command palette (Ctrl+K): one search box for every command, every
//! open tab, and the web.

use chrust_core::{Browser, Command, omnibox};

#[derive(Debug, Default)]
pub struct Palette {
    pub query: String,
    pub selected: usize,
    pub needs_focus: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Run(Command),
    SwitchToTab(usize),
    Open(String),
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub action: Action,
    pub label: String,
    pub hint: String,
}

impl Palette {
    pub fn open() -> Self {
        Self {
            needs_focus: true,
            ..Self::default()
        }
    }

    /// The entries matching the current query, best first.
    pub fn entries(&self, browser: &Browser) -> Vec<Entry> {
        let q = self.query.trim();
        let mut out = Vec::new();
        // An address goes first; a web search goes last, after any matching
        // command or tab.
        let mut search = None;
        match omnibox::resolve(q, &browser.config().general.search_url) {
            Some(omnibox::Resolved::Url(url)) => out.push(Entry {
                action: Action::Open(q.to_owned()),
                label: format!("Go to {q}"),
                hint: url,
            }),
            Some(omnibox::Resolved::Search(url)) => {
                search = Some(Entry {
                    action: Action::Open(q.to_owned()),
                    label: format!("Search for {q}"),
                    hint: url,
                });
            }
            None => {}
        }
        for (i, tab) in browser.tabs().iter().enumerate() {
            if fuzzy_match(q, tab.display_title()) || fuzzy_match(q, &tab.url) {
                out.push(Entry {
                    action: Action::SwitchToTab(i),
                    label: format!("Tab: {}", tab.display_title()),
                    hint: tab.url.clone(),
                });
            }
        }
        for &command in Command::PALETTE {
            let label = command.label();
            if fuzzy_match(q, &label) {
                out.push(Entry {
                    action: Action::Run(command),
                    label,
                    hint: browser
                        .keymap()
                        .chord_for(command)
                        .map(|c| c.to_string())
                        .unwrap_or_default(),
                });
            }
        }
        out.extend(search);
        out
    }
}

/// True if every character of `query` appears in `text` in order, ignoring
/// case, so "nt" matches "New tab".
pub fn fuzzy_match(query: &str, text: &str) -> bool {
    let mut text = text.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .all(|q| text.any(|t| t == q))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matching() {
        assert!(fuzzy_match("", "anything"));
        assert!(fuzzy_match("nt", "New tab"));
        assert!(fuzzy_match("reo cl", "Reopen closed tab"));
        assert!(!fuzzy_match("tn", "New"));
        assert!(!fuzzy_match("x", "New tab"));
    }
}
