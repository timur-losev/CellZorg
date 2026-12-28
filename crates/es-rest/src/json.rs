// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/json/JsonXContentGenerator.java
//   (writeRawField, writeRawValue, mayWriteRawData: raw XContent copied
//   token by token when the generator filters or pretty-prints)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port (with output formats observed from a live 9.6.0
// node, whose JSON layer writes floats with Java's Float.toString rules)
//
// JSON output helpers: string escaping, the layout of `?pretty` and the
// tokens a copying generator writes; Java-compatible float rendering lives
// in es-data (java_fmt) and is re-exported here.

pub use es_data::java_fmt::{java_double, java_float};

/// `?pretty` output: a compact JSON document laid out the way Elasticsearch's
/// JSON generator pretty-prints (Jackson's DefaultPrettyPrinter with a
/// two-space, LF indenter for both objects and arrays): every member and
/// element on its own line, `" : "` after field names, `{ }` and `[ ]` for
/// empty containers, a line feed at the end (lfAtEnd). String tokens are
/// copied verbatim, so escaping is unchanged.
pub fn pretty(compact: &str) -> String {
    layout(compact, false)
}

/// `?pretty` output of a response: as [`pretty`], with every scalar token
/// written again as [`copied_scalar`] does. A pretty-printing generator
/// never writes raw bytes (JsonXContentGenerator.mayWriteRawData): the
/// raw XContent a response embeds, a document's `_source` above all, is
/// parsed and copied token by token, and the tokens the builder wrote
/// itself come out unchanged.
pub fn pretty_copied(compact: &str) -> String {
    layout(compact, true)
}

fn layout(compact: &str, copy: bool) -> String {
    let b = compact.as_bytes();
    let mut out = String::with_capacity(compact.len() * 2);
    let mut depth = 0usize;
    let indent = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str("  ");
        }
    };
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                let token = &compact[start..i];
                out.push_str(if copy { copied_scalar(token) } else { token.into() }.as_ref());
                continue;
            }
            open @ (b'{' | b'[') => {
                let close = if open == b'{' { b'}' } else { b']' };
                out.push(open as char);
                if b.get(i + 1) == Some(&close) {
                    out.push(' ');
                    out.push(close as char);
                    i += 2;
                    continue;
                }
                depth += 1;
                indent(&mut out, depth);
            }
            close @ (b'}' | b']') => {
                depth = depth.saturating_sub(1);
                indent(&mut out, depth);
                out.push(close as char);
            }
            b',' => {
                out.push(',');
                indent(&mut out, depth);
            }
            b':' => out.push_str(" : "),
            b' ' | b'\n' | b'\r' | b'\t' => {}
            _ => {
                // numbers and literals
                let start = i;
                while i < b.len() && !matches!(b[i], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t') {
                    i += 1;
                }
                let token = &compact[start..i];
                out.push_str(if copy { copied_scalar(token) } else { token.into() }.as_ref());
                continue;
            }
        }
        i += 1;
    }
    out.push('\n');
    out
}

/// A scalar token of a JSON document as Jackson's generator writes it once
/// it has copied the token from a parser (copyCurrentEvent), as a filtered
/// or pretty-printed response writes the raw XContent it embeds:
/// - a string is decoded and escaped again (`\u00e9` becomes `é`, `\/`
///   becomes `/`);
/// - a floating-point number is read as a double and written with
///   Double.toString (`1E+3` becomes `1000.0`, `0.1000` becomes `0.1`),
///   an infinite one as the string `"Infinity"` or `"-Infinity"`
///   (QUOTE_NON_NUMERIC_NUMBERS);
/// - an integer keeps its digits, `-0` becoming `0`.
///
/// The tokens XContentBuilder writes itself are already in these forms.
pub fn copied_scalar(token: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    match token.as_bytes().first() {
        Some(b'"') if token.contains('\\') => match serde_json::from_str::<String>(token) {
            Ok(decoded) => Cow::Owned(string(&decoded)),
            // a lone surrogate escape: left as written
            Err(_) => Cow::Borrowed(token),
        },
        Some(b'-' | b'0'..=b'9') if token.bytes().any(|c| matches!(c, b'.' | b'e' | b'E')) => match token.parse::<f64>() {
            Ok(d) if d.is_finite() => Cow::Owned(java_double(d)),
            Ok(d) if d > 0.0 => Cow::Borrowed("\"Infinity\""),
            Ok(_) => Cow::Borrowed("\"-Infinity\""),
            Err(_) => Cow::Borrowed(token),
        },
        Some(b'-') if token == "-0" => Cow::Borrowed("0"),
        _ => Cow::Borrowed(token),
    }
}

/// A JSON tree written the way XContentBuilder writes the equivalent Java
/// map: members in order, strings escaped like Jackson, integers as
/// written, floating-point numbers with Double.toString.
pub fn value(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => i.to_string(),
            (_, Some(u), _) => u.to_string(),
            (_, _, Some(f)) => java_double(f),
            _ => n.to_string(),
        },
        Value::String(s) => string(s),
        Value::Array(items) => format!("[{}]", items.iter().map(value).collect::<Vec<_>>().join(",")),
        Value::Object(members) => format!(
            "{{{}}}",
            members.iter().map(|(k, v)| format!("{}:{}", string(k), value(v))).collect::<Vec<_>>().join(",")
        ),
    }
}

pub use es_data::json::string;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_tokens_are_written_as_jackson_copies_them() {
        // as a live 9.6.0 node returns a _source under filter_path or pretty
        let raw = r#"{"d":1E+3,"e":0.1000,"g":1.5e-7,"h":-0.0,"i":100000000000000000000000.5,"big":1e400,"neg":-0,"s":"caf\u00e9 \/ \u0001 \t tab","n":12345678901234567890123,"t":true}"#;
        let copied = pretty_copied(raw);
        assert!(copied.contains(r#""d" : 1000.0,"#), "{copied}");
        assert!(copied.contains(r#""e" : 0.1,"#), "{copied}");
        assert!(copied.contains(r#""g" : 1.5E-7,"#), "{copied}");
        assert!(copied.contains(r#""h" : -0.0,"#), "{copied}");
        assert!(copied.contains(r#""i" : 1.0000000000000001E23,"#), "{copied}");
        assert!(copied.contains(r#""big" : "Infinity","#), "{copied}");
        assert!(copied.contains(r#""neg" : 0,"#), "{copied}");
        assert!(copied.contains(r#""s" : "café / \u0001 \t tab","#), "{copied}");
        assert!(copied.contains(r#""n" : 12345678901234567890123,"#), "{copied}");
        assert_eq!(copied_scalar("-1e400"), "\"-Infinity\"");
        assert_eq!(copied_scalar("\"\\ud800\""), "\"\\ud800\"");
        // the builder's own tokens are unchanged
        for token in ["1.0E-7", "3.4028235E38", "0.1", "-12", "\"a\\\"b\\\\c\\n\"", "null", "false"] {
            assert_eq!(copied_scalar(token), token);
        }
        assert_eq!(pretty(raw).contains("1E+3"), true);
    }
}
