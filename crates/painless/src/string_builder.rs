// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.lang.txt
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// java.lang.StringBuilder as the Painless whitelist exposes it: its two
// constructors and its methods, with CharSequence's. What each does is
// what the Java SE API specification documents; the exceptions carry the
// messages a JVM gives them (observed on a reference node). The text is
// held in UTF-16 units, the units every index counts.

use std::cell::RefCell;
use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT, STRING};
use crate::value::{npe, Value};

pub const STRING_BUILDER: &str = "java.lang.StringBuilder";
const CHAR_SEQUENCE: &str = "java.lang.CharSequence";
const COMPARABLE: &str = "java.lang.Comparable";
const INT_STREAM: &str = "java.util.stream.IntStream";

/// A StringBuilder's text and capacity. capacity() is part of the API, so
/// the growth is the class's: an empty builder holds 16 units, one built
/// from a sequence its length and 16 more, and a builder that must grow
/// takes twice its capacity and 2 more, or what it needs if that is more.
#[derive(Debug)]
pub struct Builder {
    units: Vec<u16>,
    capacity: usize,
}

impl Builder {
    fn new(units: Vec<u16>) -> Self {
        let capacity = units.len() + 16;
        Builder { units, capacity }
    }

    fn ensure(&mut self, min: usize) {
        if min > self.capacity {
            self.capacity = min.max(self.capacity * 2 + 2);
        }
    }

    fn insert_units(&mut self, at: usize, units: &[u16]) {
        self.ensure(self.units.len() + units.len());
        self.units.splice(at..at, units.iter().copied());
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.units)
    }
}

/// new StringBuilder() and new StringBuilder(CharSequence)
pub fn construct(args: &[Value]) -> Result<Value, Cause> {
    let units = match args {
        [] => Vec::new(),
        [Value::Null] => return Err(npe("java.lang.CharSequence.length()", "seq")),
        [seq] => units_of(seq),
        _ => unreachable!("the constructors take at most one argument"),
    };
    Ok(Value::Obj(crate::time::Obj::StringBuilder(Rc::new(RefCell::new(Builder::new(units))))))
}

/// String.valueOf of a value, in UTF-16 units
fn units_of(v: &Value) -> Vec<u16> {
    v.to_java_string().encode_utf16().collect()
}

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "StringBuilder" | "java.lang.StringBuilder" => Some(STRING_BUILDER),
        _ => None,
    }
}

/// StringBuilder's supertypes in the whitelist, the class first
pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        STRING_BUILDER => Some(&[STRING_BUILDER, CHAR_SEQUENCE, COMPARABLE, OBJECT]),
        _ => None,
    }
}

pub fn constructor(class: &str, arity: usize) -> Option<Sig> {
    match (class, arity) {
        (STRING_BUILDER, 0) => Some(Sig { params: Vec::new(), ret: Ty::Void }),
        (STRING_BUILDER, 1) => Some(Sig { params: vec![Ty::class(CHAR_SEQUENCE)], ret: Ty::Void }),
        _ => None,
    }
}

