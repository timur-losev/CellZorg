// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/script/field/vectors/DenseVector.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Also: modules/lang-painless/src/main/resources/org/elasticsearch/painless/
// org.elasticsearch.script.fields.txt (DenseVector and its EMPTY field).

//! DenseVector.EMPTY, the vector of a document without one: a constant of
//! an anonymous class, whose canonical name Painless gives as
//! `$anonymous`. Its methods fail as the interface's defaults do once
//! they ask for the dimensions. The documents' own vectors are the
//! host's (Bindings).

use crate::error::Cause;
use crate::lookup::DENSE_VECTOR;
use crate::types::{Prim, OBJECT};
use crate::value::Value;

/// PainlessLookupUtility.typeToCanonicalTypeName of an anonymous class
pub const EMPTY_CLASS: &str = "$anonymous";
/// DenseVector.EMPTY's MISSING_VECTOR_FIELD_MESSAGE
pub const MISSING_VECTOR: &str = "Dense vector value missing for a field, use isEmpty() to check for a missing vector value";

/// DenseVector.EMPTY
pub fn empty() -> Value {
    Value::Obj(crate::time::Obj::Const(EMPTY_CLASS, "EMPTY"))
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        EMPTY_CLASS => Some(&[EMPTY_CLASS, DENSE_VECTOR, OBJECT]),
        _ => None,
    }
}

/// Object.toString of the singleton: its class name and identity hash
pub fn empty_string() -> String {
    static MARKER: u8 = 0;
    format!("org.elasticsearch.script.field.vectors.DenseVector$1@{:x}", &MARKER as *const u8 as usize as u32)
}

/// Class.getName of a value: an array's by its descriptor
pub fn class_get_name(v: &Value) -> String {
    match v {
        Value::PrimArray(p, _) => {
            let descriptor = match p {
                Prim::Boolean => 'Z',
                Prim::Byte => 'B',
                Prim::Char => 'C',
                Prim::Short => 'S',
                Prim::Int => 'I',
                Prim::Long => 'J',
                Prim::Float => 'F',
                Prim::Double => 'D',
            };
            format!("[{descriptor}")
        }
        other => other.class_name(),
    }
}

/// DenseVector.badQueryVectorType: a null fails on its getClass()
pub fn bad_query_vector(q: &Value) -> Cause {
    if q.is_null() {
        return crate::value::npe("Object.getClass()", "queryVector");
    }
    Cause::new(
        "illegal_argument_exception",
        format!("Cannot use vector [{}] with class [{}] as query vector", q.to_java_string(), class_get_name(q)),
    )
}

/// A method of DenseVector.EMPTY
pub fn empty_call(name: &str, args: &[Value]) -> Result<Value, Cause> {
    let missing = || Err(Cause::new("illegal_argument_exception", MISSING_VECTOR));
    match (name, args.len()) {
        ("isEmpty", 0) => Ok(Value::Bool(true)),
        ("size", 0) => Ok(Value::Int(0)),
        ("getMagnitude" | "getVector" | "getDims", 0) => missing(),
        // the Object overloads: a float[], List or byte[] has its length
        // checked against getDims
        ("dotProduct" | "l1Norm" | "l2Norm" | "cosineSimilarity", 1) => match &args[0] {
            Value::PrimArray(Prim::Float | Prim::Byte, _) | Value::List(_) => missing(),
            other => Err(bad_query_vector(other)),
        },
        ("toString", 0) => Ok(Value::str(&empty_string())),
        (n, a) => Err(Cause::new("illegal_argument_exception", format!("dynamic method [{EMPTY_CLASS}, {n}/{a}] not found"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_fails_once_it_needs_its_dimensions() {
        assert!(matches!(empty_call("size", &[]), Ok(Value::Int(0))));
        let err = empty_call("dotProduct", &[Value::list(vec![Value::Int(1)])]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some(MISSING_VECTOR));
        let err = empty_call("l1Norm", &[Value::str("x")]).unwrap_err();
        assert_eq!(err.reason.as_deref(), Some("Cannot use vector [x] with class [java.lang.String] as query vector"));
        assert!(empty().instance_of(DENSE_VECTOR));
    }
}
