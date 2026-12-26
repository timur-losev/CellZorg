// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.util.txt
//     (java.util.Iterator: hasNext, next, remove, forEachRemaining)
//   modules/lang-painless/src/main/java/org/elasticsearch/painless/api/Augmentation.java
//     (forEachRemaining: the iterator's own, given the consumer)
//   modules/lang-painless/src/main/java/org/elasticsearch/painless/Def.java
//     (a for-each loop over a def value walks its Iterable's iterator)
//   server/src/main/java/org/elasticsearch/script/field/SourceMapField.java
//     (iterator: an empty one, a single value's or the list's own)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The iterators a script walks, and how a for-each loop walks the lists
// and map views it is given. The JDK's iterators are fail-fast, and what a
// script sees of that (when a loop whose body changes its list ends, fails
// or goes on, and the frames of each failure) was observed on a live
// Elasticsearch 9.6.0 node; no JDK source was consulted.
//
// An ArrayList's iterator reads the list live: hasNext compares its
// cursor with the list's current size, and next fails with a
// ConcurrentModificationException once the list was changed structurally
// since the iterator was made (or since its own remove): an element added
// or removed, the list cleared, sorted, or its elements replaced (setting
// one element is no such change, nor a removeIf that removes none). The
// lists an iterator walks count those changes here, as the JDK's lists
// count them all. A HashMap's and a LinkedHashMap's views fail the same
// way, but only when an entry remains to be visited; a map counts no
// changes in this port, which compares its size instead, so a body that
// adds one entry and removes another goes on where the JDK fails
// (DIVERGENCES D-0100).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT};
use crate::value::{JMap, Value, View};

pub const ITERATOR: &str = "java.util.Iterator";
/// ArrayList.iterator()
pub const LIST_ITR: &str = "java.util.ArrayList$Itr";
/// Collections.singleton(value).iterator()
pub const SINGLETON_ITR: &str = "java.util.Collections$1";
/// Collections.emptyIterator()
pub const EMPTY_ITR: &str = "java.util.Collections$EmptyIterator";
/// Collections.unmodifiableList(list).iterator()
pub const UNMODIFIABLE_ITR: &str = "java.util.Collections$UnmodifiableCollection$1";

fn jdk(frames: &[&str]) -> Vec<String> {
    frames.iter().map(|f| format!("java.base/java.util.{f}")).collect()
}

fn fail(kind: &str, frames: &[&str]) -> Cause {
    let mut c = Cause::null_reason(kind);
    c.frames = jdk(frames);
    c
}

/// ArrayList$Itr.checkForComodification's failure, from `caller`
fn list_cme(caller: &str) -> Cause {
    fail("concurrent_modification_exception", &["ArrayList$Itr.checkForComodification(ArrayList.java:1104)", caller])
}

/// The failure of next() on a list changed under its iterator
pub fn list_next_cme() -> Cause {
    list_cme("ArrayList$Itr.next(ArrayList.java:1058)")
}

/// Objects.requireNonNull's failure, from `caller`
fn require_non_null(caller: &str) -> Cause {
    fail("null_pointer_exception", &["Objects.requireNonNull(Objects.java:220)", caller])
}

type ListRef = Rc<RefCell<Vec<Value>>>;

thread_local! {
    /// The lists an iterator walks, by address: how many walk each, and
    /// the structural changes made to it since the first began
    static WATCHED: RefCell<HashMap<usize, (usize, u64)>> = RefCell::new(HashMap::new());
}

fn address(l: &ListRef) -> usize {
    Rc::as_ptr(l) as *const () as usize
}

/// A structural change of a list (ArrayList's modCount++): counted while
/// an iterator walks the list
pub fn modified(l: &ListRef) {
    WATCHED.with(|w| {
        if let Some(e) = w.borrow_mut().get_mut(&address(l)) {
            e.1 += 1;
        }
    })
}

fn changes(l: &ListRef) -> u64 {
    WATCHED.with(|w| w.borrow().get(&address(l)).map_or(0, |e| e.1))
}

/// A list an iterator walks, the changes to it counted while it does (the
/// list kept alive, so its address names it alone)
pub struct Watch {
    list: ListRef,
}