/// The methods StringBuilder declares, CharSequence's among them
pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    if class != STRING_BUILDER {
        return None;
    }
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    let int = || Ty::Prim(Prim::Int);
    let this = || Ty::class(STRING_BUILDER);
    let string = || Ty::class(STRING);
    match (name, arity) {
        ("append", 1) => s(vec![Ty::Def], this()),
        ("append", 3) => s(vec![Ty::class(CHAR_SEQUENCE), int(), int()], this()),
        ("appendCodePoint", 1) => s(vec![int()], this()),
        ("capacity" | "length", 0) => s(vec![], int()),
        ("codePointAt" | "codePointBefore", 1) => s(vec![int()], int()),
        ("codePointCount" | "offsetByCodePoints", 2) => s(vec![int(), int()], int()),
        ("delete", 2) => s(vec![int(), int()], this()),
        ("deleteCharAt", 1) => s(vec![int()], this()),
        ("getChars", 4) => s(vec![int(), int(), Ty::class("char[]"), int()], Ty::Void),
        ("indexOf" | "lastIndexOf", 1) => s(vec![string()], int()),
        ("indexOf" | "lastIndexOf", 2) => s(vec![string(), int()], int()),
        ("insert", 2) => s(vec![int(), Ty::Def], this()),
        ("replace", 3) => s(vec![int(), int(), string()], this()),
        ("reverse", 0) => s(vec![], this()),
        ("setCharAt", 2) => s(vec![int(), Ty::Prim(Prim::Char)], Ty::Void),
        ("setLength", 1) => s(vec![int()], Ty::Void),
        ("substring", 1) => s(vec![int()], string()),
        ("substring", 2) => s(vec![int(), int()], string()),
        ("charAt", 1) => s(vec![int()], Ty::Prim(Prim::Char)),
        ("chars" | "codePoints", 0) => s(vec![], Ty::class(INT_STREAM)),
        ("subSequence", 2) => s(vec![int(), int()], Ty::class(CHAR_SEQUENCE)),
        // Augmentation's regex replacements on CharSequence
        ("replaceAll" | "replaceFirst", 2) => s(vec![Ty::Def, Ty::Def], string()),
        // Comparable<StringBuilder>, through Comparable.compareTo(def)
        ("compareTo", 1) => s(vec![Ty::Def], int()),
        ("hashCode", 0) => s(vec![], int()),
        _ => None,
    }
}

fn index_error(index: i64, len: usize) -> Cause {
    Cause::new("string_index_out_of_bounds_exception", format!("Index {index} out of bounds for length {len}"))
}

fn range_error(kind: &str, begin: i64, end: i64, len: usize) -> Cause {
    Cause::new(kind, format!("Range [{begin}, {end}) out of bounds for length {len}"))
}

const SIOOBE: &str = "string_index_out_of_bounds_exception";
const IOOBE: &str = "index_out_of_bounds_exception";

/// Preconditions.checkIndex
fn check_index(i: i32, len: usize) -> Result<usize, Cause> {
    if i < 0 || i as usize >= len {
        return Err(index_error(i as i64, len));
    }
    Ok(i as usize)
}

/// Preconditions.checkFromToIndex
fn check_range(kind: &str, begin: i32, end: i32, len: usize) -> Result<(usize, usize), Cause> {
    if begin < 0 || begin > end || end as i64 > len as i64 {
        return Err(range_error(kind, begin as i64, end as i64, len));
    }
    Ok((begin as usize, end as usize))
}

fn is_high(u: u16) -> bool {
    (0xD800..0xDC00).contains(&u)
}

fn is_low(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}

fn pair(high: u16, low: u16) -> i32 {
    0x10000 + (((high as i32) - 0xD800) << 10) + ((low as i32) - 0xDC00)
}

/// String.indexOf(String, int) on UTF-16 units
fn index_of(units: &[u16], needle: &[u16], from: i32) -> i32 {
    let from = (from.max(0) as usize).min(units.len());
    if needle.len() > units.len() - from {
        return -1;
    }
    (from..=units.len() - needle.len()).find(|&i| units[i..i + needle.len()] == *needle).map_or(-1, |i| i as i32)
}

/// String.lastIndexOf(String, int) on UTF-16 units
fn last_index_of(units: &[u16], needle: &[u16], from: i32) -> i32 {
    let Some(last) = units.len().checked_sub(needle.len()) else {
        return -1;
    };
    if from < 0 {
        return -1;
    }
    let from = (from as usize).min(last);
    (0..=from).rev().find(|&i| units[i..i + needle.len()] == *needle).map_or(-1, |i| i as i32)
}

/// indexOf reads the needle's length first, lastIndexOf its value
fn needle(v: &Value, last: bool) -> Result<Vec<u16>, Cause> {
    match v {
        Value::Null if last => Err(null_field("tgtStr")),
        Value::Null => Err(npe("String.length()", "tgtStr")),
        v => Ok(units_of(v)),
    }
}

fn null_field(what: &str) -> Cause {
    Cause::new("null_pointer_exception", format!("Cannot read field \"value\" because \"{what}\" is null"))
}

fn not_supported(name: &str, arity: usize) -> Cause {
    Cause::new("unsupported_operation_exception", format!("method [{STRING_BUILDER}, {name}/{arity}] is not supported yet"))
}

