// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   Def.java (defTo<type>Implicit / Explicit and castException: what a
//     def value converts to at run time)
//   DefMath.java (the operators on def operands: promotion by the
//     values' runtime classes, eq, lt..., their ClassCastException texts)
//   Utility.java (charToString, StringTochar)
//
// Runtime values. A value carries its Java class: a boxed number keeps
// its width, a string is a java.lang.String, a list initializer an
// ArrayList and a map initializer a HashMap; a host object (the doc map,
// a field's doc values) names its own class. JVM artifact: boxing, which
// the value enum makes implicit.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use es_data::java_fmt::{java_double, java_float};

use crate::ast::Op;
use crate::error::Cause;
use crate::types::{self, Prim, Ty};

/// An object the host provides (the doc map, a field's doc values, ...)
pub trait HostObject {
    /// the canonical Java class name (messages, dynamic dispatch)
    fn class_name(&self) -> String;
    /// whether the class is a java.util.List or a java.util.Map (the
    /// shortcuts of a def field access and brace access)
    fn is_list(&self) -> bool {
        false
    }
    fn is_map(&self) -> bool {
        false
    }
    /// the class's supertypes, for casts
    fn supertypes(&self) -> Vec<String> {
        Vec::new()
    }
    /// the object's handle: its methods run through the script's
    /// Bindings (Bindings.host_call), which hold what they read
    fn handle(&self) -> u64;
    /// Object.toString
    fn to_java_string(&self) -> String {
        self.class_name()
    }
}

/// A HashMap of values, in insertion order.
pub type JMap = Vec<(Value, Value)>;

#[derive(Clone)]
pub enum Value {
    Null,
    Bool(bool),
    Byte(i8),
    Short(i16),
    Char(u16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(Arc<str>),
    /// java.util.ArrayList
    List(Rc<RefCell<Vec<Value>>>),
    /// java.util.HashMap
    Map(Rc<RefCell<JMap>>),
    /// an array of a primitive (double[] and the like), its elements of
    /// that primitive
    PrimArray(Prim, Rc<RefCell<Vec<Value>>>),
    Host(Rc<dyn HostObject>),
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}({})", self.class_name(), self.to_java_string())
    }
}

/// a NullPointerException as the JDK's helpful message words a call on a
/// null receiver
pub fn npe(method: &str, what: &str) -> Cause {
    Cause::new("null_pointer_exception", format!("Cannot invoke \"{method}\" because \"{what}\" is null"))
}

pub fn class_cast(message: impl Into<String>) -> Cause {
    Cause::new("class_cast_exception", message)
}

impl Value {
    pub fn str(s: &str) -> Value {
        Value::Str(Arc::from(s))
    }

    pub fn list(values: Vec<Value>) -> Value {
        Value::List(Rc::new(RefCell::new(values)))
    }

    pub fn map(entries: JMap) -> Value {
        Value::Map(Rc::new(RefCell::new(entries)))
    }

