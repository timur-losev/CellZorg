// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   AnalyzerCaster.java (getLegalCast, promoteNumeric, promoteAdd,
//     promoteXor, promoteEquality, promoteConditional)
//   lookup/PainlessLookupUtility.java (typeToCanonicalTypeName)
//   lookup/def.java
//
// Painless types: void, def, the primitives, and the whitelisted classes
// by their Java names; which casts the compiler accepts, implicitly or
// explicitly, and how operands promote. JVM artifact: the Class objects
// and the boxing bytecode of PainlessCast, replaced by a type enum and
// the interpreter's value conversions.

/// The primitive types
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prim {
    Boolean,
    Byte,
    Short,
    Char,
    Int,
    Long,
    Float,
    Double,
}

impl Prim {
    pub fn name(self) -> &'static str {
        match self {
            Prim::Boolean => "boolean",
            Prim::Byte => "byte",
            Prim::Short => "short",
            Prim::Char => "char",
            Prim::Int => "int",
            Prim::Long => "long",
            Prim::Float => "float",
            Prim::Double => "double",
        }
    }

    pub fn from_name(name: &str) -> Option<Prim> {
        Some(match name {
            "boolean" => Prim::Boolean,
            "byte" => Prim::Byte,
            "short" => Prim::Short,
            "char" => Prim::Char,
            "int" => Prim::Int,
            "long" => Prim::Long,
            "float" => Prim::Float,
            "double" => Prim::Double,
            _ => return None,
        })
    }

    /// the boxed class
    pub fn boxed(self) -> &'static str {
        match self {
            Prim::Boolean => BOOLEAN,
            Prim::Byte => BYTE,
            Prim::Short => SHORT,
            Prim::Char => CHARACTER,
            Prim::Int => INTEGER,
            Prim::Long => LONG,
            Prim::Float => FLOAT,
            Prim::Double => DOUBLE,
        }
    }

    pub fn unboxed(class: &str) -> Option<Prim> {
        [Prim::Boolean, Prim::Byte, Prim::Short, Prim::Char, Prim::Int, Prim::Long, Prim::Float, Prim::Double]
            .into_iter()
            .find(|p| p.boxed() == class)
    }

    fn numeric(self) -> bool {
        self != Prim::Boolean
    }
}

pub const OBJECT: &str = "java.lang.Object";
pub const STRING: &str = "java.lang.String";
pub const NUMBER: &str = "java.lang.Number";
pub const BOOLEAN: &str = "java.lang.Boolean";
pub const BYTE: &str = "java.lang.Byte";
pub const SHORT: &str = "java.lang.Short";
pub const CHARACTER: &str = "java.lang.Character";
pub const INTEGER: &str = "java.lang.Integer";
pub const LONG: &str = "java.lang.Long";
pub const FLOAT: &str = "java.lang.Float";
pub const DOUBLE: &str = "java.lang.Double";
pub const MAP: &str = "java.util.Map";
pub const HASH_MAP: &str = "java.util.HashMap";
pub const LINKED_HASH_MAP: &str = "java.util.LinkedHashMap";
pub const SET: &str = "java.util.Set";
pub const MAP_ENTRY: &str = "java.util.Map.Entry";
/// the views and entries of the maps (their canonical names)
pub const HASH_MAP_KEY_SET: &str = "java.util.HashMap.KeySet";
pub const HASH_MAP_VALUES: &str = "java.util.HashMap.Values";
pub const HASH_MAP_ENTRY_SET: &str = "java.util.HashMap.EntrySet";
pub const HASH_MAP_NODE: &str = "java.util.HashMap.Node";
pub const LINKED_KEY_SET: &str = "java.util.LinkedHashMap.LinkedKeySet";
pub const LINKED_VALUES: &str = "java.util.LinkedHashMap.LinkedValues";
pub const LINKED_ENTRY_SET: &str = "java.util.LinkedHashMap.LinkedEntrySet";
pub const LINKED_HASH_MAP_ENTRY: &str = "java.util.LinkedHashMap.Entry";
pub const LIST: &str = "java.util.List";
pub const ARRAY_LIST: &str = "java.util.ArrayList";
pub const COLLECTION: &str = "java.util.Collection";
pub const ITERABLE: &str = "java.lang.Iterable";

/// A type of the language
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ty {
    Void,
    Def,
    Prim(Prim),
    /// a class by its canonical Java name
    Class(String),
}

impl Ty {
    pub fn class(name: &str) -> Ty {
        Ty::Class(name.to_string())
    }

