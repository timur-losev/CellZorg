// SPDX-License-Identifier: AGPL-3.0-only
// Method: original, implemented from the public Smile binary-JSON format
// specification (Jackson project). No Elastic source code involved.
//
// Smile decoder. Supports: header flags (shared names, shared string
// values, raw binary), shared key / value back-references with table reset
// at 1024 entries, tiny/short/long ASCII and Unicode strings, zigzag VInt
// int32/int64, small ints, 7-bit packed float/double, raw binary, literals.
// 7-bit binary is an error. BigInteger / BigDecimal tokens are explicit
// errors (unused by ES state).
//
// `decode_tree` keeps every value's token type (int vs long, float vs
// double, string vs binary) so a document can be written back unchanged
// (SmileGenerator::tree); `decode` is the JSON view of the same tree, with
// binary rendered as base64 text.

use serde_json::{Map, Number, Value};

/// A Smile value with its token type.
#[derive(Debug, Clone, PartialEq)]
pub enum SmileValue {
    Null,
    Bool(bool),
    /// a 32-bit integer token (small int or 0x24)
    Int(i32),
    /// a 64-bit integer token (0x25)
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    Binary(Vec<u8>),
    Array(Vec<SmileValue>),
    /// fields in document order
    Object(Vec<(String, SmileValue)>),
}

impl SmileValue {
    /// The value of field `name` of an object.
    pub fn get(&self, name: &str) -> Option<&SmileValue> {
        match self {
            SmileValue::Object(fields) => fields.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut SmileValue> {
        match self {
            SmileValue::Object(fields) => fields.iter_mut().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            SmileValue::Int(i) => Some(*i as i64),
            SmileValue::Long(l) => Some(*l),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            SmileValue::String(s) => Some(s),
            _ => None,
        }
    }

    /// The JSON view: integers as numbers, binary as base64 text.
    pub fn to_json(&self) -> Value {
        match self {
            SmileValue::Null => Value::Null,
            SmileValue::Bool(b) => Value::Bool(*b),
            SmileValue::Int(i) => Value::Number(Number::from(*i)),
            SmileValue::Long(l) => Value::Number(Number::from(*l)),
            SmileValue::Float(f) => float_value(*f as f64),
            SmileValue::Double(d) => float_value(*d),
            SmileValue::String(s) => Value::String(s.clone()),
            SmileValue::Binary(b) => Value::String(base64_std(b)),
            SmileValue::Array(a) => Value::Array(a.iter().map(SmileValue::to_json).collect()),
            SmileValue::Object(fields) => {
                let mut map = Map::new();
                for (k, v) in fields {
                    map.insert(k.clone(), v.to_json());
                }
                Value::Object(map)
            }
        }
    }
}

#[derive(Debug)]
pub struct SmileError(pub String);

impl std::fmt::Display for SmileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "smile: {}", self.0)
    }
}

impl std::error::Error for SmileError {}

type R<T> = Result<T, SmileError>;

const MAX_SHARED: usize = 1024;

struct Decoder<'a> {
    b: &'a [u8],
    pos: usize,
    shared_names_enabled: bool,
    shared_values_enabled: bool,
    names: Vec<String>,
    values: Vec<String>,
}

pub fn decode(bytes: &[u8]) -> R<Value> {
    Ok(decode_tree(bytes)?.to_json())
}

pub fn decode_tree(bytes: &[u8]) -> R<SmileValue> {
    if bytes.len() < 4 || &bytes[..3] != b":)\n" {
        return Err(SmileError("missing ':)\\n' header".into()));
    }
    let flags = bytes[3];
    if flags >> 4 != 0 {
        return Err(SmileError(format!("unsupported smile version {}", flags >> 4)));
    }
    let mut d = Decoder {
        b: bytes,
        pos: 4,
        shared_names_enabled: flags & 0x01 != 0,
        shared_values_enabled: flags & 0x02 != 0,
        names: Vec::new(),
        values: Vec::new(),
    };
    d.value()
}

impl<'a> Decoder<'a> {
    fn byte(&mut self) -> R<u8> {
        let v = *self
            .b
            .get(self.pos)
            .ok_or_else(|| SmileError(format!("unexpected end at {}", self.pos)))?;
        self.pos += 1;
        Ok(v)
    }

    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        if self.pos + n > self.b.len() {
            return Err(SmileError(format!("need {n} bytes at {}", self.pos)));
        }
        let s = &self.b[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    /// Smile VInt: 7 bits per byte (MSB clear), terminal byte has MSB set
    /// and carries 6 bits.
    fn vint(&mut self) -> R<u64> {
        let mut v: u64 = 0;
        loop {
            let b = self.byte()?;
            if b & 0x80 != 0 {
                return Ok((v << 6) | (b & 0x3F) as u64);
            }
            v = (v << 7) | b as u64;
        }
    }

    fn zigzag(v: u64) -> i64 {
        ((v >> 1) as i64) ^ -((v & 1) as i64)
    }

    fn until_end_marker(&mut self) -> R<&'a [u8]> {
        let start = self.pos;
        while self.byte()? != 0xFC {}
        Ok(&self.b[start..self.pos - 1])
    }

    fn utf8(bytes: &[u8]) -> R<String> {
        String::from_utf8(bytes.to_vec()).map_err(|_| SmileError("invalid UTF-8".into()))
    }

    fn add_shared(table: &mut Vec<String>, s: &str) {
        if table.len() >= MAX_SHARED {
            table.clear();
        }
        table.push(s.to_string());
    }

    fn shared_value_string(&mut self, s: String) -> String {
        if self.shared_values_enabled && s.len() <= 64 {
            Self::add_shared(&mut self.values, &s);
        }
        s
    }