impl Watch {
    fn new(list: ListRef) -> Watch {
        WATCHED.with(|w| w.borrow_mut().entry(address(&list)).or_insert((0, 0)).0 += 1);
        Watch { list }
    }

    fn changes(&self) -> u64 {
        changes(&self.list)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let a = address(&self.list);
        WATCHED.with(|w| {
            let mut w = w.borrow_mut();
            if let Some(e) = w.get_mut(&a) {
                e.0 -= 1;
                if e.0 == 0 {
                    w.remove(&a);
                }
            }
        })
    }
}

/// What a list's iterator expects of it: the size and the count of
/// changes it last saw
pub struct Expect {
    watch: Watch,
    len: Cell<usize>,
    changes: Cell<u64>,
}

impl Expect {
    pub(crate) fn new(list: &ListRef) -> Expect {
        let watch = Watch::new(list.clone());
        let changes = watch.changes();
        Expect { len: Cell::new(list.borrow().len()), changes: Cell::new(changes), watch }
    }

    /// checkForComodification: has the list been changed since?
    pub(crate) fn changed(&self) -> bool {
        self.watch.list.borrow().len() != self.len.get() || self.watch.changes() != self.changes.get()
    }

    fn reset(&self) {
        self.len.set(self.watch.list.borrow().len());
        self.changes.set(self.watch.changes());
    }
}

pub enum Source {
    List(Rc<RefCell<Vec<Value>>>),
    Single(Value),
    Empty,
}

/// An iterator: an ArrayList's (its cursor, the element next() returned
/// last, the list's size it last saw), a single value's or an empty one
pub struct Iter {
    source: Source,
    cursor: Cell<usize>,
    last: Cell<Option<usize>>,
    expected: Option<Expect>,
    /// a list's iterator through Collections.unmodifiableList, whose
    /// remove fails
    read_only: bool,
}

impl std::fmt::Debug for Iter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Iter({})", self.class_name())
    }
}

impl Iter {
    pub fn new(source: Source) -> Rc<Iter> {
        let expected = match &source {
            Source::List(l) => Some(Expect::new(l)),
            _ => None,
        };
        Rc::new(Iter { source, cursor: Cell::new(0), last: Cell::new(None), expected, read_only: false })
    }

    pub fn value(source: Source) -> Value {
        Value::Obj(crate::time::Obj::Iter(Iter::new(source)))
    }

    /// An iterator that cannot change its list (a list's through
    /// Collections.unmodifiableList; the others cannot change theirs)
    pub fn read_only_value(source: Source) -> Value {
        let mut iter = Iter::new(source);
        Rc::get_mut(&mut iter).expect("a new iterator").read_only = true;
        Value::Obj(crate::time::Obj::Iter(iter))
    }

    fn changed(&self) -> bool {
        self.expected.as_ref().is_some_and(Expect::changed)
    }

