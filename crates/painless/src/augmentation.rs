// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/:
//   java/org/elasticsearch/painless/api/Augmentation.java (the methods given
//     a lambda: forEach, any, count, each, eachWithIndex, every,
//     findResults, groupBy, sum, removeIf, collect, find, findAll,
//     findResult, split, and their Map forms, replaceAll; each polls for
//     cancellation once per element when a check is installed)
//   resources/org/elasticsearch/painless/java.util.txt (List.sort,
//     Map.forEach, compute, computeIfAbsent, computeIfPresent, merge)
//
// A method call whose arguments hold a lambda runs here, where the
// interpreter can call the lambda back. JVM artifact: the JDK's own
// implementations behind Augmentation's fast paths (ArrayList.removeIf's
// bit set, HashMap.compute's table walk) give the same results as the
// loops here; TimSort is a stable merge sort, as is the one here.
//
// A def lambda (one given to a def call) is linked where the call
// resolves (Def.lookupMethod, LambdaBootstrap): the method's parameter
// must be a functional interface of the lambda's arity, and the lambda's
// def result is converted to the interface method's primitive return
// with the JVM's unboxing (a widening from a smaller primitive's box, a
// ClassCastException from Class.cast otherwise). The messages and the
// java.base frames are the JVM's, as ES 9.6.0's bundled JDK reports them.

use std::cell::RefCell;
use std::rc::Rc;

use crate::error::Cause;
use crate::interp::Interp;
use crate::lookup;
use crate::types::{self, Prim, Ty};
use crate::value::{npe, JMap, Value, View};

type R<T> = Result<T, Cause>;

fn not_supported(recv: &Value, name: &str, arity: usize) -> Cause {
    Cause::new(
        "unsupported_operation_exception",
        format!("dynamic method [{}, {name}/{arity}] is not supported yet", recv.class_name()),
    )
}

/// The ClassCastException of a value cast to a boxed class
pub(crate) fn cast_failure(v: &Value, to: &str) -> Cause {
    let from = v.class_name();
    Cause::new(
        "class_cast_exception",
        format!("class {from} cannot be cast to class {to} ({from} and {to} are in module java.base of loader 'bootstrap')"),
    )
}

/// Class.cast's frame above a failed cast of a lambda's result
const CLASS_CAST: &str = "java.base/java.lang.Class.cast(Class.java:3495)";

/// The frames of ArrayList.sort down to its comparator's first call
/// (TimSort.countRunAndMakeAscending comparing the second element with
/// the first); TimSort.sort calls it from another line from 32 elements
fn first_compare_frames(len: usize) -> Vec<String> {
    let sort_line = if len < 32 { 220 } else { 234 };
    vec![
        "java.base/java.util.TimSort.countRunAndMakeAscending(TimSort.java:355)".to_string(),
        format!("java.base/java.util.TimSort.sort(TimSort.java:{sort_line})"),
        "java.base/java.util.Arrays.sort(Arrays.java:1304)".to_string(),
        "java.base/java.util.ArrayList.sortRange(ArrayList.java:1825)".to_string(),
        "java.base/java.util.ArrayList.sort(ArrayList.java:1818)".to_string(),
    ]
}

/// The frames of ArrayList.sort(null) down to the first compareTo
/// (ComparableTimSort.countRunAndMakeAscending); ComparableTimSort.sort
/// calls it from another line from 32 elements
fn comparable_first_compare_frames(len: usize) -> Vec<String> {
    let sort_line = if len < 32 { 188 } else { 202 };
    vec![
        "java.base/java.util.ComparableTimSort.countRunAndMakeAscending(ComparableTimSort.java:320)".to_string(),
        format!("java.base/java.util.ComparableTimSort.sort(ComparableTimSort.java:{sort_line})"),
        "java.base/java.util.Arrays.sort(Arrays.java:1104)".to_string(),
        "java.base/java.util.Arrays.sort(Arrays.java:1298)".to_string(),
        "java.base/java.util.ArrayList.sortRange(ArrayList.java:1825)".to_string(),
        "java.base/java.util.ArrayList.sort(ArrayList.java:1818)".to_string(),
    ]
}

