// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/:
//   resources/org/elasticsearch/painless/java.lang.txt (Object, Number,
//     String, CharSequence, Math, Integer, Long, Double, Float, Boolean,
//     System; the @nondeterministic methods)
//   resources/org/elasticsearch/painless/java.util.txt (Collection, List,
//     ArrayList, Set, Map, Map.Entry, HashMap, LinkedHashMap)
//   java/org/elasticsearch/painless/api/Augmentation.java (String
//     contains, indexOf, replace; List getLength)
//   java/org/elasticsearch/painless/lookup/PainlessLookupBuilder.java (the
//     getters a class gets from its get/is methods)
//
// The part of the core whitelist this interpreter runs: each method's
// signature (the types the compiler checks arguments and results with)
// and its implementation. A whitelisted method not listed here fails to
// compile (or, called on a def value, to run) as not supported yet; it is
// never reported as missing.

use crate::error::Cause;
use crate::types::{self, Prim, Ty};
use crate::value::{npe, Value, View};

/// A method's signature: parameter types and return type
#[derive(Clone, Debug, PartialEq)]
pub struct Sig {
    pub params: Vec<Ty>,
    pub ret: Ty,
}

fn ty(name: &str) -> Ty {
    match name {
        "void" => Ty::Void,
        "def" => Ty::Def,
        "String" => Ty::class(types::STRING),
        "Object" => Ty::class(types::OBJECT),
        "CharSequence" => Ty::class("java.lang.CharSequence"),
        "Integer" => Ty::class(types::INTEGER),
        "Long" => Ty::class(types::LONG),
        "Double" => Ty::class(types::DOUBLE),
        "Float" => Ty::class(types::FLOAT),
        "Boolean" => Ty::class(types::BOOLEAN),
        "Map" => Ty::class(types::MAP),
        "List" => Ty::class(types::LIST),
        "Collection" => Ty::class(types::COLLECTION),
        "Set" => Ty::class(types::SET),
        "Iterable" => Ty::class(types::ITERABLE),
        "Map.Entry" => Ty::class(types::MAP_ENTRY),
        "Predicate" => Ty::class(PREDICATE),
        "BiPredicate" => Ty::class(BI_PREDICATE),
        "Consumer" => Ty::class(CONSUMER),
        "BiConsumer" => Ty::class(BI_CONSUMER),
        "Function" => Ty::class(FUNCTION),
        "BiFunction" => Ty::class(BI_FUNCTION),
        "UnaryOperator" => Ty::class(UNARY_OPERATOR),
        "ToDoubleFunction" => Ty::class(TO_DOUBLE_FUNCTION),
        "ObjIntConsumer" => Ty::class(OBJ_INT_CONSUMER),
        "Comparator" => Ty::class(COMPARATOR),
        "float[]" => Ty::class("float[]"),
        p => Ty::Prim(Prim::from_name(p).expect("a known type name")),
    }
}

/// The functional interfaces a lambda may be given as, by their whitelisted
/// names (java.util.function.txt, java.util.txt)
pub const PREDICATE: &str = "java.util.function.Predicate";
pub const BI_PREDICATE: &str = "java.util.function.BiPredicate";
pub const CONSUMER: &str = "java.util.function.Consumer";
pub const BI_CONSUMER: &str = "java.util.function.BiConsumer";
pub const FUNCTION: &str = "java.util.function.Function";
pub const BI_FUNCTION: &str = "java.util.function.BiFunction";
pub const UNARY_OPERATOR: &str = "java.util.function.UnaryOperator";
pub const BINARY_OPERATOR: &str = "java.util.function.BinaryOperator";
pub const SUPPLIER: &str = "java.util.function.Supplier";
pub const TO_DOUBLE_FUNCTION: &str = "java.util.function.ToDoubleFunction";
pub const OBJ_INT_CONSUMER: &str = "java.util.function.ObjIntConsumer";
pub const COMPARATOR: &str = "java.util.Comparator";

/// The method a functional interface's lambda implements
/// (PainlessLookup.lookupFunctionalInterfacePainlessMethod): its name, its
/// parameters (the erased generics are def) and its return type
pub struct FunctionalMethod {
    pub name: &'static str,
    pub params: Vec<Ty>,
    pub ret: Ty,
}

pub fn functional_method(class: &str) -> Option<FunctionalMethod> {
    let (name, params, ret): (&'static str, &[&str], &str) = match class {
        PREDICATE => ("test", &["def"], "boolean"),
        BI_PREDICATE => ("test", &["def", "def"], "boolean"),
        CONSUMER => ("accept", &["def"], "void"),
        BI_CONSUMER => ("accept", &["def", "def"], "void"),
        FUNCTION | UNARY_OPERATOR => ("apply", &["def"], "def"),
        BI_FUNCTION | BINARY_OPERATOR => ("apply", &["def", "def"], "def"),
        SUPPLIER => ("get", &[], "def"),
        TO_DOUBLE_FUNCTION => ("applyAsDouble", &["def"], "double"),
        OBJ_INT_CONSUMER => ("accept", &["def", "int"], "void"),
        COMPARATOR => ("compare", &["def", "def"], "int"),
        other => crate::stream::functional(other)?,
    };
    let s = sig(params, ret);
    Some(FunctionalMethod { name, params: s.params, ret: s.ret })
}

fn sig(params: &[&str], ret: &str) -> Sig {
    Sig { params: params.iter().map(|p| ty(p)).collect(), ret: ty(ret) }
}

/// Imported (simple) names of the classes listed here
pub fn resolve_class(name: &str) -> Option<&'static str> {
    Some(match name {
        "Object" | "java.lang.Object" => types::OBJECT,
        "IntervalFilterScript.Interval" | INTERVAL => INTERVAL,
        "ScriptedSimilarity.Query" | SIM_QUERY => SIM_QUERY,
        "ScriptedSimilarity.Field" | SIM_FIELD => SIM_FIELD,
        "ScriptedSimilarity.Term" | SIM_TERM => SIM_TERM,
        "ScriptedSimilarity.Doc" | SIM_DOC => SIM_DOC,
        "String" | "java.lang.String" => types::STRING,
        "CharSequence" | "java.lang.CharSequence" => "java.lang.CharSequence",
        "Comparable" | "java.lang.Comparable" => "java.lang.Comparable",
        "Number" | "java.lang.Number" => types::NUMBER,
        "Boolean" | "java.lang.Boolean" => types::BOOLEAN,
        "Byte" | "java.lang.Byte" => types::BYTE,
        "Short" | "java.lang.Short" => types::SHORT,
        "Character" | "java.lang.Character" => types::CHARACTER,
        "Integer" | "java.lang.Integer" => types::INTEGER,
        "Long" | "java.lang.Long" => types::LONG,
        "Float" | "java.lang.Float" => types::FLOAT,
        "Double" | "java.lang.Double" => types::DOUBLE,
        "Math" | "java.lang.Math" => "java.lang.Math",
        "System" | "java.lang.System" => "java.lang.System",
        "Iterable" | "java.lang.Iterable" => types::ITERABLE,
        "Collection" | "java.util.Collection" => types::COLLECTION,
        "List" | "java.util.List" => types::LIST,
        "ArrayList" | "java.util.ArrayList" => types::ARRAY_LIST,
        "Map" | "java.util.Map" => types::MAP,
        "HashMap" | "java.util.HashMap" => types::HASH_MAP,
        "LinkedHashMap" | "java.util.LinkedHashMap" => types::LINKED_HASH_MAP,
        "Set" | "java.util.Set" => types::SET,
        "Map.Entry" | "java.util.Map.Entry" => types::MAP_ENTRY,
        "Predicate" | "java.util.function.Predicate" => PREDICATE,
        "BiPredicate" | "java.util.function.BiPredicate" => BI_PREDICATE,
        "Consumer" | "java.util.function.Consumer" => CONSUMER,
        "BiConsumer" | "java.util.function.BiConsumer" => BI_CONSUMER,
        "Function" | "java.util.function.Function" => FUNCTION,
        "BiFunction" | "java.util.function.BiFunction" => BI_FUNCTION,
        "UnaryOperator" | "java.util.function.UnaryOperator" => UNARY_OPERATOR,
        "BinaryOperator" | "java.util.function.BinaryOperator" => BINARY_OPERATOR,
        "Supplier" | "java.util.function.Supplier" => SUPPLIER,
        "ToDoubleFunction" | "java.util.function.ToDoubleFunction" => TO_DOUBLE_FUNCTION,
        "ObjIntConsumer" | "java.util.function.ObjIntConsumer" => OBJ_INT_CONSUMER,
        "Comparator" | "java.util.Comparator" => COMPARATOR,
        "DenseVector" | "org.elasticsearch.script.field.vectors.DenseVector" => DENSE_VECTOR,
        other => {
            return crate::time::resolve_class(other)
                .or_else(|| crate::analysis::resolve_class(other))
                .or_else(|| crate::string_builder::resolve_class(other))
                .or_else(|| crate::net::resolve_class(other))
                .or_else(|| crate::math::resolve_class(other))
                .or_else(|| crate::geo::resolve_class(other))
                .or_else(|| crate::nio::resolve_class(other))
                .or_else(|| crate::write_field::resolve_class(other))
                .or_else(|| crate::script_metadata::resolve_class(other))
                .or_else(|| crate::iterator::resolve_class(other))
                .or_else(|| crate::stream::resolve_class(other))
                .or_else(|| crate::exceptions::resolve_class(other))
                .or_else(|| crate::regex::resolve_class(other))
                .or_else(|| crate::collections::resolve_class(other))
                .or_else(|| crate::extractor::resolve_class(other))
        }
    })
}

