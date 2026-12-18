//! Web search engines and safe URL construction.
//!
//! Seek never sends anything to the network by itself: a web result is only a
//! URL handed to the default browser when the user chooses it.

/// A web search engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Engine {
    pub id: String,
    pub name: String,
    /// URL template containing `{query}`.
    pub template: String,
}

/// Built-in engines: (id, display name, template).
pub const BUILTIN: &[(&str, &str, &str)] = &[
    ("google", "Google", "https://www.google.com/search?q={query}"),
    ("bing", "Bing", "https://www.bing.com/search?q={query}"),
    ("duckduckgo", "DuckDuckGo", "https://duckduckgo.com/?q={query}"),
    ("brave", "Brave Search", "https://search.brave.com/search?q={query}"),
    ("wikipedia", "Wikipedia", "https://en.wikipedia.org/w/index.php?search={query}"),
];

/// Looks up a built-in engine.
pub fn builtin(id: &str) -> Option<Engine> {
    BUILTIN.iter().find(|(i, _, _)| *i == id).map(|(i, n, t)| Engine { id: (*i).into(), name: (*n).into(), template: (*t).into() })
}

/// Validates a custom template: it must be an `https://` (or `http://`)
/// URL with a host, contain `{query}` exactly once, and contain no
/// whitespace or control characters.
pub fn validate_template(t: &str) -> bool {
    let rest = if let Some(r) = t.strip_prefix("https://") {
        r
    } else if let Some(r) = t.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    !host.is_empty()
        && !host.contains('{')
        && !host.contains('@')
        && t.matches("{query}").count() == 1
        && !t.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '<' || c == '>')
        && t.len() <= 2048
}

/// Percent-encodes `s` as a URL query component (UTF-8, RFC 3986
/// unreserved characters kept, space as `+`).
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 15) as usize] as char);
            }
        }
    }
    out
}

/// Builds the URL for `query` on `engine`. Returns `None` if the template is
/// not valid (so a tampered settings file cannot launch other schemes).
pub fn build_url(engine: &Engine, query: &str) -> Option<String> {
    if !validate_template(&engine.template) {
        return None;
    }
    let q: String = query.chars().take(1000).collect();
    Some(engine.template.replace("{query}", &encode_component(q.trim())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode() {
        assert_eq!(encode_component("rust lang"), "rust+lang");
        assert_eq!(encode_component("a&b=c#d"), "a%26b%3Dc%23d");
        assert_eq!(encode_component("şəkil"), "%C5%9F%C9%99kil");
    }

    #[test]
    fn templates() {
        for (_, _, t) in BUILTIN {
            assert!(validate_template(t), "{t}");
        }
        assert!(!validate_template("file:///C:/x?{query}"));
        assert!(!validate_template("javascript:alert({query})"));
        assert!(!validate_template("https://{query}.evil"));
        assert!(!validate_template("https://example.com/search"));
        assert!(!validate_template("https://example.com/?a={query}&b={query}"));
        assert!(!validate_template("https://user@example.com/?q={query}"));
        assert!(validate_template("https://example.com/?q={query}"));
    }

    #[test]
    fn url() {
        let e = builtin("duckduckgo").unwrap();
        assert_eq!(build_url(&e, " a b ").unwrap(), "https://duckduckgo.com/?q=a+b");
        let bad = Engine { id: "x".into(), name: "x".into(), template: "cmd.exe /c {query}".into() };
        assert!(build_url(&bad, "x").is_none());
    }
}
