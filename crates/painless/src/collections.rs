// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.util.txt
//     (class java.util.Collections)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// java.util.Collections, the static methods Painless allows on it that
// sort, reorder, fill, count and search a list or collection in place.
// Their results are the JDK's as its documentation specifies them:
// sort is List.sort (a stable sort, with a null comparator the natural
// order), reverse, swap, fill and rotate write through List.set (so a
// list being iterated is not marked modified), and max and min keep the
// first of equal elements. JVM artifact: the JDK's RandomAccess and size
// thresholds choose between index and iterator loops with one result.
//
// The methods that return the JDK's immutable or wrapping collections
// (emptyList, singletonList, nCopies, the unmodifiable views, the EMPTY_
// constants, newSetFromMap, asLifoQueue), and binarySearch, addAll,
// shuffle, reverseOrder and the enumerations, are not provided: a script
// naming one fails to compile with a not-supported error.

use crate::augmentation::natural_compare;
use crate::error::Cause;
use crate::interp::Interp;
use crate::lookup::Sig;
use crate::types::{Prim, Ty};
use crate::value::{npe, Value};

pub const COLLECTIONS: &str = "java.util.Collections";

type R<T> = Result<T, Cause>;

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "Collections" | COLLECTIONS => Some(COLLECTIONS),
        _ => None,
    }
}

pub fn static_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    if class != COLLECTIONS {
        return None;
    }
    let list = || Ty::class(crate::types::LIST);
    let coll = || Ty::class(crate::types::COLLECTION);
    let cmp = || Ty::class(crate::lookup::COMPARATOR);
    let int = || Ty::Prim(Prim::Int);
    let boolean = || Ty::Prim(Prim::Boolean);
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    match (name, arity) {
        ("sort", 1) | ("reverse", 1) => s(vec![list()], Ty::Void),
        ("sort", 2) => s(vec![list(), cmp()], Ty::Void),
        ("swap", 3) => s(vec![list(), int(), int()], Ty::Void),
        ("fill", 2) => s(vec![list(), Ty::Def], Ty::Void),
        ("rotate", 2) => s(vec![list(), int()], Ty::Void),
        ("copy", 2) => s(vec![list(), list()], Ty::Void),
        ("frequency", 2) => s(vec![coll(), Ty::Def], int()),
        ("max" | "min", 1) => s(vec![coll()], Ty::Def),
        ("max" | "min", 2) => s(vec![coll(), cmp()], Ty::Def),
        ("disjoint", 2) => s(vec![coll(), coll()], boolean()),
        ("replaceAll", 3) => s(vec![list(), Ty::Def, Ty::Def], boolean()),
        ("indexOfSubList" | "lastIndexOfSubList", 2) => s(vec![list(), list()], int()),
        _ => None,
    }
}

fn index_out_of_bounds(index: i64, len: usize) -> Cause {
    Cause::new("index_out_of_bounds_exception", format!("Index {index} out of bounds for length {len}"))
}

/// Object.equals as the JDK's collections test elements: null equal only
/// to null
fn eq(a: &Value, b: &Value) -> bool {
    if a.is_null() || b.is_null() {
        return a.is_null() && b.is_null();
    }
    a.java_equals(b)
}