    fn seven_bit_bytes(&mut self, n_bits: usize) -> R<u128> {
        let n_bytes = n_bits.div_ceil(7);
        let mut v: u128 = 0;
        for _ in 0..n_bytes {
            v = (v << 7) | (self.byte()? & 0x7F) as u128;
        }
        Ok(v)
    }

    fn value(&mut self) -> R<SmileValue> {
        let t = self.byte()?;
        match t {
            0x01..=0x1F => {
                let i = (t - 1) as usize;
                let s = self.values.get(i).cloned().ok_or_else(|| SmileError(format!("bad shared value ref {i}")))?;
                Ok(SmileValue::String(s))
            }
            0x20 => Ok(SmileValue::String(String::new())),
            0x21 => Ok(SmileValue::Null),
            0x22 => Ok(SmileValue::Bool(false)),
            0x23 => Ok(SmileValue::Bool(true)),
            0x24 => {
                let v = Self::zigzag(self.vint()?);
                Ok(SmileValue::Int(i32::try_from(v).map_err(|_| SmileError(format!("int token out of range: {v}")))?))
            }
            0x25 => Ok(SmileValue::Long(Self::zigzag(self.vint()?))),
            0x28 => {
                let bits = self.seven_bit_bytes(32)? as u32;
                Ok(SmileValue::Float(f32::from_bits(bits)))
            }
            0x29 => {
                let bits = self.seven_bit_bytes(64)? as u64;
                Ok(SmileValue::Double(f64::from_bits(bits)))
            }
            0x26 | 0x2A => Err(SmileError("BigInteger/BigDecimal not supported".into())),
            0x40..=0x5F => {
                let s = Self::utf8(self.take((t & 0x1F) as usize + 1)?)?;
                Ok(SmileValue::String(self.shared_value_string(s)))
            }
            0x60..=0x7F => {
                let s = Self::utf8(self.take((t & 0x1F) as usize + 33)?)?;
                Ok(SmileValue::String(self.shared_value_string(s)))
            }
            0x80..=0x9F => {
                let s = Self::utf8(self.take((t & 0x1F) as usize + 2)?)?;
                Ok(SmileValue::String(self.shared_value_string(s)))
            }
            0xA0..=0xBF => {
                let s = Self::utf8(self.take((t & 0x1F) as usize + 34)?)?;
                Ok(SmileValue::String(self.shared_value_string(s)))
            }
            0xC0..=0xDF => Ok(SmileValue::Int(Self::zigzag((t & 0x1F) as u64) as i32)),
            0xE0 | 0xE4 => {
                let s = Self::utf8(self.until_end_marker()?)?;
                Ok(SmileValue::String(s))
            }
            0xE8 => Err(SmileError(
                "7-bit encoded binary not supported (Elasticsearch writes raw binary)".into(),
            )),
            0xEC..=0xEF => {
                let i = (((t & 0x03) as usize) << 8) | self.byte()? as usize;
                let s = self.values.get(i).cloned().ok_or_else(|| SmileError(format!("bad shared value ref {i}")))?;
                Ok(SmileValue::String(s))
            }
            0xF8 => {
                let mut arr = Vec::new();
                loop {
                    if self.b.get(self.pos) == Some(&0xF9) {
                        self.pos += 1;
                        return Ok(SmileValue::Array(arr));
                    }
                    arr.push(self.value()?);
                }
            }
            0xFA => self.object(),
            0xFD => {
                let len = self.vint()? as usize;
                Ok(SmileValue::Binary(self.take(len)?.to_vec()))
            }
            other => Err(SmileError(format!("unexpected value token {other:#04x} at {}", self.pos - 1))),
        }
    }

    fn object(&mut self) -> R<SmileValue> {
        let mut fields = Vec::new();
        loop {
            let t = self.byte()?;
            let key = match t {
                0xFB => return Ok(SmileValue::Object(fields)),
                0x20 => String::new(),
                0x30..=0x33 => {
                    let i = (((t & 0x03) as usize) << 8) | self.byte()? as usize;
                    self.names.get(i).cloned().ok_or_else(|| SmileError(format!("bad shared name ref {i}")))?
                }
                0x34 => {
                    // long names take a shared-table slot too (Jackson's generator
                    // back-references them)
                    let s = Self::utf8(self.until_end_marker()?)?;
                    if self.shared_names_enabled {
                        Self::add_shared(&mut self.names, &s);
                    }
                    s
                }
                0x40..=0x7F => {
                    let i = (t & 0x3F) as usize;
                    self.names.get(i).cloned().ok_or_else(|| SmileError(format!("bad shared name ref {i}")))?
                }
                0x80..=0xBF => {
                    let s = Self::utf8(self.take((t & 0x3F) as usize + 1)?)?;
                    if self.shared_names_enabled {
                        Self::add_shared(&mut self.names, &s);
                    }
                    s
                }
                0xC0..=0xF7 => {
                    let s = Self::utf8(self.take((t & 0x3F) as usize + 2)?)?;
                    if self.shared_names_enabled {
                        Self::add_shared(&mut self.names, &s);
                    }
                    s
                }
                other => return Err(SmileError(format!("unexpected key token {other:#04x} at {}", self.pos - 1))),
            };
            let v = self.value()?;
            fields.push((key, v));
        }
    }
}

fn float_value(f: f64) -> Value {
    Number::from_f64(f).map(Value::Number).unwrap_or(Value::Null)
}

pub fn base64_std(data: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = match chunk.len() {
            3 => (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8 | chunk[2] as u32,
            2 => (chunk[0] as u32) << 16 | (chunk[1] as u32) << 8,
            _ => (chunk[0] as u32) << 16,
        };
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(A[(n >> (18 - 6 * k) & 0x3F) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
