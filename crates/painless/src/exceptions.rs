// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.lang.txt
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Also: java.util.txt and java.time.txt (their exception classes), and
// phase/DefaultSemanticAnalysisPhase.java (visitTry, visitCatch).

//! The exception classes a script may catch, and the exceptions it
//! catches: a runtime error of the script, its kind (an exception's
//! ElasticsearchException name) mapped back to its Java class.
//!
//! Only what Elasticsearch throws as an Exception is caught. A Painless
//! error (PainlessError: the loop counter) is an Error, and a refusal of
//! what this node does not serve yet, or a failure to read the index,
//! is never caught: a script must not run on past them as though they
//! were Elasticsearch's own exceptions.

use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{self, Ty};
use crate::value::Value;

pub const EXCEPTION: &str = "java.lang.Exception";
const RUNTIME: &str = "java.lang.RuntimeException";
const CIRCUIT_BREAKING: &str = "org.elasticsearch.common.breaker.CircuitBreakingException";

/// (class, its superclass) of the whitelisted exceptions this node can
/// throw at a script, and their ancestors
const CLASSES: &[(&str, &str)] = &[
    (EXCEPTION, types::OBJECT),
    (RUNTIME, EXCEPTION),
    ("java.lang.ArithmeticException", RUNTIME),
    ("java.lang.ArrayIndexOutOfBoundsException", "java.lang.IndexOutOfBoundsException"),
    ("java.lang.ClassCastException", RUNTIME),
    ("java.lang.IllegalArgumentException", RUNTIME),
    ("java.lang.IllegalStateException", RUNTIME),
    ("java.lang.IndexOutOfBoundsException", RUNTIME),
    ("java.lang.NegativeArraySizeException", RUNTIME),
    ("java.lang.NullPointerException", RUNTIME),
    ("java.lang.NumberFormatException", "java.lang.IllegalArgumentException"),
    ("java.lang.StringIndexOutOfBoundsException", "java.lang.IndexOutOfBoundsException"),
    ("java.lang.UnsupportedOperationException", RUNTIME),
    ("java.time.DateTimeException", RUNTIME),
    ("java.time.format.DateTimeParseException", "java.time.DateTimeException"),
    ("java.time.temporal.UnsupportedTemporalTypeException", "java.time.DateTimeException"),
    ("java.util.ConcurrentModificationException", RUNTIME),
    ("java.util.NoSuchElementException", RUNTIME),
];

/// The class of an error's kind (ElasticsearchException.getExceptionName
/// of the class), for the kinds a script's own operations throw
pub fn class_of_kind(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "arithmetic_exception" => "java.lang.ArithmeticException",
        "array_index_out_of_bounds_exception" => "java.lang.ArrayIndexOutOfBoundsException",
        "class_cast_exception" => "java.lang.ClassCastException",
        "illegal_argument_exception" => "java.lang.IllegalArgumentException",
        "illegal_state_exception" => "java.lang.IllegalStateException",
        "index_out_of_bounds_exception" => "java.lang.IndexOutOfBoundsException",
        "negative_array_size_exception" => "java.lang.NegativeArraySizeException",
        "null_pointer_exception" => "java.lang.NullPointerException",
        "number_format_exception" => "java.lang.NumberFormatException",
        "string_index_out_of_bounds_exception" => "java.lang.StringIndexOutOfBoundsException",
        "unsupported_operation_exception" => "java.lang.UnsupportedOperationException",
        "date_time_exception" => "java.time.DateTimeException",
        "date_time_parse_exception" => "java.time.format.DateTimeParseException",
        "unsupported_temporal_type_exception" => "java.time.temporal.UnsupportedTemporalTypeException",
        "concurrent_modification_exception" => "java.util.ConcurrentModificationException",
        "no_such_element_exception" => "java.util.NoSuchElementException",
        // the regex limit's (not a whitelisted class: caught as an
        // Exception)
        "circuit_breaking_exception" => CIRCUIT_BREAKING,
        _ => return None,
    })
}

/// The simple and canonical names of the exception classes
pub fn resolve_class(name: &str) -> Option<&'static str> {
    CLASSES.iter().map(|(c, _)| *c).find(|c| *c == name || c.rsplit('.').next() == Some(name))
}

