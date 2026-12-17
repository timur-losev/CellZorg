// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (models what Jackson's FilteringParserDelegate does with a
// TokenFilter, in the mode Elasticsearch 9.6.0 uses it - include the path to
// a match, several matches allowed - as its public API describes it and as
// observed from Elasticsearch's _source filtering; no Jackson source read).
//
// A JSON document filtered as a token stream is filtered with a TokenFilter
// per value: a property is excluded, included with everything under it, or
// passed on with a filter for its value. A container under such a filter is
// written only when something in it is written, or when it is empty and the
// filter keeps empty containers; a scalar under such a filter is written
// when the filter includes scalars. Elements of an array are filtered with
// the array's own filter. The parents of a written value are written with
// it. What is copied is written as Jackson's generator copies tokens:
// integers as their value, other numbers through Double.toString, strings
// re-escaped.

use es_data::json::{JVal, Node};

use crate::json::{java_double, string};

/// What a TokenFilter answers for a property: TokenFilter.INCLUDE_ALL,
/// null, or another filter for the property's value.
pub(crate) enum Inclusion<F> {
    All,
    Exclude,
    Sub(F),
}

pub(crate) trait TokenFilter: Sized {
    fn include_property(&self, name: &str) -> Inclusion<Self>;
    /// _includeScalar: whether a scalar under this filter is written
    fn include_scalar(&self) -> bool;
    /// whether an array under this filter that writes nothing is written;
    /// `contents_filtered`: it had elements
    fn include_empty_array(&self, contents_filtered: bool) -> bool;
    fn include_empty_object(&self, contents_filtered: bool) -> bool;
}

/// A document as the filtered parser hands it on.
#[derive(Clone, Debug)]
pub(crate) enum Tree<'a> {
    /// a value copied whole
    Whole(&'a Node),
    Obj(Vec<(&'a str, Tree<'a>)>),
    Arr(Vec<Tree<'a>>),
}

enum View<'a> {
    Obj(Vec<(&'a str, Tree<'a>)>),
    Arr(Vec<Tree<'a>>),
    Scalar,
}

fn view<'a>(t: &Tree<'a>) -> View<'a> {
    match t {
        Tree::Whole(n) => match &n.val {
            JVal::Obj(fields) => View::Obj(fields.iter().map(|(k, v)| (k.as_str(), Tree::Whole(v))).collect()),
            JVal::Arr(items) => View::Arr(items.iter().map(Tree::Whole).collect()),
            _ => View::Scalar,
        },
        Tree::Obj(fields) => View::Obj(fields.clone()),
        Tree::Arr(items) => View::Arr(items.clone()),
    }
}

/// The root value through a filter: None when nothing of it is written
/// (the filtered parser then has no token at all).
pub(crate) fn filter_root<'a, F: TokenFilter>(root: &Tree<'a>, filter: &F) -> Option<Tree<'a>> {
    filter_value(root, filter)
}

fn filter_value<'a, F: TokenFilter>(t: &Tree<'a>, f: &F) -> Option<Tree<'a>> {
    match view(t) {
        View::Obj(fields) => {
            let had = !fields.is_empty();
            let mut out = Vec::new();
            for (name, v) in fields {
                match f.include_property(name) {
                    Inclusion::Exclude => {}
                    Inclusion::All => out.push((name, v)),
                    Inclusion::Sub(g) => {
                        if let Some(x) = filter_value(&v, &g) {
                            out.push((name, x));
                        }
                    }
                }
            }
            if out.is_empty() && !f.include_empty_object(had) {
                return None;
            }
            Some(Tree::Obj(out))
        }
        View::Arr(items) => {
            let had = !items.is_empty();
            let out: Vec<Tree<'a>> = items.iter().filter_map(|v| filter_value(v, f)).collect();
            if out.is_empty() && !f.include_empty_array(had) {
                return None;
            }
            Some(Tree::Arr(out))
        }
        View::Scalar => f.include_scalar().then(|| t.clone()),
    }
}

/// The tree written by Jackson's generator copying it.
pub(crate) fn write(t: &Tree, out: &mut String) {
    match t {
        Tree::Whole(n) => write_node(n, out),
        Tree::Obj(fields) => {
            out.push('{');
            for (i, (k, v)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&string(k));
                out.push(':');
                write(v, out);
            }
            out.push('}');
        }
        Tree::Arr(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(v, out);
            }
            out.push(']');
        }
    }
}

pub(crate) fn write_node(n: &Node, out: &mut String) {
    match &n.val {
        JVal::Obj(fields) => {
            out.push('{');
            for (i, (k, v)) in fields.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&string(k));
                out.push(':');
                write_node(v, out);
            }
            out.push('}');
        }
        JVal::Arr(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_node(v, out);
            }
            out.push(']');
        }
        leaf => out.push_str(&scalar(leaf)),
    }
}

/// A scalar as copied: an integer token is written as the int, long or
/// BigInteger it holds (so `-0` is `0`), another number as the double it
/// holds (Double.toString; non-finite values as quoted strings, Jackson's
/// default for them).
pub(crate) fn scalar(v: &JVal) -> String {
    match v {
        JVal::Null => "null".into(),
        JVal::Bool(b) => b.to_string(),
        JVal::Str(s) => string(s),
        JVal::Num { raw, is_int: true } => {
            let digits = raw.strip_prefix('-').unwrap_or(raw);
            if digits.bytes().all(|b| b == b'0') {
                "0".into()
            } else {
                raw.clone()
            }
        }
        JVal::Num { raw, is_int: false } => {
            let d: f64 = raw.parse().unwrap_or(0.0);
            if d.is_nan() {
                "\"NaN\"".into()
            } else if d.is_infinite() {
                if d > 0.0 { "\"Infinity\"".into() } else { "\"-Infinity\"".into() }
            } else {
                java_double(d)
            }
        }
        JVal::Obj(_) | JVal::Arr(_) => unreachable!("not a scalar"),
    }
}
