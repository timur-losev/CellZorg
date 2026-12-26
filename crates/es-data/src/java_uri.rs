// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (written from RFC 2396 and RFC 2732, and the parsing
// rules and deviations from them that the java.net.URI API documentation
// states; no JDK source consulted)
//
// Parses a URI reference the way java.net.URI's constructor does and
// answers its component getters (getScheme, getHost, getPort, getPath,
// getQuery, getFragment, getUserInfo): the decoded components, absent
// ones None (a port -1).
//
// The grammar is RFC 2396's, with the documented deviations: brackets are
// reserved characters and delimit an IPv6 host (RFC 2732); an empty
// authority is allowed when a path, query or fragment follows it; a port
// may be empty; and the "other" category admits every non-US-ASCII
// character that is neither a control nor a space character. An
// authority that does not parse as `[user-info@]host[:port]` is a
// registry-based one, which leaves host, user info and port undefined.
// Decoding replaces each run of `%XX` escapes with the UTF-8 text it
// encodes, a malformed sequence with U+FFFD.

/// The components of a parsed URI, decoded.
#[derive(Debug, Default, PartialEq)]
pub struct Uri {
    pub scheme: Option<String>,
    pub user_info: Option<String>,
    pub host: Option<String>,
    /// -1 when undefined
    pub port: i32,
    pub path: Option<String>,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

fn is_mark(c: char) -> bool {
    matches!(c, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')')
}

fn is_unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || is_mark(c)
}

fn is_reserved(c: char) -> bool {
    matches!(c, ';' | '/' | '?' | ':' | '@' | '&' | '=' | '+' | '$' | ',' | '[' | ']')
}

/// The "other" category: a non-US-ASCII character that is neither an ISO
/// control character nor a space character.
fn is_other(c: char) -> bool {
    !c.is_ascii() && !c.is_control() && !is_space_char(c)
}

/// Character.isSpaceChar: the Unicode space separators, line separator and
/// paragraph separator.
fn is_space_char(c: char) -> bool {
    matches!(
        c,
        '\u{0020}' | '\u{00A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// Checks that every character of `s` passes `allowed`, `%` starting an
/// escape of two hexadecimal digits.
fn check(s: &str, allowed: impl Fn(char) -> bool) -> Result<(), String> {
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            let (a, b) = (chars.next(), chars.next());
            if !(a.is_some_and(|a| a.is_ascii_hexdigit()) && b.is_some_and(|b| b.is_ascii_hexdigit())) {
                return Err("Malformed escape pair".into());
            }
        } else if !allowed(c) && !is_other(c) {
            return Err(format!("Illegal character {c:?}"));
        }
    }
    Ok(())
}

fn uric(c: char) -> bool {
    is_reserved(c) || is_unreserved(c)
}

fn path_char(c: char) -> bool {
    is_unreserved(c) || matches!(c, ':' | '@' | '&' | '=' | '+' | '$' | ',' | ';' | '/')
}

fn user_info_char(c: char) -> bool {
    is_unreserved(c) || matches!(c, ';' | ':' | '&' | '=' | '+' | '$' | ',')
}

fn reg_name_char(c: char) -> bool {
    is_unreserved(c) || matches!(c, '$' | ',' | ';' | ':' | '@' | '&' | '=' | '+')
}

/// The text with its `%XX` escapes decoded as UTF-8.
pub fn decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let mut out = String::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            // a run of escapes, decoded together
            let mut run = Vec::new();
            while i + 3 <= bytes.len() && bytes[i] == b'%' {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => run.push(b),
                    Err(_) => break,
                }
                i += 3;
            }
            if run.is_empty() {
                // not an escape (a parsed URI has none such)
                out.push('%');
                i += 1;
                continue;
            }
            out.push_str(&String::from_utf8_lossy(&run));
        } else {
            let c = s[i..].chars().next().expect("a char boundary");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// scheme = alpha *( alpha | digit | "+" | "-" | "." )
fn is_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// A hostname: domain labels of letters, digits and inner hyphens, the
/// last starting with a letter, an optional trailing dot.
fn is_hostname(s: &str) -> bool {
    let s = s.strip_suffix('.').unwrap_or(s);
    if s.is_empty() {
        return false;
    }
    let labels: Vec<&str> = s.split('.').collect();
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    labels.iter().all(|l| label_ok(l)) && labels.last().is_some_and(|l| l.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// IPv4address = 1*digit "." 1*digit "." 1*digit "." 1*digit, each at
/// most 255.
fn is_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok_and(|v| v <= 255))
}

/// A server-based authority: Some((user info, host, port)) when it is one.
fn server_authority(auth: &str) -> Result<Option<(Option<String>, String, i32)>, String> {
    let (user_info, host_port) = match auth.find('@') {
        Some(i) => (Some(&auth[..i]), &auth[i + 1..]),
        None => (None, auth),
    };
    if let Some(ui) = user_info {
        if check(ui, user_info_char).is_err() {
            return Ok(None);
        }
    }
    let (host, port) = if host_port.starts_with('[') {
        let Some(close) = host_port.find(']') else {
            return Err("Expected closing bracket for IPv6 address".into());
        };
        let inside = &host_port[1..close];
        if crate::inet::for_string(inside).is_err() || !inside.contains(':') {
            return Err("Malformed IPv6 address".into());
        }
        (&host_port[..=close], &host_port[close + 1..])
    } else {
        match host_port.rfind(':') {
            Some(i) => (&host_port[..i], &host_port[i..]),
            None => (host_port, ""),
        }
    };
    if !host.starts_with('[') && !is_ipv4(host) && !is_hostname(host) {
        return Ok(None);
    }
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => -1,
        None => return Ok(None),
        Some("") => -1,
        Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) => match digits.parse::<i32>() {
            Ok(p) => p,
            Err(_) => return Err("Malformed port".into()),
        },
        Some(_) => return Ok(None),
    };
    Ok(Some((user_info.map(decode), host.to_string(), port)))
}