/// A static method of a class
pub fn static_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let d = "double";
    Some(match (class, name, arity) {
        ("java.lang.Math", "abs" | "acos" | "asin" | "atan" | "cbrt" | "ceil" | "cos" | "cosh" | "exp" | "expm1" | "floor" | "log" | "log10" | "log1p" | "nextDown" | "nextUp" | "rint" | "signum" | "sin" | "sinh" | "sqrt" | "tan" | "tanh" | "toDegrees" | "toRadians" | "ulp", 1) => sig(&[d], d),
        ("java.lang.Math", "atan2" | "copySign" | "hypot" | "IEEEremainder" | "max" | "min" | "nextAfter" | "pow", 2) => sig(&[d, d], d),
        ("java.lang.Math", "round", 1) => sig(&[d], "long"),
        ("java.lang.System", "currentTimeMillis" | "nanoTime", 0) => sig(&[], "long"),
        ("java.lang.Integer", "parseInt", 1) => sig(&["String"], "int"),
        ("java.lang.Integer", "valueOf", 1) => sig(&["int"], "Integer"),
        ("java.lang.Integer", "toString", 1) => sig(&["int"], "String"),
        ("java.lang.Integer", "max" | "min" | "compare", 2) => sig(&["int", "int"], "int"),
        ("java.lang.Integer", "signum", 1) => sig(&["int"], "int"),
        ("java.lang.Long", "parseLong", 1) => sig(&["String"], "long"),
        ("java.lang.Long", "valueOf", 1) => sig(&["long"], "Long"),
        ("java.lang.Long", "toString", 1) => sig(&["long"], "String"),
        ("java.lang.Long", "max" | "min", 2) => sig(&["long", "long"], "long"),
        ("java.lang.Long", "compare", 2) => sig(&["long", "long"], "int"),
        ("java.lang.Double", "parseDouble", 1) => sig(&["String"], d),
        ("java.lang.Double", "valueOf", 1) => sig(&[d], "Double"),
        ("java.lang.Double", "toString", 1) => sig(&[d], "String"),
        ("java.lang.Double", "isNaN" | "isInfinite" | "isFinite", 1) => sig(&[d], "boolean"),
        ("java.lang.Double", "max" | "min" | "sum", 2) => sig(&[d, d], d),
        ("java.lang.Double", "compare", 2) => sig(&[d, d], "int"),
        ("java.lang.Float", "parseFloat", 1) => sig(&["String"], "float"),
        ("java.lang.Float", "valueOf", 1) => sig(&["float"], "Float"),
        ("java.lang.Float", "toString", 1) => sig(&["float"], "String"),
        ("java.lang.Float", "isNaN" | "isInfinite" | "isFinite", 1) => sig(&["float"], "boolean"),
        ("java.lang.Float", "floatToIntBits" | "floatToRawIntBits" | "hashCode", 1) => sig(&["float"], "int"),
        ("java.lang.Float", "intBitsToFloat", 1) => sig(&["int"], "float"),
        ("java.lang.Float", "max" | "min" | "sum", 2) => sig(&["float", "float"], "float"),
        ("java.lang.Float", "compare", 2) => sig(&["float", "float"], "int"),
        ("java.lang.Boolean", "parseBoolean", 1) => sig(&["String"], "boolean"),
        ("java.lang.Boolean", "valueOf", 1) => sig(&["boolean"], "Boolean"),
        ("java.lang.String", "valueOf", 1) => sig(&["def"], "String"),
        ("java.lang.String", "join", 2) => sig(&["CharSequence", "Iterable"], "String"),
        _ => {
            return crate::time::static_method(class, name, arity)
                .or_else(|| crate::math::static_method(class, name, arity))
                .or_else(|| crate::nio::static_method(class, name, arity))
                .or_else(|| crate::stream::static_method(class, name, arity))
                .or_else(|| crate::regex::static_method(class, name, arity))
                .or_else(|| crate::collections::static_method(class, name, arity))
        }
    })
}

/// A static field (a constant) of a class
/// The static methods the whitelist marks @nondeterministic (a script
/// calling one is not result-deterministic: a search compiling it is not
/// cacheable)
pub fn nondeterministic(class: &str, name: &str, arity: usize) -> bool {
    matches!((class, name, arity), ("java.lang.System", "currentTimeMillis" | "nanoTime", 0))
}

pub fn static_field(class: &str, name: &str) -> Option<(Ty, Value)> {
    Some(match (class, name) {
        (DENSE_VECTOR, "EMPTY") => (Ty::class(DENSE_VECTOR), crate::dense_vector::empty()),
        ("java.lang.Math", "PI") => (ty("double"), Value::Double(std::f64::consts::PI)),
        ("java.lang.Math", "E") => (ty("double"), Value::Double(std::f64::consts::E)),
        ("java.lang.Integer", "MAX_VALUE") => (ty("int"), Value::Int(i32::MAX)),
        ("java.lang.Integer", "MIN_VALUE") => (ty("int"), Value::Int(i32::MIN)),
        ("java.lang.Long", "MAX_VALUE") => (ty("long"), Value::Long(i64::MAX)),
        ("java.lang.Long", "MIN_VALUE") => (ty("long"), Value::Long(i64::MIN)),
        ("java.lang.Double", "MAX_VALUE") => (ty("double"), Value::Double(f64::MAX)),
        ("java.lang.Double", "MIN_VALUE") => (ty("double"), Value::Double(f64::from_bits(1))),
        ("java.lang.Double", "NaN") => (ty("double"), Value::Double(f64::NAN)),
        ("java.lang.Double", "POSITIVE_INFINITY") => (ty("double"), Value::Double(f64::INFINITY)),
        ("java.lang.Double", "NEGATIVE_INFINITY") => (ty("double"), Value::Double(f64::NEG_INFINITY)),
        ("java.lang.Float", "MAX_VALUE") => (ty("float"), Value::Float(f32::MAX)),
        ("java.lang.Float", "MIN_VALUE") => (ty("float"), Value::Float(f32::from_bits(1))),
        ("java.lang.Float", "MIN_NORMAL") => (ty("float"), Value::Float(f32::MIN_POSITIVE)),
        ("java.lang.Float", "NaN") => (ty("float"), Value::Float(f32::NAN)),
        ("java.lang.Float", "POSITIVE_INFINITY") => (ty("float"), Value::Float(f32::INFINITY)),
        ("java.lang.Float", "NEGATIVE_INFINITY") => (ty("float"), Value::Float(f32::NEG_INFINITY)),
        ("java.lang.Float", "MAX_EXPONENT") => (ty("int"), Value::Int(127)),
        ("java.lang.Float", "MIN_EXPONENT") => (ty("int"), Value::Int(-126)),
        ("java.lang.Float", "SIZE") => (ty("int"), Value::Int(32)),
        ("java.lang.Float", "BYTES") => (ty("int"), Value::Int(4)),
        _ => {
            return crate::time::static_field(class, name)
                .or_else(|| crate::math::static_field(class, name))
                .or_else(|| crate::nio::static_field(class, name))
                .or_else(|| crate::stream::static_field(class, name))
        }
    })
}

