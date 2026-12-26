// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.nio.txt
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/org.elasticsearch.txt
//     (org.apache.lucene.util.BytesRef: its fields bytes, offset and
//     length, bytesEquals, utf8ToString)
//   server/src/main/java/org/elasticsearch/script/field/BinaryDocValuesField.java
//     (getInternal: a new BytesRef of its own copy each time; toWrapped:
//     ByteBuffer.wrap of a copy)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The byte values a script sees: a binary field's doc values, as
// ScriptDocValues.BytesRefs gives them (BytesRef) and as the field API
// does (ByteBuffer), and the buffers ByteBuffer.wrap makes of a byte[].
//
// A BytesRef is Lucene's: public fields a script reads and writes (its
// byte[], an offset and a length), bytesEquals and compareTo (unsigned)
// over the slice they name, toString in hex, and utf8ToString through
// the Lucene port's UnicodeUtil, which fails where Lucene does. Its
// hashCode, murmurhash3 under a seed each JVM picks at random, is nothing
// to reproduce. The JDK's ByteBuffer is read as its documentation and the
// answers of a running node say: absolute gets against the limit (an
// IndexOutOfBoundsException without a message past it), the multi-byte
// gets in the buffer's byte order (big-endian until order changes it;
// anything but BIG_ENDIAN, null too, makes it little-endian), and
// equals, compareTo and hashCode over the remaining bytes.
//
// JVM artifact: a doc value's bytes are copied out of a reused builder
// (BytesRefBuilder.toBytesRef) before they are handed out; here each
// value handed out is built fresh, which is the same thing.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT};
use crate::value::Value;

pub const BYTES_REF: &str = "org.apache.lucene.util.BytesRef";
pub const BYTE_BUFFER: &str = "java.nio.ByteBuffer";
pub const BUFFER: &str = "java.nio.Buffer";
pub const BYTE_ORDER: &str = "java.nio.ByteOrder";
/// the class of every buffer here (getClass of a heap buffer)
pub const HEAP_BYTE_BUFFER: &str = "java.nio.HeapByteBuffer";
const CHAR_BUFFER: &str = "java.nio.CharBuffer";
const DOUBLE_BUFFER: &str = "java.nio.DoubleBuffer";
const FLOAT_BUFFER: &str = "java.nio.FloatBuffer";
const INT_BUFFER: &str = "java.nio.IntBuffer";
const LONG_BUFFER: &str = "java.nio.LongBuffer";
const SHORT_BUFFER: &str = "java.nio.ShortBuffer";
const COMPARABLE: &str = "java.lang.Comparable";
const LUCENE: &str = "org.apache.lucene.core@10.5.2/org.apache.lucene.util";

/// The other buffers, each with the primitive its get(int) returns
const VIEWS: [(&str, Prim); 6] = [
    (CHAR_BUFFER, Prim::Char),
    (DOUBLE_BUFFER, Prim::Double),
    (FLOAT_BUFFER, Prim::Float),
    (INT_BUFFER, Prim::Int),
    (LONG_BUFFER, Prim::Long),
    (SHORT_BUFFER, Prim::Short),
];

/// A BytesRef: its three public fields. `bytes` is a byte[] (shared with
/// whoever reads the field) or null.
#[derive(Debug)]
pub struct BytesRef {
    pub bytes: RefCell<Value>,
    pub offset: Cell<i32>,
    pub length: Cell<i32>,
}

impl BytesRef {
    /// The byte[] as bytes, None when it is null
    fn array(&self) -> Option<Vec<u8>> {
        match &*self.bytes.borrow() {
            Value::PrimArray(_, items) => Some(items.borrow().iter().map(|v| v.as_i32().unwrap_or(0) as u8).collect()),
            _ => None,
        }
    }

    /// The bytes the fields name, None when they name none
    /// (XContentBuilder writes a BytesRef's slice)
    pub fn slice(&self) -> Option<Vec<u8>> {
        let array = self.array()?;
        let (offset, length) = (self.offset.get(), self.length.get());
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(usize::try_from(length).ok()?)?;
        array.get(start..end).map(<[u8]>::to_vec)
    }