    pub fn class_name(&self) -> &'static str {
        match self.source {
            Source::List(_) if self.read_only => UNMODIFIABLE_ITR,
            Source::List(_) => LIST_ITR,
            Source::Single(_) => SINGLETON_ITR,
            Source::Empty => EMPTY_ITR,
        }
    }

    pub fn has_next(&self) -> bool {
        match &self.source {
            Source::List(l) => self.cursor.get() != l.borrow().len(),
            Source::Single(_) => self.cursor.get() == 0,
            Source::Empty => false,
        }
    }

    pub fn next(&self) -> Result<Value, Cause> {
        match &self.source {
            Source::List(l) => {
                if self.changed() {
                    return Err(list_next_cme());
                }
                let list = l.borrow();
                let i = self.cursor.get();
                let Some(v) = list.get(i).cloned() else {
                    return Err(fail("no_such_element_exception", &["ArrayList$Itr.next(ArrayList.java:1061)"]));
                };
                self.cursor.set(i + 1);
                self.last.set(Some(i));
                Ok(v)
            }
            Source::Single(v) => {
                if self.cursor.get() != 0 {
                    return Err(fail("no_such_element_exception", &["Collections$1.next(Collections.java:5153)"]));
                }
                self.cursor.set(1);
                Ok(v.clone())
            }
            Source::Empty => Err(fail("no_such_element_exception", &["Collections$EmptyIterator.next(Collections.java:4642)"])),
        }
    }

    pub fn remove(&self) -> Result<(), Cause> {
        match &self.source {
            Source::List(_) if self.read_only => {
                Err(fail("unsupported_operation_exception", &["Collections$UnmodifiableCollection$1.remove(Collections.java:1084)"]))
            }
            Source::List(l) => {
                let Some(last) = self.last.get() else {
                    return Err(fail("illegal_state_exception", &["ArrayList$Itr.remove(ArrayList.java:1071)"]));
                };
                if self.changed() {
                    return Err(list_cme("ArrayList$Itr.remove(ArrayList.java:1072)"));
                }
                l.borrow_mut().remove(last);
                // the list's change, which its other iterators see
                modified(l);
                self.cursor.set(last);
                self.last.set(None);
                if let Some(e) = &self.expected {
                    e.reset();
                }
                Ok(())
            }
            Source::Single(_) => Err(fail("unsupported_operation_exception", &["Collections$1.remove(Collections.java:5156)"])),
            Source::Empty => Err(fail("illegal_state_exception", &["Collections$EmptyIterator.remove(Collections.java:4643)"])),
        }
    }
}

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "Iterator" | ITERATOR => Some(ITERATOR),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    Some(match class {
        ITERATOR => &[ITERATOR, OBJECT],
        LIST_ITR => &[LIST_ITR, ITERATOR, OBJECT],
        SINGLETON_ITR => &[SINGLETON_ITR, ITERATOR, OBJECT],
        EMPTY_ITR => &[EMPTY_ITR, ITERATOR, OBJECT],
        UNMODIFIABLE_ITR => &[UNMODIFIABLE_ITR, ITERATOR, OBJECT],
        _ => return None,
    })
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    match (class, name, arity) {
        (ITERATOR, "hasNext", 0) => s(vec![], Ty::Prim(Prim::Boolean)),
        (ITERATOR, "next", 0) => s(vec![], Ty::Def),
        (ITERATOR, "remove", 0) => s(vec![], Ty::Void),
        (ITERATOR, "forEachRemaining", 1) => s(vec![Ty::class(crate::lookup::CONSUMER)], Ty::Void),
        (crate::types::LIST, "iterator", 0) => s(vec![], Ty::class(ITERATOR)),
        _ => None,
    }
}

pub fn call(this: &Rc<Iter>, name: &str, args: &[Value]) -> Result<Value, Cause> {
    Ok(match (name, args.len()) {
        ("hasNext", 0) => Value::Bool(this.has_next()),
        ("next", 0) => this.next()?,
        ("remove", 0) => {
            this.remove()?;
            Value::Null
        }
        ("hashCode", 0) => Value::Int(Rc::as_ptr(this) as usize as i32),
        // a null consumer (a lambda's goes through the interpreter)
        ("forEachRemaining", 1) if args[0].is_null() => {
            return Err(require_non_null(match this.source {
                Source::List(_) => "ArrayList$Itr.forEachRemaining(ArrayList.java:1086)",
                Source::Single(_) => "Collections$1.forEachRemaining(Collections.java:5160)",
                Source::Empty => "Collections$EmptyIterator.forEachRemaining(Collections.java:4646)",
            }))
        }
        (n, a) => {
            return Err(Cause::new(
                "unsupported_operation_exception",
                format!("the method [{}, {n}/{a}] is not supported yet", this.class_name()),
            ))
        }
    })
}

/// How a for-each loop walks its value: a list and a map's view live, as
/// their iterators do; anything else through the elements it has when the
/// loop starts
pub enum Walk {
    Items(std::vec::IntoIter<Value>),
    List { list: Rc<RefCell<Vec<Value>>>, cursor: usize, expected: Expect },
    View { view: View, map: Rc<RefCell<JMap>>, keys: std::vec::IntoIter<Value>, expected: usize },
    /// an array: its length fixed, its elements read live
    Array { array: Rc<RefCell<Vec<Value>>>, cursor: usize },
    /// a write field's docs(): its list's iterator, each element a
    /// NestedDocument (`index` of them so far)
    Docs { parent: Rc<crate::write_field::WriteField>, list: Rc<RefCell<Vec<Value>>>, cursor: usize, expected: Expect, index: usize },
}

