// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (output formats observed from Elasticsearch 9.6.0, whose
// JSON layer writes floats with Java's Float.toString rules).
//
// JSON output helpers: string escaping; Java-compatible float rendering lives
// in es-data (java_fmt) and is re-exported here.

pub use es_data::java_fmt::{java_double, java_float};

/// `?pretty` output: a compact JSON document laid out the way Elasticsearch's
/// JSON generator pretty-prints (Jackson's DefaultPrettyPrinter with a
/// two-space, LF indenter for both objects and arrays): every member and
/// element on its own line, `" : "` after field names, `{ }` and `[ ]` for
/// empty containers, a line feed at the end (lfAtEnd). String tokens are
/// copied verbatim, so escaping is unchanged.
pub fn pretty(compact: &str) -> String {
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
                out.push_str(&compact[start..i]);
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
                out.push_str(&compact[start..i]);
                continue;
            }
        }
        i += 1;
    }
    out.push('\n');
    out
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

/// JSON string literal with Jackson-style escaping.
pub fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