    /// PainlessLookupUtility.typeToCanonicalTypeName
    pub fn canonical(&self) -> String {
        match self {
            Ty::Void => "void".into(),
            Ty::Def => "def".into(),
            Ty::Prim(p) => p.name().into(),
            Ty::Class(c) => c.replace('$', "."),
        }
    }

    pub fn is_prim(&self) -> bool {
        matches!(self, Ty::Prim(_))
    }

    pub fn prim(&self) -> Option<Prim> {
        match self {
            Ty::Prim(p) => Some(*p),
            _ => None,
        }
    }

    pub fn is_string(&self) -> bool {
        matches!(self, Ty::Class(c) if c == STRING)
    }

    pub fn is(&self, class: &str) -> bool {
        matches!(self, Ty::Class(c) if c == class)
    }
}

/// The supertypes a class is assignable to (its own name first), for the
/// classes the core whitelist holds; a host class names its own.
pub fn supertypes(class: &str) -> &'static [&'static str] {
    match class {
        // an array class: the whitelist gives arrays no methods (only
        // the length field), and assignable() handles their covariance
        _ if class.ends_with("[]") => &[],
        STRING => &[STRING, "java.lang.CharSequence", "java.lang.Comparable", OBJECT],
        BOOLEAN => &[BOOLEAN, "java.lang.Comparable", OBJECT],
        CHARACTER => &[CHARACTER, "java.lang.Comparable", OBJECT],
        BYTE => &[BYTE, NUMBER, "java.lang.Comparable", OBJECT],
        SHORT => &[SHORT, NUMBER, "java.lang.Comparable", OBJECT],
        INTEGER => &[INTEGER, NUMBER, "java.lang.Comparable", OBJECT],
        LONG => &[LONG, NUMBER, "java.lang.Comparable", OBJECT],
        FLOAT => &[FLOAT, NUMBER, "java.lang.Comparable", OBJECT],
        DOUBLE => &[DOUBLE, NUMBER, "java.lang.Comparable", OBJECT],
        NUMBER => &[NUMBER, OBJECT],
        ARRAY_LIST => &[ARRAY_LIST, LIST, COLLECTION, ITERABLE, OBJECT],
        LIST => &[LIST, COLLECTION, ITERABLE, OBJECT],
        COLLECTION => &[COLLECTION, ITERABLE, OBJECT],
        ITERABLE => &[ITERABLE, OBJECT],
        HASH_MAP => &[HASH_MAP, MAP, OBJECT],
        LINKED_HASH_MAP => &[LINKED_HASH_MAP, HASH_MAP, MAP, OBJECT],
        SET => &[SET, COLLECTION, ITERABLE, OBJECT],
        HASH_MAP_KEY_SET | HASH_MAP_ENTRY_SET | LINKED_KEY_SET | LINKED_ENTRY_SET => &[SET, COLLECTION, ITERABLE, OBJECT],
        HASH_MAP_VALUES | LINKED_VALUES => &[COLLECTION, ITERABLE, OBJECT],
        MAP_ENTRY | HASH_MAP_NODE | LINKED_HASH_MAP_ENTRY => &[MAP_ENTRY, OBJECT],
        MAP => &[MAP, OBJECT],
        // the field API's Field<T> extends Iterable<T>
        crate::lookup::FIELD => &[crate::lookup::FIELD, ITERABLE, OBJECT],
        other => crate::time::supertypes(other)
            .or_else(|| crate::string_builder::supertypes(other))
            .or_else(|| crate::net::supertypes(other))
            .or_else(|| crate::math::supertypes(other))
            .or_else(|| crate::geo::supertypes(other))
            .or_else(|| crate::nio::supertypes(other))
            .or_else(|| crate::write_field::supertypes(other))
            .or_else(|| crate::script_metadata::supertypes(other))
            .or_else(|| crate::iterator::supertypes(other))
            .or_else(|| crate::stream::supertypes(other))
            .or_else(|| crate::exceptions::supertypes(other))
            .or_else(|| crate::dense_vector::supertypes(other))
            .or_else(|| crate::regex::supertypes(other))
            .or_else(|| crate::analysis::supertypes(other))
            .or_else(|| crate::extractor::supertypes(other))
            .unwrap_or(&[OBJECT]),
    }
}

/// The primitive component of an array class (`double[]` and the like)
pub fn array_component(class: &str) -> Option<Prim> {
    class.strip_suffix("[]").and_then(Prim::from_name)
}