    /// a double[]
    pub fn double_array(values: &[f64]) -> Value {
        Value::PrimArray(Prim::Double, Rc::new(RefCell::new(values.iter().map(|v| Value::Double(*v)).collect())))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// getClass().getCanonicalName()
    pub fn class_name(&self) -> String {
        match self {
            Value::Null => "null".into(),
            Value::Bool(_) => types::BOOLEAN.into(),
            Value::Byte(_) => types::BYTE.into(),
            Value::Short(_) => types::SHORT.into(),
            Value::Char(_) => types::CHARACTER.into(),
            Value::Int(_) => types::INTEGER.into(),
            Value::Long(_) => types::LONG.into(),
            Value::Float(_) => types::FLOAT.into(),
            Value::Double(_) => types::DOUBLE.into(),
            Value::Str(_) => types::STRING.into(),
            Value::List(_) => types::ARRAY_LIST.into(),
            Value::Map(_) => types::HASH_MAP.into(),
            Value::PrimArray(p, _) => format!("{}[]", p.name()),
            Value::Host(h) => h.class_name(),
        }
    }

    /// the primitive a boxed value unboxes to
    pub fn prim(&self) -> Option<Prim> {
        Some(match self {
            Value::Bool(_) => Prim::Boolean,
            Value::Byte(_) => Prim::Byte,
            Value::Short(_) => Prim::Short,
            Value::Char(_) => Prim::Char,
            Value::Int(_) => Prim::Int,
            Value::Long(_) => Prim::Long,
            Value::Float(_) => Prim::Float,
            Value::Double(_) => Prim::Double,
            _ => return None,
        })
    }

    /// PainlessLookupUtility.typeToUnboxedType(getClass()).getCanonicalName()
    fn unboxed_name(&self) -> String {
        self.prim().map_or_else(|| self.class_name(), |p| p.name().to_string())
    }

    pub fn is_list(&self) -> bool {
        match self {
            Value::List(_) => true,
            Value::Host(h) => h.is_list(),
            _ => false,
        }
    }

    pub fn is_map(&self) -> bool {
        match self {
            Value::Map(_) => true,
            Value::Host(h) => h.is_map(),
            _ => false,
        }
    }

    /// whether the value's class is assignable to the class
    pub fn instance_of(&self, class: &str) -> bool {
        match self {
            Value::Null => false,
            Value::Host(h) => class == types::OBJECT || h.class_name() == class || h.supertypes().iter().any(|s| s == class),
            Value::PrimArray(..) => class == types::OBJECT || self.class_name() == class,
            v => types::supertypes(&v.class_name()).contains(&class),
        }
    }

    /// Number.doubleValue / a char's value
    pub fn as_f64(&self) -> Option<f64> {
        Some(match self {
            Value::Byte(v) => *v as f64,
            Value::Short(v) => *v as f64,
            Value::Char(v) => *v as f64,
            Value::Int(v) => *v as f64,
            Value::Long(v) => *v as f64,
            Value::Float(v) => *v as f64,
            Value::Double(v) => *v,
            _ => return None,
        })
    }

    /// Number.longValue (Java's saturating conversion of decimals)
    pub fn as_i64(&self) -> Option<i64> {
        Some(match self {
            Value::Byte(v) => *v as i64,
            Value::Short(v) => *v as i64,
            Value::Char(v) => *v as i64,
            Value::Int(v) => *v as i64,
            Value::Long(v) => *v,
            Value::Float(v) => *v as i64,
            Value::Double(v) => *v as i64,
            _ => return None,
        })
    }

    /// Number.intValue: a long truncates, a decimal saturates
    pub fn as_i32(&self) -> Option<i32> {
        Some(match self {
            Value::Long(v) => *v as i32,
            Value::Float(v) => *v as i32,
            Value::Double(v) => *v as i32,
            v => v.as_i64()? as i32,
        })
    }

    pub fn as_f32(&self) -> Option<f32> {
        Some(match self {
            Value::Float(v) => *v,
            Value::Double(v) => *v as f32,
            Value::Long(v) => *v as f32,
            v => v.as_i64()? as f32,
        })
    }

    /// String.valueOf(Object)
    pub fn to_java_string(&self) -> String {
        match self {
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Byte(v) => v.to_string(),
            Value::Short(v) => v.to_string(),
            Value::Char(c) => String::from_utf16_lossy(&[*c]),
            Value::Int(v) => v.to_string(),
            Value::Long(v) => v.to_string(),
            Value::Float(v) => java_float(*v),
            Value::Double(v) => java_double(*v),
            Value::Str(s) => s.to_string(),
            Value::List(l) => format!("[{}]", l.borrow().iter().map(Value::to_java_string).collect::<Vec<_>>().join(", ")),
            Value::Map(m) => format!(
                "{{{}}}",
                m.borrow().iter().map(|(k, v)| format!("{}={}", k.to_java_string(), v.to_java_string())).collect::<Vec<_>>().join(", ")
            ),
            // Object.toString: the JVM descriptor and an identity hash,
            // here the address (no identity hash to match)
            Value::PrimArray(p, items) => {
                let descriptor = match p {
                    Prim::Boolean => 'Z',
                    Prim::Byte => 'B',
                    Prim::Short => 'S',
                    Prim::Char => 'C',
                    Prim::Int => 'I',
                    Prim::Long => 'J',
                    Prim::Float => 'F',
                    Prim::Double => 'D',
                };
                format!("[{descriptor}@{:x}", Rc::as_ptr(items) as usize as u32)
            }
            Value::Host(h) => h.to_java_string(),
        }
    }

    /// Object.equals
    pub fn java_equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Byte(a), Value::Byte(b)) => a == b,
            (Value::Short(a), Value::Short(b)) => a == b,
            (Value::Char(a), Value::Char(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Long(a), Value::Long(b)) => a == b,
            // Float.equals and Double.equals compare the bits (NaN equals
            // NaN, 0.0 does not equal -0.0)
            (Value::Float(a), Value::Float(b)) => canonical_f32(*a) == canonical_f32(*b),
            (Value::Double(a), Value::Double(b)) => canonical_f64(*a) == canonical_f64(*b),
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::List(a), Value::List(b)) => {
                Rc::ptr_eq(a, b) || {
                    let (a, b) = (a.borrow(), b.borrow());
                    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.java_equals(y))
                }
            }
            (Value::Map(a), Value::Map(b)) => {
                Rc::ptr_eq(a, b) || {
                    let (a, b) = (a.borrow(), b.borrow());
                    a.len() == b.len() && a.iter().all(|(k, v)| b.iter().any(|(k2, v2)| k.java_equals(k2) && v.java_equals(v2)))
                }
            }
            (Value::Host(a), Value::Host(b)) => Rc::ptr_eq(a, b),
            // an array's equals is identity
            (Value::PrimArray(_, a), Value::PrimArray(_, b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// the == of two references
    pub fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::List(a), Value::List(b)) => Rc::ptr_eq(a, b),
            (Value::Map(a), Value::Map(b)) => Rc::ptr_eq(a, b),
            (Value::PrimArray(_, a), Value::PrimArray(_, b)) => Rc::ptr_eq(a, b),
            (Value::Host(a), Value::Host(b)) => Rc::ptr_eq(a, b),
            (Value::Str(a), Value::Str(b)) => Arc::ptr_eq(a, b) || a == b,
            (Value::Null, Value::Null) => true,
            (a, b) => a.prim().is_some() && a.java_equals(b),
        }
    }
}