/// An instance method of a class or one of its supertypes
pub fn instance_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    for c in types::supertypes(class).iter().copied().chain(class_extras(class)) {
        if let Some(s) = declared(c, name, arity) {
            return Some(s);
        }
    }
    None
}

/// The field API's Field (org.elasticsearch.script.fields.txt)
pub const FIELD: &str = "org.elasticsearch.script.field.Field";

/// A method of a @dynamic_type class's subclasses, called through the
/// class: dispatched as a def call (the field API's get and as* methods)
pub fn dynamic_method(class: &str, name: &str, arity: usize) -> bool {
    class == FIELD
        && matches!(
            (name, arity),
            ("get", 0..=2) | ("asDouble" | "asString", 1 | 2) | ("asDoubles" | "asStrings", 0)
        )
}

/// The field API's dense vector (org.elasticsearch.script.fields.txt): a
/// document's vector, or DenseVector.EMPTY
pub const DENSE_VECTOR: &str = "org.elasticsearch.script.field.vectors.DenseVector";

/// The score context's ScriptTermStats and StatsSummary
/// (org.elasticsearch.script.score.txt)
pub const SCRIPT_TERM_STATS: &str = "org.elasticsearch.script.ScriptTermStats";
pub const STATS_SUMMARY: &str = "org.elasticsearch.script.StatsSummary";

/// The interval an intervals query's script filter is given
/// (IntervalFilterScript$Interval, org.elasticsearch.txt), by its
/// canonical name
pub const INTERVAL: &str = "org.elasticsearch.index.query.IntervalFilterScript.Interval";

/// The statistics a scripted similarity's scripts read
/// (ScriptedSimilarity$Query, $Field, $Term and $Doc, org.elasticsearch.txt),
/// by their canonical names
pub const SIM_QUERY: &str = "org.elasticsearch.index.similarity.ScriptedSimilarity.Query";
pub const SIM_FIELD: &str = "org.elasticsearch.index.similarity.ScriptedSimilarity.Field";
pub const SIM_TERM: &str = "org.elasticsearch.index.similarity.ScriptedSimilarity.Term";
pub const SIM_DOC: &str = "org.elasticsearch.index.similarity.ScriptedSimilarity.Doc";

/// A class this whitelist holds whole: a method it lacks is not found
/// (the others are partial, their missing methods not supported yet)
pub fn complete_class(class: &str) -> bool {
    matches!(class, FIELD | DENSE_VECTOR | INTERVAL | SIM_QUERY | SIM_FIELD | SIM_TERM | SIM_DOC | crate::analysis::TOKEN | "java.lang.CharSequence" | crate::dense_vector::EMPTY_CLASS | SCRIPT_TERM_STATS | STATS_SUMMARY | crate::string_builder::STRING_BUILDER | crate::net::IP_ADDRESS | crate::geo::GEO_POINT | crate::geo::GEO_BOUNDING_BOX | crate::nio::BYTES_REF | crate::nio::BYTE_BUFFER | crate::nio::BUFFER | crate::nio::BYTE_ORDER | crate::write_field::WRITE_FIELD | crate::write_field::SOURCE_MAP_FIELD | crate::write_field::NESTED_DOCUMENT | crate::iterator::ITERATOR) || crate::stream::complete_class(class) || crate::regex::complete_class(class) || crate::extractor::complete_class(class) || crate::math::complete_class(class) || class.ends_with("[]")
}

/// The supertypes a value's class reaches that supertypes() leaves out
fn class_extras(class: &str) -> impl Iterator<Item = &'static str> {
    let extras: &'static [&'static str] = match class {
        "java.lang.CharSequence" => &["java.lang.CharSequence"],
        FIELD => &[FIELD],
        DENSE_VECTOR => &[DENSE_VECTOR],
        SCRIPT_TERM_STATS => &[SCRIPT_TERM_STATS],
        STATS_SUMMARY => &[STATS_SUMMARY],
        INTERVAL => &[INTERVAL],
        SIM_QUERY => &[SIM_QUERY],
        SIM_FIELD => &[SIM_FIELD],
        SIM_TERM => &[SIM_TERM],
        SIM_DOC => &[SIM_DOC],
        _ => &[],
    };
    extras.iter().copied()
}

fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    Some(match (class, name, arity) {
        (types::OBJECT, "equals", 1) => sig(&["Object"], "boolean"),
        (types::OBJECT, "toString", 0) => sig(&[], "String"),
        (types::NUMBER, "intValue", 0) => sig(&[], "int"),
        (types::NUMBER, "longValue", 0) => sig(&[], "long"),
        (types::NUMBER, "floatValue", 0) => sig(&[], "float"),
        (types::NUMBER, "doubleValue", 0) => sig(&[], "double"),
        (types::NUMBER, "shortValue", 0) => sig(&[], "short"),
        (types::NUMBER, "byteValue", 0) => sig(&[], "byte"),
        (types::DOUBLE, "isNaN" | "isInfinite", 0) => sig(&[], "boolean"),
        // Object.hashCode where the class defines it by value
        (
            types::BOOLEAN
            | types::BYTE
            | types::SHORT
            | types::CHARACTER
            | types::INTEGER
            | types::LONG
            | types::FLOAT
            | types::DOUBLE
            | types::STRING,
            "hashCode",
            0,
        ) => sig(&[], "int"),
        (
            types::INTEGER | types::LONG | types::DOUBLE | types::FLOAT | types::STRING | types::BOOLEAN | types::BYTE | types::SHORT | types::CHARACTER,
            "compareTo",
            1,
        ) => {
            Sig { params: vec![Ty::class(class)], ret: ty("int") }
        }
        (FIELD, "getName", 0) => sig(&[], "String"),
        (SCRIPT_TERM_STATS, "uniqueTermsCount" | "matchedTermsCount", 0) => sig(&[], "int"),
        (SCRIPT_TERM_STATS, "docFreq" | "totalTermFreq" | "termFreq" | "termPositions", 0) => {
            Sig { params: Vec::new(), ret: Ty::class(STATS_SUMMARY) }
        }
        (STATS_SUMMARY, "getMin" | "getMax" | "getAverage" | "getSum", 0) => sig(&[], "double"),
        (STATS_SUMMARY, "getCount", 0) => sig(&[], "long"),
        (INTERVAL, "getStart" | "getEnd" | "getGaps", 0) => sig(&[], "int"),
        (SIM_QUERY, "getBoost", 0) => sig(&[], "float"),
        (SIM_FIELD, "getDocCount" | "getSumDocFreq" | "getSumTotalTermFreq", 0) => sig(&[], "long"),
        (SIM_TERM, "getDocFreq" | "getTotalTermFreq", 0) => sig(&[], "long"),
        (SIM_DOC, "getLength", 0) => sig(&[], "int"),
        (SIM_DOC, "getFreq", 0) => sig(&[], "float"),
        // Object.hashCode, which these classes keep (an identity hash)
        (SIM_QUERY | SIM_FIELD | SIM_TERM | SIM_DOC, "hashCode", 0) => sig(&[], "int"),
        (FIELD, "isEmpty", 0) => sig(&[], "boolean"),
        (DENSE_VECTOR, "getMagnitude", 0) => sig(&[], "float"),
        (DENSE_VECTOR, "dotProduct" | "l1Norm" | "l2Norm" | "cosineSimilarity", 1) => sig(&["Object"], "double"),
        (DENSE_VECTOR, "getVector", 0) => sig(&[], "float[]"),
        (DENSE_VECTOR, "isEmpty", 0) => sig(&[], "boolean"),
        (DENSE_VECTOR, "getDims" | "size", 0) => sig(&[], "int"),
        (FIELD, "size", 0) => sig(&[], "int"),
        ("java.lang.CharSequence", "length", 0) => sig(&[], "int"),
        ("java.lang.CharSequence", "charAt", 1) => sig(&["int"], "char"),
        ("java.lang.CharSequence", "subSequence", 2) => sig(&["int", "int"], "CharSequence"),
        // Object.hashCode, which the core whitelist holds for every class
        ("java.lang.CharSequence", "hashCode", 0) => sig(&[], "int"),
        (types::STRING, "isEmpty", 0) => sig(&[], "boolean"),
        (types::STRING, "contains", 1) => sig(&["CharSequence"], "boolean"),
        (types::STRING, "startsWith" | "endsWith" | "equalsIgnoreCase", 1) => sig(&["String"], "boolean"),
        (types::STRING, "indexOf" | "lastIndexOf", 1) => sig(&["String"], "int"),
        (types::STRING, "indexOf" | "lastIndexOf", 2) => sig(&["String", "int"], "int"),
        (types::STRING, "substring", 1) => sig(&["int"], "String"),
        (types::STRING, "substring", 2) => sig(&["int", "int"], "String"),
        (types::STRING, "toUpperCase" | "toLowerCase" | "trim", 0) => sig(&[], "String"),
        (types::STRING, "concat", 1) => sig(&["String"], "String"),
        (types::STRING, "replace", 2) => sig(&["CharSequence", "CharSequence"], "String"),
        // Augmentation.splitOnToken
        (types::STRING, "splitOnToken", 1) => Sig { params: vec![ty("String")], ret: Ty::class("java.lang.String[]") },
        (types::STRING, "splitOnToken", 2) => Sig { params: vec![ty("String"), ty("int")], ret: Ty::class("java.lang.String[]") },
        // the methods given a lambda (Collection.removeIf, Iterable.forEach,
        // List.sort and replaceAll, Map.forEach and compute*, and the
        // Augmentation methods of java.lang.txt and java.util.txt)
        (types::COLLECTION, "removeIf" | "find" | "findAll" | "split", 1) => match name {
            "removeIf" => sig(&["Predicate"], "boolean"),
            "find" => sig(&["Predicate"], "def"),
            "findAll" | "split" => sig(&["Predicate"], "List"),
            _ => unreachable!(),
        },
        (types::COLLECTION, "collect", 1) => sig(&["Function"], "List"),
        (types::COLLECTION, "findResult", 1) => sig(&["Function"], "def"),
        (types::COLLECTION, "findResult", 2) => sig(&["def", "Function"], "def"),
        (types::COLLECTION, "collect", 2) => sig(&["Collection", "Function"], "def"),
        (types::ITERABLE, "forEach", 1) => sig(&["Consumer"], "void"),
        (types::ITERABLE, "each", 1) => sig(&["Consumer"], "def"),
        (types::ITERABLE, "eachWithIndex", 1) => sig(&["ObjIntConsumer"], "def"),
        (types::ITERABLE, "any" | "every", 1) => sig(&["Predicate"], "boolean"),
        (types::ITERABLE, "count", 1) => sig(&["Predicate"], "int"),
        (types::ITERABLE, "findResults", 1) => sig(&["Function"], "List"),
        (types::ITERABLE, "groupBy", 1) => sig(&["Function"], "Map"),
        (types::ITERABLE, "sum", 1) => sig(&["ToDoubleFunction"], "double"),
        (types::LIST, "replaceAll", 1) => sig(&["UnaryOperator"], "void"),
        (types::LIST, "sort", 1) => sig(&["Comparator"], "void"),
        (types::MAP, "forEach", 1) => sig(&["BiConsumer"], "void"),
        (types::MAP, "each", 1) => sig(&["BiConsumer"], "def"),
        (types::MAP, "collect" | "findResults", 1) => sig(&["BiFunction"], "List"),
        (types::MAP, "count", 1) => sig(&["BiPredicate"], "int"),
        (types::MAP, "every", 1) => sig(&["BiPredicate"], "boolean"),
        (types::MAP, "find", 1) => sig(&["BiPredicate"], "Map.Entry"),
        (types::MAP, "findAll", 1) => sig(&["BiPredicate"], "Map"),
        (types::MAP, "findResult", 1) => sig(&["BiFunction"], "def"),
        (types::MAP, "findResult", 2) => sig(&["def", "BiFunction"], "def"),
        (types::MAP, "collect", 2) => sig(&["Collection", "BiFunction"], "def"),
        (types::MAP, "groupBy", 1) => sig(&["BiFunction"], "Map"),
        (types::MAP, "replaceAll", 1) => sig(&["BiFunction"], "void"),
        (types::MAP, "computeIfAbsent", 2) => sig(&["def", "Function"], "def"),
        (types::MAP, "compute" | "computeIfPresent", 2) => sig(&["def", "BiFunction"], "def"),
        (types::MAP, "merge", 3) => sig(&["def", "def", "BiFunction"], "def"),
        (types::COLLECTION, "add", 1) => sig(&["def"], "boolean"),
        (types::COLLECTION, "contains", 1) => sig(&["def"], "boolean"),
        (types::COLLECTION, "isEmpty", 0) => sig(&[], "boolean"),
        (types::COLLECTION, "size", 0) => sig(&[], "int"),
        (types::COLLECTION, "clear", 0) => sig(&[], "void"),
        (types::SET, "remove", 1) => sig(&["def"], "boolean"),
        (types::LIST, "get", 1) => sig(&["int"], "def"),
        (types::LIST, "set", 2) => sig(&["int", "def"], "def"),
        (types::LIST, "add", 2) => sig(&["int", "def"], "void"),
        (types::LIST, "remove", 1) => sig(&["int"], "def"),
        (types::LIST, "indexOf" | "lastIndexOf", 1) => sig(&["def"], "int"),
        (types::LIST, "getLength", 0) => sig(&[], "int"),
        (types::MAP, "get" | "remove", 1) => sig(&["def"], "def"),
        (types::MAP, "put" | "getOrDefault" | "putIfAbsent", 2) => sig(&["def", "def"], "def"),
        (types::MAP, "containsKey" | "containsValue", 1) => sig(&["def"], "boolean"),
        (types::MAP, "isEmpty", 0) => sig(&[], "boolean"),
        (types::MAP, "size", 0) => sig(&[], "int"),
        (types::MAP, "clear", 0) => sig(&[], "void"),
        (types::MAP, "putAll", 1) => sig(&["Map"], "void"),
        (types::MAP, "keySet" | "entrySet", 0) => sig(&[], "Set"),
        (types::MAP, "values", 0) => sig(&[], "Collection"),
        (types::MAP_ENTRY, "getKey" | "getValue", 0) => sig(&[], "def"),
        (types::MAP_ENTRY, "setValue", 1) => sig(&["def"], "def"),
        _ => {
            return crate::time::declared(class, name, arity)
                .or_else(|| crate::analysis::declared(class, name, arity))
                .or_else(|| crate::string_builder::declared(class, name, arity))
                .or_else(|| crate::net::declared(class, name, arity))
                .or_else(|| crate::math::declared(class, name, arity))
                .or_else(|| crate::geo::declared(class, name, arity))
                .or_else(|| crate::nio::declared(class, name, arity))
                .or_else(|| crate::write_field::declared(class, name, arity))
                .or_else(|| crate::script_metadata::declared(class, name, arity))
                .or_else(|| crate::iterator::declared(class, name, arity))
                .or_else(|| crate::stream::declared(class, name, arity))
                .or_else(|| crate::exceptions::declared(class, name, arity))
                .or_else(|| crate::regex::declared(class, name, arity))
                .or_else(|| crate::extractor::declared(class, name, arity))
        }
    })
}

/// A constructor of a class
pub fn constructor(class: &str, arity: usize) -> Option<Sig> {
    match (class, arity) {
        (types::ARRAY_LIST | types::HASH_MAP | types::LINKED_HASH_MAP, 0) => Some(sig(&[], "void")),
        (types::HASH_MAP | types::LINKED_HASH_MAP, 1) => Some(sig(&["Map"], "void")),
        _ => crate::string_builder::constructor(class, arity)
            .or_else(|| crate::net::constructor(class, arity))
            .or_else(|| crate::math::constructor(class, arity))
            .or_else(|| crate::geo::constructor(class, arity))
            .or_else(|| crate::exceptions::constructor(class, arity))
            .or_else(|| crate::stream::constructor(class, arity)),
    }
}