    /// BytesRef.utf8ToString: a char[length], filled by
    /// UnicodeUtil.UTF8toUTF16 from the array at the offset
    pub fn utf8_to_string(&self) -> Result<String, Cause> {
        let length = self.length.get();
        if length < 0 {
            let mut c = Cause::new("negative_array_size_exception", length.to_string());
            c.frames = vec![format!("{LUCENE}.BytesRef.utf8ToString(BytesRef.java:138)")];
            return Err(c);
        }
        let in_utf8 = |line: u32| vec![format!("{LUCENE}.UnicodeUtil.UTF8toUTF16(UnicodeUtil.java:{line})"), format!("{LUCENE}.BytesRef.utf8ToString(BytesRef.java:139)")];
        let Some(array) = self.array() else {
            if length == 0 {
                return Ok(String::new());
            }
            let mut c = Cause::new("null_pointer_exception", "Cannot load from byte/boolean array because \"utf8\" is null");
            c.frames = in_utf8(642);
            return Err(c);
        };
        match core_codec_lucene::unicode_util::utf8_to_utf16_traced(&array, self.offset.get() as i64, length as usize) {
            Ok(units) => Ok(String::from_utf16_lossy(&units)),
            Err(t) => {
                let mut c = Cause::new("array_index_out_of_bounds_exception", format!("Index {} out of bounds for length {}", t.index, t.length));
                c.frames = in_utf8(t.line);
                Err(c)
            }
        }
    }

    /// BytesRef.toString: the slice in hex, as far as the array goes
    fn to_java_string(&self) -> Result<String, Cause> {
        let Some(array) = self.array() else {
            return Err(unsupported_null(BYTES_REF, "toString"));
        };
        let (offset, length) = (self.offset.get() as i64, self.length.get().max(0) as i64);
        let mut hex = Vec::new();
        for i in offset..offset + length {
            match usize::try_from(i).ok().and_then(|i| array.get(i)) {
                Some(b) => hex.push(format!("{b:x}")),
                None => {
                    let mut c = Cause::new("array_index_out_of_bounds_exception", format!("Index {i} out of bounds for length {}", array.len()));
                    c.frames = vec![format!("{LUCENE}.BytesRef.toString(BytesRef.java:153)")];
                    return Err(c);
                }
            }
        }
        Ok(format!("[{}]", hex.join(" ")))
    }

    /// The slices bytesEquals and compareTo compare (Arrays.equals and
    /// Arrays.compareUnsigned over offset..offset + length of each)
    fn slices(&self, other: &BytesRef, method: &str) -> Result<(Vec<u8>, Vec<u8>), Cause> {
        let (Some(a), Some(b)) = (self.array(), other.array()) else {
            return Err(unsupported_null(BYTES_REF, method));
        };
        let range = |array: &[u8], r: &BytesRef| -> Option<Vec<u8>> {
            let start = usize::try_from(r.offset.get()).ok()?;
            let end = usize::try_from(r.offset.get() as i64 + r.length.get() as i64).ok()?;
            array.get(start..end).map(<[u8]>::to_vec)
        };
        match (range(&a, self), range(&b, other)) {
            (Some(x), Some(y)) => Ok((x, y)),
            // Arrays.rangeCheck past the end of this one's array
            (None, _) if self.offset.get() >= 0 && self.length.get() >= 0 && method == "bytesEquals" => {
                let mut c = Cause::new(
                    "array_index_out_of_bounds_exception",
                    format!("Array index out of range: {}", self.offset.get() as i64 + self.length.get() as i64),
                );
                c.frames = vec![
                    "java.base/java.util.Arrays.rangeCheck(Arrays.java:725)".to_string(),
                    "java.base/java.util.Arrays.equals(Arrays.java:2699)".to_string(),
                    format!("{LUCENE}.BytesRef.bytesEquals(BytesRef.java:91)"),
                ];
                Err(c)
            }
            _ => Err(Cause::new(
                "unsupported_operation_exception",
                format!("[{BYTES_REF}, {method}] over a slice outside its array is not supported yet"),
            )),
        }
    }