fn canonical_f64(v: f64) -> u64 {
    if v.is_nan() {
        f64::NAN.to_bits()
    } else {
        v.to_bits()
    }
}

fn canonical_f32(v: f32) -> u32 {
    if v.is_nan() {
        f32::NAN.to_bits()
    } else {
        v.to_bits()
    }
}

/// A value converted to a primitive type with Java's conversion (both
/// sides known numeric)
pub fn convert_prim(v: &Value, to: Prim) -> Value {
    match to {
        Prim::Boolean => v.clone(),
        Prim::Byte => Value::Byte(v.as_i32().unwrap_or(0) as i8),
        Prim::Short => Value::Short(v.as_i32().unwrap_or(0) as i16),
        Prim::Char => Value::Char(v.as_i32().unwrap_or(0) as u16),
        Prim::Int => Value::Int(v.as_i32().unwrap_or(0)),
        Prim::Long => Value::Long(v.as_i64().unwrap_or(0)),
        Prim::Float => Value::Float(v.as_f32().unwrap_or(0.0)),
        Prim::Double => Value::Double(v.as_f64().unwrap_or(0.0)),
    }
}

fn rank(p: Prim) -> u8 {
    match p {
        Prim::Boolean => 0,
        Prim::Byte => 1,
        Prim::Short | Prim::Char => 2,
        Prim::Int => 3,
        Prim::Long => 4,
        Prim::Float => 5,
        Prim::Double => 6,
    }
}

