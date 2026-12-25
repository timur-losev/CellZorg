// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (written for this project; the tag syntax is that of the
// Mustache manual, mustache(5): variable tags and their unescaped forms)
//
// Splits a Mustache template into its literal text and its variable tags:
// `{{name}}` (its value escaped), `{{{name}}}` and `{{&name}}` (its value
// as it is). The name inside a tag may be padded with spaces. Every other
// tag (sections, inverted sections, partials, comments, delimiter changes)
// is reported, for the caller to refuse the template, as is a tag left
// open. How a name is looked up and how a value is escaped is the
// caller's business.

/// A piece of a template.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Var { name: String, escaped: bool },
}

/// Why a template could not be split.
#[derive(Debug, Clone, PartialEq)]
pub enum ScanError {
    /// a tag opened at this byte offset is never closed; true for a
    /// triple-brace tag
    Unclosed(usize, bool),
    /// a tag of a kind this reader does not handle, as written
    Unsupported(String),
}

/// The parts of a template, in order.
pub fn scan(template: &str) -> Result<Vec<Part>, ScanError> {
    let mut parts = Vec::new();
    let mut rest = template;
    let mut offset = 0;
    while let Some(open) = rest.find("{{") {
        if open > 0 {
            parts.push(Part::Text(rest[..open].to_string()));
        }
        let after = &rest[open + 2..];
        let (inner, close_len, triple) = if let Some(body) = after.strip_prefix('{') {
            match body.find("}}}") {
                Some(end) => (&body[..end], 1 + end + 3, true),
                None => return Err(ScanError::Unclosed(offset + open, true)),
            }
        } else {
            match after.find("}}") {
                Some(end) => (&after[..end], end + 2, false),
                None => return Err(ScanError::Unclosed(offset + open, false)),
            }
        };
        let tag = &rest[open..open + 2 + close_len];
        let (name, escaped) = if triple {
            (inner.trim(), false)
        } else if let Some(name) = inner.trim_start().strip_prefix('&') {
            (name.trim(), false)
        } else {
            (inner.trim(), true)
        };
        let sigil = name.chars().next();
        if name.is_empty() || name.contains(char::is_whitespace) || matches!(sigil, Some('#' | '^' | '/' | '>' | '<' | '!' | '=' | '$' | '?' | '{' | '&')) || name == "." {
            return Err(ScanError::Unsupported(tag.to_string()));
        }
        parts.push(Part::Var { name: name.to_string(), escaped });
        let consumed = open + 2 + close_len;
        offset += consumed;
        rest = &rest[consumed..];
    }
    if !rest.is_empty() {
        parts.push(Part::Text(rest.to_string()));
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, escaped: bool) -> Part {
        Part::Var { name: name.into(), escaped }
    }

    #[test]
    fn text_and_variable_tags() {
        assert_eq!(scan("plain").unwrap(), vec![Part::Text("plain".into())]);
        assert_eq!(
            scan("a {{x}} b {{{ y.z }}}{{& w}}").unwrap(),
            vec![Part::Text("a ".into()), var("x", true), Part::Text(" b ".into()), var("y.z", false), var("w", false)]
        );
        assert_eq!(scan("{{ _ingest.timestamp }}").unwrap(), vec![var("_ingest.timestamp", true)]);
    }

    #[test]
    fn other_tags_and_open_tags_are_reported() {
        assert_eq!(scan("{{#list}}x{{/list}}"), Err(ScanError::Unsupported("{{#list}}".into())));
        assert_eq!(scan("{{! note }}"), Err(ScanError::Unsupported("{{! note }}".into())));
        assert_eq!(scan("{{.}}"), Err(ScanError::Unsupported("{{.}}".into())));
        assert_eq!(scan("ab {{x"), Err(ScanError::Unclosed(3, false)));
        assert_eq!(scan("{{x}"), Err(ScanError::Unclosed(0, false)));
        assert_eq!(scan("{{{x}}"), Err(ScanError::Unclosed(0, true)));
        assert_eq!(scan("{{a b}}"), Err(ScanError::Unsupported("{{a b}}".into())));
    }
}