    fn bytes_equals(&self, other: &BytesRef) -> Result<bool, Cause> {
        self.slices(other, "bytesEquals").map(|(a, b)| a == b)
    }
}

/// BytesRef.equals: bytesEquals of another BytesRef, without its
/// failures where the slices are out of their arrays
pub fn bytes_ref_equals(a: &BytesRef, b: &BytesRef) -> bool {
    matches!(a.bytes_equals(b), Ok(true))
}

fn unsupported_null(class: &str, method: &str) -> Cause {
    Cause::new("unsupported_operation_exception", format!("[{class}, {method}] without bytes is not supported yet"))
}

/// What a buffer reads: a doc value's own bytes, or the byte[] it wraps
/// (whose later writes it sees)
#[derive(Debug)]
pub enum Backing {
    Bytes(Rc<[u8]>),
    Array(Rc<RefCell<Vec<Value>>>),
}

/// A heap ByteBuffer: its backing, position and limit, and its byte
/// order (big-endian: true)
#[derive(Debug)]
pub struct Buffer {
    pub backing: Backing,
    pub position: usize,
    pub limit: usize,
    pub capacity: usize,
    pub big_endian: Cell<bool>,
}

/// The JDK frames of an absolute get past the limit, below the
/// HeapByteBuffer method (Buffer.checkIndex(int): 767; (int, int): 778)
fn check_index_frames(method: &str, check_line: u32, line: u32) -> Vec<String> {
    let mut frames: Vec<String> = [
        "java.nio.Buffer$1.apply(Buffer.java:756)",
        "java.nio.Buffer$1.apply(Buffer.java:753)",
        "jdk.internal.util.Preconditions$4.apply(Preconditions.java:213)",
        "jdk.internal.util.Preconditions$4.apply(Preconditions.java:210)",
        "jdk.internal.util.Preconditions.outOfBounds(Preconditions.java:98)",
        "jdk.internal.util.Preconditions.outOfBoundsCheckIndex(Preconditions.java:106)",
        "jdk.internal.util.Preconditions.checkIndex(Preconditions.java:302)",
    ]
    .iter()
    .map(|f| format!("java.base/{f}"))
    .collect();
    frames.push(format!("java.base/java.nio.Buffer.checkIndex(Buffer.java:{check_line})"));
    frames.push(format!("java.base/java.nio.HeapByteBuffer.{method}(HeapByteBuffer.java:{line})"));
    frames
}

/// An IndexOutOfBoundsException as the JDK's buffers throw it: no message
fn index_out_of_bounds(frames: Vec<String>) -> Cause {
    let mut c = Cause::new("index_out_of_bounds_exception", "");
    c.reason = None;
    c.frames = frames;
    c
}

impl Buffer {
    fn byte(&self, i: usize) -> i8 {
        match &self.backing {
            Backing::Bytes(b) => b[i] as i8,
            Backing::Array(a) => a.borrow().get(i).and_then(Value::as_i32).unwrap_or(0) as i8,
        }
    }

    fn remaining(&self) -> Vec<i8> {
        (self.position..self.limit).map(|i| self.byte(i)).collect()
    }

    /// ByteBuffer.equals: the remaining bytes, whatever the order
    pub fn content_equals(&self, other: &Buffer) -> bool {
        self.remaining() == other.remaining()
    }

    /// ByteBuffer.hashCode: over the remaining bytes, last to first
    pub fn java_hash_code(&self) -> i32 {
        (self.position..self.limit).rev().fold(1i32, |h, i| h.wrapping_mul(31).wrapping_add(self.byte(i) as i32))
    }

