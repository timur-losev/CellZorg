// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (YAML documents as ES's runner sees them through
// Jackson's YAML parser: plain scalars are typed with the YAML 1.1 type
// repository, yaml.org/type: bool, int, float, null; quoted and block
// scalars are strings).
//
// A test file is a stream of documents separated by `---`. The tree keeps
// each scalar's source text, style and line so the suite parser can report
// locations and hand parameters over as text, as XContentParser.text() does.

use crate::value::{number_value, Value};
use regex::Regex;
use std::sync::OnceLock;
use libyaml_safer::{EventData, ScalarStyle};

#[derive(Clone, Debug)]
pub enum YNode {
    Scalar { text: String, plain: bool, tag: Option<String>, line: usize },
    Seq { items: Vec<YNode>, line: usize },
    Map { entries: Vec<(YNode, YNode)>, line: usize },
}

impl YNode {
    pub fn line(&self) -> usize {
        match self {
            YNode::Scalar { line, .. } | YNode::Seq { line, .. } | YNode::Map { line, .. } => *line,
        }
    }

    /// XContentParser.text() of a value token; a mapping key's name.
    pub fn text(&self) -> Option<&str> {
        match self {
            YNode::Scalar { text, .. } => Some(text),
            _ => None,
        }
    }

    /// The value Jackson's YAML parser produces for this node, maps as
    /// LinkedHashMaps (mapOrdered).
    pub fn to_value(&self) -> Value {
        match self {
            YNode::Scalar { text, plain, tag, .. } => scalar_value(text, *plain, tag.as_deref()),
            YNode::Seq { items, .. } => Value::List(items.iter().map(YNode::to_value).collect()),
            YNode::Map { entries, .. } => {
                let mut out: Vec<(String, Value)> = Vec::new();
                for (k, v) in entries {
                    let key = k.key_text();
                    let v = v.to_value();
                    match out.iter_mut().find(|(k2, _)| *k2 == key) {
                        Some(e) => e.1 = v,
                        None => out.push((key, v)),
                    }
                }
                Value::Map(out)
            }
        }
    }

    pub fn key_text(&self) -> String {
        match self {
            YNode::Scalar { text, .. } => text.clone(),
            other => other.to_value().java_string(),
        }
    }
}

/// Parse a YAML stream into its documents.
///
/// Jackson's YAML parser takes a plain key of a flow mapping followed by
/// `:` and directly by a flow collection (`{_ignored:["x"]}`, as some test
/// files of 9.6.0 write it), which libyaml refuses; a stream it refuses is
/// parsed again with a space after each such `:`.
pub fn parse_documents(text: &str) -> Result<Vec<YNode>, String> {
    match parse_stream(text) {
        Ok(docs) => Ok(docs),
        Err(e) => match spaced_flow_values(text) {
            Some(spaced) => parse_stream(&spaced).map_err(|_| e),
            None => Err(e),
        },
    }
}

/// The text with a space after every `:` that ends a plain key inside a
/// flow collection and is followed by `[` or `{`; None when there is none.
fn spaced_flow_values(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    let mut depth = 0usize;
    let mut changed = false;
    let mut i = 0;
    // whether the next character starts a node: a flow collection opens
    // only there, not inside a plain scalar such as a catch regex
    let mut node_start = true;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\n' => {
                node_start = true;
                out.push(c);
            }
            '"' | '\'' if node_start || depth > 0 && matches!(out.chars().last(), Some(' ' | '[' | '{' | ',' | ':')) => {
                // a quoted scalar: copied to its closing quote
                out.push(c);
                i += 1;
                while i < chars.len() {
                    let q = chars[i];
                    out.push(q);
                    if c == '"' && q == '\\' && i + 1 < chars.len() {
                        i += 1;
                        out.push(chars[i]);
                    } else if q == c {
                        if c == '\'' && chars.get(i + 1) == Some(&'\'') {
                            i += 1;
                            out.push('\'');
                        } else {
                            break;
                        }
                    }
                    i += 1;
                }
                node_start = false;
            }
            '#' if matches!(out.chars().last(), None | Some(' ' | '\t' | '\n')) => {
                while i < chars.len() && chars[i] != '\n' {
                    out.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            '[' | '{' if node_start || depth > 0 => {
                depth += 1;
                node_start = true;
                out.push(c);
            }
            ']' | '}' if depth > 0 => {
                depth -= 1;
                node_start = false;
                out.push(c);
            }
            ',' if depth > 0 => {
                node_start = true;
                out.push(c);
            }
            ':' => {
                out.push(c);
                match chars.get(i + 1) {
                    Some('[' | '{') if depth > 0 => {
                        out.push(' ');
                        changed = true;
                        node_start = true;
                    }
                    Some(' ' | '\t' | '\n') | None => node_start = true,
                    _ => node_start = false,
                }
            }
            ' ' | '\t' => out.push(c),
            '-' if node_start && matches!(chars.get(i + 1), Some(' ' | '\n')) => out.push(c),
            _ => {
                node_start = false;
                out.push(c);
            }
        }
        i += 1;
    }
    changed.then_some(out)
}

