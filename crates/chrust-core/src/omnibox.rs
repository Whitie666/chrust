//! Turns what the user typed in the address bar into a URL to load.

use std::net::Ipv4Addr;

use url::Url;

/// Schemes that are loaded as typed.
const DIRECT_SCHEMES: &[&str] = &[
    "http",
    "https",
    "file",
    "about",
    "data",
    "chrome",
    "chrome-extension",
    "view-source",
    "chrust",
];

/// Placeholder in a search URL template that is replaced by the query.
pub const QUERY_PLACEHOLDER: &str = "{query}";

/// What the address bar decided to do with the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Load this URL.
    Url(String),
    /// Search for the input; the string is the search URL.
    Search(String),
}

impl Resolved {
    pub fn into_url(self) -> String {
        match self {
            Resolved::Url(u) | Resolved::Search(u) => u,
        }
    }
}

/// Resolves address-bar input. Returns `None` for empty input.
///
/// `search_template` is a URL containing `{query}`, such as
/// `https://www.google.com/search?q={query}`.
pub fn resolve(input: &str, search_template: &str) -> Option<Resolved> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    if let Some((scheme, _)) = input.split_once(':') {
        let scheme = scheme.to_ascii_lowercase();
        if DIRECT_SCHEMES.contains(&scheme.as_str())
            && let Ok(url) = Url::parse(input)
        {
            return Some(Resolved::Url(url.to_string()));
        }
    }

    if !input.contains(char::is_whitespace)
        && let Some(url) = guess_url(input)
    {
        return Some(Resolved::Url(url));
    }

    Some(Resolved::Search(search_url(input, search_template)))
}

/// Builds a search URL for `query` from a template containing `{query}`.
pub fn search_url(query: &str, template: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    if template.contains(QUERY_PLACEHOLDER) {
        template.replace(QUERY_PLACEHOLDER, &encoded)
    } else {
        format!("{template}{encoded}")
    }
}

/// Guesses a URL for input without a scheme, such as `example.com/path`,
/// `localhost:3000` or `192.168.1.1`.
fn guess_url(input: &str) -> Option<String> {
    let host_and_port = input
        .split(['/', '?', '#'])
        .next()
        .filter(|h| !h.is_empty())?;
    // Reject user:pass@host forms; they are almost always typos or tricks.
    if host_and_port.contains('@') {
        return None;
    }
    let (host, port) = match host_and_port.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (host_and_port, None),
    };
    if let Some(port) = port {
        port.parse::<u16>().ok()?;
    }

    let host_lower = host.to_ascii_lowercase();
    let scheme = if host_lower == "localhost"
        || host_lower.ends_with(".localhost")
        || host.parse::<Ipv4Addr>().is_ok()
    {
        "http"
    } else if looks_like_domain(&host_lower) {
        "https"
    } else {
        return None;
    };

    Url::parse(&format!("{scheme}://{input}"))
        .ok()
        .map(|u| u.to_string())
}

fn looks_like_domain(host: &str) -> bool {
    let Some((rest, tld)) = host.rsplit_once('.') else {
        return false;
    };
    !rest.is_empty()
        && tld.len() >= 2
        && tld.chars().all(|c| c.is_alphabetic())
        && host.split('.').all(|label| {
            !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || c == '-')
        })
}

/// Shortens a URL for display in the address bar when it is not focused:
/// drops `https://`, a leading `www.` and a lone trailing slash.
pub fn display_url(url: &str) -> String {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    match rest.strip_suffix('/') {
        Some(trimmed) if !trimmed.contains('/') => trimmed.to_owned(),
        _ => rest.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOGLE: &str = "https://www.google.com/search?q={query}";

    fn url(input: &str) -> String {
        match resolve(input, GOOGLE) {
            Some(Resolved::Url(u)) => u,
            other => panic!("{input:?} resolved to {other:?}"),
        }
    }

    fn search(input: &str) -> String {
        match resolve(input, GOOGLE) {
            Some(Resolved::Search(u)) => u,
            other => panic!("{input:?} resolved to {other:?}"),
        }
    }

    #[test]
    fn full_urls_load_as_typed() {
        assert_eq!(
            url("https://example.com/a?b=c"),
            "https://example.com/a?b=c"
        );
        assert_eq!(url("http://example.com"), "http://example.com/");
        assert_eq!(url("about:blank"), "about:blank");
        assert_eq!(url("file:///C:/x.html"), "file:///C:/x.html");
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(url("example.com"), "https://example.com/");
        assert_eq!(url("docs.rs/cef"), "https://docs.rs/cef");
        assert_eq!(url("  github.com  "), "https://github.com/");
    }

    #[test]
    fn local_addresses_get_http() {
        assert_eq!(url("localhost:3000"), "http://localhost:3000/");
        assert_eq!(url("192.168.1.1"), "http://192.168.1.1/");
        assert_eq!(url("app.localhost/x"), "http://app.localhost/x");
    }

    #[test]
    fn everything_else_searches() {
        assert_eq!(
            search("rust browser"),
            "https://www.google.com/search?q=rust+browser"
        );
        assert_eq!(search("hello"), "https://www.google.com/search?q=hello");
        assert_eq!(search("a&b=c"), "https://www.google.com/search?q=a%26b%3Dc");
        assert!(search("javascript:alert(1)").contains("javascript"));
        assert!(search("user@example.com").contains("%40"));
        assert_eq!(search("1.5"), "https://www.google.com/search?q=1.5");
    }

    #[test]
    fn empty_input_does_nothing() {
        assert_eq!(resolve("   ", GOOGLE), None);
    }

    #[test]
    fn display_url_is_short() {
        assert_eq!(display_url("https://www.example.com/"), "example.com");
        assert_eq!(display_url("https://example.com/a/b"), "example.com/a/b");
        assert_eq!(
            display_url("http://localhost:3000/"),
            "http://localhost:3000/"
        );
    }
}