    /// ByteBuffer.compareTo: the first remaining pair that differs, as
    /// Byte.compare does, else the difference of the remaining lengths
    fn compare(&self, other: &Buffer) -> i32 {
        let (a, b) = (self.remaining(), other.remaining());
        match a.iter().zip(&b).find(|(x, y)| x != y) {
            Some((x, y)) => *x as i32 - *y as i32,
            None => a.len() as i32 - b.len() as i32,
        }
    }

    /// HeapByteBuffer.toString
    fn to_java_string(&self) -> String {
        format!("java.nio.HeapByteBuffer[pos={} lim={} cap={}]", self.position, self.limit, self.capacity)
    }

    /// `size` bytes from `index`, in the buffer's order, after the bounds
    /// check of the absolute get `method` (its line in HeapByteBuffer)
    fn read(&self, index: &Value, size: usize, method: &str, line: u32) -> Result<u64, Cause> {
        let i = index.as_i32().unwrap_or(0);
        if i < 0 || i as usize + size > self.limit {
            return Err(index_out_of_bounds(check_index_frames(method, if size == 1 { 767 } else { 778 }, line)));
        }
        let bytes = (0..size).map(|k| self.byte(i as usize + k) as u8);
        Ok(match self.big_endian.get() {
            true => bytes.fold(0u64, |v, b| (v << 8) | b as u64),
            false => bytes.rev().fold(0u64, |v, b| (v << 8) | b as u64),
        })
    }
}

pub fn resolve_class(name: &str) -> Option<&'static str> {
    Some(match name {
        "BytesRef" | BYTES_REF => BYTES_REF,
        "ByteBuffer" | BYTE_BUFFER => BYTE_BUFFER,
        "Buffer" | BUFFER => BUFFER,
        "ByteOrder" | BYTE_ORDER => BYTE_ORDER,
        "CharBuffer" | CHAR_BUFFER => CHAR_BUFFER,
        "DoubleBuffer" | DOUBLE_BUFFER => DOUBLE_BUFFER,
        "FloatBuffer" | FLOAT_BUFFER => FLOAT_BUFFER,
        "IntBuffer" | INT_BUFFER => INT_BUFFER,
        "LongBuffer" | LONG_BUFFER => LONG_BUFFER,
        "ShortBuffer" | SHORT_BUFFER => SHORT_BUFFER,
        _ => return None,
    })
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    Some(match class {
        BYTES_REF => &[BYTES_REF, COMPARABLE, OBJECT],
        BYTE_BUFFER => &[BYTE_BUFFER, BUFFER, COMPARABLE, OBJECT],
        HEAP_BYTE_BUFFER => &[HEAP_BYTE_BUFFER, BYTE_BUFFER, BUFFER, COMPARABLE, OBJECT],
        BUFFER => &[BUFFER, OBJECT],
        BYTE_ORDER => &[BYTE_ORDER, OBJECT],
        CHAR_BUFFER => &[CHAR_BUFFER, BUFFER, COMPARABLE, OBJECT],
        DOUBLE_BUFFER => &[DOUBLE_BUFFER, BUFFER, COMPARABLE, OBJECT],
        FLOAT_BUFFER => &[FLOAT_BUFFER, BUFFER, COMPARABLE, OBJECT],
        INT_BUFFER => &[INT_BUFFER, BUFFER, COMPARABLE, OBJECT],
        LONG_BUFFER => &[LONG_BUFFER, BUFFER, COMPARABLE, OBJECT],
        SHORT_BUFFER => &[SHORT_BUFFER, BUFFER, COMPARABLE, OBJECT],
        _ => return None,
    })
}