/// Not Comparable: neither a boxed class or String nor a class whose
/// compareTo the whitelist holds
fn not_comparable(class: &str) -> bool {
    lookup::compare_to_frames(class).is_none() && lookup::instance_method(class, "compareTo", 1).is_none()
}

/// `b.compareTo(a)` as Comparable: a's class's compareTo, the bridge
/// casting its argument to that class
pub(crate) fn natural_compare(b: &Value, a: &Value) -> R<i32> {
    if b.is_null() {
        return Err(npe("java.lang.Comparable.compareTo(Object)", "a[runHi]"));
    }
    let class = b.class_name();
    if not_comparable(&class) {
        return Err(cast_failure(b, "java.lang.Comparable"));
    }
    let frames = lookup::compare_to_frames(&class);
    let bridge = |(simple, line, _, _): (&str, u32, u32, &str)| format!("java.base/java.lang.{simple}.compareTo({simple}.java:{line})");
    if a.is_null() {
        if let Some(f @ (simple, _, typed, param)) = frames {
            let mut e = Cause::new("null_pointer_exception", format!("Cannot read field \"value\" because \"{param}\" is null"));
            e.frames = vec![format!("java.base/java.lang.{simple}.compareTo({simple}.java:{typed})"), bridge(f)];
            return Err(e);
        }
    }
    if a.class_name() != class {
        let mut e = cast_failure(a, &class);
        e.frames = frames.map(bridge).into_iter().collect();
        return Err(e);
    }
    match lookup::call_instance(b, "compareTo", std::slice::from_ref(a)) {
        Some(r) => Ok(r?.as_i32().unwrap_or(0)),
        None => Err(cast_failure(b, "java.lang.Comparable")),
    }
}

/// A lambda's result as the interface method's primitive return: a typed
/// lambda's is one already; a def lambda's def unboxes as the JVM's
/// asType does (its own box, a widening from a smaller primitive's box)
pub(crate) fn functional_result(v: Value, to: Prim) -> R<Value> {
    let (boxed, unboxer) = match to {
        Prim::Boolean => ("java.lang.Boolean", "intValue"),
        Prim::Int => ("java.lang.Integer", "intValue"),
        Prim::Long => ("java.lang.Long", "longValue"),
        _ => ("java.lang.Double", "doubleValue"),
    };
    let converted = match (&v, to) {
        (Value::Bool(_), Prim::Boolean) | (Value::Int(_), Prim::Int) | (Value::Long(_), Prim::Long) | (Value::Double(_), Prim::Double) => Some(v.clone()),
        (Value::Byte(_) | Value::Short(_) | Value::Char(_), Prim::Int) => v.as_i32().map(Value::Int),
        (Value::Byte(_) | Value::Short(_) | Value::Char(_) | Value::Int(_), Prim::Long) => v.as_i64().map(Value::Long),
        (Value::Byte(_) | Value::Short(_) | Value::Char(_) | Value::Int(_) | Value::Long(_) | Value::Float(_), Prim::Double) => {
            v.as_f64().map(Value::Double)
        }
        _ => None,
    };
    if let Some(c) = converted {
        return Ok(c);
    }
    Err(match &v {
        Value::Null => Cause::new(
            "null_pointer_exception",
            format!(
                "Cannot invoke \"java.lang.Number.{unboxer}()\" because the return value of \"sun.invoke.util.ValueConversions.primitiveConversion(sun.invoke.util.Wrapper, Object, boolean)\" is null"
            ),
        ),
        Value::Bool(_) | Value::Byte(_) | Value::Short(_) | Value::Char(_) | Value::Int(_) | Value::Long(_) | Value::Float(_) | Value::Double(_) => {
            Cause::new("class_cast_exception", format!("Cannot cast {} to {boxed}", v.class_name())).with_frames(&[CLASS_CAST])
        }
        other => cast_failure(other, "java.lang.Number"),
    })
}