/// The value a constructor builds: an empty list or map, or a copy of
/// the map its argument is
pub fn construct(class: &str, args: &[Value]) -> Result<Value, Cause> {
    if class == crate::string_builder::STRING_BUILDER {
        return crate::string_builder::construct(args);
    }
    if class == crate::geo::GEO_POINT {
        return crate::geo::construct(args);
    }
    if class == crate::net::IP_ADDRESS {
        return crate::net::construct(args);
    }
    if crate::math::complete_class(class) {
        return crate::math::construct(class, args);
    }
    if let Some(thrown) = crate::exceptions::construct(class, args) {
        return Ok(thrown);
    }
    if let Some(made) = crate::stream::construct(class, args) {
        return Ok(made);
    }
    let hashed = class == types::HASH_MAP;
    Ok(match args {
        [] if class == types::ARRAY_LIST => Value::list(Vec::new()),
        [] if hashed => Value::map(Vec::new()),
        [] => Value::linked_map(Vec::new()),
        [Value::Map(m)] => Value::Map(std::rc::Rc::new(std::cell::RefCell::new(crate::value::JMap::copy_of(&m.borrow(), hashed)))),
        [Value::Null] => return Err(npe("java.util.Map.size()", "m")),
        [other] => {
            return Err(Cause::new(
                "unsupported_operation_exception",
                format!("copying a [{}] into a new map is not supported yet", other.class_name()),
            ))
        }
        _ => unreachable!("the constructors take at most one argument"),
    })
}

fn java_number_format(s: &str) -> Cause {
    Cause::new("number_format_exception", format!("For input string: \"{s}\""))
}

fn string_arg(v: &Value) -> Result<String, Cause> {
    match v {
        Value::Null => Err(npe("String.length()", "s")),
        v => Ok(v.to_java_string()),
    }
}

/// Runs a static method (arguments already cast to its parameters)
pub fn call_static(class: &str, name: &str, args: &[Value]) -> Result<Value, Cause> {
    if let Some(result) = crate::time::call_static(class, name, args) {
        return result;
    }
    if let Some(result) = crate::nio::call_static(class, name, args) {
        return result;
    }
    if let Some(result) = crate::stream::call_static(class, name, args) {
        return result;
    }
    if let Some(result) = crate::regex::call_static(class, name, args) {
        return result;
    }
    if let Some(result) = crate::math::call_static(class, name, args) {
        return result;
    }
    let d = |i: usize| args[i].as_f64().unwrap_or(0.0);
    let f = |i: usize| args[i].as_f64().unwrap_or(0.0) as f32;
    Ok(match (class, name, args.len()) {
        ("java.lang.Math", "abs", 1) => Value::Double(d(0).abs()),
        ("java.lang.Math", "acos", 1) => Value::Double(d(0).acos()),
        ("java.lang.Math", "asin", 1) => Value::Double(d(0).asin()),
        ("java.lang.Math", "atan", 1) => Value::Double(d(0).atan()),
        ("java.lang.Math", "cbrt", 1) => Value::Double(d(0).cbrt()),
        ("java.lang.Math", "ceil", 1) => Value::Double(d(0).ceil()),
        ("java.lang.Math", "cos", 1) => Value::Double(d(0).cos()),
        ("java.lang.Math", "cosh", 1) => Value::Double(d(0).cosh()),
        ("java.lang.Math", "exp", 1) => Value::Double(d(0).exp()),
        ("java.lang.Math", "expm1", 1) => Value::Double(d(0).exp_m1()),
        ("java.lang.Math", "floor", 1) => Value::Double(d(0).floor()),
        ("java.lang.Math", "log", 1) => Value::Double(d(0).ln()),
        ("java.lang.Math", "log10", 1) => Value::Double(d(0).log10()),
        ("java.lang.Math", "log1p", 1) => Value::Double(d(0).ln_1p()),
        ("java.lang.Math", "nextDown", 1) => Value::Double(next_after(d(0), f64::NEG_INFINITY)),
        ("java.lang.Math", "nextUp", 1) => Value::Double(next_after(d(0), f64::INFINITY)),
        ("java.lang.Math", "rint", 1) => Value::Double(rint(d(0))),
        ("java.lang.Math", "signum", 1) => Value::Double(if d(0) == 0.0 || d(0).is_nan() { d(0) } else { d(0).signum() }),
        ("java.lang.Math", "sin", 1) => Value::Double(d(0).sin()),
        ("java.lang.Math", "sinh", 1) => Value::Double(d(0).sinh()),
        ("java.lang.Math", "sqrt", 1) => Value::Double(d(0).sqrt()),
        ("java.lang.Math", "tan", 1) => Value::Double(d(0).tan()),
        ("java.lang.Math", "tanh", 1) => Value::Double(d(0).tanh()),
        ("java.lang.Math", "toDegrees", 1) => Value::Double(d(0).to_degrees()),
        ("java.lang.Math", "toRadians", 1) => Value::Double(d(0).to_radians()),
        ("java.lang.Math", "ulp", 1) => Value::Double((next_after(d(0).abs(), f64::INFINITY) - d(0).abs()).abs()),
        ("java.lang.Math", "atan2", 2) => Value::Double(d(0).atan2(d(1))),
        ("java.lang.Math", "copySign", 2) => Value::Double(d(0).copysign(d(1))),
        ("java.lang.Math", "hypot", 2) => Value::Double(d(0).hypot(d(1))),
        ("java.lang.Math", "IEEEremainder", 2) => Value::Double(ieee_remainder(d(0), d(1))),
        ("java.lang.Math", "max", 2) => Value::Double(java_max(d(0), d(1))),
        ("java.lang.Math", "min", 2) => Value::Double(java_min(d(0), d(1))),
        ("java.lang.Math", "nextAfter", 2) => Value::Double(next_after(d(0), d(1))),
        ("java.lang.Math", "pow", 2) => Value::Double(java_pow(d(0), d(1))),
        ("java.lang.Math", "round", 1) => Value::Long(java_round(d(0))),
        ("java.lang.System", "currentTimeMillis", 0) => {
            let since_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            Value::Long(since_epoch.as_millis() as i64)
        }
        // System.nanoTime: nanoseconds from an arbitrary origin (here
        // the first call's)
        ("java.lang.System", "nanoTime", 0) => {
            static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            Value::Long(ORIGIN.get_or_init(std::time::Instant::now).elapsed().as_nanos() as i64)
        }
        ("java.lang.Integer", "parseInt", 1) => {
            let s = string_arg(&args[0])?;
            Value::Int(s.parse::<i32>().ok().filter(|_| !s.starts_with('+') || s.len() > 1).ok_or_else(|| java_number_format(&s))?)
        }
        ("java.lang.Integer", "valueOf" | "signum", 1) if name == "valueOf" => args[0].clone(),
        ("java.lang.Integer", "signum", 1) => Value::Int(args[0].as_i32().unwrap_or(0).signum()),
        ("java.lang.Integer", "toString", 1) | ("java.lang.Long", "toString", 1) | ("java.lang.Double", "toString", 1) => {
            Value::str(&args[0].to_java_string())
        }
        ("java.lang.Integer", "max", 2) => Value::Int(args[0].as_i32().unwrap_or(0).max(args[1].as_i32().unwrap_or(0))),
        ("java.lang.Integer", "min", 2) => Value::Int(args[0].as_i32().unwrap_or(0).min(args[1].as_i32().unwrap_or(0))),
        ("java.lang.Integer", "compare", 2) => Value::Int(args[0].as_i32().cmp(&args[1].as_i32()) as i32),
        ("java.lang.Long", "parseLong", 1) => {
            let s = string_arg(&args[0])?;
            Value::Long(s.parse::<i64>().map_err(|_| java_number_format(&s))?)
        }
        ("java.lang.Long", "valueOf", 1) | ("java.lang.Double", "valueOf", 1) | ("java.lang.Boolean", "valueOf", 1) => args[0].clone(),
        ("java.lang.Long", "max", 2) => Value::Long(args[0].as_i64().unwrap_or(0).max(args[1].as_i64().unwrap_or(0))),
        ("java.lang.Long", "min", 2) => Value::Long(args[0].as_i64().unwrap_or(0).min(args[1].as_i64().unwrap_or(0))),
        ("java.lang.Long", "compare", 2) => Value::Int(args[0].as_i64().cmp(&args[1].as_i64()) as i32),
        ("java.lang.Double", "parseDouble", 1) => {
            let s = string_arg(&args[0])?;
            Value::Double(es_data::java_fmt::java_parse_double(&s).map_err(|_| java_number_format(&s))?)
        }
        ("java.lang.Float", "parseFloat", 1) => {
            let s = string_arg(&args[0])?;
            Value::Float(es_data::java_fmt::java_parse_float(&s).map_err(|_| java_number_format(&s))?)
        }
        ("java.lang.Float", "valueOf", 1) => args[0].clone(),
        ("java.lang.Float", "toString", 1) => Value::str(&args[0].to_java_string()),
        ("java.lang.Float", "isNaN", 1) => Value::Bool(f(0).is_nan()),
        ("java.lang.Float", "isInfinite", 1) => Value::Bool(f(0).is_infinite()),
        ("java.lang.Float", "isFinite", 1) => Value::Bool(f(0).is_finite()),
        // floatToIntBits and hashCode: every NaN as the canonical one
        ("java.lang.Float", "floatToIntBits" | "hashCode", 1) => {
            Value::Int(if f(0).is_nan() { f32::NAN.to_bits() } else { f(0).to_bits() } as i32)
        }
        ("java.lang.Float", "floatToRawIntBits", 1) => Value::Int(f(0).to_bits() as i32),
        ("java.lang.Float", "intBitsToFloat", 1) => Value::Float(f32::from_bits(args[0].as_i32().unwrap_or(0) as u32)),
        // Math.max and min of floats: a NaN wins, -0.0 is below 0.0 (the
        // double forms are exact for floats)
        ("java.lang.Float", "max", 2) => Value::Float(java_max(d(0), d(1)) as f32),
        ("java.lang.Float", "min", 2) => Value::Float(java_min(d(0), d(1)) as f32),
        ("java.lang.Float", "sum", 2) => Value::Float(f(0) + f(1)),
        ("java.lang.Float", "compare", 2) => Value::Int(double_compare(d(0), d(1))),
        ("java.lang.Double", "isNaN", 1) => Value::Bool(d(0).is_nan()),
        ("java.lang.Double", "isInfinite", 1) => Value::Bool(d(0).is_infinite()),
        ("java.lang.Double", "isFinite", 1) => Value::Bool(d(0).is_finite()),
        ("java.lang.Double", "max", 2) => Value::Double(java_max(d(0), d(1))),
        ("java.lang.Double", "min", 2) => Value::Double(java_min(d(0), d(1))),
        ("java.lang.Double", "sum", 2) => Value::Double(d(0) + d(1)),
        ("java.lang.Double", "compare", 2) => Value::Int(double_compare(d(0), d(1))),
        ("java.lang.Boolean", "parseBoolean", 1) => Value::Bool(matches!(&args[0], Value::Str(s) if s.eq_ignore_ascii_case("true"))),
        ("java.lang.String", "valueOf", 1) => Value::str(&args[0].to_java_string()),
        // String.join(CharSequence, Iterable): the interpreter passes the
        // Iterable's elements as a list; each must be a CharSequence
        ("java.lang.String", "join", 2) => {
            // Objects.requireNonNull of each (an NPE without a message)
            let (Value::Str(sep), Value::List(items)) = (&args[0], &args[1]) else {
                return Err(Cause::null_reason("null_pointer_exception"));
            };
            let mut parts = Vec::new();
            for item in items.borrow().iter() {
                parts.push(match item {
                    Value::Str(s) => s.to_string(),
                    Value::Null => "null".to_string(),
                    // an analysis token's term (toString, as String.join reads it)
                    term if crate::analysis::term_units(term).is_some() => term.to_java_string(),
                    other => {
                        return Err(crate::value::class_cast(format!(
                            "class {} cannot be cast to class java.lang.CharSequence",
                            other.class_name()
                        )))
                    }
                });
            }
            Value::str(&parts.join(sep.as_ref()))
        }
        _ => return Err(Cause::new("unsupported_operation_exception", format!("static method [{class}, {name}/{}] is not supported yet", args.len()))),
    })
}