/// A public field of a class (BytesRef's), as its type
pub fn field_type(class: &str, name: &str) -> Option<Ty> {
    match (class, name) {
        (BYTES_REF, "bytes") => Some(Ty::class("byte[]")),
        (BYTES_REF, "offset" | "length") => Some(Ty::Prim(Prim::Int)),
        _ => None,
    }
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let s = |params: Vec<Ty>, ret: Ty| Some(Sig { params, ret });
    let int = || Ty::Prim(Prim::Int);
    match (class, name, arity) {
        (BYTES_REF, "bytesEquals", 1) => s(vec![Ty::class(BYTES_REF)], Ty::Prim(Prim::Boolean)),
        (BYTES_REF, "utf8ToString", 0) => s(vec![], Ty::class(crate::types::STRING)),
        (BYTES_REF | BYTE_BUFFER, "hashCode", 0) => s(vec![], int()),
        // Comparable.compareTo(def)
        (BYTES_REF | BYTE_BUFFER, "compareTo", 1) => s(vec![Ty::Def], int()),
        (BUFFER | BYTE_BUFFER, "limit", 0) => s(vec![], int()),
        (BYTE_BUFFER, "get", 1) => s(vec![int()], Ty::Prim(Prim::Byte)),
        (BYTE_BUFFER, "getChar", 1) => s(vec![int()], Ty::Prim(Prim::Char)),
        (BYTE_BUFFER, "getDouble", 1) => s(vec![int()], Ty::Prim(Prim::Double)),
        (BYTE_BUFFER, "getFloat", 1) => s(vec![int()], Ty::Prim(Prim::Float)),
        (BYTE_BUFFER, "getInt", 1) => s(vec![int()], int()),
        (BYTE_BUFFER, "getLong", 1) => s(vec![int()], Ty::Prim(Prim::Long)),
        (BYTE_BUFFER, "getShort", 1) => s(vec![int()], Ty::Prim(Prim::Short)),
        (BYTE_BUFFER, "order", 0) => s(vec![], Ty::class(BYTE_ORDER)),
        (BYTE_BUFFER, "order", 1) => s(vec![Ty::class(BYTE_ORDER)], Ty::class(BYTE_BUFFER)),
        (BYTE_BUFFER, "asCharBuffer", 0) => s(vec![], Ty::class(CHAR_BUFFER)),
        (BYTE_BUFFER, "asDoubleBuffer", 0) => s(vec![], Ty::class(DOUBLE_BUFFER)),
        (BYTE_BUFFER, "asFloatBuffer", 0) => s(vec![], Ty::class(FLOAT_BUFFER)),
        (BYTE_BUFFER, "asIntBuffer", 0) => s(vec![], Ty::class(INT_BUFFER)),
        (BYTE_BUFFER, "asLongBuffer", 0) => s(vec![], Ty::class(LONG_BUFFER)),
        (BYTE_BUFFER, "asShortBuffer", 0) => s(vec![], Ty::class(SHORT_BUFFER)),
        (c, "get", 1) => VIEWS.iter().find(|(v, _)| *v == c).and_then(|(_, p)| s(vec![int()], Ty::Prim(*p))),
        _ => None,
    }
}

pub fn static_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let bytes = || Ty::class("byte[]");
    let int = || Ty::Prim(Prim::Int);
    match (class, name, arity) {
        (BYTE_BUFFER, "wrap", 1) => Some(Sig { params: vec![bytes()], ret: Ty::class(BYTE_BUFFER) }),
        (BYTE_BUFFER, "wrap", 3) => Some(Sig { params: vec![bytes(), int(), int()], ret: Ty::class(BYTE_BUFFER) }),
        _ => None,
    }
}

pub fn static_field(class: &str, name: &str) -> Option<(Ty, Value)> {
    match (class, name) {
        (BYTE_ORDER, "BIG_ENDIAN") => Some((Ty::class(BYTE_ORDER), order_value(true))),
        (BYTE_ORDER, "LITTLE_ENDIAN") => Some((Ty::class(BYTE_ORDER), order_value(false))),
        _ => None,
    }
}

fn order_value(big_endian: bool) -> Value {
    Value::Obj(crate::time::Obj::Const(BYTE_ORDER, if big_endian { "BIG_ENDIAN" } else { "LITTLE_ENDIAN" }))
}

fn byte_array(bytes: &[u8]) -> Value {
    Value::PrimArray(Prim::Byte, Rc::new(RefCell::new(bytes.iter().map(|&b| Value::Byte(b as i8)).collect())))
}