/// Def.defTo<type>Implicit / Explicit, and a cast between statically
/// known types (legal by the compiler's check): the value as the type
pub fn cast(v: Value, to: &Ty, explicit: bool) -> Result<Value, Cause> {
    match to {
        Ty::Void | Ty::Def => Ok(v),
        Ty::Prim(p) => {
            let Some(from) = v.prim() else {
                if v.is_null() {
                    return Err(npe("Object.getClass()", "value"));
                }
                // a String to char, explicitly (Utility.StringTochar)
                if let (Value::Str(s), Prim::Char, true) = (&v, p, explicit) {
                    let units: Vec<u16> = s.encode_utf16().collect();
                    if units.len() != 1 {
                        return Err(class_cast(format!("Cannot cast [String] with length [{}] to [char].", units.len())));
                    }
                    return Ok(Value::Char(units[0]));
                }
                return Err(def_cast_failure(&v.unboxed_name(), *p, explicit));
            };
            if from == *p {
                return Ok(v);
            }
            if from == Prim::Boolean || *p == Prim::Boolean {
                return Err(def_cast_failure(from.name(), *p, explicit));
            }
            // implicitly only widening (char widens to int and above)
            let widening = rank(*p) > rank(from) && !(*p == Prim::Char) && !(from == Prim::Char && *p == Prim::Short);
            if !explicit && !widening {
                return Err(class_cast(format!("cannot implicitly cast def [{}] to {}", from.name(), p.name())));
            }
            Ok(convert_prim(&v, *p))
        }
        Ty::Class(c) => {
            if v.is_null() || v.instance_of(c) {
                return Ok(v);
            }
            // a boxed target: defTo<Box>Implicit widens numbers
            if let (Some(to), Some(from)) = (Prim::unboxed(c), v.prim()) {
                if to == from {
                    return Ok(v);
                }
                if from != Prim::Boolean && to != Prim::Boolean && (explicit || rank(to) > rank(from)) && to != Prim::Char {
                    return Ok(convert_prim(&v, to));
                }
                return Err(class_cast(format!(
                    "cannot {}cast def [{}] to {}",
                    if explicit { "explicitly " } else { "implicitly " },
                    from.name(),
                    c
                )));
            }
            if v.prim() == Some(Prim::Char) && c == types::STRING && explicit {
                return Ok(Value::str(&v.to_java_string()));
            }
            Err(class_cast(format!("class {} cannot be cast to class {}", java_class_binary(&v.class_name()), java_class_binary(c))))
        }
    }
}

/// a class name as the JVM's ClassCastException words it
fn java_class_binary(name: &str) -> String {
    name.to_string()
}

/// The promoted runtime type of two def operands (DefMath.promote over
/// the unboxed classes; a non-number gives None)
fn promote(a: &Value, b: &Value, decimal: bool) -> Option<Prim> {
    let (x, y) = (a.prim()?, b.prim()?);
    if x == Prim::Boolean || y == Prim::Boolean {
        return None;
    }
    let r = rank(x).max(rank(y));
    Some(if decimal && r == 6 {
        Prim::Double
    } else if decimal && r == 5 {
        Prim::Float
    } else if r >= 4 {
        Prim::Long
    } else {
        Prim::Int
    })
}

/// Def.defTo<prim>(Implicit|Explicit)'s failure; defToboolean has no
/// implicit and explicit forms
fn def_cast_failure(from: &str, to: Prim, explicit: bool) -> Cause {
    let how = match (to, explicit) {
        (Prim::Boolean, _) => "",
        (_, true) => "explicitly ",
        (_, false) => "implicitly ",
    };
    class_cast(format!("cannot {how}cast def [{from}] to {}", to.name()))
}

/// a binary operator's failure on def operands
fn cannot_apply(op: Op, a: &Value, b: &Value) -> Cause {
    class_cast(format!("Cannot apply [{}] operation to types [{}] and [{}].", op.symbol(), a.class_name(), b.class_name()))
}

pub fn arithmetic(op: Op) -> Cause {
    Cause::new("arithmetic_exception", match op {
        Op::Div | Op::Rem => "/ by zero",
        _ => "arithmetic",
    })
}