/// The class and its superclasses, up to Object
pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    // the chains, spelled out (types::supertypes hands out static slices)
    Some(match class {
        EXCEPTION => &[EXCEPTION, types::OBJECT],
        RUNTIME => &[RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.ArrayIndexOutOfBoundsException" => {
            &["java.lang.ArrayIndexOutOfBoundsException", "java.lang.IndexOutOfBoundsException", RUNTIME, EXCEPTION, types::OBJECT]
        }
        "java.lang.StringIndexOutOfBoundsException" => {
            &["java.lang.StringIndexOutOfBoundsException", "java.lang.IndexOutOfBoundsException", RUNTIME, EXCEPTION, types::OBJECT]
        }
        "java.lang.NumberFormatException" => {
            &["java.lang.NumberFormatException", "java.lang.IllegalArgumentException", RUNTIME, EXCEPTION, types::OBJECT]
        }
        "java.time.format.DateTimeParseException" => {
            &["java.time.format.DateTimeParseException", "java.time.DateTimeException", RUNTIME, EXCEPTION, types::OBJECT]
        }
        "java.time.temporal.UnsupportedTemporalTypeException" => {
            &["java.time.temporal.UnsupportedTemporalTypeException", "java.time.DateTimeException", RUNTIME, EXCEPTION, types::OBJECT]
        }
        "java.lang.ArithmeticException" => &["java.lang.ArithmeticException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.ClassCastException" => &["java.lang.ClassCastException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.IllegalArgumentException" => &["java.lang.IllegalArgumentException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.IllegalStateException" => &["java.lang.IllegalStateException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.IndexOutOfBoundsException" => &["java.lang.IndexOutOfBoundsException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.NegativeArraySizeException" => &["java.lang.NegativeArraySizeException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.NullPointerException" => &["java.lang.NullPointerException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.lang.UnsupportedOperationException" => &["java.lang.UnsupportedOperationException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.time.DateTimeException" => &["java.time.DateTimeException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.util.ConcurrentModificationException" => &["java.util.ConcurrentModificationException", RUNTIME, EXCEPTION, types::OBJECT],
        "java.util.NoSuchElementException" => &["java.util.NoSuchElementException", RUNTIME, EXCEPTION, types::OBJECT],
        CIRCUIT_BREAKING => &[CIRCUIT_BREAKING, "org.elasticsearch.ElasticsearchException", RUNTIME, EXCEPTION, types::OBJECT],
        _ => return None,
    })
}

/// The whitelisted constructors: a message or none (DateTimeException and
/// UnsupportedTemporalTypeException a message only; DateTimeParseException's
/// is not served)
pub fn constructor(class: &str, arity: usize) -> Option<Sig> {
    let message_only = matches!(class, "java.time.DateTimeException" | "java.time.temporal.UnsupportedTemporalTypeException");
    match arity {
        _ if class == "java.time.format.DateTimeParseException" => None,
        0 if !message_only => Some(Sig { params: Vec::new(), ret: Ty::Void }),
        1 => Some(Sig { params: vec![Ty::class(types::STRING)], ret: Ty::Void }),
        _ => None,
    }
    .filter(|_| CLASSES.iter().any(|(c, _)| *c == class))
}

/// A new exception of the class, with the message given (None: not an
/// exception class)
pub fn construct(class: &str, args: &[Value]) -> Option<Value> {
    let class = CLASSES.iter().map(|(c, _)| *c).find(|c| *c == class)?;
    let message = match args.first() {
        Some(Value::Null) | None => None,
        Some(m) => Some(m.to_java_string()),
    };
    Some(Value::Obj(crate::time::Obj::Exception(Rc::new(Thrown { class, message, at: None }))))
}

/// A thrown exception as the error the script ends with: its kind the
/// class's ElasticsearchException name (the simple name in snake case)
pub fn thrown_cause(t: &Thrown) -> Cause {
    let simple = t.class.rsplit('.').next().unwrap_or(t.class);
    let mut kind = String::new();
    for (i, ch) in simple.char_indices() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                kind.push('_');
            }
            kind.push(ch.to_ascii_lowercase());
        } else {
            kind.push(ch);
        }
    }
    let mut c = Cause::null_reason(&kind);
    c.reason = t.message.clone();
    c
}

/// Exception's methods (java.lang.txt), which its subclasses inherit
pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    match (class, name, arity) {
        (EXCEPTION, "getMessage" | "getLocalizedMessage", 0) => Some(Sig { params: Vec::new(), ret: Ty::class(types::STRING) }),
        // (its elements are not served: a call fails as not supported)
        (EXCEPTION, "getStackTrace", 0) => Some(Sig { params: Vec::new(), ret: Ty::class("java.lang.StackTraceElement[]") }),
        _ => None,
    }
}

/// An exception a script caught: its class and message
#[derive(Debug)]
pub struct Thrown {
    pub class: &'static str,
    pub message: Option<String>,
    /// where the script constructed it: the JVM fills the stack trace in
    /// as a Throwable is constructed, and the script position of a
    /// failure is its top script frame's
    pub at: Option<usize>,
}

/// The exception a catch of `class` takes the error as, if it is one the
/// catch takes
pub fn caught(c: &Cause, class: &str) -> Option<Value> {
    // this node's refusals of what it does not serve yet
    if c.kind == "unsupported_operation_exception" && c.reason.as_deref().is_some_and(|r| r.ends_with(" is not supported yet")) {
        return None;
    }
    let thrown = class_of_kind(&c.kind)?;
    if !supertypes(thrown).is_some_and(|s| s.contains(&class)) {
        return None;
    }
    Some(Value::Obj(crate::time::Obj::Exception(Rc::new(Thrown { class: thrown, message: c.reason.clone(), at: None }))))
}

/// Throwable.toString: the class name, then the message
pub fn to_java_string(t: &Thrown) -> String {
    match &t.message {
        Some(m) => format!("{}: {m}", t.class),
        None => t.class.to_string(),
    }
}

pub fn call(t: &Thrown, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args.len()) {
        ("getMessage" | "getLocalizedMessage", 0) => Ok(t.message.as_deref().map_or(Value::Null, Value::str)),
        ("toString", 0) => Ok(Value::str(&to_java_string(t))),
        (n, a) => Err(Cause::new("unsupported_operation_exception", format!("method [{}, {n}/{a}] is not supported yet", t.class))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_by_the_class_hierarchy() {
        let c = Cause::new("number_format_exception", "For input string: \"x\"");
        for class in ["java.lang.NumberFormatException", "java.lang.IllegalArgumentException", RUNTIME, EXCEPTION] {
            assert!(caught(&c, class).is_some(), "{class}");
        }
        assert!(caught(&c, "java.lang.NullPointerException").is_none());
        assert!(caught(&Cause::new("painless_error", "loop"), EXCEPTION).is_none());
        assert!(caught(&Cause::new("unsupported_operation_exception", "x is not supported yet"), EXCEPTION).is_none());
        assert_eq!(resolve_class("IllegalArgumentException"), Some("java.lang.IllegalArgumentException"));
        assert_eq!(resolve_class("java.time.DateTimeException"), Some("java.time.DateTimeException"));
    }
}