fn parse_stream(text: &str) -> Result<Vec<YNode>, String> {
    let mut b = Builder { stack: Vec::new(), docs: Vec::new(), anchors: std::collections::HashMap::new() };
    let mut parser = libyaml_safer::Parser::new();
    parser.set_input(text.as_bytes());
    for ev in parser {
        let ev = ev.map_err(|e| e.to_string())?;
        b.on_event(ev.data, ev.start_mark.line as usize + 1);
    }
    Ok(b.docs)
}

enum Frame {
    Seq(Vec<YNode>, Option<String>, usize),
    Map(Vec<(YNode, YNode)>, Option<YNode>, Option<String>, usize),
}

struct Builder {
    stack: Vec<Frame>,
    docs: Vec<YNode>,
    anchors: std::collections::HashMap<String, YNode>,
}

impl Builder {
    fn push_node(&mut self, node: YNode, anchor: Option<String>) {
        if let Some(a) = anchor {
            self.anchors.insert(a, node.clone());
        }
        match self.stack.last_mut() {
            None => self.docs.push(node),
            Some(Frame::Seq(items, _, _)) => items.push(node),
            Some(Frame::Map(entries, key, _, _)) => match key.take() {
                None => *key = Some(node),
                Some(k) => entries.push((k, node)),
            },
        }
    }

    fn on_event(&mut self, ev: EventData, line: usize) {
        match ev {
            EventData::Scalar { anchor, tag, value, style, .. } => {
                let plain = style == ScalarStyle::Plain;
                self.push_node(YNode::Scalar { text: value, plain, tag, line }, anchor);
            }
            EventData::SequenceStart { anchor, .. } => self.stack.push(Frame::Seq(Vec::new(), anchor, line)),
            EventData::MappingStart { anchor, .. } => self.stack.push(Frame::Map(Vec::new(), None, anchor, line)),
            EventData::SequenceEnd => {
                if let Some(Frame::Seq(items, anchor, line)) = self.stack.pop() {
                    self.push_node(YNode::Seq { items, line }, anchor);
                }
            }
            EventData::MappingEnd => {
                if let Some(Frame::Map(entries, _, anchor, line)) = self.stack.pop() {
                    self.push_node(YNode::Map { entries, line }, anchor);
                }
            }
            EventData::Alias { anchor } => {
                let node = self.anchors.get(&anchor).cloned().unwrap_or(YNode::Scalar {
                    text: String::new(),
                    plain: true,
                    tag: None,
                    line,
                });
                self.push_node(node, None);
            }
            _ => {}
        }
    }
}

struct Resolver {
    bool_re: Regex,
    int_re: Regex,
    float_re: Regex,
    null_re: Regex,
}

fn resolver() -> &'static Resolver {
    static R: OnceLock<Resolver> = OnceLock::new();
    R.get_or_init(|| Resolver {
        bool_re: Regex::new(r"^(?:yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF)$").expect("regex"),
        int_re: Regex::new(r"^(?:[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+)$")
            .expect("regex"),
        float_re: Regex::new(
            r"^(?:[-+]?(?:\.[0-9]+|[0-9_]+(?:\.[0-9_]*)?)(?:[eE][-+]?[0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$",
        )
        .expect("regex"),
        null_re: Regex::new(r"^(?:~|null|Null|NULL|)$").expect("regex"),
    })
}