/// The element type of a one-dimensional array class: a primitive's, or
/// a class's (`java.lang.String[]`)
pub fn array_element(class: &str) -> Option<Ty> {
    let component = class.strip_suffix("[]")?;
    if component.ends_with("[]") {
        return None;
    }
    Some(match Prim::from_name(component) {
        Some(p) => Ty::Prim(p),
        None => Ty::Class(component.to_string()),
    })
}

/// Class.isAssignableFrom between class names (host classes are assumed
/// to extend only their declared supertypes and Object)
pub fn assignable(to: &str, from: &str, host_supers: &dyn Fn(&str) -> Vec<String>) -> bool {
    if to == from || to == OBJECT {
        return true;
    }
    // arrays of classes are covariant (a String[] is an Object[])
    if let (Some(Ty::Class(t)), Some(Ty::Class(f))) = (array_element(to), array_element(from)) {
        return assignable(&t, &f, host_supers);
    }
    if supertypes(from).contains(&to) {
        return true;
    }
    host_supers(from).iter().any(|s| s == to)
}

/// AnalyzerCaster.getLegalCast: whether `actual` may be cast to
/// `expected`, else the ClassCastException message
pub fn legal_cast(actual: &Ty, expected: &Ty, explicit: bool, internal: bool, host_supers: &dyn Fn(&str) -> Vec<String>) -> Result<(), String> {
    if actual == expected {
        return Ok(());
    }
    use Prim::*;
    let ok = match (actual, expected) {
        (Ty::Def, Ty::Void) => false,
        (Ty::Def, _) => true,
        (Ty::Void, _) => false,
        (_, Ty::Def) => true,
        (_, Ty::Void) => false,
        (Ty::Class(c), Ty::Prim(Char)) if c == STRING => explicit,
        (Ty::Prim(Char), Ty::Class(c)) if c == STRING => explicit,
        (Ty::Prim(Boolean), Ty::Class(c)) => internal && (c == OBJECT || c == BOOLEAN),
        (Ty::Prim(_), Ty::Prim(Boolean)) | (Ty::Prim(Boolean), Ty::Prim(_)) => false,
        (Ty::Prim(from), Ty::Prim(to)) => explicit || widens(*from, *to),
        (Ty::Prim(from), Ty::Class(c)) => {
            internal && (c == OBJECT || c == NUMBER || Prim::unboxed(c).is_some_and(|to| to == *from || (to != Char && widens(*from, to))))
        }
        (Ty::Class(c), Ty::Prim(to)) => internal && Prim::unboxed(c).is_some_and(|from| from == *to || widens(from, *to)),
        (Ty::Class(from), Ty::Class(to)) => {
            let boxed_widening = match (Prim::unboxed(from), Prim::unboxed(to)) {
                (Some(f), Some(t)) => internal && f.numeric() && t.numeric() && t != Char && widens(f, t),
                _ => false,
            };
            boxed_widening || assignable(to, from, host_supers) || (explicit && assignable(from, to, host_supers))
        }
    };
    if ok {
        Ok(())
    } else {
        Err(format!("Cannot cast from [{}] to [{}].", actual.canonical(), expected.canonical()))
    }
}

/// The implicit widening conversions between numeric primitives
fn widens(from: Prim, to: Prim) -> bool {
    use Prim::*;
    matches!(
        (from, to),
        (Byte, Short | Int | Long | Float | Double)
            | (Short, Int | Long | Float | Double)
            | (Char, Int | Long | Float | Double)
            | (Int, Long | Float | Double)
            | (Long, Float | Double)
            | (Float, Double)
    )
}

/// AnalyzerCaster.promoteNumeric(from, decimal)
pub fn promote_unary(from: &Ty, decimal: bool) -> Option<Ty> {
    use Prim::*;
    match from {
        Ty::Def => Some(Ty::Def),
        Ty::Prim(Double | Float) if decimal => Some(from.clone()),
        Ty::Prim(Long) => Some(from.clone()),
        Ty::Prim(Int | Char | Short | Byte) => Some(Ty::Prim(Int)),
        _ => None,
    }
}

/// AnalyzerCaster.promoteNumeric(from0, from1, decimal)
pub fn promote_numeric(a: &Ty, b: &Ty, decimal: bool) -> Option<Ty> {
    use Prim::*;
    if *a == Ty::Def || *b == Ty::Def {
        return Some(Ty::Def);
    }
    let either = |p: Prim| a.prim() == Some(p) || b.prim() == Some(p);
    if decimal {
        if either(Double) {
            return Some(Ty::Prim(Double));
        }
        if either(Float) {
            return Some(Ty::Prim(Float));
        }
    }
    if either(Long) {
        return Some(Ty::Prim(Long));
    }
    if either(Int) || either(Char) || either(Short) || either(Byte) {
        return Some(Ty::Prim(Int));
    }
    None
}