impl Walk {
    pub fn list(list: Rc<RefCell<Vec<Value>>>) -> Walk {
        let expected = Expect::new(&list);
        Walk::List { list, cursor: 0, expected }
    }

    pub fn docs(parent: Rc<crate::write_field::WriteField>, list: Rc<RefCell<Vec<Value>>>) -> Walk {
        let expected = Expect::new(&list);
        Walk::Docs { parent, list, cursor: 0, expected, index: 0 }
    }

    pub fn view(view: View, map: Rc<RefCell<JMap>>) -> Walk {
        let (keys, expected) = {
            let m = map.borrow();
            (m.iteration_order().into_iter().map(|i| m[i].0.clone()).collect::<Vec<_>>(), m.len())
        };
        Walk::View { view, map, keys: keys.into_iter(), expected }
    }

    /// The next element, None once hasNext is false
    pub fn step(&mut self) -> Result<Option<Value>, Cause> {
        match self {
            Walk::Items(items) => Ok(items.next()),
            Walk::Array { array, cursor } => {
                let v = array.borrow().get(*cursor).cloned();
                *cursor += 1;
                Ok(v)
            }
            Walk::Docs { parent, list, cursor, expected, index } => {
                if *cursor == list.borrow().len() {
                    return Ok(None);
                }
                if expected.changed() {
                    return Err(crate::write_field::docs_cme());
                }
                let v = list.borrow().get(*cursor).cloned().unwrap_or(Value::Null);
                *cursor += 1;
                let doc = crate::write_field::docs_element(parent, v, *index)?;
                *index += 1;
                Ok(Some(doc))
            }
            Walk::List { list, cursor, expected } => {
                if *cursor == list.borrow().len() {
                    return Ok(None);
                }
                if expected.changed() {
                    return Err(list_next_cme());
                }
                let v = list.borrow().get(*cursor).cloned();
                *cursor += 1;
                Ok(v)
            }
            Walk::View { view, map, keys, expected } => {
                let Some(key) = keys.next() else { return Ok(None) };
                let m = map.borrow();
                if m.len() != *expected {
                    let frames: &[&str] = match (m.hashed, *view) {
                        (true, View::Keys) => &["HashMap$HashIterator.nextNode(HashMap.java:1631)", "HashMap$KeyIterator.next(HashMap.java:1654)"],
                        (true, View::Values) => &["HashMap$HashIterator.nextNode(HashMap.java:1631)", "HashMap$ValueIterator.next(HashMap.java:1659)"],
                        (true, View::Entries) => &[
                            "HashMap$HashIterator.nextNode(HashMap.java:1631)",
                            "HashMap$EntryIterator.next(HashMap.java:1664)",
                            "HashMap$EntryIterator.next(HashMap.java:1662)",
                        ],
                        (false, View::Keys) => &[
                            "LinkedHashMap$LinkedHashIterator.nextNode(LinkedHashMap.java:1024)",
                            "LinkedHashMap$LinkedKeyIterator.next(LinkedHashMap.java:1047)",
                        ],
                        (false, View::Values) => &[
                            "LinkedHashMap$LinkedHashIterator.nextNode(LinkedHashMap.java:1024)",
                            "LinkedHashMap$LinkedValueIterator.next(LinkedHashMap.java:1053)",
                        ],
                        (false, View::Entries) => &[
                            "LinkedHashMap$LinkedHashIterator.nextNode(LinkedHashMap.java:1024)",
                            "LinkedHashMap$LinkedEntryIterator.next(LinkedHashMap.java:1059)",
                            "LinkedHashMap$LinkedEntryIterator.next(LinkedHashMap.java:1056)",
                        ],
                    };
                    return Err(fail("concurrent_modification_exception", frames));
                }
                // the entry's node: its value as it is now
                Ok(Some(match view {
                    View::Keys => key,
                    View::Values => m.get(&key).cloned().unwrap_or(Value::Null),
                    View::Entries => {
                        drop(m);
                        Value::Entry(map.clone(), Box::new(key))
                    }
                }))
            }
        }
    }
}

