// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources:
//   lucene/core/src/java/org/apache/lucene/search/Explanation.java
//
// Why a document scored what it did: a tree of values, each with what it
// represents. A value keeps the Java Number type Lucene gave it, which
// shows in the JSON (a float prints with a fraction, a document count as
// an integer) and in descriptions that embed it. The node that serves
// responses installs how Java prints a float (Float.toString), which
// descriptions such as "score(freq=1.0)" use.

use std::sync::OnceLock;

/// Explanation.getValue(): the Number subclass Lucene boxed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExplValue {
    Float(f32),
    Double(f64),
    Long(i64),
    Int(i32),
}

impl ExplValue {
    /// Number.floatValue
    pub fn float_value(self) -> f32 {
        match self {
            ExplValue::Float(v) => v,
            ExplValue::Double(v) => v as f32,
            ExplValue::Long(v) => v as f32,
            ExplValue::Int(v) => v as f32,
        }
    }

    /// Number.doubleValue
    pub fn double_value(self) -> f64 {
        match self {
            ExplValue::Float(v) => v as f64,
            ExplValue::Double(v) => v,
            ExplValue::Long(v) => v as f64,
            ExplValue::Int(v) => v as f64,
        }
    }

    /// The Number's toString (Float.toString, Long.toString, ...).
    pub fn java_string(self) -> String {
        match self {
            ExplValue::Float(v) => java_float(v),
            ExplValue::Double(v) => java_double(v),
            ExplValue::Long(v) => v.to_string(),
            ExplValue::Int(v) => v.to_string(),
        }
    }
}

/// Explanation
#[derive(Clone, Debug, PartialEq)]
pub struct Explanation {
    pub matched: bool,
    pub value: ExplValue,
    pub description: String,
    pub details: Vec<Explanation>,
}

impl Explanation {
    /// Explanation.match
    pub fn matched(value: ExplValue, description: impl Into<String>, details: Vec<Explanation>) -> Explanation {
        Explanation { matched: true, value, description: description.into(), details }
    }

    /// Explanation.match of a float
    pub fn float(value: f32, description: impl Into<String>, details: Vec<Explanation>) -> Explanation {
        Explanation::matched(ExplValue::Float(value), description, details)
    }

    /// Explanation.noMatch: the value 0f
    pub fn no_match(description: impl Into<String>, details: Vec<Explanation>) -> Explanation {
        Explanation { matched: false, value: ExplValue::Float(0.0), description: description.into(), details }
    }

    /// Explanation.toString: the summary of each node, two spaces deeper
    /// per level.
    pub fn to_java_string(&self) -> String {
        let mut out = String::new();
        self.write(0, &mut out);
        out
    }

    fn write(&self, depth: usize, out: &mut String) {
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str(&self.value.java_string());
        out.push_str(" = ");
        out.push_str(&self.description);
        out.push('\n');
        for d in &self.details {
            d.write(depth + 1, out);
        }
    }
}

/// How a float and a double print in Java (Float.toString and
/// Double.toString), installed by the node.
pub struct JavaNumbers {
    pub float: fn(f32) -> String,
    pub double: fn(f64) -> String,
}

static JAVA_NUMBERS: OnceLock<JavaNumbers> = OnceLock::new();

/// Install how floats and doubles print (once; later calls are ignored).
pub fn register_java_numbers(numbers: JavaNumbers) {
    let _ = JAVA_NUMBERS.set(numbers);
}

/// Float.toString, as installed (Rust's shortest form until then).
pub fn java_float(v: f32) -> String {
    match JAVA_NUMBERS.get() {
        Some(n) => (n.float)(v),
        None => format!("{v:?}"),
    }
}

/// Double.toString, as installed (Rust's shortest form until then).
pub fn java_double(v: f64) -> String {
    match JAVA_NUMBERS.get() {
        Some(n) => (n.double)(v),
        None => format!("{v:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explanations_print_like_lucene() {
        let e = Explanation::float(
            2.0,
            "sum of:",
            vec![
                Explanation::float(1.5, "a", vec![]),
                Explanation::matched(ExplValue::Long(3), "n, number of documents containing term", vec![]),
            ],
        );
        assert_eq!(e.to_java_string(), "2.0 = sum of:\n  1.5 = a\n  3 = n, number of documents containing term\n");
        assert!(!Explanation::no_match("no matching term", vec![]).matched);
    }
}