/// AnalyzerCaster.promoteAdd
pub fn promote_add(a: &Ty, b: &Ty) -> Option<Ty> {
    if a.is_string() || b.is_string() {
        return Some(Ty::class(STRING));
    }
    promote_numeric(a, b, true)
}

/// AnalyzerCaster.promoteXor
pub fn promote_xor(a: &Ty, b: &Ty) -> Option<Ty> {
    if *a == Ty::Def || *b == Ty::Def {
        return Some(Ty::Def);
    }
    if *a == Ty::Prim(Prim::Boolean) || *b == Ty::Prim(Prim::Boolean) {
        return Some(Ty::Prim(Prim::Boolean));
    }
    promote_numeric(a, b, false)
}

/// AnalyzerCaster.promoteEquality
pub fn promote_equality(a: &Ty, b: &Ty) -> Option<Ty> {
    if a.is_string() && b.is_string() {
        return Some(Ty::class(STRING));
    }
    if *a == Ty::Def || *b == Ty::Def {
        return Some(Ty::Def);
    }
    if a.is_prim() && b.is_prim() {
        if *a == Ty::Prim(Prim::Boolean) && *b == Ty::Prim(Prim::Boolean) {
            return Some(Ty::Prim(Prim::Boolean));
        }
        return promote_numeric(a, b, true);
    }
    Some(Ty::class(OBJECT))
}

/// AnalyzerCaster.promoteConditional
pub fn promote_conditional(a: &Ty, b: &Ty) -> Option<Ty> {
    use Prim::*;
    if a == b {
        return Some(a.clone());
    }
    if *a == Ty::Def || *b == Ty::Def {
        return Some(Ty::Def);
    }
    if let (Some(x), Some(y)) = (a.prim(), b.prim()) {
        if x != Boolean && y != Boolean {
            return if x == Double || y == Double {
                Some(Ty::Prim(Double))
            } else if x == Float || y == Float {
                Some(Ty::Prim(Float))
            } else if x == Long || y == Long {
                Some(Ty::Prim(Long))
            } else if x == Int || y == Int {
                Some(Ty::Prim(Int))
            } else if x == Char {
                matches!(y, Short | Byte).then_some(Ty::Prim(Int))
            } else if y == Char {
                matches!(x, Short | Byte).then_some(Ty::Prim(Int))
            } else {
                None
            };
        }
    }
    Some(Ty::class(OBJECT))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn casts_follow_the_analyzer_caster() {
        let d = Ty::Prim(Prim::Double);
        let i = Ty::Prim(Prim::Int);
        assert!(legal_cast(&i, &d, false, false, &none).is_ok());
        assert_eq!(legal_cast(&d, &i, false, false, &none), Err("Cannot cast from [double] to [int].".into()));
        assert!(legal_cast(&d, &i, true, false, &none).is_ok());
        assert_eq!(legal_cast(&Ty::class(STRING), &d, false, false, &none), Err("Cannot cast from [java.lang.String] to [double].".into()));
        assert!(legal_cast(&Ty::Def, &d, false, false, &none).is_ok());
        assert!(legal_cast(&Ty::class(ARRAY_LIST), &Ty::class(LIST), false, false, &none).is_ok());
        assert!(legal_cast(&Ty::class(LIST), &Ty::class(ARRAY_LIST), false, false, &none).is_err());
        assert!(legal_cast(&i, &Ty::class(OBJECT), false, true, &none).is_ok());
    }

    #[test]
    fn promotions() {
        let t = |p| Ty::Prim(p);
        assert_eq!(promote_numeric(&t(Prim::Int), &t(Prim::Long), true), Some(t(Prim::Long)));
        assert_eq!(promote_numeric(&t(Prim::Int), &t(Prim::Float), true), Some(t(Prim::Float)));
        // Java's: an int-like side makes it int, the other then cast
        assert_eq!(promote_numeric(&t(Prim::Int), &t(Prim::Double), false), Some(t(Prim::Int)));
        assert_eq!(promote_add(&Ty::class(STRING), &t(Prim::Int)), Some(Ty::class(STRING)));
        assert_eq!(promote_numeric(&t(Prim::Boolean), &t(Prim::Boolean), true), None);
    }
}
