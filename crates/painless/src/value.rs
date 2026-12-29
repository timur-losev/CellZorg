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
// and the JDK classes the core whitelist exposes, as their contract shows
// through a script: java.util.HashMap (iteration in table order: the
// hash spread, the 16-bucket start, doubling past 0.75 and never
// shrinking), LinkedHashMap (insertion order), their keySet, values and
// entrySet views and entries, and the hashCode of the boxed values,
// strings, lists and maps.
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

/// A java.util.HashMap (`hashed`) or LinkedHashMap of values: its entries
/// in insertion order, which a LinkedHashMap iterates in and a HashMap
/// reorders by its table (`iteration_order`). JVM artifact: the table
/// itself; only its length matters to the order, and it follows from how
/// the map was built and how large it grew (it never shrinks).
#[derive(Clone)]
pub struct JMap {
    entries: Vec<(Value, Value)>,
    pub hashed: bool,
    /// the table's length (0 before the first insertion)
    capacity: usize,
    /// before the first insertion: the length the table will be
    /// allocated with (0 for the default, 16)
    initial: usize,
}

/// HashMap.tableSizeFor: the least power of two not below `n`
fn table_size_for(n: usize) -> usize {
    n.max(1).next_power_of_two()
}

/// putMapEntries' size for `n` entries: tableSizeFor(ceil(n / 0.75))
fn presize(n: usize) -> usize {
    table_size_for((n * 4).div_ceil(3))
}

impl JMap {
    /// `new HashMap<>()` then each entry put in this order
    pub fn hash(entries: Vec<(Value, Value)>) -> JMap {
        let mut m = JMap { entries: Vec::with_capacity(entries.len()), hashed: true, capacity: 0, initial: 0 };
        for (k, v) in entries {
            m.put(k, v);
        }
        m
    }

    /// `new HashMap<>(initialCapacity)`, empty: its table allocated at
    /// tableSizeFor(initialCapacity) on the first put
    pub fn hash_with_capacity(initial_capacity: usize) -> JMap {
        JMap { entries: Vec::new(), hashed: true, capacity: 0, initial: table_size_for(initial_capacity) }
    }

    /// `new LinkedHashMap<>()` then each entry put in this order
    pub fn linked(entries: Vec<(Value, Value)>) -> JMap {
        JMap { hashed: false, ..JMap::hash(entries) }
    }

    /// `new HashMap<>(other)` (or LinkedHashMap): the table sized for the
    /// other's entries, which are put in its iteration order
    pub fn copy_of(other: &JMap, hashed: bool) -> JMap {
        let mut m = JMap { entries: Vec::with_capacity(other.len()), hashed, capacity: 0, initial: 0 };
        m.put_all(&other.ordered());
        m
    }

    /// Map.putAll (HashMap.putMapEntries): an unallocated table is sized
    /// for the entries, an allocated one grown until they fit under its
    /// threshold; then each is put
    pub fn put_all(&mut self, entries: &[(Value, Value)]) {
        let s = entries.len();
        if s > 0 {
            if self.capacity == 0 {
                self.initial = self.initial.max(presize(s));
            } else {
                while s * 4 > self.capacity * 3 {
                    self.capacity *= 2;
                }
            }
        }
        for (k, v) in entries {
            self.put(k.clone(), v.clone());
        }
    }

    pub fn position(&self, key: &Value) -> Option<usize> {
        self.entries.iter().position(|(k, _)| k.java_equals(key))
    }

    pub fn get(&self, key: &Value) -> Option<&Value> {
        self.position(key).map(|i| &self.entries[i].1)
    }

    /// Map.put: the previous value (null when there was none)
    pub fn put(&mut self, key: Value, value: Value) -> Value {
        match self.position(&key) {
            Some(i) => std::mem::replace(&mut self.entries[i].1, value),
            None => {
                self.entries.push((key, value));
                self.grow();
                Value::Null
            }
        }
    }

    /// HashMap.resize as putVal calls it: the table allocated at the
    /// first insertion, doubled each time the size passes three quarters
    /// of it
    fn grow(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        if self.capacity == 0 {
            self.capacity = if self.initial == 0 { 16 } else { self.initial };
        }
        while self.entries.len() * 4 > self.capacity * 3 {
            self.capacity *= 2;
        }
    }