impl crate::interp::Interp<'_> {
    /// Iterator.forEachRemaining: the consumer given each element left
    pub(crate) fn iterator_for_each_remaining(&mut self, this: &Rc<Iter>, f: &Value) -> Result<Value, Cause> {
        match &this.source {
            Source::List(l) => {
                if f.is_null() {
                    return Err(require_non_null("ArrayList$Itr.forEachRemaining(ArrayList.java:1086)"));
                }
                // the size it starts with bounds the walk, which stops at
                // the first change and then fails
                let size = l.borrow().len();
                let mut i = this.cursor.get();
                if i < size {
                    while i < size && !this.changed() {
                        let Some(v) = l.borrow().get(i).cloned() else { break };
                        self.call_lambda(f, vec![v])?;
                        i += 1;
                    }
                    this.cursor.set(i);
                    this.last.set(i.checked_sub(1));
                    if this.changed() {
                        return Err(list_cme("ArrayList$Itr.forEachRemaining(ArrayList.java:1098)"));
                    }
                }
            }
            Source::Single(v) => {
                if f.is_null() {
                    return Err(require_non_null("Collections$1.forEachRemaining(Collections.java:5160)"));
                }
                if this.cursor.get() == 0 {
                    this.cursor.set(1);
                    self.call_lambda(f, vec![v.clone()])?;
                }
            }
            Source::Empty => {
                if f.is_null() {
                    return Err(require_non_null("Collections$EmptyIterator.forEachRemaining(Collections.java:4646)"));
                }
            }
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_iterator_reads_live_and_fails_fast() {
        let l = Rc::new(RefCell::new(vec![Value::Int(1), Value::Int(2), Value::Int(3)]));
        let it = Iter::new(Source::List(l.clone()));
        assert_eq!(it.next().unwrap().as_i32(), Some(1));
        l.borrow_mut()[1] = Value::Int(9);
        assert_eq!(it.next().unwrap().as_i32(), Some(9));
        it.remove().unwrap();
        assert!(it.remove().unwrap_err().kind == "illegal_state_exception");
        assert_eq!(l.borrow().len(), 2);
        l.borrow_mut().push(Value::Int(4));
        assert_eq!(it.next().unwrap_err().kind, "concurrent_modification_exception");
    }

    #[test]
    fn a_loop_ends_where_the_list_ends_before_it_checks() {
        // removing an element on the second to last step ends the walk
        let l = Rc::new(RefCell::new(vec![Value::Int(1), Value::Int(2), Value::Int(3)]));
        let mut w = Walk::list(l.clone());
        assert!(w.step().unwrap().is_some());
        assert!(w.step().unwrap().is_some());
        l.borrow_mut().remove(0);
        assert!(w.step().unwrap().is_none());
        let mut w = Walk::list(l.clone());
        assert!(w.step().unwrap().is_some());
        l.borrow_mut().push(Value::Int(5));
        assert_eq!(w.step().unwrap_err().frames[1], "java.base/java.util.ArrayList$Itr.next(ArrayList.java:1058)");
    }

    #[test]
    fn a_change_that_keeps_the_size_is_counted_while_walked() {
        let l = Rc::new(RefCell::new(vec![Value::Int(1), Value::Int(2), Value::Int(3)]));
        modified(&l);
        WATCHED.with(|w| assert!(w.borrow().is_empty()));
        let mut w = Walk::list(l.clone());
        assert!(w.step().unwrap().is_some());
        l.borrow_mut().reverse();
        modified(&l);
        assert!(w.step().is_err());
        drop(w);
        WATCHED.with(|w| assert!(w.borrow().is_empty()));
    }

    #[test]
    fn single_and_empty_iterators() {
        let it = Iter::new(Source::Single(Value::Int(7)));
        assert!(it.has_next());
        assert_eq!(it.next().unwrap().as_i32(), Some(7));
        assert!(!it.has_next());
        assert_eq!(it.next().unwrap_err().kind, "no_such_element_exception");
        assert_eq!(it.remove().unwrap_err().kind, "unsupported_operation_exception");
        let it = Iter::new(Source::Empty);
        assert_eq!(it.remove().unwrap_err().kind, "illegal_state_exception");
    }
}