fn scalar_value(text: &str, plain: bool, tag: Option<&str>) -> Value {
    let kind = match tag {
        Some("!!str") | Some("tag:yaml.org,2002:str") => return Value::Str(text.to_string()),
        Some("!!int") | Some("tag:yaml.org,2002:int") => "int",
        Some("!!float") | Some("tag:yaml.org,2002:float") => "float",
        Some("!!bool") | Some("tag:yaml.org,2002:bool") => "bool",
        Some("!!null") | Some("tag:yaml.org,2002:null") => "null",
        Some(_) => return Value::Str(text.to_string()),
        None if !plain => return Value::Str(text.to_string()),
        None => {
            let r = resolver();
            if r.bool_re.is_match(text) {
                "bool"
            } else if r.int_re.is_match(text) {
                "int"
            } else if r.float_re.is_match(text) {
                "float"
            } else if r.null_re.is_match(text) {
                "null"
            } else {
                return Value::Str(text.to_string());
            }
        }
    };
    match kind {
        "bool" => Value::Bool(matches!(text, "yes" | "Yes" | "YES" | "true" | "True" | "TRUE" | "on" | "On" | "ON")),
        "null" => Value::Null,
        "int" => decode_int(text).unwrap_or_else(|| Value::Str(text.to_string())),
        _ => decode_float(text).unwrap_or_else(|| Value::Str(text.to_string())),
    }
}

fn decode_int(text: &str) -> Option<Value> {
    let clean: String = text.chars().filter(|c| *c != '_').collect();
    let (neg, body) = match clean.as_bytes().first() {
        Some(b'-') => (true, &clean[1..]),
        Some(b'+') => (false, &clean[1..]),
        _ => (false, clean.as_str()),
    };
    if body.contains(':') {
        return None; // sexagesimal ints stay text
    }
    let (radix, digits) = if let Some(h) = body.strip_prefix("0x") {
        (16, h)
    } else if let Some(b) = body.strip_prefix("0b") {
        (2, b)
    } else if body.len() > 1 && body.starts_with('0') {
        (8, &body[1..])
    } else {
        return number_value(&format!("{}{}", if neg { "-" } else { "" }, body), false);
    };
    let v = i128::from_str_radix(digits, radix).ok()?;
    let v = if neg { -v } else { v };
    number_value(&v.to_string(), false)
}

fn decode_float(text: &str) -> Option<Value> {
    let clean: String = text.chars().filter(|c| *c != '_').collect();
    let lower = clean.to_ascii_lowercase();
    let v = match lower.trim_start_matches('+') {
        ".inf" => f64::INFINITY,
        "-.inf" => f64::NEG_INFINITY,
        ".nan" => f64::NAN,
        _ => clean.parse::<f64>().ok()?,
    };
    Some(Value::Double(v))
}

/// Parse a YAML response body (format=yaml) into a value.
pub fn parse_yaml_value(text: &str) -> Result<Value, String> {
    let docs = parse_documents(text)?;
    Ok(docs.first().map(YNode::to_value).unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_typing() {
        let docs = parse_documents("a: 1\nb: '1'\nc: 1.5\nd: true\ne: ~\nf: 2015-01-01\ng: 1e3\nh: |\n  x\n---\nz: [1, two]\n").unwrap();
        assert_eq!(docs.len(), 2);
        let v = docs[0].to_value();
        assert!(matches!(v.get("a"), Some(Value::Int(1))));
        assert!(matches!(v.get("b"), Some(Value::Str(s)) if s == "1"));
        assert!(matches!(v.get("c"), Some(Value::Double(_))));
        assert!(matches!(v.get("d"), Some(Value::Bool(true))));
        assert!(matches!(v.get("e"), Some(Value::Null)));
        assert!(matches!(v.get("f"), Some(Value::Str(_))));
        assert!(matches!(v.get("g"), Some(Value::Double(_))));
        assert!(matches!(v.get("h"), Some(Value::Str(s)) if s == "x\n"));
    }

    #[test]
    fn flow_keys_run_into_flow_values() {
        let text = "- catch: /token \\[START_ARRAY\\]/\n- match: {_ignored:[\"a:b\"]}\n- close_to: {x.y:{value: 2, error: 0.1}}\n";
        let docs = parse_documents(text).unwrap();
        let Value::List(steps) = docs[0].to_value() else { panic!() };
        assert!(matches!(steps[0].get("catch"), Some(Value::Str(s)) if s == "/token \\[START_ARRAY\\]/"));
        let m = steps[1].get("match").unwrap();
        assert!(matches!(m.get("_ignored"), Some(Value::List(l)) if matches!(&l[0], Value::Str(s) if s == "a:b")));
        let c = steps[2].get("close_to").unwrap();
        assert!(matches!(c.get("x.y").and_then(|v| v.get("value")), Some(Value::Int(2))));
        assert_eq!(spaced_flow_values("a: [b, c]\n"), None);
    }
}