    /// The entry positions in the order the map iterates them: a
    /// HashMap's by bucket (hashCode spread by its high half, masked by
    /// the table length), each bucket's in insertion order.
    pub fn iteration_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.entries.len()).collect();
        if self.hashed {
            let mask = self.table_length() - 1;
            let bucket = |k: &Value| {
                let h = k.java_hash_code() as u32;
                (h ^ (h >> 16)) as usize & mask
            };
            let buckets: Vec<usize> = self.entries.iter().map(|(k, _)| bucket(k)).collect();
            order.sort_by_key(|&i| (buckets[i], i));
        }
        order
    }

    /// A HashMap's table length, once raw insertions are counted (the
    /// one it has, else the one its first insertion allocates)
    pub fn table_length(&self) -> usize {
        let mut capacity = match (self.capacity, self.initial) {
            (0, 0) => 16,
            (0, initial) => initial,
            (capacity, _) => capacity,
        };
        while self.entries.len() * 4 > capacity * 3 {
            capacity *= 2;
        }
        capacity
    }

    /// the entries, in iteration order
    pub fn ordered(&self) -> Vec<(Value, Value)> {
        self.iteration_order().into_iter().map(|i| self.entries[i].clone()).collect()
    }
}

/// Raw access to the entries in insertion order. An insertion through it
/// grows the table when the map is next borrowed mutably or ordered.
impl std::ops::Deref for JMap {
    type Target = Vec<(Value, Value)>;

    fn deref(&self) -> &Vec<(Value, Value)> {
        &self.entries
    }
}

impl std::ops::DerefMut for JMap {
    fn deref_mut(&mut self) -> &mut Vec<(Value, Value)> {
        self.grow();
        &mut self.entries
    }
}

/// Which view of a map a value is
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    /// keySet()
    Keys,
    /// values()
    Values,
    /// entrySet()
    Entries,
}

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
    /// java.util.HashMap or LinkedHashMap
    Map(Rc<RefCell<JMap>>),
    /// a live view of a map: its keySet, values or entrySet
    View(View, Rc<RefCell<JMap>>),
    /// a map's entry (Map.Entry), by its key: its value read and written
    /// through the map
    Entry(Rc<RefCell<JMap>>, Box<Value>),
    /// an array of a primitive (double[] and the like), its elements of
    /// that primitive
    PrimArray(Prim, Rc<RefCell<Vec<Value>>>),
    /// a one-dimensional array of a class (String[] and the like): the
    /// class's canonical name, and its elements (null or of the class)
    RefArray(Rc<str>, Rc<RefCell<Vec<Value>>>),
    Host(Rc<dyn HostObject>),
    /// a value of a java.time class (a ZonedDateTime) or a constant
    /// (ChronoField.YEAR, Locale.ENGLISH)
    Obj(crate::time::Obj),
    /// a lambda: its synthetic function and the values it captured
    Lambda(Rc<Lambda>),
}

/// A lambda's value (LambdaBootstrap's functional object): the synthetic
/// function the compiler made of its body, the values of the variables it
/// captured, its number of parameters, and its interface (None for a def
/// lambda, which takes the one of the method it is given to)
#[derive(Debug)]
pub struct Lambda {
    /// N of lambda$synthetic$N
    pub id: usize,
    pub function: usize,
    pub captured: Vec<Value>,
    pub arity: usize,
    pub interface: Option<String>,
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

    /// a HashMap
    pub fn map(entries: Vec<(Value, Value)>) -> Value {
        Value::Map(Rc::new(RefCell::new(JMap::hash(entries))))
    }