/// Runs a method on a builder (arguments already cast to its parameters)
pub fn call(this: &Rc<RefCell<Builder>>, name: &str, args: &[Value]) -> Result<Value, Cause> {
    let int = |i: usize| args[i].as_i32().unwrap_or(0);
    let same = || Value::Obj(crate::time::Obj::StringBuilder(this.clone()));
    // the argument's text first: a builder may be given itself
    match (name, args.len()) {
        ("append", 1) => {
            let units = units_of(&args[0]);
            let mut b = this.borrow_mut();
            let at = b.units.len();
            b.insert_units(at, &units);
            Ok(same())
        }
        ("append", 3) => {
            let source = if args[0].is_null() { "null".encode_utf16().collect() } else { units_of(&args[0]) };
            let (begin, end) = check_range(IOOBE, int(1), int(2), source.len())?;
            let mut b = this.borrow_mut();
            let at = b.units.len();
            b.insert_units(at, &source[begin..end]);
            Ok(same())
        }
        ("appendCodePoint", 1) => {
            let cp = int(0);
            let Some(c) = u32::try_from(cp).ok().filter(|c| *c <= 0x10FFFF) else {
                return Err(Cause::new("illegal_argument_exception", format!("Not a valid Unicode code point: 0x{:X}", cp as u32)));
            };
            let units: Vec<u16> = if c < 0x10000 {
                vec![c as u16]
            } else {
                let c = c - 0x10000;
                vec![0xD800 + (c >> 10) as u16, 0xDC00 + (c & 0x3FF) as u16]
            };
            let mut b = this.borrow_mut();
            let at = b.units.len();
            b.insert_units(at, &units);
            Ok(same())
        }
        ("capacity", 0) => Ok(Value::Int(this.borrow().capacity as i32)),
        ("length", 0) => Ok(Value::Int(this.borrow().units.len() as i32)),
        ("charAt", 1) => {
            let b = this.borrow();
            Ok(Value::Char(b.units[check_index(int(0), b.units.len())?]))
        }
        ("codePointAt", 1) => {
            let b = this.borrow();
            let i = check_index(int(0), b.units.len())?;
            let u = b.units[i];
            Ok(Value::Int(match b.units.get(i + 1) {
                Some(&low) if is_high(u) && is_low(low) => pair(u, low),
                _ => u as i32,
            }))
        }
        ("codePointBefore", 1) => {
            let b = this.borrow();
            let i = check_index(int(0).wrapping_sub(1), b.units.len())?;
            let u = b.units[i];
            Ok(Value::Int(match i.checked_sub(1).map(|h| b.units[h]) {
                Some(high) if is_low(u) && is_high(high) => pair(high, u),
                _ => u as i32,
            }))
        }
        ("codePointCount", 2) => {
            let b = this.borrow();
            let (begin, end) = check_range(IOOBE, int(0), int(1), b.units.len())?;
            let units = &b.units[begin..end];
            let pairs = units.windows(2).filter(|w| is_high(w[0]) && is_low(w[1])).count();
            Ok(Value::Int((units.len() - pairs) as i32))
        }
        ("offsetByCodePoints", 2) => {
            let b = this.borrow();
            let (units, index, offset) = (&b.units, int(0), int(1));
            let len = units.len() as i64;
            if index < 0 || index as i64 > len {
                return Err(Cause::null_reason(IOOBE));
            }
            let mut x = index as usize;
            if offset >= 0 {
                let mut i = 0;
                while x < units.len() && i < offset {
                    let u = units[x];
                    x += 1;
                    if is_high(u) && x < units.len() && is_low(units[x]) {
                        x += 1;
                    }
                    i += 1;
                }
                if i < offset {
                    return Err(Cause::null_reason(IOOBE));
                }
            } else {
                let mut i = offset;
                while x > 0 && i < 0 {
                    x -= 1;
                    if is_low(units[x]) && x > 0 && is_high(units[x - 1]) {
                        x -= 1;
                    }
                    i += 1;
                }
                if i < 0 {
                    return Err(Cause::null_reason(IOOBE));
                }
            }
            Ok(Value::Int(x as i32))
        }
        ("delete", 2) => {
            let mut b = this.borrow_mut();
            let len = b.units.len();
            let end = (int(1) as i64).min(len as i64) as i32;
            let (begin, end) = check_range(SIOOBE, int(0), end, len)?;
            b.units.drain(begin..end);
            drop(b);
            Ok(same())
        }
        ("deleteCharAt", 1) => {
            let mut b = this.borrow_mut();
            let i = check_index(int(0), b.units.len())?;
            b.units.remove(i);
            drop(b);
            Ok(same())
        }
        ("getChars", 4) => {
            let b = this.borrow();
            let (begin, end) = check_range(SIOOBE, int(0), int(1), b.units.len())?;
            let Value::PrimArray(Prim::Char, dst) = &args[2] else {
                return Err(npe_array("dst"));
            };
            let mut dst = dst.borrow_mut();
            let at = int(3);
            let n = (end - begin) as i32;
            check_range(IOOBE, at, at.wrapping_add(n), dst.len())?;
            for (k, u) in b.units[begin..end].iter().enumerate() {
                dst[at as usize + k] = Value::Char(*u);
            }
            Ok(Value::Null)
        }
        ("indexOf", 1 | 2) => {
            let n = needle(&args[0], false)?;
            let from = if args.len() == 2 { int(1) } else { 0 };
            Ok(Value::Int(index_of(&this.borrow().units, &n, from)))
        }
        ("lastIndexOf", 1 | 2) => {
            let n = needle(&args[0], true)?;
            let from = if args.len() == 2 { int(1) } else { i32::MAX };
            Ok(Value::Int(last_index_of(&this.borrow().units, &n, from)))
        }
        ("insert", 2) => {
            let len = this.borrow().units.len();
            let at = int(0);
            if at < 0 || at as usize > len {
                return Err(range_error(SIOOBE, at as i64, len as i64, len));
            }
            let units = units_of(&args[1]);
            this.borrow_mut().insert_units(at as usize, &units);
            Ok(same())
        }
        ("replace", 3) => {
            let len = this.borrow().units.len();
            let end = (int(1) as i64).min(len as i64) as i32;
            let (begin, end) = check_range(SIOOBE, int(0), end, len)?;
            if args[2].is_null() {
                return Err(npe("String.length()", "str"));
            }
            let units = units_of(&args[2]);
            let mut b = this.borrow_mut();
            b.ensure(len - (end - begin) + units.len());
            b.units.splice(begin..end, units);
            drop(b);
            Ok(same())
        }
        ("reverse", 0) => {
            let mut b = this.borrow_mut();
            b.units.reverse();
            // a surrogate pair stays one character
            let mut i = 0;
            while i + 1 < b.units.len() {
                if is_low(b.units[i]) && is_high(b.units[i + 1]) {
                    b.units.swap(i, i + 1);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            drop(b);
            Ok(same())
        }
        ("setCharAt", 2) => {
            let mut b = this.borrow_mut();
            let i = check_index(int(0), b.units.len())?;
            let Value::Char(c) = args[1] else { unreachable!("cast to char") };
            b.units[i] = c;
            Ok(Value::Null)
        }
        ("setLength", 1) => {
            let n = int(0);
            if n < 0 {
                return Err(Cause::new(SIOOBE, format!("String index out of range: {n}")));
            }
            let mut b = this.borrow_mut();
            b.ensure(n as usize);
            b.units.resize(n as usize, 0);
            Ok(Value::Null)
        }
        ("substring" | "subSequence", 1 | 2) => {
            let b = this.borrow();
            let len = b.units.len();
            let end = if args.len() == 2 { int(1) } else { len as i32 };
            let (begin, end) = check_range(SIOOBE, int(0), end, len)?;
            Ok(Value::str(&String::from_utf16_lossy(&b.units[begin..end])))
        }
        ("compareTo", 1) => match &args[0] {
            Value::Obj(crate::time::Obj::StringBuilder(other)) => {
                let (a, o) = (this.borrow(), other.borrow());
                let differ = a.units.iter().zip(o.units.iter()).find(|(x, y)| x != y);
                Ok(Value::Int(match differ {
                    Some((x, y)) => *x as i32 - *y as i32,
                    None => a.units.len() as i32 - o.units.len() as i32,
                }))
            }
            Value::Null => Err(null_field("another")),
            other => {
                let class = other.class_name();
                Err(Cause::new(
                    "class_cast_exception",
                    format!(
                        "class {class} cannot be cast to class {STRING_BUILDER} ({class} and {STRING_BUILDER} are in module java.base of loader 'bootstrap')"
                    ),
                ))
            }
        },
        // Object.hashCode: the identity hash
        ("hashCode", 0) => Ok(Value::Int(Rc::as_ptr(this) as usize as i32)),
        // IntStream and the regex augmentations are not here yet
        (n, a) => Err(not_supported(n, a)),
    }
}

fn npe_array(name: &str) -> Cause {
    Cause::new("null_pointer_exception", format!("Cannot read the array length because \"{name}\" is null"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn builder(s: &str) -> Rc<RefCell<Builder>> {
        let Ok(Value::Obj(crate::time::Obj::StringBuilder(b))) = construct(&[Value::str(s)]) else { panic!() };
        b
    }

    #[test]
    fn grows_as_the_class_does() {
        let b = builder("");
        assert_eq!(b.borrow().capacity, 16);
        call(&b, "append", &[Value::str("12345678901234567")]).unwrap();
        assert_eq!(b.borrow().capacity, 34);
        let b = builder("abc");
        assert_eq!(b.borrow().capacity, 19);
        call(&b, "append", &[Value::str("12345678901234567")]).unwrap();
        assert_eq!(b.borrow().capacity, 40);
        let b = builder("");
        call(&b, "setLength", &[Value::Int(40)]).unwrap();
        assert_eq!(b.borrow().capacity, 40);
    }

    #[test]
    fn edits_and_their_bounds() {
        let b = builder("abcdef");
        call(&b, "replace", &[Value::Int(1), Value::Int(3), Value::str("XYZW")]).unwrap();
        assert_eq!(b.borrow().text(), "aXYZWdef");
        let b = builder("abc");
        call(&b, "delete", &[Value::Int(1), Value::Int(10)]).unwrap();
        assert_eq!(b.borrow().text(), "a");
        let e = call(&builder("abc"), "insert", &[Value::Int(4), Value::str("x")]).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Range [4, 3) out of bounds for length 3"));
        let e = call(&builder("abc"), "delete", &[Value::Int(4), Value::Int(5)]).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Range [4, 3) out of bounds for length 3"));
        let e = call(&builder("abc"), "codePointBefore", &[Value::Int(0)]).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Index -1 out of bounds for length 3"));
        let e = call(&builder("abc"), "appendCodePoint", &[Value::Int(-1)]).unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Not a valid Unicode code point: 0xFFFFFFFF"));
        let b = builder("abcabc");
        let found = |name: &str, args: &[Value]| match call(&b, name, args) {
            Ok(Value::Int(i)) => i,
            other => panic!("{other:?}"),
        };
        assert_eq!(found("lastIndexOf", &[Value::str("c"), Value::Int(4)]), 2);
        assert_eq!(found("indexOf", &[Value::str(""), Value::Int(10)]), 6);
        assert_eq!(found("lastIndexOf", &[Value::str(""), Value::Int(-3)]), -1);
    }

    #[test]
    fn surrogate_pairs_stay_whole() {
        let b = builder("ab");
        call(&b, "appendCodePoint", &[Value::Int(128512)]).unwrap();
        call(&b, "append", &[Value::str("c")]).unwrap();
        let n = |name: &str, args: &[Value]| match call(&b, name, args) {
            Ok(Value::Int(i)) => i,
            other => panic!("{other:?}"),
        };
        assert_eq!(n("codePointAt", &[Value::Int(2)]), 128512);
        assert_eq!(n("codePointBefore", &[Value::Int(4)]), 128512);
        assert_eq!(n("codePointCount", &[Value::Int(0), Value::Int(5)]), 4);
        assert_eq!(n("offsetByCodePoints", &[Value::Int(0), Value::Int(3)]), 4);
        assert_eq!(n("offsetByCodePoints", &[Value::Int(5), Value::Int(-2)]), 2);
        call(&b, "reverse", &[]).unwrap();
        assert_eq!(b.borrow().units, vec![b'c' as u16, 0xD83D, 0xDE00, b'b' as u16, b'a' as u16]);
    }
}