impl Interp<'_> {
    /// A list argument's elements, or the NullPointerException of the
    /// first call the JDK makes on it
    fn list_arg(&mut self, v: &Value, call: &str, param: &str) -> R<std::rc::Rc<std::cell::RefCell<Vec<Value>>>> {
        match v {
            Value::List(l) => Ok(l.clone()),
            Value::Null => Err(npe(call, param)),
            other => Err(Cause::new(
                "unsupported_operation_exception",
                format!("Collections over a [{}] are not supported yet", other.class_name()),
            )),
        }
    }

    fn compare(&mut self, cmp: &Value, a: &Value, b: &Value) -> R<i32> {
        if cmp.is_null() {
            return natural_compare(a, b);
        }
        let c = self.call_lambda(cmp, vec![a.clone(), b.clone()])?;
        Ok(crate::augmentation::functional_result(c, Prim::Int)?.as_i32().unwrap_or(0))
    }

    /// A static method of java.util.Collections (arguments cast to its
    /// parameters)
    pub(crate) fn collections_call(&mut self, name: &str, args: Vec<Value>) -> R<Value> {
        match (name, args.len()) {
            ("sort", 1) => {
                self.list_arg(&args[0], "java.util.List.sort(java.util.Comparator)", "list")?;
                self.natural_sort(&args[0])
            }
            ("sort", 2) => {
                self.list_arg(&args[0], "java.util.List.sort(java.util.Comparator)", "list")?;
                if args[1].is_null() {
                    self.natural_sort(&args[0])
                } else {
                    self.call_functional(&args[0], "sort", vec![args[1].clone()])
                }
            }
            ("reverse", 1) => {
                let l = self.list_arg(&args[0], "java.util.List.size()", "list")?;
                l.borrow_mut().reverse();
                Ok(Value::Null)
            }
            ("swap", 3) => {
                let l = self.list_arg(&args[0], "java.util.List.set(int, Object)", "l")?;
                let (i, j) = (args[1].as_i32().unwrap_or(0) as i64, args[2].as_i32().unwrap_or(0) as i64);
                let len = l.borrow().len();
                // l.set(i, l.set(j, l.get(i))): i read first, then j set
                for k in [i, j] {
                    if k < 0 || k as usize >= len {
                        return Err(index_out_of_bounds(k, len));
                    }
                }
                l.borrow_mut().swap(i as usize, j as usize);
                Ok(Value::Null)
            }
            ("fill", 2) => {
                let l = self.list_arg(&args[0], "java.util.List.size()", "list")?;
                for slot in l.borrow_mut().iter_mut() {
                    *slot = args[1].clone();
                }
                Ok(Value::Null)
            }
            ("rotate", 2) => {
                let l = self.list_arg(&args[0], "java.util.List.size()", "list")?;
                let len = l.borrow().len();
                if len > 0 {
                    let d = (args[1].as_i32().unwrap_or(0) as i64).rem_euclid(len as i64) as usize;
                    l.borrow_mut().rotate_right(d);
                }
                Ok(Value::Null)
            }
            ("copy", 2) => {
                let dest = self.list_arg(&args[0], "java.util.List.size()", "dest")?;
                let src = self.list_arg(&args[1], "java.util.List.size()", "src")?;
                let items = src.borrow().clone();
                if items.len() > dest.borrow().len() {
                    return Err(Cause::new("index_out_of_bounds_exception", "Source does not fit in dest"));
                }
                for (slot, v) in dest.borrow_mut().iter_mut().zip(items) {
                    *slot = v;
                }
                Ok(Value::Null)
            }
            ("frequency", 2) => {
                if args[0].is_null() {
                    return Err(npe("java.util.Collection.iterator()", "c"));
                }
                let items = self.iterate(&args[0])?;
                Ok(Value::Int(items.iter().filter(|e| eq(&args[1], e)).count() as i32))
            }
            ("max" | "min", 1 | 2) => {
                if args[0].is_null() {
                    return Err(npe("java.util.Collection.iterator()", "coll"));
                }
                let items = self.iterate(&args[0])?;
                let cmp = args.get(1).cloned().unwrap_or(Value::Null);
                let mut it = items.into_iter();
                let Some(mut candidate) = it.next() else {
                    return Err(Cause::new("no_such_element_exception", ""));
                };
                for next in it {
                    let c = self.compare(&cmp, &next, &candidate)?;
                    if (name == "max" && c > 0) || (name == "min" && c < 0) {
                        candidate = next;
                    }
                }
                Ok(candidate)
            }
            ("disjoint", 2) => {
                if args[0].is_null() || args[1].is_null() {
                    return Err(npe("java.util.Collection.size()", if args[0].is_null() { "c1" } else { "c2" }));
                }
                let a = self.iterate(&args[0])?;
                let b = self.iterate(&args[1])?;
                Ok(Value::Bool(!a.iter().any(|x| b.iter().any(|y| eq(x, y)))))
            }
            ("replaceAll", 3) => {
                let l = self.list_arg(&args[0], "java.util.List.size()", "list")?;
                let mut replaced = false;
                for slot in l.borrow_mut().iter_mut() {
                    if eq(&args[1], slot) {
                        *slot = args[2].clone();
                        replaced = true;
                    }
                }
                Ok(Value::Bool(replaced))
            }
            ("indexOfSubList" | "lastIndexOfSubList", 2) => {
                let source = self.list_arg(&args[0], "java.util.List.size()", "source")?;
                let target = self.list_arg(&args[1], "java.util.List.size()", "target")?;
                let (s, t) = (source.borrow().clone(), target.borrow().clone());
                if t.len() > s.len() {
                    return Ok(Value::Int(-1));
                }
                let at = |i: &usize| t.iter().enumerate().all(|(k, v)| eq(v, &s[i + k]));
                let mut starts = 0..=s.len() - t.len();
                let found = if name == "indexOfSubList" { starts.find(at) } else { starts.rev().find(at) };
                Ok(Value::Int(found.map_or(-1, |i| i as i32)))
            }
            _ => Err(Cause::new(
                "unsupported_operation_exception",
                format!("static method [{COLLECTIONS}, {name}/{}] is not supported yet", args.len()),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures() {
        assert!(static_method(COLLECTIONS, "sort", 1).is_some());
        assert!(static_method(COLLECTIONS, "sort", 2).is_some());
        assert!(static_method(COLLECTIONS, "emptyList", 0).is_none());
        assert!(static_method("java.util.List", "sort", 1).is_none());
        assert_eq!(resolve_class("Collections"), Some(COLLECTIONS));
    }

    #[test]
    fn element_equality() {
        assert!(eq(&Value::Null, &Value::Null));
        assert!(!eq(&Value::Null, &Value::Int(1)));
        assert!(eq(&Value::str("a"), &Value::str("a")));
    }
}
