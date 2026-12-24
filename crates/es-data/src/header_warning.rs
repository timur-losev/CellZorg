// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/logging/HeaderWarning.java
//   server/src/main/java/org/elasticsearch/common/util/concurrent/ThreadContext.java
//     (addResponseHeader: a repeated value is dropped)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Deprecation warnings as RFC 7234 `Warning` response headers:
// `299 Elasticsearch-<version>-<build hash> "<escaped, encoded message>"`.
// The warn-agent names the product as Elasticsearch writes it, a value the
// clients' warning pattern matches (AGENTS.md 5.5).
//
// JVM artifact: Elasticsearch keeps a request's response headers in the
// ThreadContext and copies it to every thread pool the request moves to.
// A request here runs on its connection's thread from start to finish, so
// the warnings live in a thread-local the REST layer drains when it writes
// the response.

use std::cell::RefCell;
use std::sync::OnceLock;

thread_local! {
    static WARNINGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

static WARNING_PREFIX: OnceLock<String> = OnceLock::new();

/// HeaderWarning.buildWarningPrefix with Build.current(): set once by the
/// node from its version and build hash. Unset (unit tests), the hash is
/// `unknown`, a form WARNING_HEADER_PATTERN accepts.
pub fn set_build(version: &str, hash: &str) {
    let _ = WARNING_PREFIX.set(format!("299 Elasticsearch-{version}-{hash}"));
}

fn warning_prefix() -> &'static str {
    WARNING_PREFIX.get_or_init(|| "299 Elasticsearch-9.6.0-unknown".to_string())
}

/// HeaderWarning.addWarning: the formatted message joins the current
/// request's `Warning` headers unless an identical header is already
/// there (ThreadContext.addResponseHeader).
pub fn add_warning(message: &str) {
    let header = format_warning(message);
    WARNINGS.with(|w| {
        let mut w = w.borrow_mut();
        if !w.contains(&header) {
            w.push(header);
        }
    });
}

/// The warnings the current request has collected, in the order they
/// were added; the collector is left empty for the next request.
pub fn take_warnings() -> Vec<String> {
    WARNINGS.with(|w| std::mem::take(&mut *w.borrow_mut()))
}

/// HeaderWarning.formatWarning
pub fn format_warning(s: &str) -> String {
    format!("{} \"{}\"", warning_prefix(), escape_and_encode(s))
}

/// HeaderWarning.escapeAndEncode: a valid RFC 7230 quoted-string.
pub fn escape_and_encode(s: &str) -> String {
    encode(&escape_backslashes_and_quotes(s))
}

fn escape_backslashes_and_quotes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\\' || c == '"' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// HeaderWarning.doesNotNeedEncoding: tab, space, `!`, `"`, `#`, `$`,
/// `&` to `[`, `\`, `]` to `~` and 0x80 to 0xFF; `%` and the control
/// characters are percent-encoded.
fn does_not_need_encoding(c: char) -> bool {
    matches!(c as u32, 0x09 | 0x20 | 0x21 | 0x22 | 0x23..=0x24 | 0x26..=0x5B | 0x5C | 0x5D..=0x7E | 0x80..=0xFF)
}

/// HeaderWarning.encode: each run of characters that need encoding is
/// written as the percent-encoded (upper-case hex) bytes of its UTF-8 form.
fn encode(s: &str) -> String {
    if s.chars().all(does_not_need_encoding) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        if does_not_need_encoding(c) {
            out.push(c);
        } else {
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_encodes_as_header_warning_does() {
        assert_eq!(escape_and_encode("plain [x] text"), "plain [x] text");
        assert_eq!(escape_and_encode(r#"a "b" \c"#), r#"a \"b\" \\c"#);
        assert_eq!(escape_and_encode("100%\n"), "100%25%0A");
        assert_eq!(escape_and_encode("caf\u{e9}"), "caf\u{e9}");
        assert_eq!(escape_and_encode("\u{2019}\u{1F600}"), "%E2%80%99%F0%9F%98%80");
    }

    #[test]
    fn a_repeated_warning_is_kept_once() {
        let _ = take_warnings();
        add_warning("one");
        add_warning("two");
        add_warning("one");
        let got = take_warnings();
        assert_eq!(got.len(), 2);
        assert!(got[0].starts_with("299 Elasticsearch-9.6.0-"));
        assert!(got[0].ends_with(" \"one\""));
        assert!(take_warnings().is_empty());
    }
}