/// A binary doc value as ScriptDocValues.BytesRefs gives it: a new
/// BytesRef over its own copy of the bytes
pub fn bytes_ref_value(bytes: &[u8]) -> Value {
    Value::Obj(crate::time::Obj::BytesRef(Rc::new(BytesRef {
        bytes: RefCell::new(byte_array(bytes)),
        offset: Cell::new(0),
        length: Cell::new(bytes.len() as i32),
    })))
}

/// A binary doc value as the field API gives it (BinaryDocValuesField
/// .toWrapped: ByteBuffer.wrap of its bytes)
pub fn buffer_value(bytes: Rc<[u8]>) -> Value {
    let len = bytes.len();
    Value::Obj(crate::time::Obj::ByteBuffer(Rc::new(Buffer {
        backing: Backing::Bytes(bytes),
        position: 0,
        limit: len,
        capacity: len,
        big_endian: Cell::new(true),
    })))
}

/// ByteBuffer.wrap(byte[]) and wrap(byte[], offset, length)
pub fn call_static(class: &str, name: &str, args: &[Value]) -> Option<Result<Value, Cause>> {
    if (class, name) != (BYTE_BUFFER, "wrap") {
        return None;
    }
    let wrap_frame = |line: u32| format!("java.base/java.nio.ByteBuffer.wrap(ByteBuffer.java:{line})");
    let array = match &args[0] {
        Value::PrimArray(Prim::Byte, a) => a.clone(),
        Value::Null => {
            let (what, frames) = match args.len() {
                1 => ("array", vec![wrap_frame(472)]),
                _ => ("buf", vec!["java.base/java.nio.HeapByteBuffer.<init>(HeapByteBuffer.java:89)".to_string(), wrap_frame(443)]),
            };
            let mut c = Cause::new("null_pointer_exception", format!("Cannot read the array length because \"{what}\" is null"));
            c.frames = frames;
            return Some(Err(c));
        }
        _ => unreachable!("wrap takes a byte[]"),
    };
    let capacity = array.borrow().len();
    let (offset, length) = match args.len() {
        3 => (args[1].as_i32().unwrap_or(0), args[2].as_i32().unwrap_or(0)),
        _ => (0, capacity as i32),
    };
    if offset < 0 || length < 0 || offset as i64 + length as i64 > capacity as i64 {
        return Some(Err(index_out_of_bounds(vec![wrap_frame(445)])));
    }
    Some(Ok(Value::Obj(crate::time::Obj::ByteBuffer(Rc::new(Buffer {
        backing: Backing::Array(array),
        position: offset as usize,
        limit: (offset + length) as usize,
        capacity,
        big_endian: Cell::new(true),
    })))))
}

/// toString of a BytesRef whose fields may name bytes it lacks: what
/// string concatenation and the like print (the failure as Java would
/// throw it is the method call's)
pub fn bytes_ref_string(r: &BytesRef) -> String {
    r.to_java_string().unwrap_or_default()
}

pub fn buffer_string(b: &Buffer) -> String {
    b.to_java_string()
}

fn unsupported(class: &str, name: &str, arity: usize) -> Cause {
    Cause::new("unsupported_operation_exception", format!("method [{class}, {name}/{arity}] is not supported yet"))
}

/// A BytesRef's field, read
pub fn bytes_ref_field(r: &BytesRef, name: &str) -> Option<Value> {
    Some(match name {
        "bytes" => r.bytes.borrow().clone(),
        "offset" => Value::Int(r.offset.get()),
        "length" => Value::Int(r.length.get()),
        _ => return None,
    })
}