/// Runs an instance method of a core value; None when the value's class
/// has no such method here (a host object's run through its bindings)
pub fn call_instance(recv: &Value, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
    if let Value::Host(_) = recv {
        return None;
    }
    let class = recv.class_name();
    if instance_method(&class, name, args.len()).is_none() && !(name == "length" || name == "charAt") {
        return None;
    }
    Some(run_instance(recv, name, args))
}

/// A boxed class's or String's compareTo: the bridge compareTo(Object)'s
/// line, the typed compareTo's line and its parameter's name
pub(crate) fn compare_to_frames(class: &str) -> Option<(&'static str, u32, u32, &'static str)> {
    Some(match class {
        types::STRING => ("String", 173, 2406, "anotherString"),
        types::INTEGER => ("Integer", 73, 1377, "anotherInteger"),
        types::LONG => ("Long", 72, 1360, "anotherLong"),
        types::DOUBLE => ("Double", 359, 1487, "anotherDouble"),
        types::FLOAT => ("Float", 75, 1273, "anotherFloat"),
        types::BOOLEAN => ("Boolean", 56, 290, "b"),
        types::CHARACTER => ("Character", 221, 12209, "anotherCharacter"),
        types::SHORT => ("Short", 61, 505, "anotherShort"),
        types::BYTE => ("Byte", 61, 499, "anotherByte"),
        _ => return None,
    })
}

fn index_out_of_bounds(index: i64, len: usize) -> Cause {
    Cause::new("index_out_of_bounds_exception", format!("Index {index} out of bounds for length {len}"))
}