/// The arithmetic and bitwise operators on two values whose promoted type
/// is `promoted` (None: the def operators of DefMath, promoting by the
/// values)
pub fn binary(op: Op, a: &Value, b: &Value, promoted: Option<Prim>) -> Result<Value, Cause> {
    if op == Op::Add && promoted.is_none() && (matches!(a, Value::Str(_)) || matches!(b, Value::Str(_))) {
        return Ok(Value::str(&(a.to_java_string() + &b.to_java_string())));
    }
    let shift = matches!(op, Op::Lsh | Op::Rsh | Op::Ush);
    let bitwise = matches!(op, Op::BwAnd | Op::Xor | Op::BwOr);
    if bitwise {
        if let (Value::Bool(x), Value::Bool(y)) = (a, b) {
            return Ok(Value::Bool(match op {
                Op::BwAnd => *x & *y,
                Op::Xor => *x ^ *y,
                _ => *x | *y,
            }));
        }
    }
    let p = match promoted {
        Some(p) => p,
        None => {
            if a.is_null() || b.is_null() {
                return Err(npe("Object.getClass()", if a.is_null() { "left" } else { "right" }));
            }
            let decimal = !(shift || bitwise);
            let p = if shift {
                promote(a, &Value::Int(0), false)
            } else {
                promote(a, b, decimal)
            };
            match p {
                Some(p) if !shift || b.prim().is_some_and(|q| q != Prim::Boolean && rank(q) <= 4) => p,
                _ => return Err(cannot_apply(op, a, b)),
            }
        }
    };
    Ok(match p {
        Prim::Int => {
            let (x, y) = (a.as_i32().unwrap_or(0), b.as_i64().unwrap_or(0));
            let yi = y as i32;
            Value::Int(match op {
                Op::Mul => x.wrapping_mul(yi),
                Op::Div => x.checked_div(yi).or_else(|| (yi == -1).then_some(x.wrapping_neg())).ok_or_else(|| arithmetic(op))?,
                Op::Rem => {
                    if yi == 0 {
                        return Err(arithmetic(op));
                    }
                    x.wrapping_rem(yi)
                }
                Op::Add => x.wrapping_add(yi),
                Op::Sub => x.wrapping_sub(yi),
                Op::Lsh => x.wrapping_shl((y & 31) as u32),
                Op::Rsh => x.wrapping_shr((y & 31) as u32),
                Op::Ush => ((x as u32).wrapping_shr((y & 31) as u32)) as i32,
                Op::BwAnd => x & yi,
                Op::Xor => x ^ yi,
                _ => x | yi,
            })
        }
        Prim::Long => {
            let (x, y) = (a.as_i64().unwrap_or(0), b.as_i64().unwrap_or(0));
            Value::Long(match op {
                Op::Mul => x.wrapping_mul(y),
                Op::Div => x.checked_div(y).or_else(|| (y == -1).then_some(x.wrapping_neg())).ok_or_else(|| arithmetic(op))?,
                Op::Rem => {
                    if y == 0 {
                        return Err(arithmetic(op));
                    }
                    x.wrapping_rem(y)
                }
                Op::Add => x.wrapping_add(y),
                Op::Sub => x.wrapping_sub(y),
                Op::Lsh => x.wrapping_shl((y & 63) as u32),
                Op::Rsh => x.wrapping_shr((y & 63) as u32),
                Op::Ush => ((x as u64).wrapping_shr((y & 63) as u32)) as i64,
                Op::BwAnd => x & y,
                Op::Xor => x ^ y,
                _ => x | y,
            })
        }
        Prim::Float => {
            let (x, y) = (a.as_f32().unwrap_or(0.0), b.as_f32().unwrap_or(0.0));
            Value::Float(match op {
                Op::Mul => x * y,
                Op::Div => x / y,
                Op::Rem => x % y,
                Op::Add => x + y,
                _ => x - y,
            })
        }
        _ => {
            let (x, y) = (a.as_f64().unwrap_or(0.0), b.as_f64().unwrap_or(0.0));
            Value::Double(match op {
                Op::Mul => x * y,
                Op::Div => x / y,
                Op::Rem => x % y,
                Op::Add => x + y,
                _ => x - y,
            })
        }
    })
}