/// A BytesRef's field, written (None: no such field); a def store of a
/// value of another type than the field's fails as the cast would
pub fn set_bytes_ref_field(r: &BytesRef, name: &str, v: Value) -> Option<Result<(), Cause>> {
    let cast = |to: &str| {
        Err(Cause::new(
            "unsupported_operation_exception",
            format!("storing a [{}] in the [{to}] field [{BYTES_REF}, {name}] is not supported yet", v.class_name()),
        ))
    };
    Some(match (name, &v) {
        ("bytes", Value::PrimArray(Prim::Byte, _) | Value::Null) => {
            *r.bytes.borrow_mut() = v.clone();
            Ok(())
        }
        ("offset" | "length", Value::Int(i)) => {
            if name == "offset" { &r.offset } else { &r.length }.set(*i);
            Ok(())
        }
        ("bytes", _) => cast("byte[]"),
        ("offset" | "length", _) => cast("int"),
        _ => return None,
    })
}

pub fn bytes_ref_call(this: &BytesRef, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args.len()) {
        ("utf8ToString", 0) => this.utf8_to_string().map(|s| Value::str(&s)),
        ("toString", 0) => this.to_java_string().map(|s| Value::str(&s)),
        // murmurhash3 of the slice, under a fixed seed where Lucene picks
        // one at random for each JVM (StringHelper.GOOD_FAST_HASH_SEED)
        ("hashCode", 0) => Ok(Value::Int(match this.slice() {
            Some(bytes) => core_codec_lucene::string_helper::murmurhash3_x86_32(&bytes, 0),
            None => return Err(unsupported_null(BYTES_REF, "hashCode")),
        })),
        // BytesRef.equals: bytesEquals of another BytesRef
        ("equals", 1) => match &args[0] {
            Value::Obj(crate::time::Obj::BytesRef(o)) => this.bytes_equals(o).map(Value::Bool).map_err(|mut c| {
                if !c.frames.is_empty() {
                    c.frames.push(format!("{LUCENE}.BytesRef.equals(BytesRef.java:128)"));
                }
                c
            }),
            _ => Ok(Value::Bool(false)),
        },
        ("bytesEquals", 1) => match &args[0] {
            Value::Obj(crate::time::Obj::BytesRef(o)) => this.bytes_equals(o).map(Value::Bool),
            Value::Null => {
                let mut c = Cause::new("null_pointer_exception", "Cannot read field \"bytes\" because \"other\" is null");
                c.frames = vec![format!("{LUCENE}.BytesRef.bytesEquals(BytesRef.java:91)")];
                Err(c)
            }
            _ => unreachable!("bytesEquals takes a BytesRef"),
        },
        // Comparable.compareTo: Arrays.compareUnsigned
        ("compareTo", 1) => match &args[0] {
            Value::Obj(crate::time::Obj::BytesRef(o)) => {
                let (a, b) = this.slices(o, "compareTo")?;
                Ok(Value::Int(compare_unsigned(&a, &b)))
            }
            _ => Err(unsupported(BYTES_REF, name, 1)),
        },
        (n, a) => Err(unsupported(BYTES_REF, n, a)),
    }
}

/// Arrays.compareUnsigned: the first pair that differs, compared as
/// unsigned bytes, else the difference of the lengths
fn compare_unsigned(a: &[u8], b: &[u8]) -> i32 {
    match a.iter().zip(b).find(|(x, y)| x != y) {
        Some((x, y)) => *x as i32 - *y as i32,
        None => a.len() as i32 - b.len() as i32,
    }
}