fn run_instance(recv: &Value, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let int = |i: usize| args[i].as_i32().unwrap_or(0);
    Ok(match (recv, name, args.len()) {
        // BytesRef's equals and toString read the slice its fields name,
        // and fail where they name bytes it lacks
        (Value::Obj(crate::time::Obj::BytesRef(r)), "equals" | "toString", _) => return crate::nio::bytes_ref_call(r, name, args),
        (_, "equals", 1) => Value::Bool(recv.java_equals(&args[0])),
        (_, "toString", 0) => Value::str(&recv.to_java_string()),
        (Value::Obj(o), _, _) => return crate::time::call(o, name, args),
        (v, "intValue", 0) => Value::Int(v.as_i32().unwrap_or(0)),
        (v, "longValue", 0) => Value::Long(v.as_i64().unwrap_or(0)),
        (v, "floatValue", 0) => Value::Float(v.as_f32().unwrap_or(0.0)),
        (v, "doubleValue", 0) => Value::Double(v.as_f64().unwrap_or(0.0)),
        (v, "shortValue", 0) => Value::Short(v.as_i32().unwrap_or(0) as i16),
        (v, "byteValue", 0) => Value::Byte(v.as_i32().unwrap_or(0) as i8),
        (Value::Double(v), "isNaN", 0) => Value::Bool(v.is_nan()),
        (v, "hashCode", 0) if v.prim().is_some() || matches!(v, Value::Str(_)) => Value::Int(v.java_hash_code()),
        (Value::Double(v), "isInfinite", 0) => Value::Bool(v.is_infinite()),
        (v, "compareTo", 1) if v.prim().is_some() || matches!(v, Value::Str(_)) && args[0].is_null() => {
            if args[0].is_null() {
                // the typed compareTo reads its argument's field
                let class = v.class_name();
                if let Some((simple, _, typed, param)) = compare_to_frames(&class) {
                    return Err(Cause::new("null_pointer_exception", format!("Cannot read field \"value\" because \"{param}\" is null"))
                        .with_frames(&[&format!("java.base/java.lang.{simple}.compareTo({simple}.java:{typed})")]));
                }
                return Err(npe("compareTo", "anotherValue"));
            }
            Value::Int(match (v, &args[0]) {
                (Value::Double(_) | Value::Float(_), _) => double_compare(v.as_f64().unwrap_or(0.0), args[0].as_f64().unwrap_or(0.0)),
                // Boolean.compare
                (Value::Bool(x), Value::Bool(y)) => match (x, y) {
                    _ if x == y => 0,
                    (true, _) => 1,
                    _ => -1,
                },
                // Byte, Short and Character compare by difference
                (Value::Byte(_) | Value::Short(_) | Value::Char(_), _) => {
                    (v.as_i64().unwrap_or(0) - args[0].as_i64().unwrap_or(0)) as i32
                }
                _ => v.as_i64().cmp(&args[0].as_i64()) as i32,
            })
        }
        (Value::Str(s), _, _) => return string_method(s, name, args),
        (Value::List(l), _, _) => {
            let len = l.borrow().len();
            match (name, args.len()) {
                ("size" | "getLength", 0) => Value::Int(len as i32),
                ("isEmpty", 0) => Value::Bool(len == 0),
                ("iterator", 0) => crate::iterator::Iter::value(crate::iterator::Source::List(l.clone())),
                ("clear", 0) => {
                    l.borrow_mut().clear();
                    crate::iterator::modified(l);
                    Value::Null
                }
                ("add", 1) => {
                    l.borrow_mut().push(args[0].clone());
                    crate::iterator::modified(l);
                    Value::Bool(true)
                }
                ("add", 2) => {
                    let i = int(0);
                    if i < 0 || i as usize > len {
                        return Err(index_out_of_bounds(i as i64, len));
                    }
                    l.borrow_mut().insert(i as usize, args[1].clone());
                    crate::iterator::modified(l);
                    Value::Null
                }
                ("contains", 1) => Value::Bool(l.borrow().iter().any(|v| v.java_equals(&args[0]))),
                ("indexOf", 1) => Value::Int(l.borrow().iter().position(|v| v.java_equals(&args[0])).map_or(-1, |p| p as i32)),
                ("lastIndexOf", 1) => Value::Int(l.borrow().iter().rposition(|v| v.java_equals(&args[0])).map_or(-1, |p| p as i32)),
                ("get" | "remove" | "set", _) => {
                    let i = int(0);
                    if i < 0 || i as usize >= len {
                        return Err(index_out_of_bounds(i as i64, len));
                    }
                    let i = i as usize;
                    match name {
                        "get" => l.borrow()[i].clone(),
                        "remove" => {
                            let v = l.borrow_mut().remove(i);
                            crate::iterator::modified(l);
                            v
                        }
                        _ => std::mem::replace(&mut l.borrow_mut()[i], args[1].clone()),
                    }
                }
                _ => return Err(unsupported(recv, name, args.len())),
            }
        }
        (Value::Map(m), _, _) => {
            let find = |k: &Value| m.borrow().iter().position(|(key, _)| key.java_equals(k));
            match (name, args.len()) {
                ("size", 0) => Value::Int(m.borrow().len() as i32),
                ("isEmpty", 0) => Value::Bool(m.borrow().is_empty()),
                ("clear", 0) => {
                    m.borrow_mut().clear();
                    Value::Null
                }
                ("get", 1) => find(&args[0]).map_or(Value::Null, |i| m.borrow()[i].1.clone()),
                ("getOrDefault", 2) => find(&args[0]).map_or_else(|| args[1].clone(), |i| m.borrow()[i].1.clone()),
                ("containsKey", 1) => Value::Bool(find(&args[0]).is_some()),
                ("containsValue", 1) => Value::Bool(m.borrow().iter().any(|(_, v)| v.java_equals(&args[0]))),
                ("put", 2) => m.borrow_mut().put(args[0].clone(), args[1].clone()),
                ("putIfAbsent", 2) => match find(&args[0]) {
                    Some(i) if !m.borrow()[i].1.is_null() => m.borrow()[i].1.clone(),
                    Some(i) => {
                        m.borrow_mut()[i].1 = args[1].clone();
                        Value::Null
                    }
                    None => m.borrow_mut().put(args[0].clone(), args[1].clone()),
                },
                ("remove", 1) => match find(&args[0]) {
                    Some(i) => m.borrow_mut().remove(i).1,
                    None => Value::Null,
                },
                ("putAll", 1) => match &args[0] {
                    Value::Map(other) => {
                        let entries = other.borrow().ordered();
                        m.borrow_mut().put_all(&entries);
                        Value::Null
                    }
                    Value::Null => return Err(npe("java.util.Map.size()", "m")),
                    other => {
                        return Err(Cause::new(
                            "unsupported_operation_exception",
                            format!("putting all of a [{}] into a map is not supported yet", other.class_name()),
                        ))
                    }
                },
                ("keySet", 0) => Value::View(View::Keys, m.clone()),
                ("values", 0) => Value::View(View::Values, m.clone()),
                ("entrySet", 0) => Value::View(View::Entries, m.clone()),
                _ => return Err(unsupported(recv, name, args.len())),
            }
        }
        // the views write through to their map
        (Value::View(view, m), _, _) => match (name, args.len()) {
            ("size", 0) => Value::Int(m.borrow().len() as i32),
            ("isEmpty", 0) => Value::Bool(m.borrow().is_empty()),
            ("clear", 0) => {
                m.borrow_mut().clear();
                Value::Null
            }
            ("contains", 1) => Value::Bool(view_position(*view, m, &args[0]).is_some()),
            ("remove", 1) if *view != View::Values => match view_position(*view, m, &args[0]) {
                Some(i) => {
                    m.borrow_mut().remove(i);
                    Value::Bool(true)
                }
                None => Value::Bool(false),
            },
            // AbstractCollection.add
            ("add", 1) => {
                return Err(Cause::null_reason("unsupported_operation_exception")
                    .with_frames(&["java.base/java.util.AbstractCollection.add(AbstractCollection.java:253)"]))
            }
            _ => return Err(unsupported(recv, name, args.len())),
        },
        (Value::Entry(m, key), _, _) => match (name, args.len()) {
            ("getKey", 0) => (**key).clone(),
            ("getValue", 0) => recv.entry_pair().1,
            ("setValue", 1) => {
                let mut map = m.borrow_mut();
                match map.position(key) {
                    Some(i) => std::mem::replace(&mut map[i].1, args[0].clone()),
                    None => Value::Null,
                }
            }
            ("hashCode", 0) => Value::Int(recv.java_hash_code()),
            _ => return Err(unsupported(recv, name, args.len())),
        },
        _ => return Err(unsupported(recv, name, args.len())),
    })
}

/// The position in the map of the entry a view holds `item` as: the
/// key's, the first entry with that value (AbstractCollection.remove
/// iterates in the map's order), or an equal entry's
fn view_position(view: View, m: &std::rc::Rc<std::cell::RefCell<crate::value::JMap>>, item: &Value) -> Option<usize> {
    let map = m.borrow();
    match view {
        View::Keys => map.position(item),
        View::Values => map.iteration_order().into_iter().find(|&i| map[i].1.java_equals(item)),
        View::Entries => match item {
            Value::Entry(..) => {
                let (k, v) = item.entry_pair();
                map.position(&k).filter(|&i| map[i].1.java_equals(&v))
            }
            _ => None,
        },
    }
}

fn unsupported(recv: &Value, name: &str, arity: usize) -> Cause {
    Cause::new("unsupported_operation_exception", format!("method [{}, {name}/{arity}] is not supported yet", recv.class_name()))
}