/// == on def operands (DefMath.eq): numbers of different classes compare
/// by the wider type, else Object.equals
pub fn def_eq(a: &Value, b: &Value) -> bool {
    if a.is_null() || b.is_null() {
        return a.is_null() && b.is_null();
    }
    if a.class_name() == b.class_name() {
        return a.java_equals(b);
    }
    let numeric = |v: &Value| v.prim().is_some_and(|p| p != Prim::Boolean);
    if numeric(a) && numeric(b) {
        let p = promote(a, b, true).unwrap_or(Prim::Double);
        return match p {
            Prim::Double => a.as_f64() == b.as_f64(),
            Prim::Float => a.as_f32() == b.as_f32(),
            Prim::Long => a.as_i64() == b.as_i64(),
            _ => a.as_i32() == b.as_i32(),
        };
    }
    a.java_equals(b)
}

/// <, <=, >, >= on numbers (promoted by `promoted`, or by the values)
pub fn compare(op: Op, a: &Value, b: &Value, promoted: Option<Prim>) -> Result<bool, Cause> {
    let p = match promoted {
        Some(p) => p,
        None => match promote(a, b, true) {
            Some(p) => p,
            // DefMath's message reads left.getClass(), then right's
            None if a.is_null() => return Err(npe("Object.getClass()", "left")),
            None if b.is_null() => return Err(npe("Object.getClass()", "right")),
            None => return Err(cannot_apply(op, a, b)),
        },
    };
    let ord = match p {
        Prim::Double | Prim::Float => {
            let (x, y) = (a.as_f64().unwrap_or(0.0), b.as_f64().unwrap_or(0.0));
            return Ok(match op {
                Op::Lt => x < y,
                Op::Lte => x <= y,
                Op::Gt => x > y,
                _ => x >= y,
            });
        }
        _ => a.as_i64().unwrap_or(0).cmp(&b.as_i64().unwrap_or(0)),
    };
    Ok(match op {
        Op::Lt => ord.is_lt(),
        Op::Lte => ord.is_le(),
        Op::Gt => ord.is_gt(),
        _ => ord.is_ge(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn def_arithmetic_promotes_by_the_values() {
        assert!(matches!(binary(Op::Div, &Value::Int(7), &Value::Int(2), None), Ok(Value::Int(3))));
        assert!(matches!(binary(Op::Div, &Value::Int(7), &Value::Double(2.0), None), Ok(Value::Double(v)) if v == 3.5));
        assert_eq!(binary(Op::Div, &Value::Int(1), &Value::Int(0), None).unwrap_err().reason.as_deref(), Some("/ by zero"));
        assert_eq!(binary(Op::Add, &Value::str("a"), &Value::Double(1.0), None).unwrap().to_java_string(), "a1.0");
        assert_eq!(
            binary(Op::Mul, &Value::str("a"), &Value::Int(1), None).unwrap_err().reason.as_deref(),
            Some("Cannot apply [*] operation to types [java.lang.String] and [java.lang.Integer].")
        );
    }

    #[test]
    fn def_casts() {
        assert!(matches!(cast(Value::Int(2), &Ty::Prim(Prim::Double), false), Ok(Value::Double(v)) if v == 2.0));
        assert_eq!(
            cast(Value::Double(2.5), &Ty::Prim(Prim::Int), false).unwrap_err().reason.as_deref(),
            Some("cannot implicitly cast def [double] to int")
        );
        assert!(matches!(cast(Value::Double(2.5), &Ty::Prim(Prim::Int), true), Ok(Value::Int(2))));
        assert!(def_eq(&Value::Int(1), &Value::Long(1)));
        assert!(!Value::Int(1).java_equals(&Value::Long(1)));
    }
}