impl Interp<'_> {
    /// The NullPointerException of a method given a lambda on a null typed
    /// receiver: the first call Augmentation's method (or the JDK's)
    /// makes on it, which differs with a cancellation check installed
    pub(crate) fn functional_null(&self, class: &str, name: &str) -> Cause {
        let check = self.poll.is_some();
        // Augmentation's regex replacements wrap the receiver first
        if matches!(name, "replaceAll" | "replaceFirst") && types::assignable("java.lang.CharSequence", class, &|_| Vec::new()) {
            return npe("java.lang.CharSequence.length()", "wrapped");
        }
        let map = types::assignable(types::MAP, class, &|_| Vec::new());
        let called = if map {
            match name {
                "forEach" => "java.util.Map.forEach(java.util.function.BiConsumer)",
                "each" if !check => "java.util.Map.forEach(java.util.function.BiConsumer)",
                "replaceAll" if !check => "java.util.Map.replaceAll(java.util.function.BiFunction)",
                "each" | "replaceAll" | "collect" | "count" | "every" | "find" | "findAll" | "findResult" | "findResults" | "groupBy" => {
                    "java.util.Map.entrySet()"
                }
                // the JDK's own Map methods: the script's local is not
                // named as the JVM names it
                _ => return npe(&format!("java.util.Map.{name}()"), "value"),
            }
        } else {
            match name {
                "forEach" => "java.lang.Iterable.forEach(java.util.function.Consumer)",
                "each" if !check => "java.lang.Iterable.forEach(java.util.function.Consumer)",
                "each" | "eachWithIndex" | "any" | "every" | "count" | "findResults" | "groupBy" | "sum" => "java.lang.Iterable.iterator()",
                "removeIf" if !check => "java.util.Collection.removeIf(java.util.function.Predicate)",
                "removeIf" | "collect" | "find" | "findAll" | "findResult" | "split" => "java.util.Collection.iterator()",
                "replaceAll" if !check => "java.util.List.replaceAll(java.util.function.UnaryOperator)",
                "replaceAll" => "java.util.List.listIterator()",
                _ => return npe(&format!("Object.{name}()"), "value"),
            }
        };
        npe(called, "receiver")
    }

    /// Def.lookupMethod's linking of the def lambdas given to a call: each
    /// one's parameter must be a functional interface of its arity
    fn link_def_lambdas(&self, recv: &Value, name: &str, args: &[Value]) -> R<()> {
        let Some(sig) = lookup::instance_method(&recv.class_name(), name, args.len()) else {
            return Ok(());
        };
        for (arg, param) in args.iter().zip(&sig.params) {
            let Value::Lambda(l) = arg else { continue };
            if l.interface.is_some() {
                continue;
            }
            let method = match param {
                Ty::Class(c) => lookup::functional_method(c).map(|m| (c.to_string(), m)),
                _ => None,
            };
            let Some((iface, method)) = method else {
                return Err(Cause::new(
                    "illegal_argument_exception",
                    format!("cannot convert function reference [this::lambda$synthetic${}] to a non-functional interface [{}]", l.id, param.canonical()),
                ));
            };
            if method.params.len() != l.arity {
                let arity = method.params.len();
                return Err(Cause::new(
                    "illegal_argument_exception",
                    format!(
                        "function reference [this::lambda$synthetic${}/{}] matching [{iface}, {}/{arity}] not found due to an incorrect number of arguments",
                        l.id,
                        l.captured.len() + arity,
                        method.name
                    ),
                ));
            }
        }
        Ok(())
    }

    /// _pollCancellation, once per element, when a check is installed
    pub(crate) fn poll_element(&mut self) -> R<()> {
        match &mut self.poll {
            Some(p) => p.poll(),
            None => Ok(()),
        }
    }

    /// Predicate.test and BiPredicate.test: the lambda's boolean
    pub(crate) fn test(&mut self, f: &Value, args: Vec<Value>) -> R<bool> {
        let v = self.call_lambda(f, args)?;
        Ok(matches!(functional_result(v, Prim::Boolean)?, Value::Bool(true)))
    }

    /// The elements of a map: its entries in iteration order
    fn entries(m: &Rc<RefCell<JMap>>) -> Vec<(Value, Value)> {
        m.borrow().ordered()
    }

    /// A call of a method given a lambda (`args` holds one)
    pub(crate) fn call_functional(&mut self, recv: &Value, name: &str, args: Vec<Value>) -> R<Value> {
        self.link_def_lambdas(recv, name, &args)?;
        if let Value::Obj(crate::time::Obj::WriteField(f)) = recv {
            if !f.has_method(name, args.len()) {
                return Err(crate::write_field::not_found(f, name, args.len()));
            }
            return self.write_field_functional(f, name, args);
        }
        if let Some(v) = self.stream_virtual(recv, name, &args)? {
            return Ok(v);
        }
        if let (Value::Obj(crate::time::Obj::Iter(i)), "forEachRemaining", [f]) = (recv, name, args.as_slice()) {
            return self.iterator_for_each_remaining(i, f);
        }
        if let Value::Map(m) = recv {
            return self.map_functional(recv, m, name, args);
        }
        // CharSequence's replaceAll and replaceFirst given a Pattern
        if let (Value::Str(_) | Value::Obj(crate::time::Obj::StringBuilder(_)) | Value::Host(_), "replaceAll" | "replaceFirst", [p, f]) =
            (recv, name, args.as_slice())
        {
            if !matches!(recv, Value::Host(_)) || crate::analysis::term_units(recv).is_some() {
                return self.regex_replace(recv, name == "replaceAll", p, f);
            }
        }
        let f = args.last().cloned().unwrap_or(Value::Null);
        Ok(match (name, args.len()) {
            ("removeIf", 1) => Value::Bool(self.remove_if(recv, &f)?),
            ("forEach" | "each", 1) => {
                for t in self.iterate(recv)? {
                    self.call_lambda(&f, vec![t])?;
                    self.poll_element()?;
                }
                if name == "each" { recv.clone() } else { Value::Null }
            }
            ("eachWithIndex", 1) => {
                for (i, t) in self.iterate(recv)?.into_iter().enumerate() {
                    self.call_lambda(&f, vec![t, Value::Int(i as i32)])?;
                    self.poll_element()?;
                }
                recv.clone()
            }
            ("any", 1) => {
                for t in self.iterate(recv)? {
                    if self.test(&f, vec![t])? {
                        return Ok(Value::Bool(true));
                    }
                    self.poll_element()?;
                }
                Value::Bool(false)
            }
            ("every", 1) => {
                for t in self.iterate(recv)? {
                    if !self.test(&f, vec![t])? {
                        return Ok(Value::Bool(false));
                    }
                    self.poll_element()?;
                }
                Value::Bool(true)
            }
            ("count", 1) => {
                let mut count = 0;
                for t in self.iterate(recv)? {
                    if self.test(&f, vec![t])? {
                        count += 1;
                    }
                    self.poll_element()?;
                }
                Value::Int(count)
            }
            ("find", 1) => {
                for t in self.iterate(recv)? {
                    if self.test(&f, vec![t.clone()])? {
                        return Ok(t);
                    }
                    self.poll_element()?;
                }
                Value::Null
            }
            ("findAll", 1) => {
                let mut out = Vec::new();
                for t in self.iterate(recv)? {
                    if self.test(&f, vec![t.clone()])? {
                        out.push(t);
                    }
                    self.poll_element()?;
                }
                Value::list(out)
            }
            ("split", 1) => {
                let (mut matched, mut unmatched) = (Vec::new(), Vec::new());
                for t in self.iterate(recv)? {
                    if self.test(&f, vec![t.clone()])? {
                        matched.push(t);
                    } else {
                        unmatched.push(t);
                    }
                    self.poll_element()?;
                }
                Value::list(vec![Value::list(matched), Value::list(unmatched)])
            }
            ("collect", 1) => {
                let mut out = Vec::new();
                for t in self.iterate(recv)? {
                    out.push(self.call_lambda(&f, vec![t])?);
                    self.poll_element()?;
                }
                Value::list(out)
            }
            ("findResults", 1) => {
                let mut out = Vec::new();
                for t in self.iterate(recv)? {
                    let result = self.call_lambda(&f, vec![t])?;
                    if !result.is_null() {
                        out.push(result);
                    }
                    self.poll_element()?;
                }
                Value::list(out)
            }
            ("findResult", 1 | 2) => {
                for t in self.iterate(recv)? {
                    let result = self.call_lambda(&f, vec![t])?;
                    if !result.is_null() {
                        return Ok(result);
                    }
                    self.poll_element()?;
                }
                // the default result where no call gave one
                if args.len() == 2 { args[0].clone() } else { Value::Null }
            }
            ("collect", 2) => {
                let into = args[0].clone();
                for t in self.iterate(recv)? {
                    let v = self.call_lambda(&f, vec![t])?;
                    Self::add_to(&into, v)?;
                    self.poll_element()?;
                }
                into
            }
            ("groupBy", 1) => {
                let groups = Rc::new(RefCell::new(JMap::linked(Vec::new())));
                for t in self.iterate(recv)? {
                    let key = self.call_lambda(&f, vec![t.clone()])?;
                    let existing = groups.borrow().get(&key).cloned();
                    match existing {
                        Some(Value::List(l)) => l.borrow_mut().push(t),
                        _ => {
                            groups.borrow_mut().put(key, Value::list(vec![t]));
                        }
                    }
                    self.poll_element()?;
                }
                Value::Map(groups)
            }
            ("sum", 1) => {
                let mut sum = 0f64;
                for t in self.iterate(recv)? {
                    let v = self.call_lambda(&f, vec![t])?;
                    sum += functional_result(v, Prim::Double)?.as_f64().unwrap_or(0.0);
                    self.poll_element()?;
                }
                Value::Double(sum)
            }
            ("replaceAll", 1) => match recv {
                Value::List(l) => {
                    let len = l.borrow().len();
                    for i in 0..len {
                        let Some(t) = l.borrow().get(i).cloned() else { break };
                        let replaced = self.call_lambda(&f, vec![t])?;
                        if let Some(slot) = l.borrow_mut().get_mut(i) {
                            *slot = replaced;
                        }
                        self.poll_element()?;
                    }
                    crate::iterator::modified(l);
                    Value::Null
                }
                _ => return Err(not_supported(recv, name, 1)),
            },
            ("sort", 1) => match recv {
                Value::List(l) => {
                    let items = l.borrow().clone();
                    let len = items.len();
                    let mut first = true;
                    let sorted = self.merge_sort(items, &mut |interp: &mut Self, a: &Value, b: &Value| {
                        let c = interp.call_lambda(&f, vec![a.clone(), b.clone()])?;
                        let at_first = std::mem::replace(&mut first, false);
                        match functional_result(c, Prim::Int) {
                            Ok(c) => Ok(c.as_i32().unwrap_or(0)),
                            // the JDK frames are known down to the first
                            // comparison only
                            Err(mut e) if at_first => {
                                e.frames.extend(first_compare_frames(len));
                                Err(e)
                            }
                            Err(e) => Err(e),
                        }
                    })?;
                    *l.borrow_mut() = sorted;
                    crate::iterator::modified(l);
                    Value::Null
                }
                _ => return Err(not_supported(recv, name, 1)),
            },
            _ => return Err(not_supported(recv, name, args.len())),
        })
    }

    /// Collection.removeIf (Augmentation.removeIf): with a cancellation
    /// check, each element tested and removed in turn; without, ArrayList's
    /// own removeIf, which tests every element before it removes any
    fn remove_if(&mut self, recv: &Value, f: &Value) -> R<bool> {
        match recv {
            Value::List(l) => {
                if self.poll.is_some() {
                    let mut removed = false;
                    let mut i = 0;
                    while i < l.borrow().len() {
                        let t = l.borrow()[i].clone();
                        if self.test(f, vec![t])? {
                            l.borrow_mut().remove(i);
                            crate::iterator::modified(l);
                            removed = true;
                        } else {
                            i += 1;
                        }
                        self.poll_element()?;
                    }
                    return Ok(removed);
                }
                let items = l.borrow().clone();
                let mut keep = Vec::with_capacity(items.len());
                for t in &items {
                    keep.push(!self.test(f, vec![t.clone()])?);
                }
                let removed = keep.iter().any(|k| !k);
                if removed {
                    let mut kept = keep.into_iter();
                    l.borrow_mut().retain(|_| kept.next().unwrap_or(true));
                    crate::iterator::modified(l);
                }
                Ok(removed)
            }
            // a map's view removes the entries through its iterator
            Value::View(view, m) => {
                let mut removed = false;
                for (k, v) in Self::entries(m) {
                    let t = match view {
                        View::Keys => k.clone(),
                        View::Values => v,
                        View::Entries => Value::Entry(m.clone(), Box::new(k.clone())),
                    };
                    if self.test(f, vec![t])? {
                        let at = m.borrow().position(&k);
                        if let Some(i) = at {
                            m.borrow_mut().remove(i);
                        }
                        removed = true;
                    }
                    self.poll_element()?;
                }
                Ok(removed)
            }
            other => Err(not_supported(other, "removeIf", 1)),
        }
    }

    /// The Map methods given a lambda
    fn map_functional(&mut self, recv: &Value, m: &Rc<RefCell<JMap>>, name: &str, args: Vec<Value>) -> R<Value> {
        let f = args.last().cloned().unwrap_or(Value::Null);
        Ok(match (name, args.len()) {
            ("forEach" | "each", 1) => {
                for (k, v) in Self::entries(m) {
                    self.call_lambda(&f, vec![k, v])?;
                    self.poll_element()?;
                }
                if name == "each" { recv.clone() } else { Value::Null }
            }
            ("collect", 1) | ("findResults", 1) => {
                let mut out = Vec::new();
                for (k, v) in Self::entries(m) {
                    let result = self.call_lambda(&f, vec![k, v])?;
                    if name == "collect" || !result.is_null() {
                        out.push(result);
                    }
                    self.poll_element()?;
                }
                Value::list(out)
            }
            ("count", 1) => {
                let mut count = 0;
                for (k, v) in Self::entries(m) {
                    if self.test(&f, vec![k, v])? {
                        count += 1;
                    }
                    self.poll_element()?;
                }
                Value::Int(count)
            }
            ("every", 1) => {
                for (k, v) in Self::entries(m) {
                    if !self.test(&f, vec![k, v])? {
                        return Ok(Value::Bool(false));
                    }
                    self.poll_element()?;
                }
                Value::Bool(true)
            }
            ("find", 1) => {
                for (k, v) in Self::entries(m) {
                    if self.test(&f, vec![k.clone(), v])? {
                        return Ok(Value::Entry(m.clone(), Box::new(k)));
                    }
                    self.poll_element()?;
                }
                Value::Null
            }
            ("findAll", 1) => {
                let mut found = Vec::new();
                for (k, v) in Self::entries(m) {
                    if self.test(&f, vec![k.clone(), v.clone()])? {
                        found.push((k, v));
                    }
                    self.poll_element()?;
                }
                Value::linked_map(found)
            }
            ("findResult", 1 | 2) => {
                for (k, v) in Self::entries(m) {
                    let result = self.call_lambda(&f, vec![k, v])?;
                    if !result.is_null() {
                        return Ok(result);
                    }
                    self.poll_element()?;
                }
                if args.len() == 2 { args[0].clone() } else { Value::Null }
            }
            ("collect", 2) => {
                let into = args[0].clone();
                for (k, v) in Self::entries(m) {
                    let r = self.call_lambda(&f, vec![k, v])?;
                    Self::add_to(&into, r)?;
                    self.poll_element()?;
                }
                into
            }
            ("groupBy", 1) => {
                let groups = Rc::new(RefCell::new(JMap::linked(Vec::new())));
                for (k, v) in Self::entries(m) {
                    let key = self.call_lambda(&f, vec![k.clone(), v.clone()])?;
                    let existing = groups.borrow().get(&key).cloned();
                    match existing {
                        Some(Value::Map(g)) => {
                            g.borrow_mut().put(k, v);
                        }
                        _ => {
                            groups.borrow_mut().put(key, Value::linked_map(vec![(k, v)]));
                        }
                    }
                    self.poll_element()?;
                }
                Value::Map(groups)
            }
            ("replaceAll", 1) => {
                for (k, v) in Self::entries(m) {
                    let replaced = self.call_lambda(&f, vec![k.clone(), v])?;
                    let at = m.borrow().position(&k);
                    if let Some(i) = at {
                        m.borrow_mut()[i].1 = replaced;
                    }
                    self.poll_element()?;
                }
                Value::Null
            }
            // HashMap.computeIfAbsent: a value computed for a key with none
            // (or null) is put unless it is null
            ("computeIfAbsent", 2) => {
                let key = args[0].clone();
                let old = m.borrow().get(&key).cloned().unwrap_or(Value::Null);
                if !old.is_null() {
                    return Ok(old);
                }
                let v = self.call_lambda(&f, vec![key.clone()])?;
                if !v.is_null() {
                    m.borrow_mut().put(key, v.clone());
                }
                v
            }
            // HashMap.compute and computeIfPresent: a null result removes
            // the key
            ("compute" | "computeIfPresent", 2) => {
                let key = args[0].clone();
                let old = m.borrow().get(&key).cloned().unwrap_or(Value::Null);
                if name == "computeIfPresent" && old.is_null() {
                    return Ok(Value::Null);
                }
                let v = self.call_lambda(&f, vec![key.clone(), old])?;
                self.store_or_remove(m, key, v.clone());
                v
            }
            // HashMap.merge: the value where the key has none, else the
            // function of the old and the given value; null removes it
            ("merge", 3) => {
                let (key, given) = (args[0].clone(), args[1].clone());
                if given.is_null() {
                    return Err(npe("java.util.Objects.requireNonNull(Object)", "value"));
                }
                let old = m.borrow().get(&key).cloned().unwrap_or(Value::Null);
                let v = if old.is_null() { given } else { self.call_lambda(&f, vec![old, given])? };
                self.store_or_remove(m, key, v.clone());
                v
            }
            _ => return Err(not_supported(recv, name, args.len())),
        })
    }

    /// Collection.add on the collection a collect(Collection, ...) fills
    pub(crate) fn add_to(into: &Value, v: Value) -> R<()> {
        match into {
            Value::List(l) => {
                l.borrow_mut().push(v);
                crate::iterator::modified(l);
                Ok(())
            }
            Value::Null => Err(npe("java.util.Collection.add(Object)", "collection")),
            other => Err(not_supported(other, "add", 1)),
        }
    }

    fn store_or_remove(&mut self, m: &Rc<RefCell<JMap>>, key: Value, v: Value) {
        if v.is_null() {
            let at = m.borrow().position(&key);
            if let Some(i) = at {
                m.borrow_mut().remove(i);
            }
        } else {
            m.borrow_mut().put(key, v);
        }
    }

    /// List.sort(null): ArrayList.sort with the elements' natural order,
    /// each one's compareTo
    pub(crate) fn natural_sort(&mut self, recv: &Value) -> R<Value> {
        let Value::List(l) = recv else { return Ok(Value::Null) };
        let items = l.borrow().clone();
        let len = items.len();
        let mut first = true;
        let sorted = self.merge_sort(items, &mut |_: &mut Self, a: &Value, b: &Value| {
            let at_first = std::mem::replace(&mut first, false);
            natural_compare(a, b).map_err(|mut e| {
                // the JDK frames are known down to the first comparison
                if at_first {
                    e.frames.extend(comparable_first_compare_frames(len));
                }
                e
            })
        })?;
        *l.borrow_mut() = sorted;
        crate::iterator::modified(l);
        Ok(Value::Null)
    }

    /// A stable merge sort (TimSort's order for a consistent comparator),
    /// `cmp(b, a)` deciding for each a before b: the first call compares
    /// the second element with the first, as TimSort's does. Later calls'
    /// pairs and order differ from TimSort's (DIVERGENCES D-0098).
    pub(crate) fn merge_sort(&mut self, items: Vec<Value>, cmp: &mut dyn FnMut(&mut Self, &Value, &Value) -> R<i32>) -> R<Vec<Value>> {
        if items.len() <= 1 {
            return Ok(items);
        }
        let mut right = items;
        let left = right.drain(..right.len().div_ceil(2)).collect::<Vec<_>>();
        let left = self.merge_sort(left, cmp)?;
        let right = self.merge_sort(right, cmp)?;
        let mut out = Vec::with_capacity(left.len() + right.len());
        let (mut l, mut r) = (left.into_iter().peekable(), right.into_iter().peekable());
        while let (Some(a), Some(b)) = (l.peek(), r.peek()) {
            if cmp(self, b, a)? >= 0 {
                out.push(l.next().expect("peeked"));
            } else {
                out.push(r.next().expect("peeked"));
            }
        }
        out.extend(l);
        out.extend(r);
        Ok(out)
    }
}