    /// a LinkedHashMap
    pub fn linked_map(entries: Vec<(Value, Value)>) -> Value {
        Value::Map(Rc::new(RefCell::new(JMap::linked(entries))))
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
            Value::Map(m) => if m.borrow().hashed { types::HASH_MAP } else { types::LINKED_HASH_MAP }.into(),
            Value::View(view, m) => {
                let hashed = m.borrow().hashed;
                match (view, hashed) {
                    (View::Keys, true) => types::HASH_MAP_KEY_SET,
                    (View::Keys, false) => types::LINKED_KEY_SET,
                    (View::Values, true) => types::HASH_MAP_VALUES,
                    (View::Values, false) => types::LINKED_VALUES,
                    (View::Entries, true) => types::HASH_MAP_ENTRY_SET,
                    (View::Entries, false) => types::LINKED_ENTRY_SET,
                }
                .into()
            }
            Value::Entry(m, _) => if m.borrow().hashed { types::HASH_MAP_NODE } else { types::LINKED_HASH_MAP_ENTRY }.into(),
            Value::PrimArray(p, _) => format!("{}[]", p.name()),
            Value::RefArray(c, _) => format!("{c}[]"),
            Value::Host(h) => h.class_name(),
            Value::Obj(o) => crate::time::class_name(o).into(),
            // the interface it implements (LambdaMetafactory's hidden
            // class has no name to reproduce)
            Value::Lambda(l) => l.interface.clone().unwrap_or_else(|| types::OBJECT.to_string()),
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
            // arrays are covariant: a String[] is an Object[]
            Value::RefArray(c, _) => {
                class == types::OBJECT
                    || class.strip_suffix("[]").is_some_and(|to| types::supertypes(c).contains(&to) || to == types::OBJECT)
            }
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
            // AbstractMap.toString, in iteration order
            Value::Map(m) => format!(
                "{{{}}}",
                m.borrow().ordered().iter().map(|(k, v)| format!("{}={}", k.to_java_string(), v.to_java_string())).collect::<Vec<_>>().join(", ")
            ),
            // AbstractCollection.toString
            Value::View(..) => format!("[{}]", self.view_items().iter().map(Value::to_java_string).collect::<Vec<_>>().join(", ")),
            // HashMap.Node.toString
            Value::Entry(m, k) => format!("{}={}", k.to_java_string(), m.borrow().get(k).cloned().unwrap_or(Value::Null).to_java_string()),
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
            Value::RefArray(c, items) => format!("[L{c};@{:x}", Rc::as_ptr(items) as usize as u32),
            Value::Host(h) => h.to_java_string(),
            Value::Obj(o) => crate::time::to_java_string(o),
            // Object.toString of the hidden class: its address here
            Value::Lambda(l) => format!("{}$$Lambda@{:x}", self.class_name(), Rc::as_ptr(l) as usize as u32),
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
            // AbstractSet.equals: the same size, and each element of one
            // held by the other; a values view compares by identity
            (Value::View(va, a), Value::View(vb, b)) if *va == View::Values || *vb == View::Values => va == vb && Rc::ptr_eq(a, b),
            (Value::View(..), Value::View(..)) => {
                let (mine, theirs) = (self.view_items(), other.view_items());
                mine.len() == theirs.len() && mine.iter().all(|x| theirs.iter().any(|y| x.java_equals(y)))
            }
            // Map.Entry.equals: the keys and the values equal
            (Value::Entry(..), Value::Entry(..)) => {
                let (ka, va) = self.entry_pair();
                let (kb, vb) = other.entry_pair();
                ka.java_equals(&kb) && va.java_equals(&vb)
            }
            // an array's equals is identity
            (Value::PrimArray(_, a), Value::PrimArray(_, b)) | (Value::RefArray(_, a), Value::RefArray(_, b)) => Rc::ptr_eq(a, b),
            // ZonedDateTime.equals: the local date-time, offset and zone;
            // a constant equals itself alone
            (Value::Obj(a), Value::Obj(b)) => a == b,
            _ => false,
        }
    }

    /// the == of two references
    pub fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::List(a), Value::List(b)) => Rc::ptr_eq(a, b),
            (Value::Map(a), Value::Map(b)) => Rc::ptr_eq(a, b),
            // the map hands out one view of each kind
            (Value::View(va, a), Value::View(vb, b)) => va == vb && Rc::ptr_eq(a, b),
            (Value::Entry(a, ka), Value::Entry(b, kb)) => Rc::ptr_eq(a, b) && ka.java_equals(kb),
            (Value::PrimArray(_, a), Value::PrimArray(_, b)) | (Value::RefArray(_, a), Value::RefArray(_, b)) => Rc::ptr_eq(a, b),
            (Value::Host(a), Value::Host(b)) => Rc::ptr_eq(a, b),
            (Value::Obj(crate::time::Obj::Zoned(a)), Value::Obj(crate::time::Obj::Zoned(b))) => Rc::ptr_eq(a, b),
            (Value::Obj(a), Value::Obj(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => Arc::ptr_eq(a, b) || a == b,
            (Value::Null, Value::Null) => true,
            (a, b) => a.prim().is_some() && a.java_equals(b),
        }
    }
}

impl Value {
    /// the elements a map view iterates, in the map's order
    pub fn view_items(&self) -> Vec<Value> {
        let Value::View(view, m) = self else { return Vec::new() };
        let map = m.borrow();
        map.iteration_order()
            .into_iter()
            .map(|i| match view {
                View::Keys => map[i].0.clone(),
                View::Values => map[i].1.clone(),
                View::Entries => Value::Entry(m.clone(), Box::new(map[i].0.clone())),
            })
            .collect()
    }

    /// an entry's key and its current value
    pub fn entry_pair(&self) -> (Value, Value) {
        match self {
            Value::Entry(m, k) => ((**k).clone(), m.borrow().get(k).cloned().unwrap_or(Value::Null)),
            _ => (Value::Null, Value::Null),
        }
    }