/// String.indexOf etc. index arithmetic is in UTF-16 units
fn string_method(s: &str, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let arg_str = |i: usize| -> Result<String, Cause> {
        match &args[i] {
            Value::Null => Err(npe("String.length()", "str")),
            v => Ok(v.to_java_string()),
        }
    };
    let from_units = |u: &[u16]| Value::str(&String::from_utf16_lossy(u));
    Ok(match (name, args.len()) {
        ("length", 0) => Value::Int(units.len() as i32),
        ("isEmpty", 0) => Value::Bool(units.is_empty()),
        ("charAt", 1) => {
            let i = args[0].as_i32().unwrap_or(0);
            if i < 0 || i as usize >= units.len() {
                return Err(Cause::new(
                    "string_index_out_of_bounds_exception",
                    format!("Index {i} out of bounds for length {}", units.len()),
                ));
            }
            Value::Char(units[i as usize])
        }
        ("contains", 1) => Value::Bool(s.contains(arg_str(0)?.as_str())),
        ("startsWith", 1) => Value::Bool(s.starts_with(arg_str(0)?.as_str())),
        ("endsWith", 1) => Value::Bool(s.ends_with(arg_str(0)?.as_str())),
        ("equalsIgnoreCase", 1) => Value::Bool(match &args[0] {
            Value::Str(o) => s.to_lowercase() == o.to_lowercase(),
            _ => false,
        }),
        // String.indexOf and lastIndexOf, from an index clamped as the JDK
        // clamps it (Augmentation's cancellation-aware forms search alike)
        ("indexOf", 1 | 2) | ("lastIndexOf", 1 | 2) => {
            let needle: Vec<u16> = arg_str(0)?.encode_utf16().collect();
            let found = if units.len() < needle.len() {
                None
            } else {
                let last = units.len() - needle.len();
                let at = |i: &usize| units[*i..*i + needle.len()] == needle[..];
                if name == "indexOf" {
                    let from = if args.len() == 2 { args[1].as_i32().unwrap_or(0).max(0) as usize } else { 0 };
                    (from.min(units.len())..=last).find(at)
                } else {
                    let from = if args.len() == 2 { args[1].as_i32().unwrap_or(0) as i64 } else { last as i64 };
                    if from < 0 {
                        None
                    } else {
                        (0..=(from as usize).min(last)).rev().find(at)
                    }
                }
            };
            Value::Int(found.map_or(-1, |p| p as i32))
        }
        // String.subSequence(begin, end) is substring(begin, end)
        ("substring", 1 | 2) | ("subSequence", 2) => {
            let begin = args[0].as_i32().unwrap_or(0);
            let end = if args.len() == 2 { args[1].as_i32().unwrap_or(0) } else { units.len() as i32 };
            if begin < 0 || end > units.len() as i32 || begin > end {
                return Err(Cause::new(
                    "string_index_out_of_bounds_exception",
                    format!("Range [{begin}, {end}) out of bounds for length {}", units.len()),
                ));
            }
            from_units(&units[begin as usize..end as usize])
        }
        ("toUpperCase", 0) => Value::str(&s.to_uppercase()),
        ("toLowerCase", 0) => Value::str(&s.to_lowercase()),
        ("trim", 0) => Value::str(s.trim_matches(|c: char| c <= ' ')),
        ("concat", 1) => Value::str(&(s.to_string() + &arg_str(0)?)),
        ("replace", 2) => Value::str(&s.replace(arg_str(0)?.as_str(), &arg_str(1)?)),
        // Augmentation.splitOnToken: the pieces between occurrences of the
        // token, at most `limit` of them when it is above 0; a split
        // that cannot happen gives the receiver alone
        ("splitOnToken", 1 | 2) => {
            let mut limit = if args.len() == 2 { args[1].as_i32().unwrap_or(-1) } else { -1 };
            let token: Option<Vec<u16>> = match &args[0] {
                Value::Null => None,
                v => Some(v.to_java_string().encode_utf16().collect()),
            };
            let pieces = match token {
                Some(token) if !units.is_empty() && !token.is_empty() && units.len() >= token.len() => {
                    let mut out = Vec::new();
                    let mut pos = 0;
                    while limit != 1 {
                        let found = (pos..=units.len() - token.len()).find(|&i| units[i..i + token.len()] == token[..]);
                        let Some(idx) = found else { break };
                        out.push(from_units(&units[pos..idx]));
                        pos = idx + token.len();
                        limit = limit.wrapping_sub(1);
                    }
                    out.push(from_units(&units[pos..]));
                    out
                }
                _ => vec![Value::str(s)],
            };
            Value::RefArray(types::STRING.into(), std::rc::Rc::new(std::cell::RefCell::new(pieces)))
        }
        ("compareTo", 1) => {
            let o: Vec<u16> = arg_str(0)?.encode_utf16().collect();
            let common = units.iter().zip(o.iter()).find(|(a, b)| a != b);
            Value::Int(match common {
                Some((a, b)) => *a as i32 - *b as i32,
                None => units.len() as i32 - o.len() as i32,
            })
        }
        _ => return Err(Cause::new("unsupported_operation_exception", format!("method [java.lang.String, {name}/{}] is not supported yet", args.len()))),
    })
}

/// Math.max: NaN when either is, 0.0 above -0.0
pub fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() {
            b
        } else {
            a
        }
    } else if a >= b {
        a
    } else {
        b
    }
}

/// Math.min: NaN when either is, -0.0 below 0.0
pub fn java_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() {
            a
        } else {
            b
        }
    } else if a <= b {
        a
    } else {
        b
    }
}

/// Math.pow: Java's special cases where they differ from powf (a NaN
/// exponent or a base of ±1 with an infinite exponent give NaN)
fn java_pow(a: f64, b: f64) -> f64 {
    if b.is_nan() || (a.abs() == 1.0 && b.is_infinite()) {
        return f64::NAN;
    }
    a.powf(b)
}

/// Math.round: the closest long, ties toward positive infinity, NaN to 0,
/// saturating
fn java_round(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    let r = x.round();
    let r = if x - x.trunc() == -0.5 { r + 1.0 } else { r };
    r as i64
}

/// Math.rint: round half to even
fn rint(x: f64) -> f64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 {
        2.0 * (x / 2.0).round()
    } else {
        r
    }
}

fn ieee_remainder(a: f64, b: f64) -> f64 {
    let n = rint(a / b);
    a - n * b
}

fn next_after(start: f64, direction: f64) -> f64 {
    if start.is_nan() || direction.is_nan() {
        return f64::NAN;
    }
    if start == direction {
        return direction;
    }
    if start == 0.0 {
        let tiny = f64::from_bits(1);
        return if direction > 0.0 { tiny } else { -tiny };
    }
    let bits = start.to_bits();
    let up = (direction > start) == (start > 0.0);
    f64::from_bits(if up { bits + 1 } else { bits - 1 })
}

/// Double.compare
fn double_compare(a: f64, b: f64) -> i32 {
    if a < b {
        -1
    } else if a > b {
        1
    } else {
        let (x, y) = (if a.is_nan() { f64::NAN.to_bits() as i64 } else { a.to_bits() as i64 }, if b.is_nan() { f64::NAN.to_bits() as i64 } else { b.to_bits() as i64 });
        x.cmp(&y) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_follows_java() {
        assert!(matches!(call_static("java.lang.Math", "pow", &[Value::Double(2.0), Value::Double(3.0)]), Ok(Value::Double(v)) if v == 8.0));
        assert!(matches!(call_static("java.lang.Math", "round", &[Value::Double(-2.5)]), Ok(Value::Long(-2))));
        assert!(matches!(call_static("java.lang.Math", "round", &[Value::Double(2.5)]), Ok(Value::Long(3))));
        assert!(matches!(call_static("java.lang.Math", "max", &[Value::Double(f64::NAN), Value::Double(1.0)]), Ok(Value::Double(v)) if v.is_nan()));
    }

    #[test]
    fn collections() {
        let l = Value::list(vec![Value::Int(1), Value::Int(2)]);
        assert!(matches!(call_instance(&l, "size", &[]), Some(Ok(Value::Int(2)))));
        assert!(matches!(call_instance(&l, "get", &[Value::Int(1)]), Some(Ok(Value::Int(2)))));
        assert_eq!(call_instance(&l, "get", &[Value::Int(5)]).unwrap().unwrap_err().reason.as_deref(), Some("Index 5 out of bounds for length 2"));
        let s = Value::str("hello");
        assert!(matches!(call_instance(&s, "length", &[]), Some(Ok(Value::Int(5)))));
        assert!(call_instance(&s, "nope", &[]).is_none());
    }
}