/// new URI(str): the components, or the reason the text is not a URI.
pub fn parse(input: &str) -> Result<Uri, String> {
    let mut uri = Uri { port: -1, ..Uri::default() };
    // the fragment: everything after the first '#'
    let (rest, fragment) = match input.find('#') {
        Some(i) => (&input[..i], Some(&input[i + 1..])),
        None => (input, None),
    };
    if let Some(f) = fragment {
        check(f, uric)?;
        uri.fragment = Some(decode(f));
    }
    // the scheme: a ':' before any '/', '?' or '#'
    let delimiter = rest.find(['/', '?', ':']);
    let mut ssp = rest;
    if let Some(i) = delimiter.filter(|&i| rest.as_bytes()[i] == b':') {
        if i == 0 {
            return Err("Expected scheme name".into());
        }
        if !is_scheme(&rest[..i]) {
            return Err("Illegal character in scheme name".into());
        }
        uri.scheme = Some(rest[..i].to_string());
        ssp = &rest[i + 1..];
        if ssp.is_empty() {
            return Err("Expected scheme-specific part".into());
        }
        if !ssp.starts_with('/') {
            // an opaque URI: no authority, path or query
            check(ssp, uric)?;
            return Ok(uri);
        }
    }
    // hierarchical: [//authority][path][?query]
    let (before_query, query) = match ssp.find('?') {
        Some(i) => (&ssp[..i], Some(&ssp[i + 1..])),
        None => (ssp, None),
    };
    let path = match before_query.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/').unwrap_or(after.len());
            let (authority, path) = after.split_at(end);
            if authority.is_empty() {
                if path.is_empty() && query.is_none() && fragment.is_none() {
                    return Err("Expected authority".into());
                }
            } else {
                match server_authority(authority)? {
                    Some((user_info, host, port)) => {
                        uri.user_info = user_info;
                        uri.host = Some(host);
                        uri.port = port;
                    }
                    None => check(authority, reg_name_char)?,
                }
            }
            path
        }
        None => before_query,
    };
    check(path, path_char)?;
    if uri.scheme.is_none() && !path.starts_with('/') {
        // a relative path: its first segment holds no ':'
        let first = path.split('/').next().unwrap_or("");
        if first.contains(':') {
            return Err("Expected scheme name".into());
        }
    }
    uri.path = Some(decode(path));
    if let Some(q) = query {
        check(q, uric)?;
        uri.query = Some(decode(q));
    }
    Ok(uri)
}

/// The protocols java.net.URL has handlers for in the JDK's base module.
pub const URL_PROTOCOLS: [&str; 7] = ["file", "ftp", "http", "https", "jar", "jrt", "mailto"];

/// The protocol new URL(spec) would read: the text before the first ':',
/// when it is a scheme, lowercased.
pub fn url_protocol(spec: &str) -> Option<String> {
    let spec = spec.trim();
    let end = spec.find(':')?;
    let candidate = &spec[..end];
    (is_scheme(candidate) && !candidate.contains('/')).then(|| candidate.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_uri() {
        let u = parse("https://user:pw@testing.google.com:8080/foo/bar.txt?foo1=bar1&foo2=bar2#anchorVal").unwrap();
        assert_eq!(u.scheme.as_deref(), Some("https"));
        assert_eq!(u.user_info.as_deref(), Some("user:pw"));
        assert_eq!(u.host.as_deref(), Some("testing.google.com"));
        assert_eq!(u.port, 8080);
        assert_eq!(u.path.as_deref(), Some("/foo/bar.txt"));
        assert_eq!(u.query.as_deref(), Some("foo1=bar1&foo2=bar2"));
        assert_eq!(u.fragment.as_deref(), Some("anchorVal"));
    }

    #[test]
    fn registry_and_opaque() {
        // an underscore is not a hostname character: a registry authority
        let u = parse("http://a_b.example.com/x").unwrap();
        assert_eq!(u.host, None);
        assert_eq!(u.port, -1);
        assert_eq!(u.path.as_deref(), Some("/x"));
        let m = parse("mailto:someone@example.com").unwrap();
        assert_eq!(m.scheme.as_deref(), Some("mailto"));
        assert_eq!(m.path, None);
        let v6 = parse("http://[::1]:9200/").unwrap();
        assert_eq!(v6.host.as_deref(), Some("[::1]"));
        assert_eq!(v6.port, 9200);
        assert_eq!(parse("http://h:/p").unwrap().port, -1);
    }

    #[test]
    fn errors_and_decoding() {
        assert!(parse("http://a b.com/").is_err());
        assert!(parse("http://a.com/%zz").is_err());
        assert!(parse(":x").is_err());
        assert!(parse("http://").is_err());
        assert_eq!(parse("/a%20b/%C3%A9").unwrap().path.as_deref(), Some("/a b/é"));
        assert_eq!(parse("").unwrap().path.as_deref(), Some(""));
        assert_eq!(url_protocol("HTTP://x y"), Some("http".into()));
        assert_eq!(url_protocol("no-colon"), None);
    }
}