    /// Object.hashCode for the values whose hash is part of their
    /// contract; an identity hash (a host object, an array) has none to
    /// reproduce and counts as 0
    pub fn java_hash_code(&self) -> i32 {
        match self {
            Value::Null => 0,
            Value::Bool(b) => {
                if *b {
                    1231
                } else {
                    1237
                }
            }
            Value::Byte(b) => *b as i32,
            Value::Short(s) => *s as i32,
            Value::Char(c) => *c as i32,
            Value::Int(i) => *i,
            Value::Long(l) => (*l ^ ((*l as u64) >> 32) as i64) as i32,
            Value::Float(f) => canonical_f32(*f) as i32,
            Value::Double(d) => {
                let bits = canonical_f64(*d);
                (bits ^ (bits >> 32)) as i32
            }
            Value::Str(s) => s.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32)),
            // List.hashCode
            Value::List(l) => l.borrow().iter().fold(1i32, |h, v| h.wrapping_mul(31).wrapping_add(v.java_hash_code())),
            // Map.hashCode: the sum of the entries' key ^ value
            Value::Map(m) => m.borrow().iter().fold(0i32, |h, (k, v)| h.wrapping_add(k.java_hash_code() ^ v.java_hash_code())),
            // AbstractSet.hashCode: the sum of the elements'
            Value::View(View::Keys | View::Entries, _) => self.view_items().iter().fold(0i32, |h, v| h.wrapping_add(v.java_hash_code())),
            Value::Entry(..) => {
                let (k, v) = self.entry_pair();
                k.java_hash_code() ^ v.java_hash_code()
            }
            Value::Obj(crate::time::Obj::StringBuilder(b)) => Rc::as_ptr(b) as usize as i32,
            Value::Obj(crate::time::Obj::Ip(a)) => Rc::as_ptr(a) as usize as i32,
            Value::Obj(crate::time::Obj::Exception(e)) => Rc::as_ptr(e) as usize as i32,
            Value::Obj(crate::time::Obj::Stream(s)) => s.hash_code(),
            Value::Obj(crate::time::Obj::Pattern(p) | crate::time::Obj::PatternPredicate(p)) => p.id() as i32,
            Value::Obj(crate::time::Obj::Matcher(m)) => Rc::as_ptr(m) as usize as i32,
            Value::Obj(crate::time::Obj::GeoPoint(p)) => p.java_hash_code(),
            Value::Obj(crate::time::Obj::GeoBox(b)) => b.java_hash_code(),
            Value::Obj(crate::time::Obj::ByteBuffer(b)) => b.java_hash_code(),
            Value::Obj(crate::time::Obj::BigInteger(v)) => v.hash_code(),
            Value::Obj(crate::time::Obj::BigDecimal(v)) => v.hash_code(),
            Value::Obj(crate::time::Obj::MathContext(c)) => c.hash_code(),
            Value::Obj(crate::time::Obj::RoundingMode(m)) => crate::math::mode_hash(*m),
            // Instant.hashCode
            Value::Obj(crate::time::Obj::Instant(seconds, nanos)) => {
                ((*seconds ^ ((*seconds as u64) >> 32) as i64) as i32).wrapping_add(51i32.wrapping_mul(*nanos as i32))
            }
            // (ZonedDateTime.hashCode and an enum's identity hash are
            // not reproduced)
            Value::View(View::Values, _) | Value::PrimArray(..) | Value::RefArray(..) | Value::Host(_) | Value::Obj(_) | Value::Lambda(_) => 0,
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
            // Def.defToStringImplicit and defToStringExplicit: castException
            // naming the value's unboxed type
            if c == types::STRING {
                return Err(class_cast(format!(
                    "cannot {}cast def [{}] to {}",
                    if explicit { "explicitly " } else { "implicitly " },
                    v.unboxed_name(),
                    c
                )));
            }
            Err(class_cast(jvm_cast_message(&v.class_name(), c)))
        }
    }
}

/// a class name as the JVM's ClassCastException words it
fn java_class_binary(name: &str) -> String {
    name.to_string()
}

/// The JVM's ClassCastException message for a checkcast: the classes,
/// and their modules where both are the JDK's own (java.base, loaded by
/// the bootstrap loader; the others' modules are not named here)
pub(crate) fn jvm_cast_message(from: &str, to: &str) -> String {
    let (from, to) = (java_class_binary(from), java_class_binary(to));
    if from.starts_with("java.") && to.starts_with("java.") {
        format!("class {from} cannot be cast to class {to} ({from} and {to} are in module java.base of loader 'bootstrap')")
    } else {
        format!("class {from} cannot be cast to class {to}")
    }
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