pub fn buffer_call(this: &Rc<Buffer>, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args.len()) {
        ("limit", 0) => Ok(Value::Int(this.limit as i32)),
        ("hashCode", 0) => Ok(Value::Int(this.java_hash_code())),
        ("get", 1) => this.read(&args[0], 1, "get", 180).map(|v| Value::Byte(v as u8 as i8)),
        ("getShort", 1) => this.read(&args[0], 2, "getShort", 444).map(|v| Value::Short(v as u16 as i16)),
        ("getChar", 1) => this.read(&args[0], 2, "getChar", 392).map(|v| Value::Char(v as u16)),
        ("getInt", 1) => this.read(&args[0], 4, "getInt", 496).map(|v| Value::Int(v as u32 as i32)),
        ("getFloat", 1) => this.read(&args[0], 4, "getFloat", 601).map(|v| Value::Float(f32::from_bits(v as u32))),
        ("getLong", 1) => this.read(&args[0], 8, "getLong", 548).map(|v| Value::Long(v as i64)),
        ("getDouble", 1) => this.read(&args[0], 8, "getDouble", 657).map(|v| Value::Double(f64::from_bits(v))),
        ("order", 0) => Ok(order_value(this.big_endian.get())),
        // ByteBuffer.order(bo): big-endian only for BIG_ENDIAN itself
        ("order", 1) => {
            let big = matches!(&args[0], Value::Obj(crate::time::Obj::Const(BYTE_ORDER, "BIG_ENDIAN")));
            this.big_endian.set(big);
            Ok(Value::Obj(crate::time::Obj::ByteBuffer(this.clone())))
        }
        ("compareTo", 1) => match &args[0] {
            Value::Obj(crate::time::Obj::ByteBuffer(o)) => Ok(Value::Int(this.compare(o))),
            _ => Err(unsupported(BYTE_BUFFER, name, 1)),
        },
        (n, a) => Err(unsupported(BYTE_BUFFER, n, a)),
    }
}

pub fn order_call(name: &str, args: &[Value]) -> Result<Value, Cause> {
    Err(unsupported(BYTE_ORDER, name, args.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buffer(bytes: &[u8]) -> Rc<Buffer> {
        let Value::Obj(crate::time::Obj::ByteBuffer(b)) = buffer_value(Rc::from(bytes)) else { panic!() };
        b
    }

    fn bytes_ref(bytes: &[u8]) -> Rc<BytesRef> {
        let Value::Obj(crate::time::Obj::BytesRef(r)) = bytes_ref_value(bytes) else { panic!() };
        r
    }

    #[test]
    fn buffers_read_in_their_byte_order() {
        let b = buffer(b"Some binary blob");
        assert!(matches!(buffer_call(&b, "getInt", &[Value::Int(0)]), Ok(Value::Int(1399811429))));
        assert_eq!(b.java_hash_code(), -2086009039);
        buffer_call(&b, "order", &[Value::Null]).unwrap();
        assert!(matches!(buffer_call(&b, "getInt", &[Value::Int(0)]), Ok(Value::Int(1701670739))));
        assert!(matches!(buffer_call(&b, "getLong", &[Value::Int(0)]), Ok(Value::Long(7955998108006838099))));
        let e = buffer_call(&b, "getInt", &[Value::Int(13)]).unwrap_err();
        assert_eq!((e.kind.as_str(), e.reason.as_deref()), ("index_out_of_bounds_exception", None));
        assert_eq!(e.frames.last().map(String::as_str), Some("java.base/java.nio.HeapByteBuffer.getInt(HeapByteBuffer.java:496)"));
    }

    #[test]
    fn bytes_refs_follow_their_fields() {
        let a = bytes_ref(b"Some");
        assert_eq!(a.to_java_string().unwrap(), "[53 6f 6d 65]");
        a.offset.set(1);
        a.length.set(2);
        assert_eq!(a.utf8_to_string().unwrap(), "om");
        let b = bytes_ref(b"Some");
        assert!(matches!(bytes_ref_call(&a, "compareTo", &[Value::Obj(crate::time::Obj::BytesRef(b))]), Ok(Value::Int(28))));
        a.length.set(6);
        let e = a.utf8_to_string().unwrap_err();
        assert_eq!(e.reason.as_deref(), Some("Index 4 out of bounds for length 4"));
        a.length.set(-1);
        assert_eq!(a.utf8_to_string().unwrap_err().kind, "negative_array_size_exception");
        let e = bytes_ref(&[0xf0, 0x9f, 0x98]).utf8_to_string().unwrap_err();
        assert_eq!(e.frames[0], format!("{LUCENE}.UnicodeUtil.UTF8toUTF16(UnicodeUtil.java:654)"));
    }
}
